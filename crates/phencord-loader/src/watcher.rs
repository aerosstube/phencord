//! Hot-reload file watcher for Phencord config and themes (explicitly excluding `plugin-data/`).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use phencord_common::PhencordPaths;

static SELF_CONFIG_WRITE_GEN: AtomicU64 = AtomicU64::new(0);
static SELF_CONFIG_WRITE_UNTIL: LazyLock<Mutex<Option<Instant>>> =
    LazyLock::new(|| Mutex::new(None));

/// Marks that Phencord itself is writing `config.json` so the file watcher suppresses
/// duplicate hot-reloads triggered by our own atomic save.
pub(crate) fn mark_self_config_write() {
    SELF_CONFIG_WRITE_GEN.fetch_add(1, Ordering::AcqRel);
    *SELF_CONFIG_WRITE_UNTIL
        .lock()
        .unwrap_or_else(PoisonError::into_inner) =
        Some(Instant::now() + Duration::from_millis(1000));
}

fn is_self_config_write_suppressed() -> bool {
    let guard = SELF_CONFIG_WRITE_UNTIL
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    guard.is_some_and(|until| Instant::now() < until)
}

fn is_config_atomic_tmp(p: &Path, root: &Path) -> bool {
    if p.parent() != Some(root) {
        return false;
    }
    p.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with("config.") && name.ends_with(".tmp"))
}

fn is_ignored_watcher_path(
    p: &Path,
    paths: &PhencordPaths,
    plugin_data_dir: &Path,
    config_tmp: &Path,
) -> bool {
    p.starts_with(&paths.logs_dir)
        || p.starts_with(&paths.cache_dir)
        || p.starts_with(&paths.shadow_dir)
        || p.starts_with(plugin_data_dir)
        || p == config_tmp
        || is_config_atomic_tmp(p, &paths.root)
}

pub(crate) fn spawn_file_watcher(paths: PhencordPaths) {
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
                            !is_ignored_watcher_path(p, &paths, &plugin_data_dir, &config_tmp)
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
                        crate::apply_all_user_config(&paths);
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn watcher_ignores_atomic_config_temps_and_plugin_data() {
        let paths = PhencordPaths::from_root(PathBuf::from("/tmp/phencord-watcher-test"));
        let plugin_data = paths.root.join("plugin-data");
        let config_tmp = paths.config_file.with_extension("json.tmp");

        assert!(is_ignored_watcher_path(
            &paths.root.join("config.12345.7.tmp"),
            &paths,
            &plugin_data,
            &config_tmp
        ));
        assert!(is_ignored_watcher_path(
            &config_tmp,
            &paths,
            &plugin_data,
            &config_tmp
        ));
        assert!(is_ignored_watcher_path(
            &plugin_data.join("messageLogger.json"),
            &paths,
            &plugin_data,
            &config_tmp
        ));
        assert!(!is_ignored_watcher_path(
            &paths.config_file,
            &paths,
            &plugin_data,
            &config_tmp
        ));
        assert!(!is_ignored_watcher_path(
            &paths.themes_dir.join("custom.theme.css"),
            &paths,
            &plugin_data,
            &config_tmp
        ));
    }
}
