//! The Updater page: what there is to update, how often Phencord looks for it,
//! the release channel, and how this Discord and this build get along.

use phencord_common::{
   PhencordConfig,
   config::UpdateConfig,
   health::{
      self,
      HookState,
   },
};
use phencord_updater::{
   BUILD_CHANNEL,
   BUILD_COMMIT,
   CURRENT_VERSION,
   PhoenixCompatStatus,
   SUPPORTED_PHOENIX_VERSION,
   UpdateBannerState,
   UpdateChannel,
   UpdateKind,
   current_banner,
   format_degraded_summary,
};

use super::{
   actions::Action,
   builder::Builder,
   raw_div::RawDiv,
   state::OpenSelect,
   style::{
      BtnSize,
      BtnVariant,
   },
};

fn render_phoenix_compat_section(b: &Builder, banner: &UpdateBannerState) -> RawDiv {
   let phx = &banner.phoenix;
   let snap = health::snapshot();

   let (active_hooks, total_hooks, live_degraded) = if phx.total_hooks > 0 {
      (
         phx.active_hooks,
         phx.total_hooks,
         phx.degraded_subsystems.clone(),
      )
   } else {
      let mut active = 0usize;
      let mut total = 0usize;
      let mut deg = Vec::new();
      for (name, sub) in &snap.subsystems {
         match sub.state {
            HookState::Active => {
               active += 1;
               total += 1;
            },
            HookState::Failed => {
               deg.push(name.clone());
               total += 1;
            },
            HookState::Pending | HookState::Skipped => {},
         }
      }
      (active, total, deg)
   };

   let (installed_ver, installed_ch) =
      if phx.installed_version.is_some() || phx.installed_channel.is_some() {
         (phx.installed_version.clone(), phx.installed_channel.clone())
      } else {
         let info = crate::self_update::detect_installed_phoenix(
            std::env::current_exe().ok().as_deref(),
            snap.binary_sha256.clone(),
         );
         (info.version, Some(info.channel))
      };

   let is_warn = matches!(
      phx.status,
      PhoenixCompatStatus::UpstreamWaitForPatch
         | PhoenixCompatStatus::DegradedWaitingForPatch
         | PhoenixCompatStatus::DegradedPatchReady
   ) || !live_degraded.is_empty();

   let status_heading = match phx.status {
      PhoenixCompatStatus::UpToDate if !live_degraded.is_empty() => "Compatibility check pending",
      PhoenixCompatStatus::UpToDate => "Compatible",
      PhoenixCompatStatus::UpdatedAllGood => "Discord updated, all hooks active",
      PhoenixCompatStatus::UpstreamSupported => "New Discord build already supported",
      PhoenixCompatStatus::UpstreamPatchReady => "Update Phencord before updating Discord",
      PhoenixCompatStatus::UpstreamWaitForPatch => "New Discord build out, patch pending",
      PhoenixCompatStatus::DegradedPatchReady => "Patch available for this Discord build",
      PhoenixCompatStatus::DegradedWaitingForPatch => "Waiting for Phencord patch",
   };

   let summary_text = if banner.last_checked_unix.is_some() {
      phx.settings_summary(banner.latest_version.as_deref())
   } else if !live_degraded.is_empty() {
      let s = format_degraded_summary(&live_degraded);
      format!(
         "Some hooks did not apply ({s}). Click Check for Updates to check patch availability."
      )
   } else {
      "Click Check for Updates to verify the latest Discord Phoenix build and patch availability."
         .to_owned()
   };

   let installed_line = match (installed_ver.as_deref(), installed_ch.as_deref()) {
      (Some(v), Some(ch)) => format!("Installed Discord: Phoenix {v} ({ch})"),
      (Some(v), None) => format!("Installed Discord: Phoenix {v}"),
      (None, Some(ch)) => format!("Installed Discord: Phoenix ({ch})"),
      (None, None) => "Installed Discord: Phoenix".to_owned(),
   };
   let discord_line = match phx.latest_upstream_version.as_deref() {
      Some(up) => format!("{installed_line}  ·  Latest on Discord: {up}"),
      None => installed_line,
   };

   let tested_base = if SUPPORTED_PHOENIX_VERSION.is_empty() {
      "Tested Discord build: unknown".to_owned()
   } else {
      format!("Tested Discord build: {SUPPORTED_PHOENIX_VERSION}")
   };
   let tested_line = match phx.release_supported_version.as_deref() {
      Some(rv) => format!("{tested_base}  ·  Latest release supports: {rv}"),
      None => tested_base,
   };

   let hooks_line = if live_degraded.is_empty() {
      if total_hooks > 0 {
         format!("Runtime hooks: all {active_hooks}/{total_hooks} active")
      } else {
         "Runtime hooks: initializing".to_owned()
      }
   } else {
      let deg_summary = format_degraded_summary(&live_degraded);
      format!("Runtime hooks: {active_hooks}/{total_hooks} active  ·  Degraded: {deg_summary}")
   };

   let (card_bg, card_border) = if is_warn {
      (b.pal.warn_bg, b.pal.warn_border)
   } else {
      (b.pal.card_bg, b.pal.card_border)
   };

   let mut card = b.card(6.0, 14.0, 16.0, card_bg, card_border);
   card = b.push_div(
      card,
      b.text_line(status_heading, 16.0, Some(600.0), b.pal.text_strong),
   );
   card = b.push_div(
      card,
      b.text_line(&summary_text, 14.0, None, b.pal.text_primary),
   );
   card = b.push_div(card, b.muted_text(&discord_line));
   card = b.push_div(card, b.muted_text(&tested_line));
   card = b.push_div(card, b.muted_text(&hooks_line));
   b.page_section("Discord Phoenix", "", card)
}

/// Hours between two checks a person can choose. A config file can hold any
/// other number within `1..=168`.
const CHECK_EVERY: [(u32, &str); 3] = [(1, "Every hour"), (6, "Every 6 hours"), (24, "Once a day")];

pub(super) fn check_every_choices(raw_hours: u32) -> (u32, Vec<(u32, String)>) {
   let hours = UpdateConfig::clamp_check_every_hours(raw_hours);
   let mut choices: Vec<(u32, String)> = CHECK_EVERY
      .iter()
      .map(|&(hours, label)| (hours, label.to_owned()))
      .collect();
   if let Err(at) = choices.binary_search_by_key(&hours, |choice| choice.0) {
      choices.insert(at, (hours, format!("Every {hours} hours")));
   }
   (hours, choices)
}

pub(super) fn render_updater_page(b: &Builder, mut root: RawDiv, cfg: &PhencordConfig) -> RawDiv {
   let banner = current_banner();
   let channel = UpdateChannel::parse(&cfg.updates.channel);
   root = b.push_div(root, updates(b, &banner, channel));
   root = b.push_div(root, checks(b, cfg));
   let channels = [UpdateChannel::Beta, UpdateChannel::Nightly];
   let select = b.select_of(
      "pc-upd-channel",
      "Release Channel",
      (7, OpenSelect::UpdateChannel),
      channel.as_str(),
      channels.into_iter().zip(0..).map(|(channel, i)| {
         (
            channel.as_str().to_owned(),
            channel.label().to_owned(),
            Action::SetUpdateChannel(i),
         )
      }),
      Action::SelectUpdateChannel,
   );
   root = b.push_div(
      root,
      b.page_section(
         "Release channel",
         "Beta brings the numbered versions, Nightly is built every night from the newest code.",
         select,
      ),
   );
   root = b.push_div(root, render_phoenix_compat_section(b, &banner));
   b.push_div(root, this_build(b, cfg))
}

fn checks(b: &Builder, cfg: &PhencordConfig) -> RawDiv {
   let mut body = b.v_stack(16.0);
   body = b.push_div(
      body,
      b.switch_row(
         "pc-upd-auto",
         "Look for updates by itself",
         "When Discord starts and while it stays open",
         cfg.updates.auto_check,
         Action::ToggleAutoUpdate,
      ),
   );
   if cfg.updates.auto_check {
      let (hours, choices) = check_every_choices(cfg.updates.check_every_hours);
      let select = b.select_of(
         "pc-upd-every",
         "How often",
         (8, OpenSelect::CheckEvery),
         &hours.to_string(),
         choices
            .into_iter()
            .map(|(hours, label)| (hours.to_string(), label, Action::SetCheckEvery(hours))),
         Action::SelectCheckEvery,
      );
      body = b.push_div(body, b.field("How often", select));
   }
   body = b.push_div(
      body,
      b.switch_row(
         "pc-upd-notify",
         "Get notified when an update is available",
         "A card in the corner tells about a new Phencord or a new Discord",
         cfg.updates.notify_on_update,
         Action::ToggleNotifyOnUpdate,
      ),
   );
   b.page_section("Automatic checks", "", body)
}

fn this_build(b: &Builder, cfg: &PhencordConfig) -> RawDiv {
   let build_tag = if BUILD_COMMIT.is_empty() {
      format!("v{CURRENT_VERSION} · {BUILD_CHANNEL}")
   } else {
      format!("v{CURRENT_VERSION} · {BUILD_CHANNEL} · {BUILD_COMMIT}")
   };
   let mut line = b.h_row_auto(8.0, false);
   line = b.push_div(line, b.link_text(&cfg.updates.github_repo));
   line = b.push_div(line, b.note(&build_tag));
   b.page_section("This build", "", line)
}

/// What there is to install, and the buttons for it.
fn updates(b: &Builder, banner: &UpdateBannerState, channel: UpdateChannel) -> RawDiv {
   let in_flight = crate::self_update::is_update_in_flight();
   let live_status = crate::self_update::current_update_status();
   let channel_mismatch = !BUILD_CHANNEL.eq_ignore_ascii_case("local")
      && !BUILD_CHANNEL.eq_ignore_ascii_case(channel.as_str());
   let can_update_discord = banner.phoenix.status == PhoenixCompatStatus::UpstreamSupported;
   let can_update_both = banner.phoenix.can_update_discord_and_phencord();
   let phencord_or_channel_pending = banner.kind == UpdateKind::NewRelease
      || banner.phoenix.status.has_installable_patch()
      || channel_mismatch;
   let has_installable = banner.kind == UpdateKind::NewRelease
      || banner.phoenix.status.has_installable_patch()
      || can_update_discord;
   let can_install_update = in_flight || has_installable || channel_mismatch;
   let status_line = if let Some(progress_msg) = live_status {
      progress_msg
   } else if banner.phoenix.status.should_notify() {
      banner
         .phoenix
         .settings_summary(banner.latest_version.as_deref())
   } else {
      match banner.kind {
         UpdateKind::UpToDate if channel_mismatch => {
            format!(
               "Running {BUILD_CHANNEL} build; click Switch & Restart ({}) to install the latest {} release.",
               channel.label(),
               channel.label()
            )
         },
         UpdateKind::UpToDate => "Up to Date!".to_owned(),
         UpdateKind::NewRelease => {
            banner
               .message
               .clone()
               .unwrap_or_else(|| "A newer Phencord release is available.".to_owned())
         },
         UpdateKind::PhoenixUpdated => {
            banner.message.clone().unwrap_or_else(|| {
               "Some hooks did not apply on this Discord build. Waiting for a Phencord patch."
                  .to_owned()
            })
         },
      }
   };

   let mut btn_row = b.h_row(10.0, false, true);
   let discord_btn_label = match banner.phoenix.latest_upstream_version.as_deref() {
      Some(up) if !up.is_empty() => format!("Update Discord ({up})"),
      _ => "Update Discord".to_owned(),
   };
   if can_install_update {
      let (install_label, install_action) = if in_flight {
         ("Updating...".to_owned(), Action::InstallUpdate)
      } else if can_update_both {
         (
            "Update Discord & Phencord".to_owned(),
            Action::UpdateDiscordAndPhencord,
         )
      } else if can_update_discord && !phencord_or_channel_pending {
         (discord_btn_label.clone(), Action::UpdateDiscord)
      } else if channel_mismatch
         && banner.kind != UpdateKind::NewRelease
         && !banner.phoenix.status.has_installable_patch()
      {
         (
            format!("Switch & Restart ({})", channel.label()),
            Action::InstallUpdate,
         )
      } else {
         ("Update & Restart".to_owned(), Action::InstallUpdate)
      };
      let install_variant = if in_flight {
         BtnVariant::Secondary
      } else {
         BtnVariant::Primary
      };
      btn_row = b.push_button(
         btn_row,
         b.button(
            "pc-upd-install",
            &install_label,
            install_variant,
            BtnSize::Md,
            install_action,
         ),
      );
      // When a Phencord release or channel switch shares the screen with a
      // supported Discord build, keep both actions reachable.
      if !in_flight && can_update_discord && phencord_or_channel_pending {
         btn_row = b.push_button(
            btn_row,
            b.button(
               "pc-upd-discord",
               &discord_btn_label,
               BtnVariant::Secondary,
               BtnSize::Md,
               Action::UpdateDiscord,
            ),
         );
      }
   }
   btn_row = b.push_button(
      btn_row,
      b.button(
         "pc-upd-check",
         "Check for Updates",
         if can_install_update {
            BtnVariant::Secondary
         } else {
            BtnVariant::Primary
         },
         BtnSize::Md,
         Action::CheckUpdates,
      ),
   );
   b.page_section("Updates", &status_line, btn_row)
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn check_every_choices_clamps_out_of_range_and_inserts_custom_hours_sorted() {
      let (h0, c0) = check_every_choices(0);
      assert_eq!(h0, 1);
      assert_eq!(c0.len(), 3);
      assert_eq!(c0[0], (1, "Every hour".to_owned()));

      for (preset, idx) in [(1, 0), (6, 1), (24, 2)] {
         let (h, c) = check_every_choices(preset);
         assert_eq!(h, preset);
         assert_eq!(c.len(), 3);
         assert_eq!(c[idx].0, preset);
      }

      let (h12, c12) = check_every_choices(12);
      assert_eq!(h12, 12);
      assert_eq!(c12.iter().map(|(h, _)| *h).collect::<Vec<_>>(), vec![
         1, 6, 12, 24
      ]);
      assert_eq!(c12[2].1, "Every 12 hours");

      let (h_big, c_big) = check_every_choices(9999);
      assert_eq!(h_big, UpdateConfig::MAX_CHECK_EVERY_HOURS);
      assert_eq!(c_big.iter().map(|(h, _)| *h).collect::<Vec<_>>(), vec![
         1, 6, 24, 168
      ]);
      assert_eq!(c_big[3].1, "Every 168 hours");
   }
}
