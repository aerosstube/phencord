use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (PreIdent::Numeric(a), PreIdent::Numeric(b)) => a.cmp(b),
            // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
            (PreIdent::Numeric(_), PreIdent::AlphaNum(_)) => Ordering::Less,
            (PreIdent::AlphaNum(_), PreIdent::Numeric(_)) => Ordering::Greater,
            (PreIdent::AlphaNum(a), PreIdent::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pub(super) prerelease: Option<Vec<PreIdent>>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                // SemVer 2.0.0 §11.3: a pre-release version has lower precedence than a normal version.
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(super) fn parse_semver(v: &str) -> Option<SemVer> {
    let trimmed = v.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    // SemVer 2.0.0 §10: ignore `+build` metadata when comparing precedence.
    let without_build = match without_v.split_once('+') {
        Some((before, build)) => {
            if build.is_empty() {
                return None;
            }
            before
        }
        None => without_v,
    };

    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };

    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }

    let prerelease = match pre_str {
        Some(pre) => {
            if pre.is_empty() {
                return None;
            }
            let mut idents = Vec::new();
            for raw in pre.split('.') {
                if raw.is_empty()
                    || !raw
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return None;
                }
                if raw.bytes().all(|b| b.is_ascii_digit()) {
                    let num = raw.parse::<u64>().ok()?;
                    idents.push(PreIdent::Numeric(num));
                } else {
                    idents.push(PreIdent::AlphaNum(raw.to_owned()));
                }
            }
            Some(idents)
        }
        None => None,
    };

    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

pub fn is_newer_semver(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(c), Some(n)) => n > c,
        _ => false,
    }
}

pub(super) fn is_nightly_tag(tag: &str) -> bool {
    let trimmed = tag.trim();
    if trimmed.eq_ignore_ascii_case("nightly") {
        return true;
    }
    parse_semver(trimmed)
        .and_then(|sv| sv.prerelease)
        .and_then(|idents| idents.into_iter().next())
        .is_some_and(|first| {
            matches!(first, PreIdent::AlphaNum(ref s) if s.eq_ignore_ascii_case("nightly"))
        })
}
