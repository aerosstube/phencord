//! Cross-platform native GUI Installer for Phencord styled directly after Vencord Installer
//! (Gruvbox Material Dark palette, install radio list, 4 accent action buttons, modal dialogs).
#![forbid(unsafe_code)]
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
#[cfg(target_os = "macos")]
mod macos_menu;

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::Result;
use base64::Engine as _;
use serde::Deserialize;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Theme, WindowBuilder};
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};
use wry::WebViewBuilder;

const INSTALLER_HTML: &str = include_str!("installer.html");
const INSTALLER_CSS: &str = include_str!("installer.css");
const INSTALLER_JS: &str = include_str!("installer.js");
const ICON_128_PNG: &[u8] = include_bytes!("../../../assets/phencord-128.png");

fn render_installer_html(icon_uri: &str) -> String {
    INSTALLER_HTML
        .replace("__PHENCORD_INSTALLER_CSS__", INSTALLER_CSS.trim_end_matches(['\r', '\n']))
        .replace("__PHENCORD_INSTALLER_JS__", INSTALLER_JS.trim_end_matches(['\r', '\n']))
        .replace("__PHENCORD_ICON_DATA_URI__", icon_uri)
}

static MUTATION_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct InFlightGuard;

impl InFlightGuard {
    fn try_acquire() -> Option<Self> {
        MUTATION_IN_FLIGHT
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        MUTATION_IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

const INSTALLER_PROTOCOL: &str = "phencord";
const INSTALLER_URL: &str = "phencord://localhost/";
const GRUVBOX_BG0_RGBA: (u8, u8, u8, u8) = (0x1d, 0x20, 0x21, 0xff);

fn is_allowed_navigation(url: &str) -> bool {
    matches!(
        url,
        "about:blank"
            | "about:srcdoc"
            | "phencord://localhost"
            | "phencord://localhost/"
            | "http://phencord.localhost"
            | "http://phencord.localhost/"
            | "https://phencord.localhost"
            | "https://phencord.localhost/"
    )
}

fn build_installer_response(
    req: &Request<Vec<u8>>,
    html_bytes: &Arc<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let empty = || Response::new(Cow::Borrowed(&[][..]));
    match req.uri().path() {
        "/" | "/index.html" => Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Cow::Owned(html_bytes.as_ref().clone()))
            .unwrap_or_else(|_| empty()),
        "/favicon.ico" => Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Cow::Borrowed(&[][..]))
            .unwrap_or_else(|_| empty()),
        _ => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..]))
            .unwrap_or_else(|_| empty()),
    }
}

#[cfg(target_os = "windows")]
fn windows_webview_data_dir() -> PathBuf {
    let dir = phencord_common::PhencordPaths::resolve()
        .map(|p| p.cache_dir.join("installer-webview2"))
        .unwrap_or_else(|_| std::env::temp_dir().join("phencord-installer-webview2"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(target_os = "windows")]
fn load_windows_icon() -> Option<tao::window::Icon> {
    use tao::platform::windows::IconExtWindows;
    tao::window::Icon::from_resource(1, None).ok()
}

#[derive(Debug)]
enum UiEvent {
    EvalJson(String),
    Quit,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum IpcCommand {
    Init,
    Scan { path: String },
    Install { path: String, repair: bool },
    Uninstall { path: String },
    Launch { path: String, safe: bool },
    DownloadPhoenix,
    CheckUpdate,
    SelfUpdate,
    OpenUrl { url: String },
    Quit,
}

impl IpcCommand {
    fn requires_in_flight_guard(&self) -> bool {
        matches!(
            self,
            Self::Scan { .. }
                | Self::Install { .. }
                | Self::Uninstall { .. }
                | Self::Launch { .. }
                | Self::DownloadPhoenix
                | Self::SelfUpdate
        )
    }
}

fn push_event(proxy: &EventLoopProxy<UiEvent>, payload: serde_json::Value) {
    let json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
    let _ = proxy.send_event(UiEvent::EvalJson(json));
}

fn handle_ipc(raw: String, proxy: EventLoopProxy<UiEvent>) {
    let cmd: IpcCommand = match serde_json::from_str(&raw) {
        Ok(c) => c,
        Err(e) => {
            push_event(
                &proxy,
                serde_json::json!({ "type": "modal_error", "title": "Oh No :(", "message": format!("IPC error: {e}") }),
            );
            return;
        }
    };

    if matches!(cmd, IpcCommand::Quit) {
        let _ = proxy.send_event(UiEvent::Quit);
        return;
    }

    let guard = if cmd.requires_in_flight_guard() {
        match InFlightGuard::try_acquire() {
            Some(g) => Some(g),
            None => return,
        }
    } else {
        None
    };

    std::thread::spawn(move || {
        let _guard = guard;
        match cmd {
            IpcCommand::Init => match actions::collect_snapshot() {
                Ok(snap) => push_event(&proxy, serde_json::json!({ "type": "snapshot", "data": snap })),
                Err(e) => push_event(
                    &proxy,
                    serde_json::json!({ "type": "modal_error", "title": "Oh No :(", "message": e.to_string() }),
                ),
            },
            IpcCommand::Scan { path } => {
                push_event(
                    &proxy,
                    serde_json::json!({ "type": "busy", "label": "Checking Discord Phoenix compatibility (sigscan)..." }),
                );
                match actions::scan_phoenix_binary(&PathBuf::from(path)) {
                    Ok(sig) => push_event(&proxy, serde_json::json!({ "type": "sigscan", "data": sig })),
                    Err(e) => push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Compatibility Check Failed", "message": e.to_string() }),
                    ),
                }
            }
            IpcCommand::Install { path, repair } => {
                let label = if repair {
                    "Repairing shadow copy and reinstalling Phencord..."
                } else {
                    "Installing Phencord..."
                };
                push_event(&proxy, serde_json::json!({ "type": "busy", "label": label }));
                match actions::install_phencord(&PathBuf::from(&path), repair) {
                    Ok(msg) => {
                        if let Ok(snap) = actions::collect_snapshot() {
                            push_event(&proxy, serde_json::json!({ "type": "snapshot", "data": snap }));
                        }
                        push_event(
                            &proxy,
                            serde_json::json!({
                                "type": "modal_success",
                                "title": if repair { "Repaired!" } else { "Installed!" },
                                "message": "Phencord was successfully installed!",
                                "extra": msg,
                                "launch_path": path
                            }),
                        );
                    }
                    Err(e) => push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Install Failed", "message": e.to_string() }),
                    ),
                }
            }
            IpcCommand::Uninstall { path } => {
                push_event(
                    &proxy,
                    serde_json::json!({ "type": "busy", "label": "Uninstalling Phencord..." }),
                );
                match actions::uninstall_phencord(&PathBuf::from(path)) {
                    Ok(msg) => {
                        if let Ok(snap) = actions::collect_snapshot() {
                            push_event(&proxy, serde_json::json!({ "type": "snapshot", "data": snap }));
                        }
                        push_event(
                            &proxy,
                            serde_json::json!({
                                "type": "modal_success",
                                "title": "Uninstalled",
                                "message": "Phencord has been uninstalled!",
                                "extra": msg
                            }),
                        );
                    }
                    Err(e) => push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Uninstall Failed", "message": e.to_string() }),
                    ),
                }
            }
            IpcCommand::Launch { path, safe } => {
                push_event(
                    &proxy,
                    serde_json::json!({ "type": "busy", "label": "Launching Phencord..." }),
                );
                match actions::launch_phencord(&PathBuf::from(path), safe) {
                    Ok(msg) => push_event(
                        &proxy,
                        serde_json::json!({
                            "type": "modal_success",
                            "title": "Launched!",
                            "message": "Discord Phoenix started with Phencord.",
                            "extra": msg
                        }),
                    ),
                    Err(e) => push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Launch Failed", "message": e.to_string() }),
                    ),
                }
            }
            IpcCommand::DownloadPhoenix => {
                push_event(
                    &proxy,
                    serde_json::json!({ "type": "busy", "label": "Downloading official Discord Phoenix from updates.discord.com & verifying SHA-256..." }),
                );
                match actions::download_official_phoenix() {
                    Ok((ver, path)) => {
                        if let Ok(snap) = actions::collect_snapshot() {
                            push_event(&proxy, serde_json::json!({ "type": "snapshot", "data": snap }));
                        }
                        push_event(
                            &proxy,
                            serde_json::json!({
                                "type": "modal_success",
                                "title": "Discord Phoenix Ready!",
                                "message": format!("Downloaded official Discord Phoenix v{ver}."),
                                "extra": path
                            }),
                        );
                    }
                    Err(e) => push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Download Failed", "message": e.to_string() }),
                    ),
                }
            }
            IpcCommand::CheckUpdate => match actions::check_updates_summary() {
                Ok(val) => push_event(&proxy, serde_json::json!({ "type": "update", "data": val })),
                Err(e) => push_event(
                    &proxy,
                    serde_json::json!({ "type": "update_err", "message": e.to_string() }),
                ),
            },
            IpcCommand::SelfUpdate => {
                push_event(
                    &proxy,
                    serde_json::json!({ "type": "busy", "label": "Downloading and verifying latest Phencord Installer..." }),
                );
                match actions::self_update_installer() {
                    Ok(outcome) => {
                        if outcome.relaunched {
                            std::process::exit(0);
                        }
                        push_event(
                            &proxy,
                            serde_json::json!({
                                "type": "modal_success",
                                "title": "Installer Update Ready",
                                "message": outcome.message,
                                "extra": outcome.detail,
                            }),
                        );
                    }
                    Err(e) => push_event(
                        &proxy,
                        serde_json::json!({
                            "type": "modal_error",
                            "title": "Installer Update Failed",
                            "message": e.to_string(),
                            "offer_release_url": true,
                        }),
                    ),
                }
            }
            IpcCommand::OpenUrl { url } => {
                if let Err(e) = actions::open_external_url(&url) {
                    push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Blocked URL", "message": e.to_string() }),
                    );
                }
            }
            IpcCommand::Quit => {}
        }
    });
}

fn main() -> Result<()> {
    actions::cleanup_old_installer_backup();
    let event_loop = EventLoopBuilder::<UiEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    macos_menu::install_default_menu();
    let proxy = event_loop.create_proxy();

    let window_builder = WindowBuilder::new()
        .with_title("Phencord Installer")
        .with_theme(Some(Theme::Dark))
        .with_inner_size(LogicalSize::new(820.0, 560.0))
        .with_min_inner_size(LogicalSize::new(680.0, 480.0));
    #[cfg(target_os = "windows")]
    let window_builder = window_builder.with_window_icon(load_windows_icon());
    let window = window_builder.build(&event_loop)?;

    let icon_uri = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(ICON_128_PNG)
    );
    let html_bytes = Arc::new(render_installer_html(&icon_uri).into_bytes());

    // On Windows, store WebView2 user data inside LocalAppData/Phencord/cache instead of
    // creating a `<exe>.WebView2` folder beside the standalone installer executable.
    #[cfg(target_os = "windows")]
    let mut web_context = wry::WebContext::new(Some(windows_webview_data_dir()));
    #[cfg(target_os = "windows")]
    let builder = WebViewBuilder::new_with_web_context(&mut web_context);
    #[cfg(not(target_os = "windows"))]
    let builder = WebViewBuilder::new();

    let ipc_proxy = proxy.clone();
    let proto_html = Arc::clone(&html_bytes);
    let builder = builder
        .with_background_color(GRUVBOX_BG0_RGBA)
        .with_custom_protocol(INSTALLER_PROTOCOL.to_owned(), move |_id, req| {
            build_installer_response(&req, &proto_html)
        })
        .with_url(INSTALLER_URL)
        .with_navigation_handler(|url| is_allowed_navigation(&url))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_ipc_handler(move |req| {
            handle_ipc(req.into_body(), ipc_proxy.clone());
        });

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let webview = builder.build(&window)?;
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| anyhow::anyhow!("failed to access GTK container"))?;
        builder.build_gtk(vbox)?
    };

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(UiEvent::EvalJson(json)) => {
                let safe_json = json
                    .replace('\u{2028}', "\\u2028")
                    .replace('\u{2029}', "\\u2029");
                let script =
                    format!("window.__phencordEvent && window.__phencordEvent({safe_json});");
                let _ = webview.evaluate_script(&script);
            }
            Event::UserEvent(UiEvent::Quit)
            | Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_handler_allows_only_installer_origin_and_blank() {
        assert!(is_allowed_navigation("about:blank"));
        assert!(is_allowed_navigation("about:srcdoc"));
        assert!(is_allowed_navigation("phencord://localhost/"));
        assert!(is_allowed_navigation("http://phencord.localhost/"));
        assert!(is_allowed_navigation("https://phencord.localhost/"));
        assert!(!is_allowed_navigation("https://example.com"));
        assert!(!is_allowed_navigation("http://127.0.0.1:37912"));
        assert!(!is_allowed_navigation("file:///etc/passwd"));
        assert!(!is_allowed_navigation("javascript:alert(1)"));
        assert!(!is_allowed_navigation("data:text/html,<h1>hi</h1>"));
        assert!(!is_allowed_navigation("http://phencord.localhost/evil"));
        assert!(!is_allowed_navigation("http://phencord.localhost.evil.com/"));
        assert!(!is_allowed_navigation("phencord://evil/"));
    }

    #[test]
    fn custom_protocol_serves_only_root_html_and_favicon() {
        let html = Arc::new(b"<!doctype html><title>ok</title>".to_vec());

        let root_req = Request::builder().uri("phencord://localhost/").body(Vec::new()).unwrap();
        let root_res = build_installer_response(&root_req, &html);
        assert_eq!(root_res.status(), StatusCode::OK);
        assert_eq!(root_res.body().as_ref(), html.as_slice());

        let fav_req = Request::builder()
            .uri("phencord://localhost/favicon.ico")
            .body(Vec::new())
            .unwrap();
        assert_eq!(build_installer_response(&fav_req, &html).status(), StatusCode::NO_CONTENT);

        let other_req = Request::builder()
            .uri("phencord://localhost/secret")
            .body(Vec::new())
            .unwrap();
        assert_eq!(build_installer_response(&other_req, &html).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn in_flight_guard_serializes_concurrent_mutations() {
        let g1 = InFlightGuard::try_acquire();
        assert!(g1.is_some());
        assert!(InFlightGuard::try_acquire().is_none());
        drop(g1);
        let g2 = InFlightGuard::try_acquire();
        assert!(g2.is_some());
        drop(g2);
    }

    #[test]
    fn installer_html_has_csp_and_zero_inner_html() {
        let rendered = render_installer_html("data:image/png;base64,");
        assert!(rendered.contains("Content-Security-Policy"));
        assert!(!rendered.contains("__PHENCORD_INSTALLER_CSS__"));
        assert!(!rendered.contains("__PHENCORD_INSTALLER_JS__"));
        assert!(!rendered.contains("innerHTML"));
        assert!(!INSTALLER_HTML.contains("innerHTML"));
        assert!(!INSTALLER_JS.contains("innerHTML"));
        let quit_cmd: IpcCommand = serde_json::from_str(r#"{"action":"quit"}"#).unwrap();
        assert!(!quit_cmd.requires_in_flight_guard());
    }
}
