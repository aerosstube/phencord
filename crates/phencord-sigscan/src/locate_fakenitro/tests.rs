use super::*;
use crate::image::{BinaryFormat, PointerMode, Section};

fn synthetic_x64_image<'a>(text: &'a [u8], starts: Vec<u64>) -> BinaryImage<'a> {
    BinaryImage {
        format: BinaryFormat::Pe,
        arch: Arch::X64,
        base_va: 0x1_4000_0000,
        slide: 0,
        text: Section {
            name: ".text".to_owned(),
            va: 0x1_4000_1000,
            bytes: text,
            executable: true,
        },
        rodata: Vec::new(),
        data: Vec::new(),
        function_starts: starts,
        pointer_mode: PointerMode::Direct,
        relocs: Vec::new(),
    }
}

#[test]
fn x64_can_stream_core_recognizes_movzx_and_test_byte_loads() {
    // Real Win64 `can_stream_core` prologue:
    //   push rsi; push rdi; push rbp; push rbx
    //   movzx ebx, byte ptr [rcx + 0x4f]
    //   test byte ptr [rcx + 0x50], 1
    //   ret
    let code: [u8; 13] = [
        0x56, 0x57, 0x55, 0x53, 0x0f, 0xb6, 0x59, 0x4f, 0xf6, 0x41, 0x50, 0x01, 0xc3,
    ];
    let base = 0x1_4000_1000;
    let img = synthetic_x64_image(&code, vec![base, base + code.len() as u64]);
    assert!(looks_like_can_stream_core(&img, base));
}

#[test]
fn x64_final_tail_jump_follows_win64_non_tail_forwarding_call() {
    // Wrapper at +0x00 calling helper at +0x30 then forwarding via non-tail `call` to +0x40:
    //   0x00: push rbx (1)
    //   0x01: sub rsp, 0x30 (4) -> 0x05
    //   0x05: call +0x30 (rel32 = 0x26) -> 0x0a
    //   0x0a: call +0x40 (rel32 = 0x31) -> 0x0f
    //   0x0f: nop (1) -> 0x10
    //   0x10: add rsp, 0x30 (4) -> 0x14
    //   0x14: pop rbx (1) -> 0x15
    //   0x15: ret (1) -> 0x16
    let mut code = vec![0x90u8; 0x50];
    let wrapper: [u8; 22] = [
        0x53, 0x48, 0x83, 0xec, 0x30, 0xe8, 0x26, 0x00, 0x00, 0x00, 0xe8, 0x31, 0x00, 0x00, 0x00,
        0x90, 0x48, 0x83, 0xc4, 0x30, 0x5b, 0xc3,
    ];
    code[..wrapper.len()].copy_from_slice(&wrapper);
    code[0x30] = 0xc3;
    code[0x40] = 0xc3;
    let base = 0x1_4000_1000;
    let img = synthetic_x64_image(&code, vec![base, base + 0x30, base + 0x40, base + 0x50]);
    assert_eq!(final_tail_jump(&img, base), Some(base + 0x40));
}
