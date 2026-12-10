//! Direct, reversible installation patching for Discord Phoenix across Desktop OSes:
//! - macOS (`arm64` / Intel `x86_64`): injects `LC_LOAD_DYLIB @executable_path/libphencord.dylib`
//!   into the Mach-O 64 header padding, copies `libphencord.dylib` beside the binary, and ad-hoc signs
//!   the bundle (so launching `Discord Development.app` directly from Finder/Dock/Spotlight loads Phencord).
//! - Linux (`x86_64` / `arm64`): wraps `DiscordDevelopment` with an `LD_PRELOAD` launcher while
//!   backing up the original to `DiscordDevelopment.phencord-orig`.
//! - Windows (`x86_64` / `arm64`): copies `phencord.dll` beside `DiscordDevelopment.exe` and injects
//!   a reversible `.phnc` PE32+ Import Table section referencing `phencord.dll!phencord_entry` so
//!   launching `DiscordDevelopment.exe` directly loads Phencord natively via `ntdll`.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

pub const MACOS_DYLIB_LOAD_PATH: &str = "@executable_path/libphencord.dylib";
pub const WINDOWS_DLL_NAME: &str = "phencord.dll";
pub const WINDOWS_ENTRY_SYMBOL: &str = "phencord_entry";

const MH_MAGIC_64: u32 = 0xfeed_facf;
const LC_LOAD_DYLIB: u32 = 0x0c;
const LC_SEGMENT_64: u32 = 0x19;
const MAX_HEADER_READ: usize = 64 * 1024;

const PE_SECTION_NAME: [u8; 8] = *b".phnc\0\0\0";
const PE_META_MAGIC: [u8; 8] = *b"PHNCPE01";
const PE_META_SIZE: usize = 80;
const PE_MACHINE_AMD64: u16 = 0x8664;
const PE_MACHINE_ARM64: u16 = 0xaa64;
const PE_OPT_MAGIC_64: u16 = 0x20b;
const PE_DIR_IMPORT: usize = 1;
const PE_DIR_SECURITY: usize = 4;
const PE_DIR_LOAD_CONFIG: usize = 10;
const PE_DIR_BOUND_IMPORT: usize = 11;
const PE_SCN_RW_DATA: u32 = 0xC000_0040;
const LOAD_LIBRARY_SEARCH_APPLICATION_DIR: u16 = 0x0200;
const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u16 = 0x1000;
const LOAD_CONFIG_DEP_FLAGS_OFF: usize = 0x4E;
const LOAD_CONFIG_MIN_SIZE_FOR_DEP_FLAGS: u32 = 0x50;
const MAX_PE_IMPORT_SCAN: usize = 256 * 1024;

fn rd_u16(b: &[u8], o: usize) -> Option<u16> {
    let end = o.checked_add(2)?;
    Some(u16::from_le_bytes(b.get(o..end)?.try_into().ok()?))
}

fn wr_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn rd_u32(b: &[u8], o: usize) -> Option<u32> {
    let end = o.checked_add(4)?;
    Some(u32::from_le_bytes(b.get(o..end)?.try_into().ok()?))
}

fn wr_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn rd_u64(b: &[u8], o: usize) -> Option<u64> {
    let end = o.checked_add(8)?;
    Some(u64::from_le_bytes(b.get(o..end)?.try_into().ok()?))
}

fn wr_u64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

fn align_up_usize(val: usize, align: usize) -> Option<usize> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    Some(val.checked_add(align - 1)? & !(align - 1))
}

fn align_up_u32(val: u32, align: u32) -> Option<u32> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    Some(val.checked_add(align - 1)? & !(align - 1))
}

fn align_up_u64(val: u64, align: u64) -> Option<u64> {
    if align == 0 || !align.is_power_of_two() {
        return None;
    }
    Some(val.checked_add(align - 1)? & !(align - 1))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn read_header_prefix(file: &mut fs::File) -> Result<Vec<u8>> {
    let file_len = file.metadata()?.len();
    let want = usize::try_from(file_len)
        .unwrap_or(MAX_HEADER_READ)
        .min(MAX_HEADER_READ);
    let mut buf = vec![0u8; want];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn phencord_orig_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".phencord-orig");
    PathBuf::from(os)
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn is_elf_file(path: &Path) -> Result<bool> {
    let mut f = fs::File::open(path)?;
    let mut magic = [0u8; 4];
    match f.read_exact(&mut magic) {
        Ok(()) => Ok(&magic == b"\x7fELF"),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Resolves the main executable file inside a Discord Phoenix bundle or directory.
pub fn resolve_executable(app_path: &Path) -> Result<PathBuf> {
    if app_path.is_file() {
        return Ok(app_path.to_path_buf());
    }
    for c in [
        app_path.join("Contents/MacOS/Discord Development"),
        app_path.join("Contents/MacOS/Discord"),
        app_path.join("Discord Development.app/Contents/MacOS/Discord Development"),
        app_path.join("bin/DiscordDevelopment"),
        app_path.join("DiscordDevelopment.exe"),
    ] {
        if c.is_file() {
            return Ok(c);
        }
    }
    bail!(
        "Discord Phoenix executable not found inside {}",
        app_path.display()
    )
}

/// Inspects a Mach-O 64 binary buffer to check whether `LC_LOAD_DYLIB` for `dylib_path` is present.
pub fn macho_has_load_dylib(bytes: &[u8], dylib_path: &str) -> bool {
    let Some(magic) = rd_u32(bytes, 0) else {
        return false;
    };
    if magic != MH_MAGIC_64 {
        return false;
    }
    let Some(ncmds) = rd_u32(bytes, 16) else {
        return false;
    };
    let mut off = 32usize;
    for _ in 0..ncmds {
        let (Some(cmd), Some(cmdsize)) = (
            rd_u32(bytes, off),
            off.checked_add(4).and_then(|o| rd_u32(bytes, o)),
        ) else {
            break;
        };
        let cmdsize = cmdsize as usize;
        let Some(cmd_end) = off.checked_add(cmdsize) else {
            break;
        };
        if cmdsize < 8 || cmd_end > bytes.len() {
            break;
        }
        if cmd == LC_LOAD_DYLIB && cmdsize >= 24 {
            let name_off = rd_u32(bytes, off + 8).unwrap_or(24) as usize;
            if name_off < cmdsize {
                if let Some(name_start) = off.checked_add(name_off) {
                    let raw = &bytes[name_start..cmd_end];
                    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                    if &raw[..end] == dylib_path.as_bytes() {
                        return true;
                    }
                }
            }
        }
        off = cmd_end;
    }
    false
}

/// Appends an `LC_LOAD_DYLIB` command for `dylib_path` into the free zero padding after
/// existing load commands in a Mach-O 64 executable. Idempotent if already present.
pub fn macho_inject_load_dylib(bytes: &mut [u8], dylib_path: &str) -> Result<bool> {
    if macho_has_load_dylib(bytes, dylib_path) {
        return Ok(false);
    }
    let magic = rd_u32(bytes, 0).context("truncated mach_header_64")?;
    if magic != MH_MAGIC_64 {
        bail!("expected 64-bit Mach-O executable (magic {magic:#x})");
    }
    let ncmds = rd_u32(bytes, 16).context("missing ncmds")?;
    let sizeofcmds = rd_u32(bytes, 20).context("missing sizeofcmds")? as usize;
    let insert_at = 32usize
        .checked_add(sizeofcmds)
        .context("sizeofcmds overflow")?;
    if insert_at > bytes.len() {
        bail!("sizeofcmds out of bounds");
    }

    // Determine earliest non-zero file offset of any section in __TEXT to verify free header space.
    let mut min_sect_off = usize::MAX;
    let mut off = 32usize;
    for _ in 0..ncmds {
        let cmd = rd_u32(bytes, off).context("truncated load command")?;
        let cmdsize = rd_u32(bytes, off.checked_add(4).context("cmdsize overflow")?)
            .context("truncated cmdsize")? as usize;
        let cmd_end = off
            .checked_add(cmdsize)
            .context("load command offset overflow")?;
        if cmdsize < 8 || cmd_end > bytes.len() || cmd_end > insert_at {
            bail!("malformed Mach-O load command at {off:#x}");
        }
        if cmd == LC_SEGMENT_64 {
            if cmdsize < 72 {
                bail!("malformed LC_SEGMENT_64 (cmdsize {cmdsize} < 72) at {off:#x}");
            }
            let seg = &bytes[off + 8..off + 24];
            let seg_end = seg.iter().position(|&c| c == 0).unwrap_or(seg.len());
            if &seg[..seg_end] == b"__TEXT" {
                let nsects = rd_u32(bytes, off + 64).unwrap_or(0) as usize;
                let mut soff = off + 72;
                for _ in 0..nsects {
                    let Some(next_soff) = soff.checked_add(80) else {
                        break;
                    };
                    if next_soff > cmd_end {
                        break;
                    }
                    let s_off = rd_u32(bytes, soff + 48).unwrap_or(0) as usize;
                    if s_off > 0 && s_off < min_sect_off {
                        min_sect_off = s_off;
                    }
                    soff = next_soff;
                }
            }
        }
        off = cmd_end;
    }

    let name_bytes = dylib_path.as_bytes();
    // dylib_command header is 24 bytes; align total cmdsize to 8 bytes including NUL terminator.
    let raw_size = 24usize
        .checked_add(name_bytes.len())
        .and_then(|v| v.checked_add(1))
        .context("dylib path too long")?;
    let cmdsize = (raw_size.checked_add(7).context("cmdsize align overflow")?) & !7;
    let insert_end = insert_at
        .checked_add(cmdsize)
        .context("insert_end overflow")?;

    if insert_end > min_sect_off || insert_end > bytes.len() {
        bail!(
            "insufficient Mach-O header padding (need {cmdsize} bytes, available {})",
            min_sect_off.saturating_sub(insert_at)
        );
    }
    if bytes[insert_at..insert_end].iter().any(|&b| b != 0) {
        bail!("non-zero bytes found in Mach-O header padding at {insert_at:#x}");
    }

    let new_ncmds = ncmds.checked_add(1).context("ncmds overflow")?;
    let new_sizeofcmds = u32::try_from(
        sizeofcmds
            .checked_add(cmdsize)
            .context("sizeofcmds overflow")?,
    )
    .context("sizeofcmds exceeds u32")?;

    // Write `struct dylib_command`.
    wr_u32(bytes, insert_at, LC_LOAD_DYLIB);
    wr_u32(bytes, insert_at + 4, u32::try_from(cmdsize).context("cmdsize exceeds u32")?);
    wr_u32(bytes, insert_at + 8, 24); // dylib.name.offset
    wr_u32(bytes, insert_at + 12, 2); // timestamp
    wr_u32(bytes, insert_at + 16, 0x0001_0000); // current_version 1.0.0
    wr_u32(bytes, insert_at + 20, 0x0001_0000); // compatibility_version 1.0.0
    bytes[insert_at + 24..insert_at + 24 + name_bytes.len()].copy_from_slice(name_bytes);
    bytes[insert_at + 24 + name_bytes.len()..insert_end].fill(0);

    wr_u32(bytes, 16, new_ncmds);
    wr_u32(bytes, 20, new_sizeofcmds);
    Ok(true)
}

/// Removes an injected `LC_LOAD_DYLIB` command matching `dylib_path` from a Mach-O 64 binary,
/// compacting subsequent load commands and zero-filling the reclaimed tail padding.
pub fn macho_remove_load_dylib(bytes: &mut [u8], dylib_path: &str) -> Result<bool> {
    let magic = rd_u32(bytes, 0).context("truncated mach_header_64")?;
    if magic != MH_MAGIC_64 {
        bail!("expected 64-bit Mach-O executable");
    }
    let ncmds = rd_u32(bytes, 16).context("missing ncmds")?;
    let sizeofcmds = rd_u32(bytes, 20).context("missing sizeofcmds")? as usize;
    let end_of_cmds = 32usize
        .checked_add(sizeofcmds)
        .context("sizeofcmds overflow")?;
    if end_of_cmds > bytes.len() {
        bail!("sizeofcmds out of bounds");
    }

    let mut off = 32usize;
    for _ in 0..ncmds {
        let cmd = rd_u32(bytes, off).context("truncated load command")?;
        let cmdsize = rd_u32(bytes, off.checked_add(4).context("cmdsize overflow")?)
            .context("truncated cmdsize")? as usize;
        let cmd_end = off
            .checked_add(cmdsize)
            .context("load command offset overflow")?;
        if cmdsize < 8 || cmd_end > end_of_cmds || cmd_end > bytes.len() {
            bail!("malformed Mach-O load command at {off:#x}");
        }
        if cmd == LC_SEGMENT_64 && cmdsize < 72 {
            bail!("malformed LC_SEGMENT_64 (cmdsize {cmdsize} < 72) at {off:#x}");
        }
        if cmd == LC_LOAD_DYLIB && cmdsize >= 24 {
            let name_off = rd_u32(bytes, off + 8).unwrap_or(24) as usize;
            if name_off < cmdsize {
                if let Some(name_start) = off.checked_add(name_off) {
                    let raw = &bytes[name_start..cmd_end];
                    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
                    if &raw[..end] == dylib_path.as_bytes() {
                        // Shift trailing load commands down and zero the reclaimed bytes.
                        bytes.copy_within(cmd_end..end_of_cmds, off);
                        bytes[end_of_cmds - cmdsize..end_of_cmds].fill(0);
                        wr_u32(bytes, 16, ncmds - 1);
                        wr_u32(bytes, 20, (sizeofcmds - cmdsize) as u32);
                        return Ok(true);
                    }
                }
            }
        }
        off = cmd_end;
    }

    Ok(false)
}

#[derive(Clone, Copy)]
struct PeSectionInfo {
    name: [u8; 8],
    vsize: u32,
    vaddr: u32,
    raw_size: u32,
    raw_ptr: u32,
}

struct PeHeaderInfo {
    coff: usize,
    num_sections: u16,
    opt: usize,
    section_alignment: u32,
    file_alignment: u32,
    size_of_image: u32,
    size_of_headers: u32,
    checksum_off: usize,
    checksum: u32,
    num_rva_and_sizes: usize,
    data_dir_off: usize,
    sect_table_off: usize,
    sections: Vec<PeSectionInfo>,
}

impl PeHeaderInfo {
    fn parse(hdr: &[u8]) -> Result<Self> {
        if hdr.get(0..2) != Some(b"MZ") {
            bail!("expected PE executable (missing MZ signature)");
        }
        let pe_off = rd_u32(hdr, 0x3c).context("truncated PE e_lfanew")? as usize;
        let coff = pe_off.checked_add(4).context("e_lfanew overflow")?;
        if hdr.get(pe_off..coff) != Some(b"PE\0\0") {
            bail!("invalid PE signature at {pe_off:#x}");
        }
        let machine = rd_u16(hdr, coff).context("truncated PE machine")?;
        if !matches!(machine, PE_MACHINE_AMD64 | PE_MACHINE_ARM64) {
            bail!("unsupported PE machine {machine:#x} (expected AMD64 or ARM64)");
        }
        let num_sections = rd_u16(hdr, coff + 2).context("truncated PE NumberOfSections")?;
        let opt_size = rd_u16(hdr, coff + 16).context("truncated PE SizeOfOptionalHeader")? as usize;
        let opt = coff.checked_add(20).context("PE optional header overflow")?;
        if opt_size < 112 {
            bail!("PE optional header too small ({opt_size} bytes)");
        }
        let opt_magic = rd_u16(hdr, opt).context("truncated PE optional magic")?;
        if opt_magic != PE_OPT_MAGIC_64 {
            bail!("expected 64-bit PE32+ executable (magic {opt_magic:#x})");
        }
        let section_alignment = rd_u32(hdr, opt + 32).context("missing SectionAlignment")?;
        let file_alignment = rd_u32(hdr, opt + 36).context("missing FileAlignment")?;
        if section_alignment == 0
            || !section_alignment.is_power_of_two()
            || file_alignment == 0
            || !file_alignment.is_power_of_two()
        {
            bail!(
                "invalid PE alignment (section={section_alignment:#x}, file={file_alignment:#x})"
            );
        }
        let size_of_image = rd_u32(hdr, opt + 56).context("missing SizeOfImage")?;
        let size_of_headers = rd_u32(hdr, opt + 60).context("missing SizeOfHeaders")?;
        let checksum_off = opt + 64;
        let checksum = rd_u32(hdr, checksum_off).context("missing CheckSum")?;
        let num_rva_and_sizes =
            rd_u32(hdr, opt + 108).context("missing NumberOfRvaAndSizes")? as usize;
        let data_dir_off = opt + 112;
        let sect_table_off = opt
            .checked_add(opt_size)
            .context("PE section table offset overflow")?;
        let dir_bytes = num_rva_and_sizes
            .min(16)
            .checked_mul(8)
            .context("PE data directory size overflow")?;
        if data_dir_off
            .checked_add(dir_bytes)
            .is_none_or(|end| end > sect_table_off)
        {
            bail!("PE data directory exceeds SizeOfOptionalHeader");
        }
        if num_rva_and_sizes <= PE_DIR_IMPORT {
            bail!("PE executable has no Import DataDirectory");
        }

        let sect_bytes = usize::from(num_sections)
            .checked_mul(40)
            .context("PE section table size overflow")?;
        let sect_end = sect_table_off
            .checked_add(sect_bytes)
            .context("PE section table end overflow")?;
        if sect_end > hdr.len() {
            bail!("PE section table extends past header buffer");
        }

        let mut sections = Vec::with_capacity(usize::from(num_sections));
        for i in 0..usize::from(num_sections) {
            let off = sect_table_off + i * 40;
            let mut name = [0u8; 8];
            name.copy_from_slice(&hdr[off..off + 8]);
            sections.push(PeSectionInfo {
                name,
                vsize: rd_u32(hdr, off + 8).unwrap_or(0),
                vaddr: rd_u32(hdr, off + 12).unwrap_or(0),
                raw_size: rd_u32(hdr, off + 16).unwrap_or(0),
                raw_ptr: rd_u32(hdr, off + 20).unwrap_or(0),
            });
        }

        Ok(Self {
            coff,
            num_sections,
            opt,
            section_alignment,
            file_alignment,
            size_of_image,
            size_of_headers,
            checksum_off,
            checksum,
            num_rva_and_sizes,
            data_dir_off,
            sect_table_off,
            sections,
        })
    }

    fn data_dir(&self, hdr: &[u8], idx: usize) -> (u32, u32) {
        if idx >= self.num_rva_and_sizes {
            return (0, 0);
        }
        let off = self.data_dir_off + idx * 8;
        (
            rd_u32(hdr, off).unwrap_or(0),
            rd_u32(hdr, off + 4).unwrap_or(0),
        )
    }

    fn set_data_dir(&self, hdr: &mut [u8], idx: usize, rva: u32, size: u32) {
        if idx < self.num_rva_and_sizes {
            let off = self.data_dir_off + idx * 8;
            wr_u32(hdr, off, rva);
            wr_u32(hdr, off + 4, size);
        }
    }

    fn rva_to_file_off(&self, rva: u32) -> Option<(u64, u32)> {
        for s in &self.sections {
            let span = s.vsize.max(s.raw_size);
            let end = s.vaddr.checked_add(span)?;
            if rva >= s.vaddr && rva < end {
                let delta = rva - s.vaddr;
                if delta >= s.raw_size {
                    return None;
                }
                let file_off = u64::from(s.raw_ptr).checked_add(u64::from(delta))?;
                return Some((file_off, s.raw_size - delta));
            }
        }
        None
    }
}

trait PeStream: Read + Write + Seek {
    fn stream_len_bytes(&mut self) -> io::Result<u64>;
    fn set_stream_len(&mut self, len: u64) -> io::Result<()>;
}

impl PeStream for fs::File {
    fn stream_len_bytes(&mut self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }

    fn set_stream_len(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)
    }
}

impl PeStream for io::Cursor<&mut Vec<u8>> {
    fn stream_len_bytes(&mut self) -> io::Result<u64> {
        Ok(self.get_ref().len() as u64)
    }

    fn set_stream_len(&mut self, len: u64) -> io::Result<()> {
        let new_len = usize::try_from(len)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "length overflow"))?;
        self.get_mut().resize(new_len, 0);
        Ok(())
    }
}

fn read_stream_prefix<S: PeStream>(stream: &mut S) -> Result<(Vec<u8>, u64)> {
    let file_len = stream.stream_len_bytes()?;
    let want = usize::try_from(file_len)
        .unwrap_or(MAX_HEADER_READ)
        .min(MAX_HEADER_READ);
    let mut buf = vec![0u8; want];
    stream.seek(SeekFrom::Start(0))?;
    stream.read_exact(&mut buf)?;
    Ok((buf, file_len))
}

fn stream_pe_checksum<S: PeStream>(stream: &mut S, checksum_off: usize) -> Result<u32> {
    let total_len = stream.stream_len_bytes()?;
    stream.seek(SeekFrom::Start(0))?;

    let skip_start = checksum_off as u64;
    let skip_end = skip_start + 4;
    let mut sum: u32 = 0;
    let mut pos: u64 = 0;
    let mut carry: Option<u8> = None;
    let mut chunk = [0u8; 64 * 1024];

    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        for &raw_b in &chunk[..n] {
            let b = if pos >= skip_start && pos < skip_end {
                0
            } else {
                raw_b
            };
            pos += 1;
            if let Some(lo) = carry.take() {
                sum = sum.wrapping_add(u32::from(u16::from_le_bytes([lo, b])));
                sum = (sum & 0xffff) + (sum >> 16);
            } else {
                carry = Some(b);
            }
        }
    }
    if let Some(lo) = carry {
        sum = sum.wrapping_add(u32::from(u16::from_le_bytes([lo, 0])));
        sum = (sum & 0xffff) + (sum >> 16);
    }
    sum = (sum & 0xffff) + (sum >> 16);
    Ok(sum.wrapping_add(total_len as u32))
}

/// Inspects a PE32+ header prefix (first 64 KiB) to check whether Phencord's `.phnc` import
/// section is present.
pub fn pe_has_phencord_section(header_bytes: &[u8]) -> bool {
    PeHeaderInfo::parse(header_bytes)
        .map(|info| info.sections.iter().any(|s| s.name == PE_SECTION_NAME))
        .unwrap_or(false)
}

fn pe_inject_import_stream<S: PeStream>(
    stream: &mut S,
    dll_name: &str,
    func_name: &str,
) -> Result<bool> {
    if dll_name.is_empty() || dll_name.as_bytes().contains(&0) {
        bail!("invalid Windows DLL name");
    }
    if func_name.is_empty() || func_name.as_bytes().contains(&0) {
        bail!("invalid Windows import symbol name");
    }

    let (mut hdr, orig_file_len) = read_stream_prefix(stream)?;
    let info = PeHeaderInfo::parse(&hdr)?;
    if info.sections.iter().any(|s| s.name == PE_SECTION_NAME) {
        return Ok(false);
    }

    let new_sect_hdr_off = info
        .sect_table_off
        .checked_add(info.sections.len().checked_mul(40).context("section table overflow")?)
        .context("new section header offset overflow")?;
    let new_sect_hdr_end = new_sect_hdr_off
        .checked_add(40)
        .context("new section header end overflow")?;
    let min_raw_ptr = info
        .sections
        .iter()
        .filter(|s| s.raw_ptr > 0)
        .map(|s| s.raw_ptr as usize)
        .min()
        .unwrap_or(info.size_of_headers as usize);
    if new_sect_hdr_end > hdr.len()
        || new_sect_hdr_end > info.size_of_headers as usize
        || new_sect_hdr_end > min_raw_ptr
    {
        bail!(
            "insufficient PE header padding for new section header (need offset {new_sect_hdr_end:#x}, available {min_raw_ptr:#x})"
        );
    }
    if hdr[new_sect_hdr_off..new_sect_hdr_end]
        .iter()
        .any(|&b| b != 0)
    {
        bail!("non-zero bytes found in PE header padding at {new_sect_hdr_off:#x}");
    }

    let (orig_import_rva, orig_import_size) = info.data_dir(&hdr, PE_DIR_IMPORT);
    let (orig_sec_off, orig_sec_size) = info.data_dir(&hdr, PE_DIR_SECURITY);
    let (orig_bound_rva, orig_bound_size) = info.data_dir(&hdr, PE_DIR_BOUND_IMPORT);

    let mut existing_descs: Vec<[u8; 20]> = Vec::new();
    if orig_import_rva != 0 {
        let (imp_file_off, imp_avail) = info
            .rva_to_file_off(orig_import_rva)
            .context("PE Import Directory RVA does not map to any section")?;
        let scan_len = (imp_avail as usize).min(MAX_PE_IMPORT_SCAN);
        let max_read = usize::try_from(orig_file_len.saturating_sub(imp_file_off))
            .unwrap_or(scan_len)
            .min(scan_len);
        let mut raw_imp = vec![0u8; max_read];
        stream.seek(SeekFrom::Start(imp_file_off))?;
        stream.read_exact(&mut raw_imp)?;

        let mut terminated = false;
        let mut off = 0usize;
        while off + 20 <= raw_imp.len() {
            let mut desc = [0u8; 20];
            desc.copy_from_slice(&raw_imp[off..off + 20]);
            if desc.iter().all(|&b| b == 0) {
                terminated = true;
                break;
            }
            // Clear stale bound-import timestamps when BOUND_IMPORT is cleared.
            if orig_bound_rva != 0 || rd_u32(&desc, 4) == Some(u32::MAX) {
                wr_u32(&mut desc, 4, 0);
                wr_u32(&mut desc, 8, 0);
            }
            existing_descs.push(desc);
            off += 20;
        }
        if !terminated {
            bail!("unterminated PE Import Directory");
        }
    }

    // If LoadConfig restricts static DLL search strictly to System32, allow Application Dir
    // while patched and preserve the original 2-byte flag for bit-exact uninstall.
    let mut dep_flags_file_off: u64 = 0;
    let mut orig_dep_flags: u16 = 0;
    let mut new_dep_flags: u16 = 0;
    let (lc_rva, _) = info.data_dir(&hdr, PE_DIR_LOAD_CONFIG);
    if lc_rva != 0 {
        if let Some((lc_off, lc_avail)) = info.rva_to_file_off(lc_rva) {
            if lc_avail >= LOAD_CONFIG_MIN_SIZE_FOR_DEP_FLAGS
                && lc_off
                    .checked_add(u64::from(LOAD_CONFIG_MIN_SIZE_FOR_DEP_FLAGS))
                    .is_some_and(|end| end <= orig_file_len)
            {
                let mut lc_buf = [0u8; LOAD_CONFIG_MIN_SIZE_FOR_DEP_FLAGS as usize];
                stream.seek(SeekFrom::Start(lc_off))?;
                stream.read_exact(&mut lc_buf)?;
                let lc_size = rd_u32(&lc_buf, 0).unwrap_or(0);
                let flags = rd_u16(&lc_buf, LOAD_CONFIG_DEP_FLAGS_OFF).unwrap_or(0);
                if lc_size >= LOAD_CONFIG_MIN_SIZE_FOR_DEP_FLAGS
                    && flags != 0
                    && (flags & (LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS))
                        == 0
                {
                    dep_flags_file_off = lc_off + LOAD_CONFIG_DEP_FLAGS_OFF as u64;
                    orig_dep_flags = flags;
                    new_dep_flags = flags | LOAD_LIBRARY_SEARCH_APPLICATION_DIR;
                }
            }
        }
    }

    let max_va_end = info
        .sections
        .iter()
        .try_fold(info.size_of_headers, |acc, s| {
            let span = s.vsize.max(s.raw_size);
            let end = s.vaddr.checked_add(span)?;
            Some(acc.max(end))
        })
        .context("PE section virtual address overflow")?;
    let new_vaddr = align_up_u32(max_va_end.max(info.size_of_image), info.section_alignment)
        .context("PE new section VirtualAddress overflow")?;
    let new_raw_ptr_u64 = align_up_u64(orig_file_len, u64::from(info.file_alignment))
        .context("PE new section file offset overflow")?;
    let new_raw_ptr =
        u32::try_from(new_raw_ptr_u64).context("PE executable exceeds 4 GiB section limit")?;

    // Layout inside `.phnc`:
    //   [0..80]                  Reversibility metadata (`PHNCPE01`)
    //   [80..96]                 OriginalFirstThunk (ILT: [hint_name_rva, 0])
    //   [96..112]                FirstThunk (IAT: [hint_name_rva, 0])
    //   [112..hint_name_off]     NUL-terminated DLL name (8-byte aligned)
    //   [hint_name_off..desc]    IMAGE_IMPORT_BY_NAME (u16 hint=0 + NUL-terminated symbol)
    //   [desc_table_off..end]    Copied original descriptors + Phencord descriptor + null terminator
    let ilt_off = PE_META_SIZE;
    let iat_off = ilt_off + 16;
    let dll_name_off = iat_off + 16;
    let hint_name_off = align_up_usize(dll_name_off + dll_name.len() + 1, 8)
        .context("DLL name layout overflow")?;
    let desc_table_off = align_up_usize(hint_name_off + 2 + func_name.len() + 1, 8)
        .context("import symbol layout overflow")?;
    let desc_count_with_null = existing_descs
        .len()
        .checked_add(2)
        .context("import descriptor count overflow")?;
    let desc_table_bytes = desc_count_with_null
        .checked_mul(20)
        .context("import descriptor table overflow")?;
    let payload_len = desc_table_off
        .checked_add(desc_table_bytes)
        .context("new PE section size overflow")?;

    let new_vsize = u32::try_from(payload_len).context("new PE section exceeds u32")?;
    let new_raw_size = align_up_u32(new_vsize, info.file_alignment)
        .context("new PE section raw size overflow")?;
    let _ = new_raw_ptr
        .checked_add(new_raw_size)
        .context("new PE section end exceeds 4 GiB")?;
    let new_size_of_image = align_up_u32(
        new_vaddr
            .checked_add(new_vsize)
            .context("SizeOfImage overflow")?,
        info.section_alignment,
    )
    .context("aligned SizeOfImage overflow")?;
    let new_num_sections = info
        .num_sections
        .checked_add(1)
        .context("PE NumberOfSections overflow")?;

    let ilt_rva = new_vaddr
        .checked_add(ilt_off as u32)
        .context("ILT RVA overflow")?;
    let iat_rva = new_vaddr
        .checked_add(iat_off as u32)
        .context("IAT RVA overflow")?;
    let dll_name_rva = new_vaddr
        .checked_add(dll_name_off as u32)
        .context("DLL name RVA overflow")?;
    let hint_name_rva = new_vaddr
        .checked_add(hint_name_off as u32)
        .context("Hint/Name RVA overflow")?;
    let desc_table_rva = new_vaddr
        .checked_add(desc_table_off as u32)
        .context("Import table RVA overflow")?;

    let mut payload = vec![0u8; new_raw_size as usize];
    payload[0..8].copy_from_slice(&PE_META_MAGIC);
    wr_u32(&mut payload, 8, orig_import_rva);
    wr_u32(&mut payload, 12, orig_import_size);
    wr_u32(&mut payload, 16, orig_bound_rva);
    wr_u32(&mut payload, 20, orig_bound_size);
    wr_u32(&mut payload, 24, orig_sec_off);
    wr_u32(&mut payload, 28, orig_sec_size);
    wr_u32(&mut payload, 32, info.size_of_image);
    wr_u32(&mut payload, 36, info.checksum);
    wr_u64(&mut payload, 40, orig_file_len);
    wr_u64(&mut payload, 48, dep_flags_file_off);
    wr_u16(&mut payload, 56, orig_dep_flags);

    wr_u64(&mut payload, ilt_off, u64::from(hint_name_rva));
    wr_u64(&mut payload, iat_off, u64::from(hint_name_rva));
    payload[dll_name_off..dll_name_off + dll_name.len()].copy_from_slice(dll_name.as_bytes());
    wr_u16(&mut payload, hint_name_off, 0);
    payload[hint_name_off + 2..hint_name_off + 2 + func_name.len()]
        .copy_from_slice(func_name.as_bytes());

    let mut cur = desc_table_off;
    for d in &existing_descs {
        payload[cur..cur + 20].copy_from_slice(d);
        cur += 20;
    }
    wr_u32(&mut payload, cur, ilt_rva);
    wr_u32(&mut payload, cur + 4, 0);
    wr_u32(&mut payload, cur + 8, 0);
    wr_u32(&mut payload, cur + 12, dll_name_rva);
    wr_u32(&mut payload, cur + 16, iat_rva);
    // Final 20-byte null terminator is already zeroed.

    // Populate the new `.phnc` section header and updated PE directories in `hdr`.
    hdr[new_sect_hdr_off..new_sect_hdr_off + 8].copy_from_slice(&PE_SECTION_NAME);
    wr_u32(&mut hdr, new_sect_hdr_off + 8, new_vsize);
    wr_u32(&mut hdr, new_sect_hdr_off + 12, new_vaddr);
    wr_u32(&mut hdr, new_sect_hdr_off + 16, new_raw_size);
    wr_u32(&mut hdr, new_sect_hdr_off + 20, new_raw_ptr);
    wr_u32(&mut hdr, new_sect_hdr_off + 36, PE_SCN_RW_DATA);

    wr_u16(&mut hdr, info.coff + 2, new_num_sections);
    wr_u32(&mut hdr, info.opt + 56, new_size_of_image);
    info.set_data_dir(&mut hdr, PE_DIR_IMPORT, desc_table_rva, desc_table_bytes as u32);
    info.set_data_dir(&mut hdr, PE_DIR_SECURITY, 0, 0);
    info.set_data_dir(&mut hdr, PE_DIR_BOUND_IMPORT, 0, 0);

    // 1. Append alignment padding and `.phnc` section at EOF.
    let pad_len = usize::try_from(new_raw_ptr_u64 - orig_file_len).context("padding overflow")?;
    stream.seek(SeekFrom::Start(orig_file_len))?;
    if pad_len > 0 {
        stream.write_all(&vec![0u8; pad_len])?;
    }
    stream.write_all(&payload)?;

    // 2. Commit updated PE header bytes only (`0..SizeOfHeaders`, never touching section data).
    let hdr_write_len = (info.size_of_headers as usize).min(hdr.len());
    stream.seek(SeekFrom::Start(0))?;
    stream.write_all(&hdr[..hdr_write_len])?;

    // 3. Patch `DependentLoadFlags` if LoadConfig restricted search strictly to System32.
    if dep_flags_file_off != 0 {
        stream.seek(SeekFrom::Start(dep_flags_file_off))?;
        stream.write_all(&new_dep_flags.to_le_bytes())?;
    }

    // 4. Recompute PE checksum when the original binary carried a non-zero checksum.
    if info.checksum != 0 {
        let new_checksum = stream_pe_checksum(stream, info.checksum_off)?;
        stream.seek(SeekFrom::Start(info.checksum_off as u64))?;
        stream.write_all(&new_checksum.to_le_bytes())?;
    }
    stream.flush()?;
    Ok(true)
}

fn pe_remove_import_stream<S: PeStream>(stream: &mut S) -> Result<bool> {
    let (mut hdr, cur_file_len) = read_stream_prefix(stream)?;
    let info = PeHeaderInfo::parse(&hdr)?;

    let Some(idx) = info.sections.iter().position(|s| s.name == PE_SECTION_NAME) else {
        return Ok(false);
    };
    if idx + 1 != info.sections.len() {
        bail!("cannot safely unpatch PE: .phnc is not the final section");
    }

    let sec = info.sections[idx];
    let meta_off = u64::from(sec.raw_ptr);
    if sec.raw_size < PE_META_SIZE as u32
        || meta_off
            .checked_add(PE_META_SIZE as u64)
            .is_none_or(|end| end > cur_file_len)
    {
        bail!("corrupted .phnc PE section metadata");
    }

    let mut meta = [0u8; PE_META_SIZE];
    stream.seek(SeekFrom::Start(meta_off))?;
    stream.read_exact(&mut meta)?;
    if meta[0..8] != PE_META_MAGIC {
        bail!("unexpected .phnc PE metadata magic");
    }

    let orig_import_rva = rd_u32(&meta, 8).unwrap_or(0);
    let orig_import_size = rd_u32(&meta, 12).unwrap_or(0);
    let orig_bound_rva = rd_u32(&meta, 16).unwrap_or(0);
    let orig_bound_size = rd_u32(&meta, 20).unwrap_or(0);
    let orig_sec_off = rd_u32(&meta, 24).unwrap_or(0);
    let orig_sec_size = rd_u32(&meta, 28).unwrap_or(0);
    let orig_size_of_image = rd_u32(&meta, 32).unwrap_or(0);
    let orig_checksum = rd_u32(&meta, 36).unwrap_or(0);
    let orig_file_len = rd_u64(&meta, 40).unwrap_or(0);
    let dep_flags_file_off = rd_u64(&meta, 48).unwrap_or(0);
    let orig_dep_flags = rd_u16(&meta, 56).unwrap_or(0);

    if orig_file_len == 0 || orig_file_len > meta_off || orig_file_len > cur_file_len {
        bail!("invalid original PE length {orig_file_len} in .phnc metadata");
    }

    let sect_hdr_off = info.sect_table_off + idx * 40;
    hdr[sect_hdr_off..sect_hdr_off + 40].fill(0);
    wr_u16(&mut hdr, info.coff + 2, info.num_sections - 1);
    wr_u32(&mut hdr, info.opt + 56, orig_size_of_image);
    wr_u32(&mut hdr, info.checksum_off, orig_checksum);
    info.set_data_dir(&mut hdr, PE_DIR_IMPORT, orig_import_rva, orig_import_size);
    info.set_data_dir(&mut hdr, PE_DIR_SECURITY, orig_sec_off, orig_sec_size);
    info.set_data_dir(&mut hdr, PE_DIR_BOUND_IMPORT, orig_bound_rva, orig_bound_size);

    if dep_flags_file_off != 0
        && dep_flags_file_off
            .checked_add(2)
            .is_none_or(|end| end > orig_file_len)
    {
        bail!("invalid DependentLoadFlags restore offset in .phnc metadata");
    }

    let hdr_write_len = (info.size_of_headers as usize).min(hdr.len());
    stream.seek(SeekFrom::Start(0))?;
    stream.write_all(&hdr[..hdr_write_len])?;

    if dep_flags_file_off != 0 {
        stream.seek(SeekFrom::Start(dep_flags_file_off))?;
        stream.write_all(&orig_dep_flags.to_le_bytes())?;
    }

    stream.set_stream_len(orig_file_len)?;
    stream.flush()?;
    Ok(true)
}

/// Injects `dll_name!func_name` into an in-memory PE32+ executable buffer via a reversible `.phnc`
/// section. Idempotent if already patched.
pub fn pe_inject_import_dll(
    bytes: &mut Vec<u8>,
    dll_name: &str,
    func_name: &str,
) -> Result<bool> {
    let mut cursor = io::Cursor::new(bytes);
    pe_inject_import_stream(&mut cursor, dll_name, func_name)
}

/// Cleanly reverses [`pe_inject_import_dll`], restoring the PE32+ buffer bit-for-bit.
pub fn pe_remove_import_dll(bytes: &mut Vec<u8>) -> Result<bool> {
    let mut cursor = io::Cursor::new(bytes);
    pe_remove_import_stream(&mut cursor)
}

/// Streams a reversible `.phnc` PE32+ import injection directly onto a file on disk without
/// loading the entire executable into RAM.
pub fn pe_inject_import_file(
    file: &mut fs::File,
    dll_name: &str,
    func_name: &str,
) -> Result<bool> {
    let injected = pe_inject_import_stream(file, dll_name, func_name)?;
    if injected {
        file.sync_all()?;
    }
    Ok(injected)
}

/// Reverses [`pe_inject_import_file`] directly on disk, restoring the executable bit-for-bit.
pub fn pe_remove_import_file(file: &mut fs::File) -> Result<bool> {
    let removed = pe_remove_import_stream(file)?;
    if removed {
        file.sync_all()?;
    }
    Ok(removed)
}

/// Returns true if the given Discord Phoenix installation is currently patched with Phencord.
pub fn is_patched(app_path: &Path) -> bool {
    let Ok(exe) = resolve_executable(app_path) else {
        return false;
    };

    #[cfg(target_os = "macos")]
    {
        let dylib_ok = exe
            .parent()
            .is_some_and(|d| d.join("libphencord.dylib").is_file());
        if !dylib_ok {
            return false;
        }
        // Only read the first 64 KiB (covers the Mach-O header and all load commands).
        if let Ok(mut f) = fs::File::open(&exe) {
            if let Ok(buf) = read_header_prefix(&mut f) {
                return macho_has_load_dylib(&buf, MACOS_DYLIB_LOAD_PATH);
            }
        }
        false
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        phencord_orig_path(&exe).is_file()
    }

    #[cfg(target_os = "windows")]
    {
        let dll_ok = exe
            .parent()
            .is_some_and(|d| d.join(WINDOWS_DLL_NAME).is_file());
        if !dll_ok {
            return false;
        }
        if let Ok(mut f) = fs::File::open(&exe) {
            if let Ok(buf) = read_header_prefix(&mut f) {
                return pe_has_phencord_section(&buf);
            }
        }
        false
    }
}

/// Directly patches `app_path` in place so launching Discord Phoenix normally loads Phencord.
pub fn patch_install(app_path: &Path, loader_lib: &Path) -> Result<String> {
    let exe = resolve_executable(app_path)?;
    let exe_dir = exe.parent().context("executable has no parent directory")?;

    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let dst_dylib = exe_dir.join("libphencord.dylib");
        let tmp_dylib = exe_dir.join("libphencord.dylib.tmp");
        fs::copy(loader_lib, &tmp_dylib).with_context(|| {
            format!(
                "failed to copy {} to {}",
                loader_lib.display(),
                tmp_dylib.display()
            )
        })?;
        fs::set_permissions(&tmp_dylib, fs::Permissions::from_mode(0o755))?;
        fs::rename(&tmp_dylib, &dst_dylib).with_context(|| {
            format!("failed to replace {}", dst_dylib.display())
        })?;

        // Patch only the first 64 KiB header in place (avoiding copying 340 MiB into RAM).
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&exe)
            .with_context(|| format!("missing write permission for {}", exe.display()))?;
        let mut hdr = read_header_prefix(&mut file)?;

        let injected = macho_inject_load_dylib(&mut hdr, MACOS_DYLIB_LOAD_PATH)?;
        if injected {
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&hdr)?;
            file.sync_all()?;
        }
        drop(file);

        // Re-sign ad-hoc WITHOUT Hardened Runtime so macOS loads `@executable_path/libphencord.dylib`.
        let bundle = if app_path.is_dir() && app_path.extension().and_then(|e| e.to_str()) == Some("app") {
            app_path.to_path_buf()
        } else {
            exe.clone()
        };
        let status = Command::new("/usr/bin/codesign")
            .args(["--force", "--deep", "--sign", "-", "--"])
            .arg(&bundle)
            .status()
            .context("failed to execute /usr/bin/codesign")?;
        if !status.success() {
            bail!("codesign failed with status ({status})");
        }
        Ok(format!(
            "Patched {} (LC_LOAD_DYLIB + ad-hoc codesign). You can now launch Discord directly.",
            bundle.display()
        ))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::PermissionsExt;

        let orig = phencord_orig_path(&exe);
        if orig.exists() {
            if !is_elf_file(&orig)? {
                bail!("expected an ELF binary at {}", orig.display());
            }
        } else if !is_elf_file(&exe)? {
            bail!("expected an ELF binary at {}", exe.display());
        }

        let dst_so = exe_dir.join("libphencord.so");
        fs::copy(loader_lib, &dst_so)?;
        fs::set_permissions(&dst_so, fs::Permissions::from_mode(0o755))?;

        if !orig.exists() {
            fs::rename(&exe, &orig)?;
        }
        let orig_name = orig
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("invalid filename: {}", orig.display()))?;
        let quoted_orig = shell_single_quote(orig_name);
        let wrapper = format!(
            "#!/bin/sh\nDIR=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\nexport LD_PRELOAD=\"$DIR/libphencord.so${{LD_PRELOAD:+:$LD_PRELOAD}}\"\nexec \"$DIR\"/{quoted_orig} \"$@\"\n"
        );
        fs::write(&exe, wrapper)?;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755))?;
        Ok(format!(
            "Installed LD_PRELOAD wrapper at {}. You can now launch Discord directly.",
            exe.display()
        ))
    }

    #[cfg(target_os = "windows")]
    {
        let dst_dll = exe_dir.join(WINDOWS_DLL_NAME);
        let tmp_dll = exe_dir.join("phencord.dll.tmp");
        fs::copy(loader_lib, &tmp_dll).with_context(|| {
            format!(
                "failed to copy {} to {}",
                loader_lib.display(),
                tmp_dll.display()
            )
        })?;
        if let Err(e) = fs::rename(&tmp_dll, &dst_dll) {
            let _ = fs::remove_file(&tmp_dll);
            return Err(e).with_context(|| {
                format!(
                    "failed to update {} (close Discord Phoenix first)",
                    dst_dll.display()
                )
            });
        }

        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&exe)
            .with_context(|| {
                format!(
                    "failed to open {} for patching (close Discord Phoenix first)",
                    exe.display()
                )
            })?;
        pe_inject_import_file(&mut file, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL)?;
        Ok(format!(
            "Patched {} (PE Import Table + {}). You can now launch Discord directly.",
            exe.display(),
            WINDOWS_DLL_NAME
        ))
    }
}

/// Cleanly reverses `patch_install` and restores Discord Phoenix to stock.
pub fn unpatch_install(app_path: &Path) -> Result<String> {
    let exe = resolve_executable(app_path)?;
    let exe_dir = exe.parent().context("executable has no parent directory")?;

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;

        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&exe)
            .with_context(|| format!("missing write permission for {}", exe.display()))?;
        let mut hdr = read_header_prefix(&mut file)?;

        let removed = macho_remove_load_dylib(&mut hdr, MACOS_DYLIB_LOAD_PATH)?;
        if removed {
            file.seek(SeekFrom::Start(0))?;
            file.write_all(&hdr)?;
            file.sync_all()?;
        }
        drop(file);

        let dst_dylib = exe_dir.join("libphencord.dylib");
        if dst_dylib.exists() {
            let _ = fs::remove_file(&dst_dylib);
        }

        let bundle = if app_path.is_dir() && app_path.extension().and_then(|e| e.to_str()) == Some("app") {
            app_path.to_path_buf()
        } else {
            exe.clone()
        };
        if !removed {
            return Ok(format!(
                "Phencord was not installed in {} (app signature left untouched).",
                bundle.display()
            ));
        }

        let status = Command::new("/usr/bin/codesign")
            .args(["--force", "--deep", "--sign", "-", "--"])
            .arg(&bundle)
            .status()
            .context("failed to re-sign bundle after uninstall")?;
        if !status.success() {
            bail!("codesign failed after uninstall ({status})");
        }
        Ok(format!(
            "Uninstalled Phencord from {} (removed LC_LOAD_DYLIB and libphencord.dylib).",
            bundle.display()
        ))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let orig = phencord_orig_path(&exe);
        if orig.exists() {
            if !is_elf_file(&orig)? {
                bail!("backup {} is not a valid ELF binary", orig.display());
            }
            fs::rename(&orig, &exe)?;
        }
        let _ = fs::remove_file(exe_dir.join("libphencord.so"));
        Ok(format!("Restored original binary at {}.", exe.display()))
    }

    #[cfg(target_os = "windows")]
    {
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&exe)
            .with_context(|| {
                format!(
                    "failed to open {} for unpatching (close Discord Phoenix first)",
                    exe.display()
                )
            })?;
        let removed = pe_remove_import_file(&mut file)?;
        drop(file);

        let dst_dll = exe_dir.join(WINDOWS_DLL_NAME);
        if dst_dll.exists() {
            fs::remove_file(&dst_dll).with_context(|| {
                format!(
                    "failed to remove {} (close Discord Phoenix first)",
                    dst_dll.display()
                )
            })?;
        }
        if removed {
            Ok(format!(
                "Restored {} (removed PE Import Table patch and {}).",
                exe.display(),
                WINDOWS_DLL_NAME
            ))
        } else {
            Ok(format!("Removed {} from {}.", WINDOWS_DLL_NAME, exe_dir.display()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_macho() -> Vec<u8> {
        let mut buf = vec![0u8; 4096];
        wr_u32(&mut buf, 0, MH_MAGIC_64);
        wr_u32(&mut buf, 16, 1); // ncmds = 1
        wr_u32(&mut buf, 20, 152); // sizeofcmds = 72 + 80
        // LC_SEGMENT_64 "__TEXT" with 1 section at fileoff = 1024
        wr_u32(&mut buf, 32, LC_SEGMENT_64);
        wr_u32(&mut buf, 32 + 4, 152);
        buf[32 + 8..32 + 14].copy_from_slice(b"__TEXT");
        wr_u32(&mut buf, 32 + 64, 1); // nsects = 1
        wr_u32(&mut buf, 32 + 72 + 48, 1024); // section.offset = 1024
        buf
    }

    #[test]
    fn macho_load_dylib_inject_idempotent_and_remove_roundtrip() {
        let orig = synthetic_macho();
        let mut buf = orig.clone();
        assert!(!macho_has_load_dylib(&buf, MACOS_DYLIB_LOAD_PATH));

        // First inject succeeds
        assert!(macho_inject_load_dylib(&mut buf, MACOS_DYLIB_LOAD_PATH).unwrap());
        assert!(macho_has_load_dylib(&buf, MACOS_DYLIB_LOAD_PATH));

        // Second inject is idempotent (no duplicate command)
        assert!(!macho_inject_load_dylib(&mut buf, MACOS_DYLIB_LOAD_PATH).unwrap());
        assert_eq!(rd_u32(&buf, 16), Some(2));

        // Remove restores exact byte-for-byte original header
        assert!(macho_remove_load_dylib(&mut buf, MACOS_DYLIB_LOAD_PATH).unwrap());
        assert!(!macho_has_load_dylib(&buf, MACOS_DYLIB_LOAD_PATH));
        assert_eq!(buf, orig);
    }

    #[test]
    fn macho_inject_rejects_malformed_cmdsize() {
        let mut zero_cmd = synthetic_macho();
        wr_u32(&mut zero_cmd, 32 + 4, 0);
        assert!(macho_inject_load_dylib(&mut zero_cmd, MACOS_DYLIB_LOAD_PATH).is_err());

        let mut short_seg = synthetic_macho();
        wr_u32(&mut short_seg, 20, 40);
        wr_u32(&mut short_seg, 32 + 4, 40);
        assert!(macho_inject_load_dylib(&mut short_seg, MACOS_DYLIB_LOAD_PATH).is_err());
    }

    #[test]
    fn linux_orig_path_and_shell_quoting_are_safe() {
        assert_eq!(
            phencord_orig_path(Path::new("/opt/discord/Discord.bin")),
            PathBuf::from("/opt/discord/Discord.bin.phencord-orig")
        );
        assert_eq!(
            shell_single_quote("Discord'$(id)`x`"),
            "'Discord'\\''$(id)`x`'"
        );

        let elf_path = std::env::temp_dir().join(format!("phencord-elf-{}", std::process::id()));
        let non_elf_path =
            std::env::temp_dir().join(format!("phencord-sh-{}", std::process::id()));
        fs::write(&elf_path, b"\x7fELF\x02\x01\x01\x00").unwrap();
        fs::write(&non_elf_path, b"#!/bin/sh\n").unwrap();
        assert!(is_elf_file(&elf_path).unwrap());
        assert!(!is_elf_file(&non_elf_path).unwrap());
        let _ = fs::remove_file(&elf_path);
        let _ = fs::remove_file(&non_elf_path);
    }

    fn synthetic_pe64(machine: u16, dep_load_flags: u16, with_security_cert: bool) -> Vec<u8> {
        // File layout:
        //   0x000..0x400  Headers (DOS + PE32+ + 2 section headers + zero padding)
        //   0x400..0x600  .text  (VA 0x1000)
        //   0x600..0xA00  .rdata (VA 0x2000): Import Directory + strings + LoadConfig
        //   0xA00..0xB4D  Optional Authenticode cert blob (333 bytes, intentionally unaligned)
        let mut buf = vec![0u8; 0xA00];
        buf[0..2].copy_from_slice(b"MZ");
        let pe_off = 0x80usize;
        wr_u32(&mut buf, 0x3c, pe_off as u32);
        buf[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");

        let coff = pe_off + 4;
        wr_u16(&mut buf, coff, machine);
        wr_u16(&mut buf, coff + 2, 2); // NumberOfSections = 2
        wr_u16(&mut buf, coff + 16, 240); // SizeOfOptionalHeader = 240

        let opt = coff + 20;
        wr_u16(&mut buf, opt, PE_OPT_MAGIC_64);
        wr_u64(&mut buf, opt + 24, 0x1_4000_0000); // ImageBase
        wr_u32(&mut buf, opt + 32, 0x1000); // SectionAlignment
        wr_u32(&mut buf, opt + 36, 0x200); // FileAlignment
        wr_u32(&mut buf, opt + 56, 0x3000); // SizeOfImage
        wr_u32(&mut buf, opt + 60, 0x400); // SizeOfHeaders
        wr_u32(&mut buf, opt + 108, 16); // NumberOfRvaAndSizes

        let dir_off = opt + 112;
        // DataDirectory[1]: IMPORT at VA 0x2000 (2 existing descriptors + null = 60 bytes)
        wr_u32(&mut buf, dir_off + PE_DIR_IMPORT * 8, 0x2000);
        wr_u32(&mut buf, dir_off + PE_DIR_IMPORT * 8 + 4, 60);
        // DataDirectory[10]: LOAD_CONFIG at VA 0x2200 (0x100 bytes)
        wr_u32(&mut buf, dir_off + PE_DIR_LOAD_CONFIG * 8, 0x2200);
        wr_u32(&mut buf, dir_off + PE_DIR_LOAD_CONFIG * 8 + 4, 0x100);
        // DataDirectory[11]: BOUND_IMPORT sentinel (non-zero to test clearing & restore)
        wr_u32(&mut buf, dir_off + PE_DIR_BOUND_IMPORT * 8, 0x280);
        wr_u32(&mut buf, dir_off + PE_DIR_BOUND_IMPORT * 8 + 4, 0x20);

        let sect_off = opt + 240;
        // Section 0: .text
        buf[sect_off..sect_off + 5].copy_from_slice(b".text");
        wr_u32(&mut buf, sect_off + 8, 0x200);
        wr_u32(&mut buf, sect_off + 12, 0x1000);
        wr_u32(&mut buf, sect_off + 16, 0x200);
        wr_u32(&mut buf, sect_off + 20, 0x400);
        wr_u32(&mut buf, sect_off + 36, 0x6000_0020);
        buf[0x400] = 0xc3; // ret

        // Section 1: .rdata
        let s1 = sect_off + 40;
        buf[s1..s1 + 6].copy_from_slice(b".rdata");
        wr_u32(&mut buf, s1 + 8, 0x400);
        wr_u32(&mut buf, s1 + 12, 0x2000);
        wr_u32(&mut buf, s1 + 16, 0x400);
        wr_u32(&mut buf, s1 + 20, 0x600);
        wr_u32(&mut buf, s1 + 36, 0x4000_0040);

        // Populate 2 existing import descriptors at .rdata + 0 (file 0x600, VA 0x2000)
        // Descriptor 0: kernel32.dll (name at VA 0x2100, bound timestamp = u32::MAX)
        wr_u32(&mut buf, 0x600, 0x2140);
        wr_u32(&mut buf, 0x604, u32::MAX);
        wr_u32(&mut buf, 0x608, 1);
        wr_u32(&mut buf, 0x60c, 0x2100);
        wr_u32(&mut buf, 0x610, 0x2150);
        // Descriptor 1: user32.dll (name at VA 0x2120)
        wr_u32(&mut buf, 0x614, 0x2160);
        wr_u32(&mut buf, 0x620, 0x2120);
        wr_u32(&mut buf, 0x624, 0x2170);
        // Descriptor 2 (0x628..0x63c): null terminator (already zeroed)
        buf[0x700..0x70c].copy_from_slice(b"kernel32.dll");
        buf[0x720..0x72a].copy_from_slice(b"user32.dll");

        // LoadConfig at .rdata + 0x200 (file 0x800, VA 0x2200)
        wr_u32(&mut buf, 0x800, 0x100);
        wr_u16(&mut buf, 0x800 + LOAD_CONFIG_DEP_FLAGS_OFF, dep_load_flags);

        if with_security_cert {
            let cert_off = buf.len() as u32;
            let cert: Vec<u8> = (0..333usize).map(|i| ((i * 37) & 0xff) as u8).collect();
            let cert_len = cert.len() as u32;
            buf.extend_from_slice(&cert);
            wr_u32(&mut buf, dir_off + PE_DIR_SECURITY * 8, cert_off);
            wr_u32(&mut buf, dir_off + PE_DIR_SECURITY * 8 + 4, cert_len);
        }

        // Write a valid initial PE checksum.
        let mut cursor = io::Cursor::new(&mut buf);
        let csum = stream_pe_checksum(&mut cursor, opt + 64).unwrap();
        wr_u32(&mut buf, opt + 64, csum);
        buf
    }

    fn read_cstr_at_rva(buf: &[u8], info: &PeHeaderInfo, rva: u32) -> String {
        let (off, avail) = info.rva_to_file_off(rva).expect("valid RVA");
        let slice = &buf[off as usize..(off as usize + avail as usize).min(buf.len())];
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        String::from_utf8_lossy(&slice[..end]).into_owned()
    }

    #[test]
    fn pe_import_inject_idempotent_and_bit_exact_remove_roundtrip() {
        for machine in [PE_MACHINE_AMD64, PE_MACHINE_ARM64] {
            let orig = synthetic_pe64(machine, 0x0800, true);
            let mut buf = orig.clone();
            assert!(!pe_has_phencord_section(&buf));

            assert!(pe_inject_import_dll(&mut buf, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).unwrap());
            assert!(pe_has_phencord_section(&buf));

            // Verify patched PE header, descriptors, DependentLoadFlags, cleared Security/Bound, and valid checksum.
            let info = PeHeaderInfo::parse(&buf).unwrap();
            assert_eq!(info.num_sections, 3);
            assert_eq!(info.sections[2].name, PE_SECTION_NAME);
            assert_eq!(info.data_dir(&buf, PE_DIR_SECURITY), (0, 0));
            assert_eq!(info.data_dir(&buf, PE_DIR_BOUND_IMPORT), (0, 0));
            assert_eq!(
                rd_u16(&buf, 0x800 + LOAD_CONFIG_DEP_FLAGS_OFF),
                Some(0x0800 | LOAD_LIBRARY_SEARCH_APPLICATION_DIR)
            );

            let (imp_rva, imp_size) = info.data_dir(&buf, PE_DIR_IMPORT);
            assert_eq!(imp_size, 4 * 20); // 2 original + phencord.dll + null terminator
            let (imp_off, _) = info.rva_to_file_off(imp_rva).unwrap();
            let imp_off = imp_off as usize;

            // Existing descriptors preserved with stale bound timestamp cleared.
            assert_eq!(
                read_cstr_at_rva(&buf, &info, rd_u32(&buf, imp_off + 12).unwrap()),
                "kernel32.dll"
            );
            assert_eq!(rd_u32(&buf, imp_off + 4), Some(0));
            assert_eq!(
                read_cstr_at_rva(&buf, &info, rd_u32(&buf, imp_off + 20 + 12).unwrap()),
                "user32.dll"
            );
            // Phencord descriptor appended with valid ILT/IAT -> IMAGE_IMPORT_BY_NAME("phencord_entry").
            let ph_off = imp_off + 40;
            assert_eq!(
                read_cstr_at_rva(&buf, &info, rd_u32(&buf, ph_off + 12).unwrap()),
                WINDOWS_DLL_NAME
            );
            let ilt_rva = rd_u32(&buf, ph_off).unwrap();
            let iat_rva = rd_u32(&buf, ph_off + 16).unwrap();
            let (ilt_off, _) = info.rva_to_file_off(ilt_rva).unwrap();
            let (iat_off, _) = info.rva_to_file_off(iat_rva).unwrap();
            let hint_rva = rd_u64(&buf, ilt_off as usize).unwrap() as u32;
            assert_eq!(rd_u64(&buf, iat_off as usize), Some(u64::from(hint_rva)));
            assert_eq!(rd_u64(&buf, ilt_off as usize + 8), Some(0));
            assert_eq!(rd_u64(&buf, iat_off as usize + 8), Some(0));
            assert_eq!(read_cstr_at_rva(&buf, &info, hint_rva + 2), WINDOWS_ENTRY_SYMBOL);
            // Null terminator descriptor present.
            assert!(buf[imp_off + 60..imp_off + 80].iter().all(|&b| b == 0));

            // Checksum matches recomputed streaming PE checksum.
            let stored_csum = info.checksum;
            let mut c = io::Cursor::new(&mut buf);
            assert_eq!(stream_pe_checksum(&mut c, info.checksum_off).unwrap(), stored_csum);

            // Offline PE parser still parses the patched binary cleanly.
            #[cfg(any(target_os = "windows", feature = "all-targets"))]
            {
                let parsed = crate::pe::parse_offline(&buf).unwrap();
                assert_eq!(parsed.format, crate::BinaryFormat::Pe);
            }

            // Second inject is a strict idempotent no-op.
            let after_first = buf.clone();
            assert!(!pe_inject_import_dll(&mut buf, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).unwrap());
            assert_eq!(buf, after_first);

            // Remove restores the exact original signed PE bit-for-bit.
            assert!(pe_remove_import_dll(&mut buf).unwrap());
            assert!(!pe_has_phencord_section(&buf));
            assert_eq!(buf, orig);
            assert!(!pe_remove_import_dll(&mut buf).unwrap());
        }
    }

    #[test]
    fn pe_import_file_streaming_roundtrip() {
        let orig = synthetic_pe64(PE_MACHINE_AMD64, 0, true);
        let path = std::env::temp_dir().join(format!("phencord-pe-test-{}.exe", std::process::id()));
        fs::write(&path, &orig).unwrap();

        let mut f = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        assert!(pe_inject_import_file(&mut f, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).unwrap());
        assert!(!pe_inject_import_file(&mut f, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).unwrap());
        assert!(pe_remove_import_file(&mut f).unwrap());
        drop(f);

        let restored = fs::read(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(restored, orig);
    }

    #[test]
    fn pe_inject_rejects_malformed_headers_and_missing_padding() {
        // Non-PE buffer rejected.
        let mut garbage = vec![0u8; 4096];
        assert!(pe_inject_import_dll(&mut garbage, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).is_err());

        // 32-bit PE (magic 0x10b) rejected.
        let mut pe32 = synthetic_pe64(PE_MACHINE_AMD64, 0, false);
        wr_u16(&mut pe32, 0x80 + 4 + 20, 0x10b);
        assert!(pe_inject_import_dll(&mut pe32, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).is_err());

        // Non-zero bytes in header slot after section table rejected without corrupting buffer.
        let mut dirty_pad = synthetic_pe64(PE_MACHINE_AMD64, 0, false);
        let new_sect_off = 0x80 + 4 + 20 + 240 + 2 * 40;
        dirty_pad[new_sect_off] = 0xff;
        assert!(pe_inject_import_dll(&mut dirty_pad, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).is_err());

        // Unterminated import directory rejected.
        let mut bad_imp = synthetic_pe64(PE_MACHINE_AMD64, 0, false);
        bad_imp[0x628..0xA00].fill(0x11);
        assert!(pe_inject_import_dll(&mut bad_imp, WINDOWS_DLL_NAME, WINDOWS_ENTRY_SYMBOL).is_err());
    }
}
