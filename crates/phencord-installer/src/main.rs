//! Cross-platform native GUI Installer for Phencord styled directly after Vencord Installer
//! (Gruvbox Material Dark palette, install radio list, 4 accent action buttons, modal dialogs).
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod actions;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use base64::Engine as _;
use serde::Deserialize;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::WindowBuilder;
use wry::WebViewBuilder;

const INSTALLER_HTML: &str = include_str!("installer.html");
const ICON_128_PNG: &[u8] = include_bytes!("../../../assets/phencord-128.png");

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

fn is_allowed_navigation(url: &str) -> bool {
    matches!(url, "about:blank" | "about:srcdoc")
}

#[derive(Debug)]
enum UiEvent {
    EvalJson(String),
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
    OpenUrl { url: String },
    OpenPanel,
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
            IpcCommand::OpenUrl { url } => {
                if let Err(e) = actions::open_external_url(&url) {
                    push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Blocked URL", "message": e.to_string() }),
                    );
                }
            }
            IpcCommand::OpenPanel => {
                if let Err(e) = actions::open_local_panel() {
                    push_event(
                        &proxy,
                        serde_json::json!({ "type": "modal_error", "title": "Open Panel Failed", "message": e.to_string() }),
                    );
                }
            }
        }
    });
}

fn main() -> Result<()> {
    let event_loop = EventLoopBuilder::<UiEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window = WindowBuilder::new()
        .with_title("Phencord Installer")
        .with_inner_size(LogicalSize::new(820.0, 560.0))
        .with_min_inner_size(LogicalSize::new(680.0, 480.0))
        .build(&event_loop)?;

    let icon_uri = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(ICON_128_PNG)
    );
    let html = INSTALLER_HTML.replace("__PHENCORD_ICON_DATA_URI__", &icon_uri);

    let ipc_proxy = proxy.clone();
    let builder = WebViewBuilder::new()
        .with_html(html)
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
            Event::WindowEvent {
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
    fn navigation_handler_allows_only_blank_and_srcdoc() {
        assert!(is_allowed_navigation("about:blank"));
        assert!(is_allowed_navigation("about:srcdoc"));
        assert!(!is_allowed_navigation("https://example.com"));
        assert!(!is_allowed_navigation("http://127.0.0.1:37912"));
        assert!(!is_allowed_navigation("file:///etc/passwd"));
        assert!(!is_allowed_navigation("javascript:alert(1)"));
        assert!(!is_allowed_navigation("data:text/html,<h1>hi</h1>"));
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
        assert!(INSTALLER_HTML.contains("Content-Security-Policy"));
        assert!(!INSTALLER_HTML.contains("innerHTML"));
    }
}
