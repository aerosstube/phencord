//! Windows shell integration: Control Panel ("Programs and Features") Uninstall
//! registry entry under `HKCU` (zero admin/UAC required), Start Menu `.lnk` shortcut,
//! and verbatim `\\?\` path normalization.

use std::path::{Path, PathBuf};

/// Strips the Windows extended-length path prefix (`\\?\` or `\\?\UNC\`) produced by
/// `std::fs::canonicalize` so spawned executables, registry entries, and shortcuts receive
/// standard Win32 paths.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Formats the Control Panel `UninstallString` invoking `phencord.exe uninstall --app <exe>`.
pub fn format_uninstall_command(launcher_exe: &Path, phoenix_exe: &Path) -> String {
    let launcher = strip_verbatim_prefix(launcher_exe);
    let phoenix = strip_verbatim_prefix(phoenix_exe);
    format!(
        "\"{}\" uninstall --app \"{}\"",
        launcher.display(),
        phoenix.display()
    )
}

/// Picks the best `DisplayIcon` string (`app.ico` next to the binary if present, else `<exe>,0`).
pub fn choose_display_icon(phoenix_exe: &Path) -> String {
    let clean_exe = strip_verbatim_prefix(phoenix_exe);
    if let Some(dir) = clean_exe.parent() {
        let ico = dir.join("app.ico");
        if ico.is_file() {
            return ico.display().to_string();
        }
    }
    format!("{},0", clean_exe.display())
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use crate::PhencordPaths;
    use anyhow::{bail, Result};
    use std::ffi::{c_void, OsStr};
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const KEY_WRITE: u32 = 0x0002_0006;
    const REG_OPTION_NON_VOLATILE: u32 = 0;
    const REG_SZ: u32 = 1;
    const REG_DWORD: u32 = 4;

    const UNINSTALL_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Phencord";
    const DISPLAY_NAME: &str = "Discord Phoenix (Phencord)";
    const SHORTCUT_FILENAME: &str = "Discord Phoenix (Phencord).lnk";

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const S_OK: i32 = 0;
    const S_FALSE: i32 = 1;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const CLSID_SHELL_LINK: Guid = Guid {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_ISHELL_LINK_W: Guid = Guid {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IPERSIST_FILE: Guid = Guid {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            h_key: isize,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *const c_void,
            phk_result: *mut isize,
            lpdw_disposition: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: isize,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegCloseKey(h_key: isize) -> i32;
        fn RegDeleteTreeW(h_key: isize, lp_sub_key: *const u16) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn set_reg_sz(hkey: isize, name: &str, value: &str) -> Result<()> {
        let wname = to_wide(OsStr::new(name));
        let wval = to_wide(OsStr::new(value));
        let byte_len = u32::try_from(wval.len() * 2).unwrap_or(u32::MAX);
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                wname.as_ptr(),
                0,
                REG_SZ,
                wval.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        if rc != 0 {
            bail!("RegSetValueExW({name}) failed with code {rc}");
        }
        Ok(())
    }

    fn set_reg_dword(hkey: isize, name: &str, value: u32) -> Result<()> {
        let wname = to_wide(OsStr::new(name));
        let bytes = value.to_le_bytes();
        let rc = unsafe {
            RegSetValueExW(hkey, wname.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), 4)
        };
        if rc != 0 {
            bail!("RegSetValueExW({name}) failed with code {rc}");
        }
        Ok(())
    }

    fn estimate_dir_kb(dir: &Path) -> u32 {
        let mut total = 0u64;
        if let Ok(rd) = fs::read_dir(dir) {
            for entry in rd.flatten() {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
        }
        let kb = total / 1024;
        u32::try_from(kb.max(10_240)).unwrap_or(u32::MAX)
    }

    fn write_uninstall_registry(
        phoenix_exe: &Path,
        paths: &PhencordPaths,
        version: &str,
    ) -> Result<()> {
        let clean_exe = strip_verbatim_prefix(phoenix_exe);
        let install_dir = clean_exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| strip_verbatim_prefix(&paths.root));
        let launcher_exe = strip_verbatim_prefix(&paths.root.join("bin").join("phencord.exe"));
        let uninstall_cmd = format_uninstall_command(&launcher_exe, &clean_exe);
        let display_icon = choose_display_icon(&clean_exe);
        let est_kb = estimate_dir_kb(&install_dir);

        let subkey_w = to_wide(OsStr::new(UNINSTALL_SUBKEY));
        let mut hkey: isize = 0;
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if rc != 0 {
            bail!("RegCreateKeyExW failed with code {rc}");
        }

        let res = (|| -> Result<()> {
            set_reg_sz(hkey, "DisplayName", DISPLAY_NAME)?;
            set_reg_sz(hkey, "DisplayVersion", version)?;
            set_reg_sz(hkey, "Publisher", "Phencord")?;
            set_reg_sz(hkey, "InstallLocation", &install_dir.display().to_string())?;
            set_reg_sz(hkey, "DisplayIcon", &display_icon)?;
            set_reg_sz(hkey, "UninstallString", &uninstall_cmd)?;
            set_reg_sz(hkey, "QuietUninstallString", &uninstall_cmd)?;
            set_reg_sz(hkey, "URLInfoAbout", "https://github.com/aerosstube/phencord")?;
            set_reg_dword(hkey, "NoModify", 1)?;
            set_reg_dword(hkey, "NoRepair", 1)?;
            set_reg_dword(hkey, "EstimatedSize", est_kb)?;
            Ok(())
        })();

        unsafe {
            RegCloseKey(hkey);
        }
        res
    }

    fn start_menu_shortcut_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA").filter(|v| !v.is_empty())?;
        Some(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join(SHORTCUT_FILENAME),
        )
    }

    fn create_start_menu_shortcut(phoenix_exe: &Path) -> Result<()> {
        let Some(lnk_path) = start_menu_shortcut_path() else {
            return Ok(());
        };
        if let Some(parent) = lnk_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let clean_exe = strip_verbatim_prefix(phoenix_exe);
        let work_dir = clean_exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let icon_path = clean_exe
            .parent()
            .map(|d| d.join("app.ico"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| clean_exe.clone());

        let hr_init = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        let should_uninit = hr_init == S_OK || hr_init == S_FALSE;
        if !should_uninit && hr_init != RPC_E_CHANGED_MODE {
            bail!("CoInitializeEx failed with HRESULT {hr_init:#x}");
        }

        let res = (|| -> Result<()> {
            let mut shell_link: *mut c_void = ptr::null_mut();
            let hr = unsafe {
                CoCreateInstance(
                    &CLSID_SHELL_LINK,
                    ptr::null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ISHELL_LINK_W,
                    &mut shell_link,
                )
            };
            if hr < 0 || shell_link.is_null() {
                bail!("CoCreateInstance(ShellLink) failed with HRESULT {hr:#x}");
            }

            type QueryInterfaceFn =
                unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32;
            type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
            type SetStrFn = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
            type SetIconFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;
            type SaveFn = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;

            unsafe {
                let vtbl = *(shell_link.cast::<*const *const c_void>());
                let qi = std::mem::transmute::<*const c_void, QueryInterfaceFn>(*vtbl.add(0));
                let release_sl = std::mem::transmute::<*const c_void, ReleaseFn>(*vtbl.add(2));
                let set_desc = std::mem::transmute::<*const c_void, SetStrFn>(*vtbl.add(7));
                let set_workdir = std::mem::transmute::<*const c_void, SetStrFn>(*vtbl.add(9));
                let set_icon = std::mem::transmute::<*const c_void, SetIconFn>(*vtbl.add(17));
                let set_path = std::mem::transmute::<*const c_void, SetStrFn>(*vtbl.add(20));

                let exe_w = to_wide(clean_exe.as_os_str());
                let dir_w = to_wide(work_dir.as_os_str());
                let icon_w = to_wide(icon_path.as_os_str());
                let desc_w = to_wide(OsStr::new("Discord Phoenix with Phencord"));
                let lnk_w = to_wide(lnk_path.as_os_str());

                let mut hr_step = set_path(shell_link, exe_w.as_ptr());
                if hr_step >= 0 {
                    hr_step = set_workdir(shell_link, dir_w.as_ptr());
                }
                if hr_step >= 0 {
                    hr_step = set_desc(shell_link, desc_w.as_ptr());
                }
                if hr_step >= 0 {
                    hr_step = set_icon(shell_link, icon_w.as_ptr(), 0);
                }

                let mut persist: *mut c_void = ptr::null_mut();
                if hr_step >= 0 {
                    hr_step = qi(shell_link, &IID_IPERSIST_FILE, &mut persist);
                }
                if hr_step >= 0 && !persist.is_null() {
                    let pvtbl = *(persist.cast::<*const *const c_void>());
                    let release_pf =
                        std::mem::transmute::<*const c_void, ReleaseFn>(*pvtbl.add(2));
                    let save_pf = std::mem::transmute::<*const c_void, SaveFn>(*pvtbl.add(6));
                    hr_step = save_pf(persist, lnk_w.as_ptr(), 1);
                    release_pf(persist);
                }
                release_sl(shell_link);
                if hr_step < 0 {
                    bail!("IShellLinkW/IPersistFile failed with HRESULT {hr_step:#x}");
                }
            }
            Ok(())
        })();

        if should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
        res
    }

    /// Registers Discord Phoenix (Phencord) in Windows Control Panel ("Programs and Features")
    /// under `HKCU` and creates a Start Menu shortcut.
    pub fn register_windows_installation(
        phoenix_exe: &Path,
        paths: &PhencordPaths,
        version: &str,
        launcher_src: Option<&Path>,
    ) -> Result<()> {
        if let Some(src) = launcher_src {
            let bin_dir = paths.root.join("bin");
            let dest = bin_dir.join("phencord.exe");
            let src_clean = strip_verbatim_prefix(src);
            let dest_clean = strip_verbatim_prefix(&dest);
            if src_clean.is_file() && src_clean != dest_clean {
                let _ = fs::create_dir_all(&bin_dir);
                let _ = fs::copy(&src_clean, &dest_clean);
            }
        }
        write_uninstall_registry(phoenix_exe, paths, version)?;
        if let Err(e) = create_start_menu_shortcut(phoenix_exe) {
            log::warn!("windows_shell: Start Menu shortcut creation skipped: {e}");
        }
        Ok(())
    }

    /// Removes the Windows Control Panel Uninstall registry key and Start Menu shortcut.
    pub fn unregister_windows_installation() {
        let subkey_w = to_wide(OsStr::new(UNINSTALL_SUBKEY));
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr());
        }
        if let Some(lnk) = start_menu_shortcut_path() {
            let _ = fs::remove_file(lnk);
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::{register_windows_installation, unregister_windows_installation};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_prefix_normalizes_win32_and_unc_paths() {
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\C:\Users\aeross\DiscordDevelopment.exe")),
            PathBuf::from(r"C:\Users\aeross\DiscordDevelopment.exe")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\DiscordDevelopment.exe")),
            PathBuf::from(r"\\server\share\DiscordDevelopment.exe")
        );
        assert_eq!(
            strip_verbatim_prefix(Path::new("/Applications/Discord Development.app")),
            PathBuf::from("/Applications/Discord Development.app")
        );
    }

    #[test]
    fn uninstall_command_strips_verbatim_prefix_and_quotes_paths() {
        let cmd = format_uninstall_command(
            Path::new(r"\\?\C:\Users\aeross\AppData\Local\Phencord\bin\phencord.exe"),
            Path::new(r"\\?\C:\Users\aeross\AppData\Local\Phencord\phoenix\DiscordDevelopment.exe"),
        );
        assert_eq!(
            cmd,
            r#""C:\Users\aeross\AppData\Local\Phencord\bin\phencord.exe" uninstall --app "C:\Users\aeross\AppData\Local\Phencord\phoenix\DiscordDevelopment.exe""#
        );
    }

    #[test]
    fn display_icon_falls_back_to_exe_index_zero() {
        assert_eq!(
            choose_display_icon(Path::new(
                r"\\?\C:\nonexistent\phoenix\DiscordDevelopment.exe"
            )),
            r"C:\nonexistent\phoenix\DiscordDevelopment.exe,0"
        );
    }
}
