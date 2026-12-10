//! Bounded bytecode compiler and backtracking VM for `TextReplace` regular expressions.

use std::collections::HashSet;
use std::sync::Arc;

use super::regex_parser::{
    ClassItem, RegexAst, RegexFlags, RegexParser, MAX_REGEX_STACK_DEPTH,
};
use super::text_replace::{
    expand_regex_replacement, push_char_capped, MAX_TEXT_REPLACE_OUTPUT_BYTES,
};

const MAX_REGEX_STEPS: usize = 50_000;
const MAX_REGEX_OPS: usize = 2048;

#[derive(Clone, Debug)]
enum RegexOp {
    Char(char),
    Dot,
    Class {
        negated: bool,
        items: Arc<[ClassItem]>,
    },
    AnchorStart,
    AnchorEnd,
    WordBoundary(bool),
    Save(usize),
    Jump(usize),
    Split(usize, usize),
    Match,
}

pub(super) struct CompiledRegex {
    ops: Vec<RegexOp>,
    num_groups: usize,
    flags: RegexFlags,
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn chars_match(a: char, b: char, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if ignore_case {
        a.eq_ignore_ascii_case(&b)
    } else {
        false
    }
}

fn class_item_matches(item: &ClassItem, c: char, ignore_case: bool) -> bool {
    match *item {
        ClassItem::Single(ch) => chars_match(c, ch, ignore_case),
        ClassItem::Range(lo, hi) => {
            if ignore_case {
                let cl = c.to_ascii_lowercase();
                let ll = lo.to_ascii_lowercase();
                let hl = hi.to_ascii_lowercase();
                (cl >= ll && cl <= hl) || (c >= lo && c <= hi)
            } else {
                c >= lo && c <= hi
            }
        }
        ClassItem::Digit => c.is_ascii_digit(),
        ClassItem::NonDigit => !c.is_ascii_digit(),
        ClassItem::Word => is_word_char(c),
        ClassItem::NonWord => !is_word_char(c),
        ClassItem::Space => c.is_whitespace(),
        ClassItem::NonSpace => !c.is_whitespace(),
    }
}

fn push_regex_op(ops: &mut Vec<RegexOp>, op: RegexOp) -> Option<()> {
    if ops.len() >= MAX_REGEX_OPS {
        return None;
    }
    ops.push(op);
    Some(())
}

fn compile_ast(ast: &RegexAst, ops: &mut Vec<RegexOp>, compile_steps: &mut usize) -> Option<()> {
    *compile_steps = compile_steps.saturating_add(1);
    if *compile_steps > MAX_REGEX_OPS * 2 || ops.len() >= MAX_REGEX_OPS {
        return None;
    }
    match ast {
        RegexAst::Empty => Some(()),
        RegexAst::Literal(c) => push_regex_op(ops, RegexOp::Char(*c)),
        RegexAst::Dot => push_regex_op(ops, RegexOp::Dot),
        RegexAst::Class { negated, items } => push_regex_op(
            ops,
            RegexOp::Class {
                negated: *negated,
                items: Arc::clone(items),
            },
        ),
        RegexAst::AnchorStart => push_regex_op(ops, RegexOp::AnchorStart),
        RegexAst::AnchorEnd => push_regex_op(ops, RegexOp::AnchorEnd),
        RegexAst::WordBoundary(neg) => push_regex_op(ops, RegexOp::WordBoundary(*neg)),
        RegexAst::Seq(items) => {
            for item in items {
                compile_ast(item, ops, compile_steps)?;
            }
            Some(())
        }
        RegexAst::Group { index, inner } => {
            if let Some(idx) = index {
                push_regex_op(ops, RegexOp::Save(idx * 2))?;
                compile_ast(inner, ops, compile_steps)?;
                push_regex_op(ops, RegexOp::Save(idx * 2 + 1))?;
            } else {
                compile_ast(inner, ops, compile_steps)?;
            }
            Some(())
        }
        RegexAst::Alt(branches) => {
            let mut jump_ends = Vec::with_capacity(branches.len());
            for (i, branch) in branches.iter().enumerate() {
                if i + 1 < branches.len() {
                    let split_idx = ops.len();
                    push_regex_op(ops, RegexOp::Split(0, 0))?;
                    let left_start = ops.len();
                    compile_ast(branch, ops, compile_steps)?;
                    let jump_idx = ops.len();
                    push_regex_op(ops, RegexOp::Jump(0))?;
                    jump_ends.push(jump_idx);
                    let right_start = ops.len();
                    ops[split_idx] = RegexOp::Split(left_start, right_start);
                } else {
                    compile_ast(branch, ops, compile_steps)?;
                }
            }
            let end = ops.len();
            for j in jump_ends {
                ops[j] = RegexOp::Jump(end);
            }
            Some(())
        }
        RegexAst::Repeat {
            inner,
            min,
            max,
            lazy,
        } => {
            if *min > MAX_REGEX_OPS {
                return None;
            }
            for _ in 0..*min {
                if ops.len() >= MAX_REGEX_OPS {
                    return None;
                }
                compile_ast(inner, ops, compile_steps)?;
            }
            match max {
                None => {
                    if ops.len().saturating_add(2) > MAX_REGEX_OPS {
                        return None;
                    }
                    let split_idx = ops.len();
                    push_regex_op(ops, RegexOp::Split(0, 0))?;
                    let body_start = ops.len();
                    compile_ast(inner, ops, compile_steps)?;
                    push_regex_op(ops, RegexOp::Jump(split_idx))?;
                    let exit = ops.len();
                    ops[split_idx] = if *lazy {
                        RegexOp::Split(exit, body_start)
                    } else {
                        RegexOp::Split(body_start, exit)
                    };
                }
                Some(m) => {
                    let extra = m.saturating_sub(*min);
                    if extra > MAX_REGEX_OPS || ops.len().saturating_add(extra) > MAX_REGEX_OPS {
                        return None;
                    }
                    for _ in 0..extra {
                        if ops.len() >= MAX_REGEX_OPS {
                            return None;
                        }
                        let split_idx = ops.len();
                        push_regex_op(ops, RegexOp::Split(0, 0))?;
                        let body_start = ops.len();
                        compile_ast(inner, ops, compile_steps)?;
                        let exit = ops.len();
                        ops[split_idx] = if *lazy {
                            RegexOp::Split(exit, body_start)
                        } else {
                            RegexOp::Split(body_start, exit)
                        };
                    }
                }
            }
            Some(())
        }
    }
}

impl CompiledRegex {
    pub(super) fn parse_spec(spec: &str) -> Option<Self> {
        let (pattern, flags) = if let Some(rest) = spec.strip_prefix('/') {
            if let Some(last_slash) = rest.rfind('/') {
                let pat = &rest[..last_slash];
                let flag_str = &rest[last_slash + 1..];
                if flag_str
                    .chars()
                    .all(|c| matches!(c, 'g' | 'i' | 'm' | 's' | 'u'))
                {
                    (
                        pat,
                        RegexFlags {
                            global: flag_str.contains('g'),
                            ignore_case: flag_str.contains('i'),
                            multiline: flag_str.contains('m'),
                            dot_all: flag_str.contains('s'),
                        },
                    )
                } else {
                    (
                        spec,
                        RegexFlags {
                            global: true,
                            ignore_case: false,
                            multiline: false,
                            dot_all: false,
                        },
                    )
                }
            } else {
                (
                    spec,
                    RegexFlags {
                        global: true,
                        ignore_case: false,
                        multiline: false,
                        dot_all: false,
                    },
                )
            }
        } else {
            (
                spec,
                RegexFlags {
                    global: true,
                    ignore_case: false,
                    multiline: false,
                    dot_all: false,
                },
            )
        };

        let mut parser = RegexParser::new(pattern);
        let ast = parser.parse_alt(0)?;
        if parser.pos != parser.chars.len() {
            return None;
        }
        let mut ops = Vec::new();
        let mut compile_steps = 0usize;
        push_regex_op(&mut ops, RegexOp::Save(0))?;
        compile_ast(&ast, &mut ops, &mut compile_steps)?;
        push_regex_op(&mut ops, RegexOp::Save(1))?;
        push_regex_op(&mut ops, RegexOp::Match)?;

        Some(Self {
            ops,
            num_groups: parser.next_group,
            flags,
        })
    }

    fn match_at(
        &self,
        chars: &[char],
        start_pos: usize,
        steps: &mut usize,
    ) -> Option<Vec<Option<usize>>> {
        let slots_len = self.num_groups * 2;
        let mut stack: Vec<(usize, usize, Vec<Option<usize>>)> =
            vec![(0, start_pos, vec![None; slots_len])];
        let mut visited: HashSet<(usize, usize)> = HashSet::new();

        while let Some((mut pc, mut pos, mut slots)) = stack.pop() {
            loop {
                *steps = steps.saturating_add(1);
                if *steps > MAX_REGEX_STEPS {
                    return None;
                }
                let Some(op) = self.ops.get(pc) else {
                    break;
                };
                match op {
                    RegexOp::Char(expected) => {
                        if let Some(&actual) = chars.get(pos) {
                            if chars_match(actual, *expected, self.flags.ignore_case) {
                                pos += 1;
                                pc += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    RegexOp::Dot => {
                        if let Some(&actual) = chars.get(pos) {
                            if self.flags.dot_all || actual != '\n' {
                                pos += 1;
                                pc += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    RegexOp::Class { negated, items } => {
                        if let Some(&actual) = chars.get(pos) {
                            let hit = items
                                .iter()
                                .any(|it| class_item_matches(it, actual, self.flags.ignore_case));
                            if hit != *negated {
                                pos += 1;
                                pc += 1;
                                continue;
                            }
                        }
                        break;
                    }
                    RegexOp::AnchorStart => {
                        let ok = pos == 0
                            || (self.flags.multiline
                                && pos > 0
                                && chars.get(pos - 1) == Some(&'\n'));
                        if ok {
                            pc += 1;
                            continue;
                        }
                        break;
                    }
                    RegexOp::AnchorEnd => {
                        let ok = pos == chars.len()
                            || (self.flags.multiline && chars.get(pos) == Some(&'\n'));
                        if ok {
                            pc += 1;
                            continue;
                        }
                        break;
                    }
                    RegexOp::WordBoundary(negated) => {
                        let prev_word =
                            pos > 0 && chars.get(pos - 1).copied().is_some_and(is_word_char);
                        let next_word = chars.get(pos).copied().is_some_and(is_word_char);
                        let is_boundary = prev_word != next_word;
                        if is_boundary != *negated {
                            pc += 1;
                            continue;
                        }
                        break;
                    }
                    RegexOp::Save(slot) => {
                        if *slot < slots.len() {
                            slots[*slot] = Some(pos);
                        }
                        pc += 1;
                    }
                    RegexOp::Jump(target) => {
                        if !visited.insert((*target, pos)) {
                            break;
                        }
                        pc = *target;
                    }
                    RegexOp::Split(first, second) => {
                        if stack.len() >= MAX_REGEX_STACK_DEPTH {
                            return None;
                        }
                        // Push fallback (`second`) first so LIFO stack explores `first` first.
                        stack.push((*second, pos, slots.clone()));
                        pc = *first;
                    }
                    RegexOp::Match => {
                        return Some(slots);
                    }
                }
            }
        }
        None
    }

    pub(super) fn replace_in(&self, input: &str, replacement: &str) -> String {
        let chars: Vec<char> = input.chars().collect();
        let mut out = String::with_capacity(input.len().min(MAX_TEXT_REPLACE_OUTPUT_BYTES));
        let mut pos = 0usize;
        let mut replaced_any = false;
        let mut total_steps = 0usize;

        while pos <= chars.len() && out.len() < MAX_TEXT_REPLACE_OUTPUT_BYTES {
            if (replaced_any && !self.flags.global) || total_steps > MAX_REGEX_STEPS {
                for &c in &chars[pos..] {
                    if !push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES) {
                        break;
                    }
                }
                break;
            }
            if let Some(slots) = self.match_at(&chars, pos, &mut total_steps) {
                let m_start = slots.first().copied().flatten().unwrap_or(pos);
                let m_end = slots.get(1).copied().flatten().unwrap_or(pos);
                expand_regex_replacement(
                    replacement,
                    &chars,
                    &slots,
                    &mut out,
                    MAX_TEXT_REPLACE_OUTPUT_BYTES,
                );
                replaced_any = true;
                if m_end > m_start {
                    pos = m_end;
                } else {
                    if let Some(&c) = chars.get(pos) {
                        let _ = push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES);
                    }
                    pos += 1;
                }
            } else if total_steps > MAX_REGEX_STEPS {
                for &c in &chars[pos..] {
                    if !push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES) {
                        break;
                    }
                }
                break;
            } else if let Some(&c) = chars.get(pos) {
                let _ = push_char_capped(&mut out, c, MAX_TEXT_REPLACE_OUTPUT_BYTES);
                pos += 1;
            } else {
                break;
            }
        }
        out
    }
}
