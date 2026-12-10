use std::path::{Path, PathBuf};

#[cfg(unix)]
use anyhow::Context;
use anyhow::{bail, Result};
use phencord_common::PhencordPaths;

pub fn loader_filename() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "libphencord.dylib"
    }
    #[cfg(target_os = "windows")]
    {
        "phencord.dll"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "libphencord.so"
    }
}

pub fn find_phoenix_app(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        if p.exists() {
            return Ok(p);
        }
        bail!("specified Phoenix app path does not exist: {}", p.display());
    }

    if let Ok(paths) = PhencordPaths::resolve() {
        let managed = paths.root.join("phoenix");
        if resolve_executable(&managed).is_ok() {
            #[cfg(target_os = "macos")]
            {
                let inner_app = managed.join("Discord Development.app");
                if inner_app.exists() {
                    return Ok(inner_app);
                }
            }
            return Ok(managed);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![
            PathBuf::from("/Applications/Discord Development.app"),
            PathBuf::from("/Applications/Discord Phoenix.app"),
        ];
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            let home = PathBuf::from(home);
            candidates.push(home.join("Applications/Discord Development.app"));
            candidates.push(home.join("Applications/Discord Phoenix.app"));
        }
        for c in candidates {
            if c.exists() {
                return Ok(c);
            }
        }
        bail!("Discord Development.app not found; run `phencord download-phoenix` or pass --app <path>");
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|l| !l.is_empty()) {
            let local = PathBuf::from(local);
            let dev_dir = local.join("DiscordDevelopment");
            let mut candidates = vec![dev_dir.join("DiscordDevelopment.exe")];
            if let Ok(rd) = std::fs::read_dir(&dev_dir) {
                let mut app_dirs: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_dir()
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.starts_with("app-"))
                    })
                    .collect();
                app_dirs.sort();
                app_dirs.reverse();
                for dir in app_dirs {
                    candidates.push(dir.join("DiscordDevelopment.exe"));
                }
            }
            candidates.push(local.join("DiscordPhoenix/DiscordDevelopment.exe"));
            for c in candidates {
                if c.exists() {
                    return Ok(c);
                }
            }
        }
        bail!("DiscordDevelopment.exe not found; run `phencord download-phoenix` or pass --app <path>");
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut candidates = Vec::new();
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            candidates.push(PathBuf::from(home).join(".local/opt/discord-phoenix/bin/DiscordDevelopment"));
        }
        candidates.push(PathBuf::from("/opt/discord-development/DiscordDevelopment"));
        candidates.push(PathBuf::from("/usr/bin/discord-development"));
        for c in candidates {
            if c.exists() {
                return Ok(c);
            }
        }
        bail!("DiscordDevelopment binary not found; run `phencord download-phoenix` or pass --app <path>");
    }
}

pub fn resolve_executable(app_path: &Path) -> Result<PathBuf> {
    if app_path.is_file() {
        return Ok(app_path.to_path_buf());
    }
    let candidates = [
        app_path.join("Contents/MacOS/Discord Development"),
        app_path.join("Contents/MacOS/Discord"),
        app_path.join("Discord Development.app/Contents/MacOS/Discord Development"),
        app_path.join("bin/DiscordDevelopment"),
        app_path.join("DiscordDevelopment.exe"),
    ];
    for c in candidates {
        if c.is_file() {
            return Ok(c);
        }
    }
    bail!(
        "could not locate main executable inside {}",
        app_path.display()
    )
}

#[cfg(target_os = "macos")]
pub fn launch_with_loader(
    paths: &PhencordPaths,
    app_path: &Path,
    loader_lib: &Path,
    safe_mode: bool,
) -> Result<()> {
    use phencord_common::paths::file_sha256;
    use std::fs;
    use std::process::Command;

    if !app_path.is_dir() {
        bail!(
            "expected a .app bundle directory for macOS shadow copy, got {}",
            app_path.display()
        );
    }

    let src_exe = resolve_executable(app_path)?;
    let src_sha = file_sha256(&src_exe)?;

    let shadow_app = paths.shadow_dir.join("Discord Development.app");
    let stamp_path = paths.shadow_dir.join("source.sha256");
    let current_stamp = fs::read_to_string(&stamp_path).unwrap_or_default();

    if !shadow_app.exists() || current_stamp.trim() != src_sha {
        println!("Preparing ad-hoc shadow copy of Phoenix (without Hardened Runtime)...");
        if shadow_app.exists() {
            fs::remove_dir_all(&shadow_app)?;
        }
        let status = Command::new("/usr/bin/ditto")
            .arg(app_path)
            .arg(&shadow_app)
            .status()
            .context("failed to run /usr/bin/ditto")?;
        if !status.success() {
            bail!("ditto failed with status {status}");
        }
        let status = Command::new("/usr/bin/codesign")
            .args(["--force", "--deep", "--sign", "-"])
            .arg(&shadow_app)
            .status()
            .context("failed to run /usr/bin/codesign")?;
        if !status.success() {
            bail!("codesign failed with status {status}");
        }
        fs::write(&stamp_path, format!("{src_sha}\n"))?;
    }

    let shadow_exe = resolve_executable(&shadow_app)?;
    let abs_loader = fs::canonicalize(loader_lib)?;
    println!("Launching {}...", shadow_exe.display());

    let mut cmd = Command::new(&shadow_exe);
    cmd.env("DYLD_INSERT_LIBRARIES", &abs_loader)
        .env("PHENCORD_HOME", &paths.root)
        .env("PHENCORD_SAFE_MODE", if safe_mode { "1" } else { "0" });

    let child = cmd.spawn().context("failed to launch shadow Phoenix app")?;
    println!("Phoenix started (pid={}). Logs: {}", child.id(), paths.log_file.display());
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn launch_with_loader(
    paths: &PhencordPaths,
    app_path: &Path,
    loader_lib: &Path,
    safe_mode: bool,
) -> Result<()> {
    use std::fs;
    use std::process::Command;

    let exe = resolve_executable(app_path)?;
    let abs_loader = fs::canonicalize(loader_lib)?;
    let mut cmd = Command::new(&exe);
    cmd.env("LD_PRELOAD", &abs_loader)
        .env("PHENCORD_HOME", &paths.root)
        .env("PHENCORD_SAFE_MODE", if safe_mode { "1" } else { "0" });

    let child = cmd.spawn().context("failed to launch Phoenix with LD_PRELOAD")?;
    println!("Phoenix started (pid={}). Logs: {}", child.id(), paths.log_file.display());
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn launch_with_loader(
    paths: &PhencordPaths,
    app_path: &Path,
    loader_lib: &Path,
    safe_mode: bool,
) -> Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const PAGE_READWRITE: u32 = 0x04;

    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        x: u32,
        y: u32,
        x_size: u32,
        y_size: u32,
        x_count_chars: u32,
        y_count_chars: u32,
        fill_attr: u32,
        flags: u32,
        show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        std_input: *mut std::ffi::c_void,
        std_output: *mut std::ffi::c_void,
        std_error: *mut std::ffi::c_void,
    }

    #[repr(C)]
    struct ProcessInformation {
        h_process: *mut std::ffi::c_void,
        h_thread: *mut std::ffi::c_void,
        dw_process_id: u32,
        dw_thread_id: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateProcessW(
            app: *const u16,
            cmd: *mut u16,
            pa: *const std::ffi::c_void,
            ta: *const std::ffi::c_void,
            inherit: i32,
            flags: u32,
            env: *const std::ffi::c_void,
            cwd: *const u16,
            si: *const StartupInfoW,
            pi: *mut ProcessInformation,
        ) -> i32;
        fn VirtualAllocEx(
            hp: *mut std::ffi::c_void,
            addr: *const std::ffi::c_void,
            size: usize,
            alloc_type: u32,
            prot: u32,
        ) -> *mut std::ffi::c_void;
        fn WriteProcessMemory(
            hp: *mut std::ffi::c_void,
            base: *mut std::ffi::c_void,
            buf: *const std::ffi::c_void,
            size: usize,
            written: *mut usize,
        ) -> i32;
        fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
        fn GetProcAddress(hmod: *mut std::ffi::c_void, name: *const u8) -> *mut std::ffi::c_void;
        fn QueueUserAPC(
            pfn: *mut std::ffi::c_void,
            thread: *mut std::ffi::c_void,
            data: usize,
        ) -> u32;
        fn ResumeThread(thread: *mut std::ffi::c_void) -> u32;
        fn TerminateProcess(hp: *mut std::ffi::c_void, exit_code: u32) -> i32;
        fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
    }

    struct SuspendedProcess {
        h_process: *mut std::ffi::c_void,
        h_thread: *mut std::ffi::c_void,
        resumed: bool,
    }

    impl SuspendedProcess {
        fn resume(&mut self) -> Result<()> {
            let prev = unsafe { ResumeThread(self.h_thread) };
            if prev == u32::MAX {
                bail!("ResumeThread failed");
            }
            self.resumed = true;
            Ok(())
        }
    }

    impl Drop for SuspendedProcess {
        fn drop(&mut self) {
            unsafe {
                if !self.resumed && !self.h_process.is_null() {
                    TerminateProcess(self.h_process, 1);
                }
                if !self.h_thread.is_null() {
                    CloseHandle(self.h_thread);
                }
                if !self.h_process.is_null() {
                    CloseHandle(self.h_process);
                }
            }
        }
    }

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    std::env::set_var("PHENCORD_HOME", &paths.root);
    std::env::set_var("PHENCORD_SAFE_MODE", if safe_mode { "1" } else { "0" });

    let exe = phencord_common::windows_shell::strip_verbatim_prefix(&resolve_executable(app_path)?);
    if phencord_sigscan::patcher::is_patched(&exe) {
        let child = std::process::Command::new(&exe)
            .env("PHENCORD_HOME", &paths.root)
            .env("PHENCORD_SAFE_MODE", if safe_mode { "1" } else { "0" })
            .spawn()
            .map_err(|e| anyhow::anyhow!("failed to launch {}: {e}", exe.display()))?;
        println!(
            "Phoenix started (PE-patched, pid={}). Logs: {}",
            child.id(),
            paths.log_file.display()
        );
        return Ok(());
    }
    let abs_loader = std::fs::canonicalize(loader_lib)?;
    let app_w = to_wide(exe.as_os_str());
    let dll_w = to_wide(abs_loader.as_os_str());
    let kernel32_w = to_wide(OsStr::new("kernel32.dll"));

    let mut si: StartupInfoW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<StartupInfoW>() as u32;
    let mut pi: ProcessInformation = unsafe { std::mem::zeroed() };

    let ok = unsafe {
        CreateProcessW(
            app_w.as_ptr(),
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_SUSPENDED,
            ptr::null(),
            ptr::null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        bail!("CreateProcessW failed for {}", exe.display());
    }

    // Wrap handles immediately so any subsequent error terminates the suspended child and closes handles.
    let mut child = SuspendedProcess {
        h_process: pi.h_process,
        h_thread: pi.h_thread,
        resumed: false,
    };

    let bytes_len = dll_w.len() * 2;
    let remote = unsafe {
        VirtualAllocEx(
            child.h_process,
            ptr::null(),
            bytes_len,
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        )
    };
    if remote.is_null() {
        bail!("VirtualAllocEx failed");
    }
    let mut written = 0usize;
    let wrote = unsafe {
        WriteProcessMemory(
            child.h_process,
            remote,
            dll_w.as_ptr().cast(),
            bytes_len,
            &mut written,
        )
    };
    if wrote == 0 || written != bytes_len {
        bail!("WriteProcessMemory failed");
    }

    let load_lib = unsafe {
        let k32 = GetModuleHandleW(kernel32_w.as_ptr());
        if k32.is_null() {
            bail!("GetModuleHandleW(kernel32.dll) failed");
        }
        GetProcAddress(k32, c"LoadLibraryW".as_ptr().cast::<u8>())
    };
    if load_lib.is_null() {
        bail!("failed to resolve kernel32!LoadLibraryW");
    }

    if unsafe { QueueUserAPC(load_lib, child.h_thread, remote as usize) } == 0 {
        bail!("QueueUserAPC failed");
    }
    child.resume()?;

    println!(
        "Phoenix started with APC loader injection (pid={}). Logs: {}",
        pi.dw_process_id,
        paths.log_file.display()
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_uninstall_targets(home: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut targets = vec![PathBuf::from("/Applications/Phencord.app")];
    if let Some(home) = home.filter(|h| !h.is_empty()) {
        targets.push(PathBuf::from(home).join("Applications/Phencord.app"));
    }
    targets
}

pub fn uninstall(paths: &PhencordPaths) -> Result<()> {
    use std::fs;

    if paths.shadow_dir.exists() {
        let _ = fs::remove_dir_all(&paths.shadow_dir);
    }
    if paths.cache_dir.exists() {
        let _ = fs::remove_dir_all(&paths.cache_dir);
    }

    #[cfg(target_os = "macos")]
    {
        for p in macos_uninstall_targets(std::env::var_os("HOME")) {
            if p.exists() {
                let _ = fs::remove_dir_all(p);
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            let home = PathBuf::from(home);
            let _ = fs::remove_dir_all(home.join(".local/opt/phencord"));
            let _ = fs::remove_file(home.join(".local/share/applications/phencord.desktop"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        phencord_common::windows_shell::unregister_windows_installation();
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|l| !l.is_empty()) {
            let _ = fs::remove_dir_all(PathBuf::from(local).join("Phencord").join("bin"));
        }
    }

    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn uninstall_skips_home_path_when_home_unset_or_empty() {
        assert_eq!(
            macos_uninstall_targets(None),
            vec![PathBuf::from("/Applications/Phencord.app")]
        );
        assert_eq!(
            macos_uninstall_targets(Some(std::ffi::OsString::new())),
            vec![PathBuf::from("/Applications/Phencord.app")]
        );
        assert_eq!(
            macos_uninstall_targets(Some(std::ffi::OsString::from("/Users/alice"))),
            vec![
                PathBuf::from("/Applications/Phencord.app"),
                PathBuf::from("/Users/alice/Applications/Phencord.app"),
            ]
        );
    }

    #[test]
    fn launch_with_loader_requires_directory_app_bundle() {
        let root = std::env::temp_dir().join(format!(
            "phencord-platform-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("not-a-dir");
        std::fs::write(&file, b"hi").unwrap();

        let paths = PhencordPaths::from_root(root.clone());
        let err = launch_with_loader(&paths, &file, &file, false).unwrap_err();
        assert!(err.to_string().contains(".app bundle directory"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
