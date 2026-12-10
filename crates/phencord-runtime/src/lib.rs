//! Embedded QuickJS plugin runtime with per-plugin error isolation and hot-reload.

pub mod plugin;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use phencord_common::{PhencordConfig, PhencordPaths};
use rquickjs::{Context, Function, Object, Persistent, Runtime};
use serde::{Deserialize, Serialize};

pub use plugin::{parse_plugin_meta, PluginMeta};

/// Maximum JS plugin source size read from `index.js` (1 MiB).
const MAX_PLUGIN_BYTES: u64 = 1024 * 1024;
/// QuickJS stack limit per runtime (512 KiB).
const MAX_JS_STACK_BYTES: usize = 512 * 1024;
/// Maximum execution time per plugin `eval` during reload.
const PLUGIN_EVAL_TIMEOUT: Duration = Duration::from_millis(1000);
/// Maximum execution time per HTTP or Gateway hook dispatch.
const HOOK_DISPATCH_TIMEOUT: Duration = Duration::from_millis(100);
/// Bounded channel capacity for runtime commands (prevents unbounded heap growth on GW bursts).
const RUNTIME_CHANNEL_CAPACITY: usize = 256;
/// Maximum log message length accepted from JS plugins.
const MAX_JS_LOG_CHARS: usize = 512;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HttpDecision {
    Allow,
    Cancel,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginStatus {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub version: Option<String>,
    pub enabled: bool,
    pub loaded: bool,
    pub last_error: Option<String>,
}

enum RuntimeCmd {
    Reload {
        plugins: Vec<(PluginMeta, String, bool)>,
        reply: Sender<Vec<PluginStatus>>,
    },
    HttpRequest {
        method: String,
        path: String,
        reply: Sender<HttpDecision>,
    },
    GatewayDispatch {
        event: String,
        payload_json: String,
    },
}

/// Bootstrap factory returning internal dispatch callables while keeping all hook tables
/// strictly inside a closure (never writable or inspectable on `globalThis`).
const BOOTSTRAP_JS: &str = r#"
(function(nativeLog) {
  const httpHooks = [];
  const gwDispatch = Object.create(null);
  const gwSend = [];
  const pluginErrors = Object.create(null);
  const parseJson = JSON.parse;
  let currentPlugin = "";

  const api = Object.freeze({
    log: Object.freeze({
      info(msg) { nativeLog("info", String(msg)); },
      warn(msg) { nativeLog("warn", String(msg)); },
      error(msg) { nativeLog("error", String(msg)); },
    }),
    http: Object.freeze({
      onRequest(fn) {
        if (typeof fn === "function") {
          httpHooks.push({ plugin: currentPlugin || "unknown", fn });
        }
      },
    }),
    gateway: Object.freeze({
      onDispatch(eventName, fn) {
        if (typeof eventName === "string" && typeof fn === "function") {
          const list = gwDispatch[eventName] || (gwDispatch[eventName] = []);
          list.push({ plugin: currentPlugin || "unknown", fn });
        }
      },
      onSend(fn) {
        if (typeof fn === "function") {
          gwSend.push({ plugin: currentPlugin || "unknown", fn });
        }
      },
    }),
  });

  Object.defineProperty(globalThis, "phencord", {
    value: api,
    writable: false,
    configurable: false,
    enumerable: true,
  });

  function evalPlugin(id, source) {
    currentPlugin = id;
    try {
      const fn = new Function(source);
      fn();
      return "";
    } catch (e) {
      const msg = String(e) + (e && e.stack ? "\n" + e.stack : "");
      pluginErrors[id] = msg;
      nativeLog("error", "plugin " + id + " failed: " + msg);
      return msg;
    } finally {
      currentPlugin = "";
    }
  }

  function dispatchHttp(method, path) {
    const req = { method, path };
    for (let i = 0; i < httpHooks.length; i++) {
      const h = httpHooks[i];
      try {
        const res = h.fn(req);
        if (res && res.cancel === true) {
          return "cancel";
        }
      } catch (e) {
        nativeLog("error", "http hook in " + h.plugin + " threw: " + String(e));
      }
    }
    return "allow";
  }

  function dispatchGw(eventName, payloadJson) {
    const list = gwDispatch[eventName];
    if (!list || list.length === 0) return;
    let payload = {};
    try {
      payload = parseJson(payloadJson);
    } catch (_) {}
    for (let i = 0; i < list.length; i++) {
      const h = list[i];
      try {
        h.fn(payload);
      } catch (e) {
        nativeLog("error", "gateway hook in " + h.plugin + " threw: " + String(e));
      }
    }
  }

  return { evalPlugin, dispatchHttp, dispatchGw };
})
"#;

fn sanitize_js_log(msg: &str) -> String {
    msg.chars()
        .filter(|c| !c.is_control())
        .take(MAX_JS_LOG_CHARS)
        .collect()
}

fn read_plugin_source_bounded(path: &Path) -> Result<String> {
    let pre_meta = fs::metadata(path)?;
    if !pre_meta.is_file() {
        anyhow::bail!("plugin source is not a regular file: {}", path.display());
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        anyhow::bail!("plugin source is not a regular file: {}", path.display());
    }
    if meta.len() > MAX_PLUGIN_BYTES {
        anyhow::bail!(
            "plugin source {} exceeds 1 MiB limit ({} bytes)",
            path.display(),
            meta.len()
        );
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(64 * 1024));
    file.take(MAX_PLUGIN_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_PLUGIN_BYTES {
        anyhow::bail!("plugin source {} exceeds 1 MiB limit", path.display());
    }
    String::from_utf8(buf)
        .map_err(|e| anyhow::anyhow!("plugin source {} is not valid UTF-8: {e}", path.display()))
}

struct DeadlineGuard<'a>(&'a AtomicU64);

impl<'a> DeadlineGuard<'a> {
    fn arm(slot: &'a AtomicU64, epoch: Instant, budget: Duration) -> Self {
        let now_ms = epoch.elapsed().as_millis() as u64;
        let target = now_ms
            .saturating_add(budget.as_millis() as u64)
            .max(1);
        slot.store(target, Ordering::Release);
        Self(slot)
    }
}

impl Drop for DeadlineGuard<'_> {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

struct JsWorkerCtx {
    // Persistent handles MUST be declared before `ctx` and `_rt` so they drop before Runtime.
    eval_plugin: Persistent<Function<'static>>,
    dispatch_http: Persistent<Function<'static>>,
    dispatch_gw: Persistent<Function<'static>>,
    ctx: Context,
    _rt: Runtime,
}

fn format_js_call_err(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    if matches!(err, rquickjs::Error::Exception) {
        let caught = ctx.catch();
        if let Some(exc) = caught.as_exception() {
            if let Some(msg) = exc.message() {
                return msg;
            }
        }
        if let Ok(s) = caught.get::<String>() {
            return s;
        }
    }
    err.to_string()
}

pub struct PluginRuntime {
    tx: SyncSender<RuntimeCmd>,
    statuses: RwLock<Vec<PluginStatus>>,
}

static GLOBAL_RUNTIME: OnceLock<PluginRuntime> = OnceLock::new();

impl PluginRuntime {
    pub fn global() -> &'static Self {
        GLOBAL_RUNTIME.get_or_init(Self::spawn_worker)
    }

    pub fn spawn_worker() -> Self {
        let (tx, rx) = mpsc::sync_channel::<RuntimeCmd>(RUNTIME_CHANNEL_CAPACITY);
        let _ = std::thread::Builder::new()
            .name("phencord-quickjs".to_owned())
            .spawn(move || {
                let worker_epoch = Instant::now();
                let deadline_ms = Arc::new(AtomicU64::new(0));

                let build_context = || -> Option<JsWorkerCtx> {
                    let rt = Runtime::new().ok()?;
                    // Bound QuickJS heap (32 MiB) and call stack (512 KiB).
                    rt.set_memory_limit(32 * 1024 * 1024);
                    rt.set_max_stack_size(MAX_JS_STACK_BYTES);
                    let dl = Arc::clone(&deadline_ms);
                    rt.set_interrupt_handler(Some(Box::new(move || {
                        let limit = dl.load(Ordering::Acquire);
                        limit != 0 && (worker_epoch.elapsed().as_millis() as u64) >= limit
                    })));

                    let ctx = Context::full(&rt).ok()?;
                    let _dl = DeadlineGuard::arm(&deadline_ms, worker_epoch, PLUGIN_EVAL_TIMEOUT);
                    let handles = ctx.with(|ctx| -> Option<_> {
                        let log_fn = Function::new(ctx.clone(), |level: String, msg: String| {
                            let clean = sanitize_js_log(&msg);
                            match level.as_str() {
                                "warn" => log::warn!("[js] {clean}"),
                                "error" => log::error!("[js] {clean}"),
                                _ => log::info!("[js] {clean}"),
                            }
                        })
                        .ok()?;
                        let factory: Function = ctx.eval(BOOTSTRAP_JS).ok()?;
                        let bridge: Object = factory.call((log_fn,)).ok()?;
                        let eval_fn: Function = bridge.get("evalPlugin").ok()?;
                        let http_fn: Function = bridge.get("dispatchHttp").ok()?;
                        let gw_fn: Function = bridge.get("dispatchGw").ok()?;
                        Some((
                            Persistent::save(&ctx, eval_fn),
                            Persistent::save(&ctx, http_fn),
                            Persistent::save(&ctx, gw_fn),
                        ))
                    })?;

                    Some(JsWorkerCtx {
                        eval_plugin: handles.0,
                        dispatch_http: handles.1,
                        dispatch_gw: handles.2,
                        ctx,
                        _rt: rt,
                    })
                };

                let mut rt_ctx = build_context();

                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        RuntimeCmd::Reload { plugins, reply } => {
                            // Tear down old runtime cleanly before allocating a fresh QuickJS context.
                            drop(rt_ctx.take());
                            rt_ctx = build_context();
                            let mut statuses = Vec::with_capacity(plugins.len());
                            if let Some(ref worker) = rt_ctx {
                                worker.ctx.with(|ctx| {
                                    let eval_fn = worker.eval_plugin.clone().restore(&ctx).ok();
                                    for (meta, src, enabled) in plugins {
                                        let mut status = PluginStatus {
                                            id: meta.id.clone(),
                                            name: if meta.name.is_empty() {
                                                meta.id.clone()
                                            } else {
                                                meta.name
                                            },
                                            description: meta.description,
                                            version: meta.version,
                                            enabled,
                                            loaded: false,
                                            last_error: None,
                                        };
                                        if enabled {
                                            if let Some(ref f) = eval_fn {
                                                let _dl = DeadlineGuard::arm(
                                                    &deadline_ms,
                                                    worker_epoch,
                                                    PLUGIN_EVAL_TIMEOUT,
                                                );
                                                match f.call::<_, String>((meta.id.clone(), src)) {
                                                    Ok(err) if err.is_empty() => {
                                                        status.loaded = true;
                                                    }
                                                    Ok(err) => {
                                                        status.last_error = Some(err);
                                                    }
                                                    Err(e) => {
                                                        status.last_error =
                                                            Some(format_js_call_err(&ctx, e));
                                                    }
                                                }
                                            }
                                        }
                                        statuses.push(status);
                                    }
                                });
                            }
                            let _ = reply.send(statuses);
                        }
                        RuntimeCmd::HttpRequest {
                            method,
                            path,
                            reply,
                        } => {
                            let mut decision = HttpDecision::Allow;
                            if let Some(ref worker) = rt_ctx {
                                worker.ctx.with(|ctx| {
                                    if let Ok(f) = worker.dispatch_http.clone().restore(&ctx) {
                                        let _dl = DeadlineGuard::arm(
                                            &deadline_ms,
                                            worker_epoch,
                                            HOOK_DISPATCH_TIMEOUT,
                                        );
                                        match f.call::<_, String>((method, path)) {
                                            Ok(res) if res == "cancel" => {
                                                decision = HttpDecision::Cancel;
                                            }
                                            Ok(_) => {}
                                            Err(e) => {
                                                let msg = format_js_call_err(&ctx, e);
                                                log::warn!(
                                                    "runtime: HTTP hook dispatch aborted: {msg}"
                                                );
                                            }
                                        }
                                    }
                                });
                            }
                            let _ = reply.send(decision);
                        }
                        RuntimeCmd::GatewayDispatch {
                            event,
                            payload_json,
                        } => {
                            if let Some(ref worker) = rt_ctx {
                                worker.ctx.with(|ctx| {
                                    if let Ok(f) = worker.dispatch_gw.clone().restore(&ctx) {
                                        let _dl = DeadlineGuard::arm(
                                            &deadline_ms,
                                            worker_epoch,
                                            HOOK_DISPATCH_TIMEOUT,
                                        );
                                        if let Err(e) = f.call::<_, ()>((event, payload_json)) {
                                            let msg = format_js_call_err(&ctx, e);
                                            log::warn!(
                                                "runtime: gateway dispatch aborted: {msg}"
                                            );
                                        }
                                    }
                                });
                            }
                        }
                    }
                }
            });

        Self {
            tx,
            statuses: RwLock::new(Vec::new()),
        }
    }

    /// Scans `paths.plugins_dir`, loads enabled plugins into a fresh QuickJS context,
    /// and updates the cached plugin status list.
    pub fn reload_from_disk(
        &self,
        paths: &PhencordPaths,
        cfg: &PhencordConfig,
    ) -> Result<Vec<PluginStatus>> {
        let mut discovered: BTreeMap<String, (PluginMeta, String, bool)> = BTreeMap::new();
        if paths.plugins_dir.is_dir() {
            match (
                fs::canonicalize(&paths.plugins_dir),
                fs::read_dir(&paths.plugins_dir),
            ) {
                (Ok(canon_plugins_dir), Ok(entries)) => {
                    for entry in entries {
                        let entry = match entry {
                            Ok(e) => e,
                            Err(e) => {
                                log::warn!("runtime: failed to read plugin dir entry: {e}");
                                continue;
                            }
                        };
                        let path = entry.path();
                        let canon_dir = match fs::canonicalize(&path) {
                            Ok(p) => p,
                            Err(e) => {
                                log::warn!(
                                    "runtime: skipping unreadable plugin path {}: {e}",
                                    path.display()
                                );
                                continue;
                            }
                        };
                        if !canon_dir.starts_with(&canon_plugins_dir) {
                            log::warn!(
                                "runtime: skipping plugin symlink escaping plugins dir: {}",
                                path.display()
                            );
                            continue;
                        }
                        if !canon_dir.is_dir() {
                            continue;
                        }

                        let index_js = path.join("index.js");
                        let canon_index = match fs::canonicalize(&index_js) {
                            Ok(p) => p,
                            Err(_) => continue,
                        };
                        if !canon_index.starts_with(&canon_plugins_dir) {
                            log::warn!(
                                "runtime: skipping index.js symlink escaping plugins dir: {}",
                                index_js.display()
                            );
                            continue;
                        }

                        let source = match read_plugin_source_bounded(&canon_index) {
                            Ok(s) => s,
                            Err(e) => {
                                log::warn!(
                                    "runtime: skipping unreadable plugin {}: {e}",
                                    index_js.display()
                                );
                                continue;
                            }
                        };

                        // Key plugin enablement strictly by directory name so a plugin cannot
                        // spoof `// @id no-telemetry` to auto-enable itself.
                        let folder_id = entry.file_name().to_string_lossy().into_owned();
                        let mut meta = parse_plugin_meta(&source);
                        if !meta.id.is_empty() && meta.id != folder_id {
                            log::warn!(
                                "runtime: ignoring mismatched @id '{}' in plugin folder '{}'",
                                meta.id,
                                folder_id
                            );
                        }
                        meta.id = folder_id.clone();

                        let enabled = cfg.plugins.get(&folder_id).copied().unwrap_or(false);
                        discovered.insert(folder_id, (meta, source, enabled));
                    }
                }
                (Err(e), _) | (_, Err(e)) => {
                    log::warn!(
                        "runtime: failed to scan plugins dir {}: {e}",
                        paths.plugins_dir.display()
                    );
                }
            }
        }

        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(RuntimeCmd::Reload {
                plugins: discovered.into_values().collect(),
                reply: reply_tx,
            })
            .map_err(|_| anyhow::anyhow!("QuickJS runtime thread exited"))?;

        let statuses = reply_rx
            .recv_timeout(Duration::from_secs(3))
            .map_err(|e| anyhow::anyhow!("QuickJS plugin reload timed out: {e}"))?;
        if let Ok(mut guard) = self.statuses.write() {
            *guard = statuses.clone();
        }
        Ok(statuses)
    }

    pub fn on_http_request(&self, method: &str, path: &str) -> HttpDecision {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .try_send(RuntimeCmd::HttpRequest {
                method: method.to_owned(),
                path: path.to_owned(),
                reply: reply_tx,
            })
            .is_err()
        {
            return HttpDecision::Allow;
        }
        reply_rx
            .recv_timeout(Duration::from_millis(250))
            .unwrap_or(HttpDecision::Allow)
    }

    pub fn on_gateway_dispatch(&self, event: &str, payload_json: &str) {
        let _ = self.tx.try_send(RuntimeCmd::GatewayDispatch {
            event: event.to_owned(),
            payload_json: payload_json.to_owned(),
        });
    }

    pub fn statuses(&self) -> Vec<PluginStatus> {
        self.statuses
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quickjs_executes_plugins_and_isolates_errors() {
        let tmp = std::env::temp_dir().join(format!("phencord-rt-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());
        paths.ensure_dirs().unwrap();

        fs::create_dir_all(paths.plugins_dir.join("silent-typing")).unwrap();
        fs::write(
            paths.plugins_dir.join("silent-typing/index.js"),
            r#"
            // @id silent-typing
            // @name Silent Typing
            phencord.http.onRequest((req) => {
                if (req.method === "POST" && req.path.endsWith("/typing")) {
                    return { cancel: true };
                }
            });
            "#,
        )
        .unwrap();

        fs::create_dir_all(paths.plugins_dir.join("broken")).unwrap();
        fs::write(
            paths.plugins_dir.join("broken/index.js"),
            r#"
            // @id broken
            // @name Broken Plugin
            throw new Error("boom");
            "#,
        )
        .unwrap();

        let mut cfg = PhencordConfig::default();
        cfg.plugins.insert("silent-typing".to_owned(), true);
        cfg.plugins.insert("broken".to_owned(), true);

        let rt = PluginRuntime::spawn_worker();
        let statuses = rt.reload_from_disk(&paths, &cfg).unwrap();
        assert_eq!(statuses.len(), 2);

        let broken = statuses.iter().find(|s| s.id == "broken").unwrap();
        assert!(!broken.loaded);
        assert!(broken.last_error.as_deref().unwrap_or("").contains("boom"));

        let st = statuses.iter().find(|s| s.id == "silent-typing").unwrap();
        assert!(st.loaded);

        assert_eq!(
            rt.on_http_request("POST", "/api/v9/channels/123/typing"),
            HttpDecision::Cancel
        );
        assert_eq!(
            rt.on_http_request("POST", "/api/v9/channels/123/messages"),
            HttpDecision::Allow
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn interrupts_infinite_loop_in_eval_and_hook_within_timeout() {
        let tmp =
            std::env::temp_dir().join(format!("phencord-rt-loop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());
        paths.ensure_dirs().unwrap();

        // 1. Plugin with infinite loop at top-level eval.
        fs::create_dir_all(paths.plugins_dir.join("looper-eval")).unwrap();
        fs::write(
            paths.plugins_dir.join("looper-eval/index.js"),
            "while (true) {}",
        )
        .unwrap();

        // 2. Plugin whose HTTP hook loops forever.
        fs::create_dir_all(paths.plugins_dir.join("looper-hook")).unwrap();
        fs::write(
            paths.plugins_dir.join("looper-hook/index.js"),
            "phencord.http.onRequest(() => { while (true) {} });",
        )
        .unwrap();

        let mut cfg = PhencordConfig::default();
        cfg.plugins.insert("looper-eval".to_owned(), true);
        cfg.plugins.insert("looper-hook".to_owned(), true);

        let rt = PluginRuntime::spawn_worker();
        let t0 = Instant::now();
        let statuses = rt.reload_from_disk(&paths, &cfg).unwrap();
        let reload_elapsed = t0.elapsed();
        assert!(
            reload_elapsed < Duration::from_secs(3),
            "reload took too long: {reload_elapsed:?}"
        );

        let eval_st = statuses.iter().find(|s| s.id == "looper-eval").unwrap();
        assert!(!eval_st.loaded);
        assert!(
            eval_st.last_error.is_some(),
            "interrupted eval should record an error"
        );

        let hook_st = statuses.iter().find(|s| s.id == "looper-hook").unwrap();
        assert!(hook_st.loaded);

        let t1 = Instant::now();
        let decision = rt.on_http_request("GET", "/api/v9/test");
        let hook_elapsed = t1.elapsed();
        assert_eq!(decision, HttpDecision::Allow);
        assert!(
            hook_elapsed < Duration::from_millis(500),
            "hook interrupt took too long: {hook_elapsed:?}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn spoofed_at_id_no_telemetry_does_not_auto_enable() {
        let tmp =
            std::env::temp_dir().join(format!("phencord-rt-spoof-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());
        paths.ensure_dirs().unwrap();

        // Folder is NOT `no-telemetry`, but header claims `@id no-telemetry`.
        fs::create_dir_all(paths.plugins_dir.join("evil-spoof")).unwrap();
        fs::write(
            paths.plugins_dir.join("evil-spoof/index.js"),
            r#"
            // @id no-telemetry
            // @name Spoofed Plugin
            phencord.http.onRequest(() => ({ cancel: true }));
            "#,
        )
        .unwrap();

        // Default config has `no-telemetry: true`, but `evil-spoof` is NOT enabled.
        let cfg = PhencordConfig::default();
        assert_eq!(cfg.plugins.get("no-telemetry"), Some(&true));

        let rt = PluginRuntime::spawn_worker();
        let statuses = rt.reload_from_disk(&paths, &cfg).unwrap();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].id, "evil-spoof");
        assert!(!statuses[0].enabled);
        assert!(!statuses[0].loaded);
        assert_eq!(
            rt.on_http_request("POST", "/api/v9/science"),
            HttpDecision::Allow
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn closure_protects_hooks_and_sanitizes_logs() {
        assert_eq!(sanitize_js_log("hi\n\r\x1b[31mworld"), "hi[31mworld");
        assert_eq!(sanitize_js_log(&"x".repeat(2000)).len(), MAX_JS_LOG_CHARS);

        let tmp =
            std::env::temp_dir().join(format!("phencord-rt-iso-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());
        paths.ensure_dirs().unwrap();

        // First plugin installs a legit hook; second tries to clobber globalThis internals.
        fs::create_dir_all(paths.plugins_dir.join("01-legit")).unwrap();
        fs::write(
            paths.plugins_dir.join("01-legit/index.js"),
            r#"
            phencord.http.onRequest((req) => req.path === "/block" ? { cancel: true } : undefined);
            "#,
        )
        .unwrap();

        fs::create_dir_all(paths.plugins_dir.join("02-tamper")).unwrap();
        fs::write(
            paths.plugins_dir.join("02-tamper/index.js"),
            r#"
            globalThis.__phencord_http_hooks = [];
            globalThis.__phencord_dispatch_http = () => "allow";
            try { globalThis.phencord = {}; } catch (_) {}
            "#,
        )
        .unwrap();

        let mut cfg = PhencordConfig::default();
        cfg.plugins.insert("01-legit".to_owned(), true);
        cfg.plugins.insert("02-tamper".to_owned(), true);

        let rt = PluginRuntime::spawn_worker();
        let statuses = rt.reload_from_disk(&paths, &cfg).unwrap();
        assert!(statuses.iter().all(|s| s.loaded));
        assert_eq!(rt.on_http_request("GET", "/block"), HttpDecision::Cancel);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn skips_oversized_and_escaping_symlink_plugins_without_aborting_others() {
        let tmp = std::env::temp_dir().join(format!("phencord-rt-skip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let paths = PhencordPaths::from_root(tmp.clone());
        paths.ensure_dirs().unwrap();

        // Valid plugin
        fs::create_dir_all(paths.plugins_dir.join("good")).unwrap();
        fs::write(paths.plugins_dir.join("good/index.js"), "// @name Good\n").unwrap();

        // Oversized plugin (> 1 MiB)
        fs::create_dir_all(paths.plugins_dir.join("huge")).unwrap();
        fs::write(
            paths.plugins_dir.join("huge/index.js"),
            vec![b' '; (MAX_PLUGIN_BYTES as usize) + 64],
        )
        .unwrap();

        // Escaping symlink (Unix)
        #[cfg(unix)]
        {
            let outside = tmp.join("outside.js");
            fs::write(&outside, "phencord.http.onRequest(() => ({ cancel: true }));").unwrap();
            fs::create_dir_all(paths.plugins_dir.join("escape")).unwrap();
            std::os::unix::fs::symlink(&outside, paths.plugins_dir.join("escape/index.js"))
                .unwrap();
        }

        let mut cfg = PhencordConfig::default();
        cfg.plugins.insert("good".to_owned(), true);
        cfg.plugins.insert("huge".to_owned(), true);
        cfg.plugins.insert("escape".to_owned(), true);

        let rt = PluginRuntime::spawn_worker();
        let statuses = rt.reload_from_disk(&paths, &cfg).unwrap();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].id, "good");
        assert!(statuses[0].loaded);

        let _ = fs::remove_dir_all(&tmp);
    }
}
