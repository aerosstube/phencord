use std::collections::BTreeSet;

use crate::plugins::api::{
   HookCaps,
   NativePlugin,
   PluginContext,
   PluginSpec,
   SelectChoice,
   SettingDef,
   SettingKind,
};

// ---------------------------------------------------------------------------
// 3. BetterFolders
// ---------------------------------------------------------------------------

const BETTER_FOLDERS_SHOW_ICON_OPTIONS: &[SelectChoice] = &[
   SelectChoice {
      label: "Never",
      value: "0",
   },
   SelectChoice {
      label: "Always",
      value: "1",
   },
   SelectChoice {
      label: "When more than one folder is expanded",
      value: "2",
   },
];

const BETTER_FOLDERS_SETTINGS: &[SettingDef] = &[
   SettingDef {
      key:              "sidebar",
      label:            "Sidebar",
      description:      "Display servers from folder on dedicated sidebar",
      kind:             SettingKind::Bool { default: true },
      requires_restart: true,
   },
   SettingDef {
      key:              "sidebarAnim",
      label:            "Sidebar Anim",
      description:      "Animate opening the folder sidebar",
      kind:             SettingKind::Bool { default: true },
      requires_restart: false,
   },
   SettingDef {
      key:              "closeAllFolders",
      label:            "Close All Folders",
      description:      "Close all folders when selecting a server not in a folder",
      kind:             SettingKind::Bool { default: false },
      requires_restart: false,
   },
   SettingDef {
      key:              "closeAllHomeButton",
      label:            "Close All Home Button",
      description:      "Close all folders when clicking on the home button",
      kind:             SettingKind::Bool { default: false },
      requires_restart: true,
   },
   SettingDef {
      key:              "closeOthers",
      label:            "Close Others",
      description:      "Close other folders when opening a folder",
      kind:             SettingKind::Bool { default: false },
      requires_restart: false,
   },
   SettingDef {
      key:              "closeServerFolder",
      label:            "Close Server Folder",
      description:      "Close folder when selecting a server in that folder",
      kind:             SettingKind::Bool { default: false },
      requires_restart: false,
   },
   SettingDef {
      key:              "forceOpen",
      label:            "Force Open",
      description:      "Force a folder to open when switching to a server of that folder",
      kind:             SettingKind::Bool { default: false },
      requires_restart: false,
   },
   SettingDef {
      key:              "keepIcons",
      label:            "Keep Icons",
      description:      "Keep showing guild icons in the primary guild bar folder when it's open in the BetterFolders sidebar",
      kind:             SettingKind::Bool { default: false },
      requires_restart: true,
   },
   SettingDef {
      key:              "showFolderIcon",
      label:            "Show Folder Icon",
      description:      "Show the folder icon above the folder guilds in the BetterFolders sidebar",
      kind:             SettingKind::Select {
         default: "1",
         options: BETTER_FOLDERS_SHOW_ICON_OPTIONS,
      },
      requires_restart: true,
   },
];

pub const BETTER_FOLDERS_SPEC: PluginSpec = PluginSpec {
   id:               "betterFolders",
   name:             "BetterFolders",
   description:      "Shows server folders on dedicated sidebar and adds folder related improvements",
   authors:          &["aerosstube"],
   tags:             &["Organisation", "Servers", "Appearance"],
   required:         false,
   hidden:           false,
   requires_restart: true,
   default_enabled:  false,
   dependencies:     &[],
   capabilities:     HookCaps::DYNAMIC_THEME,
   settings:         BETTER_FOLDERS_SETTINGS,
};

/// Folder icon visibility mode for `BetterFolders`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderIconMode {
   Never       = 0,
   Always      = 1,
   MoreThanOne = 2,
}

/// Resolved `BetterFolders` behavior settings snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BetterFoldersSettings {
   pub sidebar:               bool,
   pub sidebar_anim:          bool,
   pub close_all_folders:     bool,
   pub close_all_home_button: bool,
   pub close_others:          bool,
   pub close_server_folder:   bool,
   pub force_open:            bool,
   pub keep_icons:            bool,
   pub show_folder_icon:      FolderIconMode,
}

impl BetterFoldersSettings {
   pub fn from_ctx(ctx: &PluginContext<'_>) -> Self {
      let icon_mode = match read_select_or_int(ctx, "showFolderIcon", "1").as_str() {
         "0" => FolderIconMode::Never,
         "2" => FolderIconMode::MoreThanOne,
         _ => FolderIconMode::Always,
      };
      Self {
         sidebar:               ctx.bool("sidebar"),
         sidebar_anim:          ctx.bool("sidebarAnim"),
         close_all_folders:     ctx.bool("closeAllFolders"),
         close_all_home_button: ctx.bool("closeAllHomeButton"),
         close_others:          ctx.bool("closeOthers"),
         close_server_folder:   ctx.bool("closeServerFolder"),
         force_open:            ctx.bool("forceOpen"),
         keep_icons:            ctx.bool("keepIcons"),
         show_folder_icon:      icon_mode,
      }
   }

   /// Computes next expanded folder set when toggling `folder_id`.
   #[allow(dead_code)]
   pub fn apply_folder_toggle(&self, expanded: &mut BTreeSet<u64>, folder_id: u64) {
      if expanded.contains(&folder_id) {
         expanded.remove(&folder_id);
      } else {
         if self.close_others {
            expanded.clear();
         }
         expanded.insert(folder_id);
      }
   }

   /// Computes next expanded folder set when navigating to a guild (or home
   /// when `is_home`).
   #[allow(dead_code)]
   pub fn apply_guild_navigation(
      &self,
      expanded: &mut BTreeSet<u64>,
      containing_folder: Option<u64>,
      is_home: bool,
   ) {
      if is_home {
         if self.close_all_home_button {
            expanded.clear();
         }
         return;
      }
      match containing_folder {
         None => {
            if self.close_all_folders {
               expanded.clear();
            }
         },
         Some(fid) => {
            if self.close_server_folder {
               expanded.remove(&fid);
            } else if self.force_open {
               if self.close_others {
                  expanded.clear();
               }
               expanded.insert(fid);
            }
         },
      }
   }
}

fn read_select_or_int(ctx: &PluginContext<'_>, key: &str, default: &str) -> String {
   if let Some(raw) = ctx
      .config
      .plugin_settings
      .get(ctx.spec.id)
      .and_then(|m| m.get(key))
   {
      if let Some(s) = raw.as_str() {
         return s.to_owned();
      }
      if let Some(n) = raw.as_i64() {
         return n.to_string();
      }
   }
   ctx.str(key).if_empty_then(default).to_owned()
}

trait StrExt {
   fn if_empty_then<'a>(&'a self, fallback: &'a str) -> &'a str;
}

impl StrExt for str {
   fn if_empty_then<'a>(&'a self, fallback: &'a str) -> &'a str {
      if self.is_empty() { fallback } else { self }
   }
}

pub struct BetterFoldersPlugin;

impl NativePlugin for BetterFoldersPlugin {
   fn spec(&self) -> &'static PluginSpec {
      &BETTER_FOLDERS_SPEC
   }

   fn dynamic_css(&self, ctx: &PluginContext<'_>) -> Option<String> {
      let s = BetterFoldersSettings::from_ctx(ctx);
      let sidebar_display = if s.sidebar { "flex" } else { "none" };
      let anim_rule = if s.sidebar_anim {
         "transition: width 200ms cubic-bezier(0.2, 0.8, 0.2, 1), opacity 180ms ease;"
      } else {
         "transition: none !important; animation: none !important;"
      };
      let folder_icon_css = match s.show_folder_icon {
         FolderIconMode::Never => ".vc-betterFolders-sidebar-icon { display: none !important; }",
         FolderIconMode::Always => {
            ".vc-betterFolders-sidebar-icon { display: flex; align-items: center; justify-content: center; }"
         },
         FolderIconMode::MoreThanOne => {
            ".vc-betterFolders-sidebar[data-expanded-count=\"1\"] .vc-betterFolders-sidebar-icon { display: none; }\n\
                 .vc-betterFolders-sidebar .vc-betterFolders-sidebar-icon { display: flex; align-items: center; justify-content: center; }"
         },
      };
      let keep_icons_css = if s.keep_icons {
         "[class*=\"expandedFolderBackground_\"] ~ ul [class*=\"listItem_\"] { display: flex !important; opacity: 1; }"
      } else {
         ".vc-betterFolders-sidebar-open [class*=\"expandedFolderBackground_\"] ~ ul { display: none; }"
      };

      Some(format!(
         "/* Phencord: BetterFolders */\n\
             :root {{\n\
               --phencord-bf-sidebar: {sidebar};\n\
               --phencord-bf-sidebar-anim: {sidebar_anim};\n\
               --phencord-bf-close-all-folders: {close_all};\n\
               --phencord-bf-close-all-home: {close_home};\n\
               --phencord-bf-close-others: {close_others};\n\
               --phencord-bf-close-server-folder: {close_server};\n\
               --phencord-bf-force-open: {force_open};\n\
               --phencord-bf-keep-icons: {keep_icons};\n\
               --phencord-bf-show-folder-icon: {icon_mode};\n\
             }}\n\
             .vc-betterFolders-sidebar {{\n\
               display: {sidebar_display};\n\
               flex-direction: column;\n\
               width: 72px;\n\
               flex-shrink: 0;\n\
               overflow: hidden auto;\n\
               background: var(--background-tertiary, #1e1f22);\n\
               {anim_rule}\n\
             }}\n\
             {folder_icon_css}\n\
             {keep_icons_css}\n",
         sidebar = u8::from(s.sidebar),
         sidebar_anim = u8::from(s.sidebar_anim),
         close_all = u8::from(s.close_all_folders),
         close_home = u8::from(s.close_all_home_button),
         close_others = u8::from(s.close_others),
         close_server = u8::from(s.close_server_folder),
         force_open = u8::from(s.force_open),
         keep_icons = u8::from(s.keep_icons),
         icon_mode = s.show_folder_icon as u8,
      ))
   }
}
