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

#[test]
fn find_location_slots_by_suffix_resolves_elf64_rela_relocs() {
    use crate::image::{Arch, BinaryFormat, BinaryImage, PointerMode, RelativeReloc, Section};

    let base = 0x0u64;
    let path_str = b"crates/voice/src/user_volume.rs";
    let mut rel_ro = [0u8; 24];
    // Raw pointer bytes are zero in offline ELF64 RELA; pointer comes from `relocs`.
    rel_ro[8..16].copy_from_slice(&(path_str.len() as u64).to_le_bytes());
    rel_ro[16..20].copy_from_slice(&42u32.to_le_bytes()); // line
    rel_ro[20..24].copy_from_slice(&7u32.to_le_bytes()); // col

    let img = BinaryImage {
        format: BinaryFormat::Elf,
        arch: Arch::X64,
        base_va: base,
        slide: 0,
        text: Section {
            name: ".text".to_owned(),
            va: 0x1000,
            bytes: &[0xc3],
            executable: true,
        },
        rodata: vec![Section {
            name: ".rodata".to_owned(),
            va: 0x2000,
            bytes: path_str,
            executable: false,
        }],
        data: vec![Section {
            name: ".data.rel.ro".to_owned(),
            va: 0x3000,
            bytes: &rel_ro,
            executable: false,
        }],
        function_starts: vec![0x1000],
        pointer_mode: PointerMode::Direct,
        relocs: vec![RelativeReloc {
            va: 0x3000,
            target_va: 0x2000,
        }],
    };

    let slots = super::find_location_slots_by_suffix(&img, b"user_volume.rs");
    assert!(slots.contains(&0x3000), "expected ELF64 RELA Location slot 0x3000");
    assert!(super::find_location_slots_by_suffix(&img, b"other.rs").is_empty());
}

#[cfg(any(target_arch = "x86_64", feature = "all-targets"))]
#[test]
fn x64_volume_clamp_patch_handles_both_minss_operand_orders() {
    use crate::image::{Arch, BinaryFormat, BinaryImage, PointerMode, Section};

    let rodata = 200.0f32.to_le_bytes();
    fn make_img<'a>(text: &'a [u8], rodata: &'a [u8]) -> BinaryImage<'a> {
        BinaryImage {
            format: BinaryFormat::Pe,
            arch: Arch::X64,
            base_va: 0x1000,
            slide: 0,
            text: Section {
                name: ".text".to_owned(),
                va: 0x1000,
                bytes: text,
                executable: true,
            },
            rodata: vec![Section {
                name: ".rdata".to_owned(),
                va: 0x2000,
                bytes: rodata,
                executable: false,
            }],
            data: Vec::new(),
            function_starts: vec![0x1000],
            pointer_mode: PointerMode::Direct,
            relocs: Vec::new(),
        }
    }

    // `movss xmm6, [rip + 0x0ff8]` (0x1008 + 0x0ff8 = 0x2000 -> 200.0f32)
    let movss_xmm6_200 = [0xf3u8, 0x0f, 0x10, 0x35, 0xf8, 0x0f, 0x00, 0x00];

    // Case 1: `minss xmm6, xmm0` (dst == xmm6 == 200.0f32) -> `movss xmm6, xmm0`
    let mut text_dst = movss_xmm6_200.to_vec();
    text_dst.extend_from_slice(&[0xf3, 0x0f, 0x5d, 0xf0, 0xc3]);
    let img_dst = make_img(&text_dst, &rodata);
    let patch_dst = super::audio_voice::find_volume_200_clamp_x64(
        &img_dst,
        0x1000,
        0x1000 + text_dst.len() as u64,
    )
    .expect("expected MOVSS patch for minss xmm_200, xmm_vol");
    assert_eq!(patch_dst.rva, 8);
    assert_eq!(patch_dst.orig_bytes, [0xf3, 0x0f, 0x5d, 0xf0]);
    assert_eq!(patch_dst.patch_bytes, [0xf3, 0x0f, 0x10, 0xf0]);

    // Case 2: `minss xmm0, xmm6` (src == xmm6 == 200.0f32) -> NOPs (never overwrite xmm0 with 200.0!)
    let mut text_src = movss_xmm6_200.to_vec();
    text_src.extend_from_slice(&[0xf3, 0x0f, 0x5d, 0xc6, 0xc3]);
    let img_src = make_img(&text_src, &rodata);
    let patch_src = super::audio_voice::find_volume_200_clamp_x64(
        &img_src,
        0x1000,
        0x1000 + text_src.len() as u64,
    )
    .expect("expected NOP patch for minss xmm_vol, xmm_200");
    assert_eq!(patch_src.rva, 8);
    assert_eq!(patch_src.orig_bytes, [0xf3, 0x0f, 0x5d, 0xc6]);
    assert_eq!(patch_src.patch_bytes, [0x90, 0x90, 0x90, 0x90]);

    // Case 3: `minss xmm2, xmm3` (unrelated registers) -> must NOT patch
    let mut text_other = movss_xmm6_200.to_vec();
    text_other.extend_from_slice(&[0xf3, 0x0f, 0x5d, 0xd3, 0xc3]);
    let img_other = make_img(&text_other, &rodata);
    assert!(
        super::audio_voice::find_volume_200_clamp_x64(
            &img_other,
            0x1000,
            0x1000 + text_other.len() as u64,
        )
        .is_none(),
        "unrelated minss must not be patched"
    );
}
