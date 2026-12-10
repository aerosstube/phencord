//! `libphencord.dylib` / `libphencord.so` / `phencord.dll`
//!
//! Cross-platform Desktop injected library for Discord Phoenix (`macos`, `linux`, `windows`
//! on `aarch64` and `x86_64`).

mod gpui;
mod native_input;
pub(crate) mod plugin_bus;
pub(crate) mod plugins;
mod settings;
mod theme_hook;

pub(crate) use plugins::fakenitro;

use std::env;
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

static BOOTSTRAPPED: AtomicBool = AtomicBool::new(false);
static SELF_CONFIG_WRITE_GEN: AtomicU64 = AtomicU64::new(0);
static SELF_CONFIG_WRITE_UNTIL: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

/// Marks that Phencord itself is writing `config.json` so the file watcher suppresses
/// duplicate hot-reloads triggered by our own atomic save.
pub(crate) fn mark_self_config_write() {
    SELF_CONFIG_WRITE_GEN.fetch_add(1, Ordering::AcqRel);
    *SELF_CONFIG_WRITE_UNTIL
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now() + Duration::from_millis(1000));
}

fn is_self_config_write_suppressed() -> bool {
    let guard = SELF_CONFIG_WRITE_UNTIL
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    guard.is_some_and(|until| Instant::now() < until)
}

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use phencord_common::health::{self, HookState};
use phencord_common::paths::file_sha256;
use phencord_common::{logging, PhencordConfig, PhencordPaths};
use phencord_runtime::PluginRuntime;
use phencord_sigscan::{locate_all, BinaryImage, ScanReport, SCAN_SCHEMA_VERSION};
use phencord_themes::ThemeEngine;
use phencord_updater::{
    check_release, compute_banner, set_banner, UpdateChannel, UpdateKind, CURRENT_VERSION,
};

#[cfg(unix)]
#[used]
#[cfg_attr(target_vendor = "apple", link_section = "__DATA,__mod_init_func")]
#[cfg_attr(not(target_vendor = "apple"), link_section = ".init_array")]
static CONSTRUCTOR: extern "C" fn() = unix_init;

#[cfg(unix)]
extern "C" fn unix_init() {
    if cfg!(test) {
        return;
    }
    let _ = panic::catch_unwind(AssertUnwindSafe(bootstrap_entry));
}

/// Exported anchor symbol referenced by the patched Windows PE Import Table so `ntdll`
/// statically loads `phencord.dll` before `DiscordDevelopment.exe`'s entry point runs.
#[cfg(windows)]
#[no_mangle]
pub extern "C" fn phencord_entry() {}

/// Windows DLL entry point invoked by the OS loader.
///
/// # Safety
/// Must only be called by the Windows loader according to the `DllMain` contract.
#[cfg(windows)]
#[no_mangle]
pub unsafe extern "system" fn DllMain(
    module: *mut std::ffi::c_void,
    reason: u32,
    _reserved: *mut std::ffi::c_void,
) -> i32 {
    if cfg!(test) {
        return 1;
    }
    const DLL_PROCESS_ATTACH: u32 = 1;

    #[link(name = "kernel32")]
    extern "system" {
        fn DisableThreadLibraryCalls(h: *mut std::ffi::c_void) -> i32;
        fn GetCurrentThread() -> *mut std::ffi::c_void;
        fn QueueUserAPC(
            pfn: unsafe extern "system" fn(usize),
            thread: *mut std::ffi::c_void,
            data: usize,
        ) -> u32;
    }

    unsafe extern "system" fn apc_entry(_: usize) {
        let _ = panic::catch_unwind(AssertUnwindSafe(bootstrap_entry));
    }

    if reason == DLL_PROCESS_ATTACH {
        unsafe {
            DisableThreadLibraryCalls(module);
            QueueUserAPC(apc_entry, GetCurrentThread(), 0);
        }
    }
    1
}

/// Returns true only for the primary Discord Phoenix host process (never CEF/Media/Crash helpers).
fn is_host_process() -> bool {
    if let Ok(exe) = env::current_exe() {
        let name = exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.contains("helper") || name.contains("crash") {
            return false;
        }
    }
    for arg in env::args() {
        if arg.starts_with("--type=") {
            return false;
        }
    }
    true
}

fn load_or_scan_sigs(paths: &PhencordPaths, image: &BinaryImage<'_>, sha: Option<&str>) -> ScanReport {
    if let Some(sha) = sha {
        let cache_path = paths.sig_cache_path(sha);
        if let Ok(raw) = fs::read_to_string(&cache_path) {
            if let Ok(cached) = serde_json::from_str::<ScanReport>(&raw) {
                if cached.schema_version == SCAN_SCHEMA_VERSION
                    && cached.format == image.format
                    && cached.arch == image.arch
                {
                    log::info!("sigscan: loaded cached signatures v{SCAN_SCHEMA_VERSION} for {sha}");
                    return cached;
                }
                log::info!(
                    "sigscan: cached schema/target mismatch (v{}, {:?}/{:?}) != (v{SCAN_SCHEMA_VERSION}, {:?}/{:?}), rescanning",
                    cached.schema_version,
                    cached.format,
                    cached.arch,
                    image.format,
                    image.arch,
                );
            }
        }
    }

    let t0 = Instant::now();
    let report = locate_all(image);
    log::info!(
        "sigscan: scanned {:.1} MiB ({} funcs) in {:.1} ms",
        report.text_size as f64 / (1024.0 * 1024.0),
        report.function_count,
        t0.elapsed().as_secs_f64() * 1000.0
    );

    if let Some(sha) = sha {
        let cache_path = paths.sig_cache_path(sha);
        if let Ok(json) = serde_json::to_string_pretty(&report) {
            let tmp_path = cache_path.with_extension(format!("json.tmp.{}", std::process::id()));
            if fs::write(&tmp_path, json).is_ok() && fs::rename(&tmp_path, &cache_path).is_err() {
                let _ = fs::remove_file(&tmp_path);
            }
        }
    }
    report
}

pub(crate) fn apply_all_user_config(paths: &PhencordPaths) {
    gpui::invalidate_ui_caches();
    let cfg = match PhencordConfig::load_or_default(&paths.config_file) {
        Ok(c) => c,
        Err(e) => {
            log::error!("config: reload failed: {e}");
            return;
        }
    };

    fakenitro::apply_config(&cfg.fake_nitro);
    plugins::apply_config(&cfg);

    let parsed_theme = match ThemeEngine::global().reload_from_config(paths, &cfg) {
        Ok(t) => t,
        Err(e) => {
            log::error!("themes: reload failed: {e}");
            None
        }
    };

    // Merge theme `--phencord-bg-*` overrides with explicit `config.json` backdrop settings.
    let mut effective_bg = cfg.backdrop.clone();
    if let Some(ref t) = parsed_theme {
        if effective_bg.image.is_none() {
            if let Some(ref img) = t.backdrop.image {
                let trimmed = img.trim();
                if !trimmed.is_empty() && paths.resolve_contained(trimmed).is_some() {
                    effective_bg.image = Some(trimmed.to_owned());
                    effective_bg.enabled = true;
                } else if !trimmed.is_empty() {
                    log::warn!(
                        "backdrop: ignored theme --phencord-bg-image outside Phencord root: {trimmed}"
                    );
                }
            }
        }
        if let Some(blur) = t.backdrop.blur {
            if effective_bg.blur == 0.0 {
                effective_bg.blur = blur;
            }
        }
        if let Some(dim) = t.backdrop.dim {
            effective_bg.dim = dim;
        }
        if let Some(op) = t.backdrop.opacity {
            effective_bg.surface_opacity = op;
        }
        if let Some(fit) = t.backdrop.fit {
            effective_bg.fit = fit;
        }
    }

    match phencord_backdrop::apply(paths, &effective_bg) {
        Ok(()) => {
            let drawn = phencord_backdrop::is_drawn();
            ThemeEngine::global().set_backdrop_drawn(drawn);
            theme_hook::notify_config_changed(effective_bg.enabled, effective_bg.surface_opacity);
            health::set_subsystem(
                "backdrop",
                if effective_bg.enabled {
                    HookState::Active
                } else {
                    HookState::Skipped
                },
                if effective_bg.enabled {
                    format!("enabled (drawn={drawn})")
                } else {
                    "disabled in config".to_owned()
                },
            );
        }
        Err(e) => {
            log::warn!("backdrop: apply failed: {e}");
            ThemeEngine::global().set_backdrop_drawn(false);
            theme_hook::notify_config_changed(false, effective_bg.surface_opacity);
            health::set_subsystem("backdrop", HookState::Failed, e.to_string());
        }
    }

    match PluginRuntime::global().reload_from_disk(paths, &cfg) {
        Ok(statuses) => {
            let loaded = statuses.iter().filter(|s| s.loaded).count();
            let failed = statuses.iter().filter(|s| s.last_error.is_some()).count();
            health::set_subsystem(
                "runtime",
                if failed > 0 && loaded == 0 {
                    HookState::Failed
                } else {
                    HookState::Active
                },
                format!("{loaded} loaded, {failed} error(s), {} total", statuses.len()),
            );
        }
        Err(e) => {
            log::error!("runtime: reload failed: {e}");
            health::set_subsystem("runtime", HookState::Failed, e.to_string());
        }
    }
}

fn spawn_file_watcher(paths: PhencordPaths) {
    let _ = std::thread::Builder::new()
        .name("phencord-watcher".to_owned())
        .spawn(move || {
            let (tx, rx) = std::sync::mpsc::channel();
            let Ok(mut watcher) = RecommendedWatcher::new(
                move |res| {
                    let _ = tx.send(res);
                },
                notify::Config::default(),
            ) else {
                log::warn!("watcher: failed to create file watcher");
                return;
            };

            let _ = watcher.watch(&paths.root, RecursiveMode::Recursive);
            log::info!("watcher: watching {} for hot-reload", paths.root.display());

            let plugin_data_dir = paths.root.join("plugin-data");
            let config_tmp = paths.config_file.with_extension("json.tmp");
            let mut last_reload: Option<Instant> = None;
            let mut last_seen_write_gen = SELF_CONFIG_WRITE_GEN.load(Ordering::Acquire);

            while let Ok(evt) = rx.recv() {
                if let Ok(event) = evt {
                    // Ignore logs, caches, shadow copies, plugin-data writes, and atomic temp files
                    // to prevent hot-reload feedback storms.
                    let relevant_paths: Vec<&std::path::PathBuf> = event
                        .paths
                        .iter()
                        .filter(|p| {
                            !p.starts_with(&paths.logs_dir)
                                && !p.starts_with(&paths.cache_dir)
                                && !p.starts_with(&paths.shadow_dir)
                                && !p.starts_with(&plugin_data_dir)
                                && *p != &config_tmp
                        })
                        .collect();

                    if relevant_paths.is_empty() {
                        continue;
                    }

                    // Suppress duplicate reloads caused by Phencord's own `config.json` saves.
                    let cur_write_gen = SELF_CONFIG_WRITE_GEN.load(Ordering::Acquire);
                    let config_only = relevant_paths
                        .iter()
                        .all(|p| *p == &paths.config_file || *p == &paths.root);
                    if config_only
                        && (cur_write_gen != last_seen_write_gen
                            || is_self_config_write_suppressed())
                    {
                        last_seen_write_gen = cur_write_gen;
                        continue;
                    }
                    last_seen_write_gen = cur_write_gen;

                    let ready = last_reload
                        .is_none_or(|prev| prev.elapsed() >= Duration::from_millis(300));
                    if ready {
                        last_reload = Some(Instant::now());
                        log::info!("watcher: config/asset change detected, hot-reloading");
                        apply_all_user_config(&paths);
                    }
                }
            }
        });
}

fn bootstrap_entry() {
    if !is_host_process() {
        return;
    }
    if BOOTSTRAPPED.swap(true, Ordering::AcqRel) {
        return;
    }

    let Ok(paths) = PhencordPaths::resolve() else {
        return;
    };
    let _ = paths.ensure_dirs();
    logging::init_file_logger(&paths.log_file, false);

    let safe_env = env::var("PHENCORD_SAFE_MODE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let cfg = PhencordConfig::load_or_default(&paths.config_file).unwrap_or_default();
    let safe_mode = safe_env || cfg.safe_mode;

    let exe_sha = env::current_exe()
        .ok()
        .and_then(|p| file_sha256(&p).ok());
    health::set_binary_info(exe_sha.clone(), safe_mode);

    log::info!(
        "phencord loader initialized (os={}, arch={}, safe_mode={}, sha={})",
        env::consts::OS,
        env::consts::ARCH,
        safe_mode,
        exe_sha.as_deref().unwrap_or("unknown")
    );

    // Phase 1: Live Mach-O/PE/ELF image parse + synchronous access-gate patch in RAM.
    let image = match unsafe { BinaryImage::current_process() } {
        Ok(img) => img,
        Err(e) => {
            log::error!("sigscan: failed to inspect current process image: {e}");
            health::set_subsystem("sigscan", HookState::Failed, e.to_string());
            return;
        }
    };
    let base_live = image.base_va as usize;
    let report = load_or_scan_sigs(&paths, &image, exe_sha.as_deref());
    health::set_subsystem(
        "sigscan",
        HookState::Active,
        format!("{:?}/{:?}, {} funcs", report.format, report.arch, report.function_count),
    );

    match &report.access_gate {
        Ok(gate) => {
            let mut patched = 0usize;
            for &rva in &gate.evaluator_rvas {
                let addr = image.rva_to_live(rva);
                match unsafe { phencord_hook::patch_return_true(addr) } {
                    Ok(_) => patched += 1,
                    Err(e) => log::error!("access_gate: failed to patch {rva:#x} ({addr:#x}): {e}"),
                }
            }
            health::set_subsystem(
                "access_gate",
                if patched == gate.evaluator_rvas.len() {
                    HookState::Active
                } else {
                    HookState::Failed
                },
                format!("{patched}/{} evaluators patched", gate.evaluator_rvas.len()),
            );
            log::info!(
                "access_gate: patched {patched}/{} evaluators in RAM",
                gate.evaluator_rvas.len()
            );
        }
        Err(e) => {
            log::warn!("access_gate: {e}");
            health::set_subsystem("access_gate", HookState::Failed, e.clone());
        }
    }

    if safe_mode {
        log::info!("safe mode active - skipping themes, backdrop, plugins, and settings UI");
        health::set_subsystem("settings", HookState::Skipped, "safe mode");
        health::set_subsystem("mana_theme", HookState::Skipped, "safe mode");
        health::set_subsystem("fakenitro", HookState::Skipped, "safe mode");
        health::set_subsystem("backdrop", HookState::Skipped, "safe mode");
        health::set_subsystem("runtime", HookState::Skipped, "safe mode");
        return;
    }

    // Phase 2 (synchronous, before Discord spawns UI threads): install native User Settings & live ManaTheme hooks.
    match &report.settings {
        Ok(s) => match unsafe { settings::install(base_live, s, report.gpui.as_ref().ok()) } {
            Ok(summary) => health::set_subsystem("settings", HookState::Active, summary),
            Err(e) => {
                log::warn!("settings: hook install failed: {e}");
                health::set_subsystem("settings", HookState::Failed, e);
            }
        },
        Err(e) => {
            log::warn!("settings: {e}");
            health::set_subsystem("settings", HookState::Failed, e.clone());
        }
    }

    match &report.mana_theme {
        Ok(m) => match unsafe { theme_hook::install(base_live, m) } {
            Ok(summary) => health::set_subsystem("mana_theme", HookState::Active, summary),
            Err(e) => {
                log::warn!("mana_theme: hook install failed: {e}");
                health::set_subsystem("mana_theme", HookState::Failed, e);
            }
        },
        Err(e) => {
            log::warn!("mana_theme: {e}");
            health::set_subsystem("mana_theme", HookState::Failed, e.clone());
        }
    }

    // Record shared message JSON pipeline RVAs WITHOUT attaching any hooks yet (strictly lazy).
    if let Ok(fn_sigs) = &report.fake_nitro {
        plugin_bus::init(base_live, fn_sigs);
    }

    // Boot-time lazy activation for all registered native plugins (only enabled/required ones).
    plugins::init_at_boot(&cfg);

    fakenitro::apply_config(&cfg.fake_nitro);
    if cfg.fake_nitro.enabled {
        match &report.fake_nitro {
            Ok(fn_sigs) => match unsafe { fakenitro::install(base_live, fn_sigs) } {
                Ok(summary) => health::set_subsystem("fakenitro", HookState::Active, summary),
                Err(e) => {
                    log::warn!("fakenitro: hook install failed: {e}");
                    health::set_subsystem("fakenitro", HookState::Failed, e);
                }
            },
            Err(e) => {
                log::warn!("fakenitro: {e}");
                health::set_subsystem("fakenitro", HookState::Failed, e.clone());
            }
        }
    } else {
        log::info!(
            "fakenitro: disabled in config — skipping native hook installation (0 hooks attached)"
        );
        health::set_subsystem("fakenitro", HookState::Skipped, "disabled in config (0 hooks)");
    }

    // Defer UI/runtime startup to a background thread so dyld/OS loader returns immediately.
    let gw_sigs = report.gateway.clone();
    let upd_cfg = cfg.updates.clone();
    let _ = std::thread::Builder::new()
        .name("phencord-bootstrap".to_owned())
        .spawn(move || {
            // Brief wait so Discord's main() initializes NSApplication / GPUI cleanly.
            std::thread::sleep(Duration::from_millis(400));

            native_input::install();

            match &gw_sigs {
                Ok(gw) => health::set_subsystem(
                    "gateway",
                    HookState::Active,
                    format!(
                        "{} adopt, {} dispatch anchors located",
                        gw.socket_adopt_rvas.len(),
                        gw.dispatch_observer_rvas.len()
                    ),
                ),
                Err(e) => health::set_subsystem("gateway", HookState::Failed, e.clone()),
            }

            apply_all_user_config(&paths);
            spawn_file_watcher(paths.clone());

            // Background update check -> drives Vencord-style bottom-right toast in Discord.
            if upd_cfg.auto_check {
                let _ = std::thread::Builder::new()
                    .name("phencord-updater".to_owned())
                    .spawn(move || {
                        std::thread::sleep(Duration::from_secs(2));
                        let degraded: Vec<String> = health::snapshot()
                            .subsystems
                            .into_iter()
                            .filter(|(_, s)| s.state == HookState::Failed)
                            .map(|(k, _)| k)
                            .collect();
                        let channel = UpdateChannel::parse(&upd_cfg.channel);
                        let banner = match check_release(&upd_cfg.github_repo, channel) {
                            Ok(rel) => compute_banner(
                                CURRENT_VERSION,
                                Some(&rel),
                                degraded,
                                upd_cfg.dismissed_version.as_deref(),
                                None,
                            ),
                            Err(e) => compute_banner(
                                CURRENT_VERSION,
                                None,
                                degraded,
                                upd_cfg.dismissed_version.as_deref(),
                                Some(e.to_string()),
                            ),
                        };
                        let should_toast = upd_cfg.notify_on_update
                            && banner.kind != UpdateKind::UpToDate
                            && !banner.dismissed;
                        let title = banner
                            .title
                            .clone()
                            .unwrap_or_else(|| "Phencord Update".to_owned());
                        let msg = banner.message.clone().unwrap_or_default();
                        set_banner(banner);
                        if should_toast {
                            let body = format!("{msg} Open Settings > Phencord > Updater.");
                            phencord_backdrop::toast::show_update_toast(&title, &body);
                        }
                    });
            }
        });
}
