use std::collections::BTreeSet;

use super::{
   actions::{
      DetectedInstall,
      EnvSnapshot,
      InstalledBuild,
   },
   ipc::{
      InFlightGuard,
      IpcCommand,
      download_event,
      failure,
      is_mutation_in_flight,
      to_look_at,
   },
   *,
};

const IPC_RS: &str = include_str!("ipc.rs");

/// Every name between `before` and `after` in a source file.
fn names<'a>(source: &'a str, before: &str, after: char) -> BTreeSet<&'a str> {
   source
      .split(before)
      .skip(1)
      .filter_map(|rest| rest.split(after).next())
      .collect()
}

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
   assert!(!is_allowed_navigation(
      "http://phencord.localhost.evil.com/"
   ));
   assert!(!is_allowed_navigation("phencord://evil/"));
}

#[test]
fn custom_protocol_serves_only_root_html_and_favicon() {
   let html = Arc::new(b"<!doctype html><title>ok</title>".to_vec());

   let root_req = Request::builder()
      .uri("phencord://localhost/")
      .body(Vec::new())
      .unwrap();
   let root_res = build_installer_response(&root_req, &html);
   assert_eq!(root_res.status(), StatusCode::OK);
   assert_eq!(root_res.body().as_ref(), html.as_slice());

   let fav_req = Request::builder()
      .uri("phencord://localhost/favicon.ico")
      .body(Vec::new())
      .unwrap();
   assert_eq!(
      build_installer_response(&fav_req, &html).status(),
      StatusCode::NO_CONTENT
   );

   let other_req = Request::builder()
      .uri("phencord://localhost/secret")
      .body(Vec::new())
      .unwrap();
   assert_eq!(
      build_installer_response(&other_req, &html).status(),
      StatusCode::NOT_FOUND
   );
}

#[test]
fn in_flight_guard_serializes_concurrent_mutations() {
   assert!(!is_mutation_in_flight());
   let g1 = InFlightGuard::try_acquire();
   assert!(g1.is_some());
   assert!(is_mutation_in_flight());
   assert!(InFlightGuard::try_acquire().is_none());
   drop(g1);
   assert!(!is_mutation_in_flight());
   let g2 = InFlightGuard::try_acquire();
   assert!(g2.is_some());
   assert!(is_mutation_in_flight());
   drop(g2);
   assert!(!is_mutation_in_flight());
}

#[test]
fn installer_html_has_csp_zero_inner_html_and_macos_gated_quit_shortcut() {
   let svg_src = include_str!("../../../assets/phencord.svg");
   assert!(svg_src.starts_with("<svg"));
   assert!(svg_src.contains("</svg>"));
   assert!(!svg_src.to_ascii_lowercase().contains("<image"));
   assert!(!svg_src.to_ascii_lowercase().contains("base64"));

   let rendered = render_installer_html();
   assert!(rendered.contains("Content-Security-Policy"));
   assert!(!rendered.contains("__PHENCORD_INSTALLER_CSS__"));
   assert!(!rendered.contains("__PHENCORD_INSTALLER_JS__"));
   assert!(!rendered.contains("innerHTML"));
   assert!(!INSTALLER_HTML.contains("innerHTML"));
   assert!(!INSTALLER_JS.contains("innerHTML"));
   assert!(INSTALLER_JS.contains("snapshot.os === 'macos'"));
   assert!(INSTALLER_JS.contains("key === 'q'"));
   assert!(INSTALLER_JS.contains("isNonAsciiChar"));
   let quit_cmd: IpcCommand = serde_json::from_str(r#"{"action":"quit"}"#).unwrap();
   assert!(!quit_cmd.requires_in_flight_guard());
}

#[test]
fn the_page_sends_only_commands_the_program_knows() {
   let sent = names(INSTALLER_JS, "action: '", '\'');
   assert_eq!(
      sent,
      BTreeSet::from([
         "check_update",
         "init",
         "install",
         "launch",
         "open_url",
         "quit",
         "self_update",
         "setup",
         "uninstall",
      ])
   );
   for action in sent {
      let raw =
         format!(r#"{{"action":"{action}","path":"p","url":"u","repair":false,"safe":false}}"#);
      assert!(serde_json::from_str::<IpcCommand>(&raw).is_ok(), "{action}");
   }
   assert!(serde_json::from_str::<IpcCommand>(r#"{"action":"init"}"#).is_ok());
}

#[test]
fn the_page_knows_every_event_and_has_every_element() {
   let handlers = INSTALLER_JS
      .split_once("const EVENTS = {")
      .and_then(|(_, rest)| rest.split_once("\n};"))
      .map(|(body, _)| body)
      .unwrap();
   for event in names(IPC_RS, "\"type\": \"", '"') {
      assert!(
         handlers.contains(&format!("\n  {event}(")),
         "no handler for {event}"
      );
   }
   for what in ["removed", "started"] {
      assert!(
         IPC_RS.contains(&format!("\"{what}\"")),
         "{what} is never sent"
      );
      assert!(
         INSTALLER_JS.contains(&format!("news === '{what}'")),
         "{what}"
      );
   }

   // The picture follows the step the program is at, one word has a text of its
   // own.
   let steps = names(INSTALLER_JS, "step === '", '\'');
   assert!(steps.contains("phoenix") && steps.contains("phencord"));
   for word in steps
      .into_iter()
      .chain(names(INSTALLER_JS, "work.label === '", '\''))
   {
      assert!(
         IPC_RS.contains(&format!("\"{word}\"")),
         "{word:?} is never sent"
      );
   }

   let ids = names(INSTALLER_HTML, " id=\"", '"');
   for id in names(INSTALLER_JS, "$('", '\'') {
      assert!(ids.contains(id), "no element with the id {id}");
   }
}

#[test]
fn the_page_asks_for_nothing_its_policy_forbids() {
   // The policy allows no pictures and no connections, the page paints
   // everything itself.
   let rendered = render_installer_html();
   for forbidden in [
      "url(", "data:", "http:", "https:", "<img", "fetch(", "eval(", "import ", "src=",
   ] {
      assert!(!rendered.contains(forbidden), "{forbidden}");
   }
}

#[test]
fn the_window_opens_smaller_on_a_small_screen_and_keeps_its_shape() {
   assert_eq!(opening_size(None), WINDOW_SIZE);
   let on = |width, height| opening_size(Some(LogicalSize::new(width, height)));
   assert_eq!(on(1920.0, 1080.0), WINDOW_SIZE);
   assert_eq!(on(1366.0, 768.0), WINDOW_SIZE);
   // 1366x768 at 125 percent: the title bar and the taskbar still fit.
   let small = on(1093.0, 614.0);
   assert_eq!(small, LogicalSize::new(719.0, 518.0));
   let shape = |size: LogicalSize<f64>| size.width / size.height;
   assert!((shape(small) - shape(WINDOW_SIZE)).abs() < 0.01);
   // A monitor that stands upright.
   assert_eq!(on(768.0, 1366.0), LogicalSize::new(768.0, 554.0));
   // Smaller than the page can be read.
   assert_eq!(on(800.0, 480.0), MIN_WINDOW_SIZE);
}

#[test]
fn the_window_opens_above_the_taskbar() {
   // Windows 11 at 100 percent: 31 for the title bar, 48 for the taskbar.
   for (width, height) in [
      (1024.0, 768.0),
      (1366.0, 768.0),
      (1093.0, 614.0),
      (1920.0, 1080.0),
   ] {
      let screen = LogicalSize::new(width, height);
      let size = opening_size(Some(screen));
      let place = opening_place(screen, size);
      let right = width - place.x - size.width;
      assert!((place.x - right).abs() < 1.0, "{width}x{height}: {place:?}");
      let lower_edge = place.y + 31.0 + size.height;
      assert!(
         place.y >= 0.0 && lower_edge <= height - 48.0,
         "{width}x{height}: {place:?}"
      );
   }
   // Too small for the window, its title bar stays in sight.
   let tiny = LogicalSize::new(640.0, 480.0);
   let place = opening_place(tiny, opening_size(Some(tiny)));
   assert_eq!((place.x, place.y), (0.0, 0.0));
}

#[test]
fn a_command_the_page_waits_for_holds_the_guard() {
   let waits = |raw: &str| {
      serde_json::from_str::<IpcCommand>(raw)
         .unwrap()
         .requires_in_flight_guard()
   };
   // `run()` in the page blocks its buttons until `idle`, which only a command
   // with the guard sends.
   assert!(waits(r#"{"action":"setup"}"#));
   assert!(waits(r#"{"action":"init","path":"/a"}"#));
   assert!(waits(r#"{"action":"self_update"}"#));
   assert!(waits(r#"{"action":"install","path":"/a","repair":true}"#));
   assert!(waits(r#"{"action":"uninstall","path":"/a"}"#));
   assert!(waits(r#"{"action":"launch","path":"/a","safe":true}"#));
   // The first question of the page must not end a command that runs already.
   assert!(!waits(r#"{"action":"init"}"#));
   assert!(!waits(r#"{"action":"check_update"}"#));
   assert!(!waits(
      r#"{"action":"open_url","url":"https://github.com"}"#
   ));
}

#[test]
fn only_a_discord_with_the_phencord_of_this_installer_is_scanned() {
   let with = |phencord| {
      let install = |path: &str, phencord| {
         DetectedInstall {
            label: "Discord Development".to_owned(),
            path: path.to_owned(),
            phencord,
            phencord_version: None,
            trouble: None,
            is_managed: false,
         }
      };
      EnvSnapshot {
         version:       "0.3.6".to_owned(),
         os:            "macos".to_owned(),
         arch:          "aarch64".to_owned(),
         phencord_home: "/home".to_owned(),
         was_here:      true,
         installs:      vec![
            install("/other", InstalledBuild::Current),
            install("/chosen", phencord),
         ],
         chosen:        Some("/chosen".to_owned()),
         path_example:  String::new(),
         has_loader:    true,
      }
   };
   for other in [
      InstalledBuild::None,
      InstalledBuild::Older,
      InstalledBuild::Newer,
   ] {
      assert_eq!(to_look_at(&with(other)), None, "{other:?}");
   }
   let snap = with(InstalledBuild::Current);
   assert_eq!(to_look_at(&snap).as_deref(), Some("/chosen"));
   let nowhere = EnvSnapshot {
      chosen: None,
      ..snap
   };
   assert_eq!(to_look_at(&nowhere), None);
}

#[test]
fn a_download_reports_each_megabyte_once_and_then_the_unpacking() {
   let mut shown = None;
   let mut at = |done| download_event("2.0.102043", done, Some(3_000_000), &mut shown);

   let first = at(262_144).unwrap();
   assert_eq!(first["label"], "Downloading Discord Phoenix 2.0.102043");
   assert_eq!(
      (&first["done"], &first["total"]),
      (&262_144.into(), &3_000_000.into())
   );
   assert!(at(524_288).is_none());
   assert!(at(999_999).is_none());
   assert_eq!(at(1_048_576).unwrap()["done"], 1_048_576);
   assert!(at(1_310_720).is_none());
   assert!(at(2_097_152).is_some());

   // All bytes are here, the rest has no number.
   let last = at(3_000_000).unwrap();
   assert_eq!(last["label"], "Checking and unpacking Discord Phoenix");
   assert!(last.get("done").is_none() && last.get("total").is_none());

   let mut shown = None;
   let unknown = download_event("1", 5_000_000, None, &mut shown).unwrap();
   assert!(unknown["total"].is_null());
}

#[test]
fn an_error_says_what_to_do_and_keeps_the_technical_text_below() {
   let cause = anyhow::anyhow!("Access is denied. (os error 5)");
   let open = cause.context("failed to update C:\\x\\phencord.dll (close Discord Phoenix first)");
   let event = failure("Phencord could not be installed", "", &open);
   assert_eq!(event["title"], "Discord Phoenix is still open");
   assert!(
      event["message"]
         .as_str()
         .unwrap()
         .contains("Quit it yourself")
   );
   assert!(event["detail"].as_str().unwrap().contains("os error 5"));

   let net = anyhow::anyhow!("Dns Failed").context("failed to fetch");
   let event = failure("No download", "Check your internet connection.", &net);
   assert_eq!(event["title"], "No download");
   assert_eq!(event["message"], "Check your internet connection.");
   assert_eq!(event["detail"], "failed to fetch: Dns Failed");

   // One line is enough when there is nothing more to say.
   let event = failure(
      "This Discord cannot be used",
      "",
      &anyhow::anyhow!("not found: /a"),
   );
   assert_eq!(
      (&event["message"], &event["detail"]),
      (&"not found: /a".into(), &"".into())
   );
}
