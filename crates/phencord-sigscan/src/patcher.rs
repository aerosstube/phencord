//! Direct, reversible installation patching for Discord Phoenix across Desktop OSes:
//! - macOS (`arm64` / Intel `x86_64`): injects `LC_LOAD_DYLIB @executable_path/libphencord.dylib`
//!   into the Mach-O 64 header padding, copies `libphencord.dylib` beside the binary, and ad-hoc signs
//!   the bundle (so launching `Discord Development.app` directly from Finder/Dock/Spotlight loads Phencord).
//! - Linux (`x86_64` / `arm64`): wraps `DiscordDevelopment` with an `LD_PRELOAD` launcher while
//!   backing up the original to `DiscordDevelopment.phencord-orig`.
//! - Windows (`x86_64` / `arm64`): places `phencord.dll` + `phencord.exe` beside `DiscordDevelopment.exe`.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

pub const MACOS_DYLIB_LOAD_PATH: &str = "@executable_path/libphencord.dylib";
const MH_MAGIC_64: u32 = 0xfeed_facf;
const LC_LOAD_DYLIB: u32 = 0x0c;
const LC_SEGMENT_64: u32 = 0x19;
#[cfg(any(test, target_os = "macos"))]
const MAX_HEADER_READ: usize = 64 * 1024;

fn rd_u32(b: &[u8], o: usize) -> Option<u32> {
    let end = o.checked_add(4)?;
    Some(u32::from_le_bytes(b.get(o..end)?.try_into().ok()?))
}

fn wr_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

#[cfg(any(test, target_os = "macos"))]
fn read_header_prefix(file: &mut fs::File) -> Result<Vec<u8>> {
    use std::io::Read as _;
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
    use std::io::Read as _;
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
        exe.parent()
            .is_some_and(|d| d.join("phencord.dll").is_file())
    }
}

/// Directly patches `app_path` in place so launching Discord Phoenix normally loads Phencord.
pub fn patch_install(app_path: &Path, loader_lib: &Path) -> Result<String> {
    let exe = resolve_executable(app_path)?;
    let exe_dir = exe.parent().context("executable has no parent directory")?;

    #[cfg(target_os = "macos")]
    {
        use std::io::{Seek as _, SeekFrom, Write as _};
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
        } else {
            if !is_elf_file(&exe)? {
                bail!("expected an ELF binary at {}", exe.display());
            }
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
        let dst_dll = exe_dir.join("phencord.dll");
        fs::copy(loader_lib, &dst_dll)?;
        Ok(format!(
            "Copied phencord.dll alongside {}.",
            exe.display()
        ))
    }
}

/// Cleanly reverses `patch_install` and restores Discord Phoenix to stock.
pub fn unpatch_install(app_path: &Path) -> Result<String> {
    let exe = resolve_executable(app_path)?;
    let exe_dir = exe.parent().context("executable has no parent directory")?;

    #[cfg(target_os = "macos")]
    {
        use std::io::{Seek as _, SeekFrom, Write as _};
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
        let _ = fs::remove_file(exe_dir.join("phencord.dll"));
        Ok(format!("Removed phencord.dll from {}.", exe_dir.display()))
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
}
