//! Cross-platform GUI installer for Phencord: a phoenix strung on a board with
//! one cord, and one main button for what is needed next.
#![forbid(unsafe_code)]
#![cfg_attr(
   all(target_os = "windows", not(debug_assertions)),
   windows_subsystem = "windows"
)]

mod actions;
mod ipc;
#[cfg(target_os = "macos")] mod macos_menu;
#[cfg(test)] mod tests;

#[cfg(target_os = "windows")] use std::path::PathBuf;
use std::{
   borrow::Cow,
   sync::Arc,
};

use anyhow::Result;
use tao::{
   dpi::LogicalSize,
   event::{
      Event,
      WindowEvent,
   },
   event_loop::{
      ControlFlow,
      EventLoopBuilder,
   },
   window::{
      Theme,
      WindowBuilder,
   },
};
use wry::{
   WebViewBuilder,
   http::{
      Request,
      Response,
      StatusCode,
      header::CONTENT_TYPE,
   },
};

const INSTALLER_HTML: &str = include_str!("installer.html");
const INSTALLER_CSS: &str = include_str!("installer.css");
/// They become one script. The files in `picture` draw the board and know
/// nothing about Discord.
const INSTALLER_JS: &str = concat!(
   include_str!("picture/bird.js"),
   "\n",
   include_str!("picture/paint.js"),
   "\n",
   include_str!("picture/paper.js"),
   "\n",
   include_str!("picture/cord.js"),
   "\n",
   include_str!("picture/scene.js"),
   "\n",
   include_str!("picture/motion.js"),
   "\n",
   include_str!("screens.js"),
   "\n",
   include_str!("installer.js"),
);

fn render_installer_html() -> String {
   INSTALLER_HTML
      .replace(
         "__PHENCORD_INSTALLER_CSS__",
         INSTALLER_CSS.trim_end_matches(['\r', '\n']),
      )
      .replace(
         "__PHENCORD_INSTALLER_JS__",
         INSTALLER_JS.trim_end_matches(['\r', '\n']),
      )
}

const INSTALLER_PROTOCOL: &str = "phencord";
const INSTALLER_URL: &str = "phencord://localhost/";
/// `--board` in `installer.css`, seen until the page is there.
const BOARD_RGBA: (u8, u8, u8, u8) = (0x17, 0x53, 0x5F, 0xFF);

/// The drawing of the page has this size, a larger window makes it larger.
const WINDOW_SIZE: LogicalSize<f64> = LogicalSize::new(860.0, 620.0);
const MIN_WINDOW_SIZE: LogicalSize<f64> = LogicalSize::new(700.0, 505.0);
/// What a title bar and the bars of the desktop take from the height.
const TAKEN_BY_BARS: f64 = 96.0;

/// The size of the page in a new window. A notebook with 1366x768 pixels at
/// 125 percent has not enough height for the whole drawing.
fn opening_size(screen: Option<LogicalSize<f64>>) -> LogicalSize<f64> {
   let Some(screen) = screen else {
      return WINDOW_SIZE;
   };
   let share = (screen.width / WINDOW_SIZE.width)
      .min((screen.height - TAKEN_BY_BARS) / WINDOW_SIZE.height)
      .min(1.0);
   LogicalSize::new(
      (WINDOW_SIZE.width * share)
         .round()
         .max(MIN_WINDOW_SIZE.width),
      (WINDOW_SIZE.height * share)
         .round()
         .max(MIN_WINDOW_SIZE.height),
   )
}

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
      "/" | "/index.html" => {
         Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Cow::Owned(html_bytes.as_ref().clone()))
            .unwrap_or_else(|_| empty())
      },
      "/favicon.ico" => {
         Response::builder()
            .status(StatusCode::NO_CONTENT)
            .body(Cow::Borrowed(&[][..]))
            .unwrap_or_else(|_| empty())
      },
      _ => {
         Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..]))
            .unwrap_or_else(|_| empty())
      },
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
pub(crate) enum UiEvent {
   EvalJson(String),
   Quit,
}

fn main() -> Result<()> {
   actions::cleanup_old_installer_backup();
   let event_loop = EventLoopBuilder::<UiEvent>::with_user_event().build();
   let proxy = event_loop.create_proxy();
   #[cfg(target_os = "macos")]
   macos_menu::install_default_menu(proxy.clone());

   let screen = event_loop
      .primary_monitor()
      .map(|monitor| monitor.size().to_logical(monitor.scale_factor()));
   let window_builder = WindowBuilder::new()
      .with_title("Phencord Installer")
      .with_theme(Some(Theme::Dark))
      .with_inner_size(opening_size(screen))
      .with_min_inner_size(MIN_WINDOW_SIZE);
   #[cfg(target_os = "windows")]
   let window_builder = window_builder.with_window_icon(load_windows_icon());
   let window = window_builder.build(&event_loop)?;

   let html_bytes = Arc::new(render_installer_html().into_bytes());

   // On Windows, store WebView2 user data inside LocalAppData/Phencord/cache
   // instead of creating a `<exe>.WebView2` folder beside the standalone
   // installer executable.
   #[cfg(target_os = "windows")]
   let mut web_context = wry::WebContext::new(Some(windows_webview_data_dir()));
   #[cfg(target_os = "windows")]
   let builder = WebViewBuilder::new_with_web_context(&mut web_context);
   #[cfg(not(target_os = "windows"))]
   let builder = WebViewBuilder::new();

   let ipc_proxy = proxy.clone();
   let proto_html = Arc::clone(&html_bytes);
   let builder = builder
      .with_background_color(BOARD_RGBA)
      .with_custom_protocol(INSTALLER_PROTOCOL.to_owned(), move |_id, req| {
         build_installer_response(&req, &proto_html)
      })
      .with_url(INSTALLER_URL)
      .with_navigation_handler(|url| is_allowed_navigation(&url))
      .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
      .with_ipc_handler(move |req| {
         ipc::handle_ipc(req.into_body(), ipc_proxy.clone());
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
            let script = format!("window.__phencordEvent && window.__phencordEvent({safe_json});");
            let _ = webview.evaluate_script(&script);
         },
         Event::UserEvent(UiEvent::Quit)
         | Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
         } => {
            if ipc::is_mutation_in_flight() {
               ipc::notify_busy_cannot_quit(&proxy);
            } else {
               *control_flow = ControlFlow::Exit;
            }
         },
         _ => {},
      }
   });
}
