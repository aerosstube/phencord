#[test]
fn arm64_movz_200_f32_patch_encodes_1000_f32() {
    // Real instruction from macOS Discord Phoenix `set_user_volume`: `mov w8, #0x43480000`
    let orig: u32 = 0x52a8_6908;
    assert_eq!(orig & 0xffff_ffe0, 0x52a8_6900);
    let patched = (orig & !0x001f_ffe0) | (0x447a << 5);
    // Extract imm16 (bits 5..21) and verify it equals 1000.0f32 high 16 bits.
    let imm16 = (patched >> 5) & 0xffff;
    assert_eq!(imm16, 0x447a);
    assert_eq!(f32::from_bits(imm16 << 16), 1000.0);
    // Register rd (w8) and shift (LSL #16) must remain unchanged.
    assert_eq!(patched & 0x1f, 8);
    assert_eq!(patched & 0xffe0_0000, 0x52a0_0000);
}

#[test]
fn x64_minss_to_movss_opcode_patch_preserves_operands() {
    // Real instruction from Windows Discord Phoenix `set_user_volume`: `minss xmm6, xmm0`
    let orig = [0xf3u8, 0x0f, 0x5d, 0xf0];
    let mut patched = orig;
    patched[2] = 0x10; // `movss xmm6, xmm0`
    assert_eq!(patched, [0xf3, 0x0f, 0x10, 0xf0]);
}

#[test]
fn arm64_loading_quote_b_hi_to_b_al_preserves_target() {
    // Real instruction from macOS Discord Phoenix `LoadingView::render`: `b.hi +0xeb4`
    let orig: u32 = 0x5400_75a8;
    assert_eq!(orig & 0xff00_001f, 0x5400_0008);
    let patched = (orig & !0xf) | 0xe;
    assert_eq!(patched, 0x5400_75ae); // `b.al +0xeb4`
    // Branch offset imm19 (bits 5..24) must remain unchanged.
    assert_eq!(patched & 0x00ff_ffe0, orig & 0x00ff_ffe0);
}

#[test]
fn x64_loading_quote_ja_to_nop_jmp_preserves_rel32() {
    // Real instruction from Windows Discord Phoenix `LoadingView::render`: `ja +0x1f80`
    let orig = [0x0fu8, 0x87, 0x80, 0x1f, 0x00, 0x00];
    let mut patched = orig;
    patched[0] = 0x90; // `nop`
    patched[1] = 0xe9; // `jmp rel32`
    assert_eq!(patched, [0x90, 0xe9, 0x80, 0x1f, 0x00, 0x00]);
    assert_eq!(&patched[2..6], &orig[2..6]);
}

#[test]
fn typing_dots_call_skip_patches_zero_return_register() {
    // ARM64 `mov w0, #0`
    assert_eq!(0x5280_0000u32.to_le_bytes(), [0x00, 0x00, 0x80, 0x52]);
    // x86_64 `xor eax, eax; nop; nop; nop` (exact 5-byte replacement for `call rel32`)
    let x64_patch = [0x31u8, 0xc0, 0x90, 0x90, 0x90];
    assert_eq!(x64_patch.len(), 5);
}
