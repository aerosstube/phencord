//! MessageLogger specification and bounded in-memory LRU state.

use std::collections::{HashMap, VecDeque};

use serde_json::Value;

use crate::plugins::api::{HookCaps, PluginSpec, SelectChoice, SettingDef, SettingKind};

// ===========================================================================
// 5. MessageLogger
// ===========================================================================

static DELETE_STYLE_CHOICES: &[SelectChoice] = &[
    SelectChoice {
        label: "Red text",
        value: "text",
    },
    SelectChoice {
        label: "Red overlay",
        value: "overlay",
    },
];

static MESSAGE_LOGGER_SETTINGS: &[SettingDef] = &[
    SettingDef {
        key: "deleteStyle",
        label: "Delete Style",
        description: "The style of deleted messages",
        kind: SettingKind::Select {
            default: "text",
            options: DELETE_STYLE_CHOICES,
        },
        requires_restart: false,
    },
    SettingDef {
        key: "logDeletes",
        label: "Log Deletes",
        description: "Whether to log deleted messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "collapseDeleted",
        label: "Collapse Deleted",
        description: "Whether to collapse deleted messages, similar to blocked messages",
        kind: SettingKind::Bool { default: false },
        requires_restart: true,
    },
    SettingDef {
        key: "logEdits",
        label: "Log Edits",
        description: "Whether to log edited messages",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "logDeletedAttachments",
        label: "Log Deleted Attachments",
        description: "Whether to log deleted attachments",
        kind: SettingKind::Bool { default: true },
        requires_restart: true,
    },
    SettingDef {
        key: "inlineEdits",
        label: "Inline Edits",
        description: "Whether to display edit history as part of message content",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreBots",
        label: "Ignore Bots",
        description: "Whether to ignore messages by bots",
        kind: SettingKind::Bool { default: true },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreSelf",
        label: "Ignore Self",
        description: "Whether to ignore messages by yourself",
        kind: SettingKind::Bool { default: false },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreUsers",
        label: "Ignore Users",
        description: "Comma-separated list of user IDs to ignore",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreChannels",
        label: "Ignore Channels",
        description: "Comma-separated list of channel IDs to ignore",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
    SettingDef {
        key: "ignoreGuilds",
        label: "Ignore Guilds",
        description: "Comma-separated list of guild IDs to ignore",
        kind: SettingKind::String {
            default: "",
            placeholder: "123456789012345678, ...",
        },
        requires_restart: false,
    },
];

pub(super) static MESSAGE_LOGGER_SPEC: PluginSpec = PluginSpec {
    id: "messageLogger",
    name: "MessageLogger",
    description: "Temporarily logs deleted and edited messages.",
    authors: &["aerosstube"],
    tags: &["Chat", "Utility"],
    required: false,
    hidden: false,
    requires_restart: false,
    default_enabled: false,
    dependencies: &["_api/messageUpdater"],
    capabilities: HookCaps(
        HookCaps::INCOMING_MESSAGE.0 | HookCaps::DYNAMIC_THEME.0 | HookCaps::GATEWAY.0,
    ),
    settings: MESSAGE_LOGGER_SETTINGS,
};

pub(super) fn escape_logger_markdown(s: &str) -> String {
    s.replace("```", "\\`\\`\\`")
        .replace("||", "\\|\\|")
        .replace("~~", "\\~\\~")
}

#[derive(Clone, Debug)]
pub(super) struct EditHistoryEntry {
    #[allow(dead_code)]
    pub(super) timestamp: String,
    pub(super) content: String,
}

#[derive(Clone, Debug)]
pub(super) struct LoggedMessage {
    pub(super) id: String,
    #[allow(dead_code)]
    pub(super) channel_id: String,
    #[allow(dead_code)]
    pub(super) guild_id: Option<String>,
    #[allow(dead_code)]
    pub(super) author_id: String,
    #[allow(dead_code)]
    pub(super) author_name: String,
    pub(super) latest_content: String,
    pub(super) edits: Vec<EditHistoryEntry>,
    pub(super) attachments: Vec<Value>,
    pub(super) deleted: bool,
}

#[derive(Default)]
pub(super) struct MessageLoggerState {
    capacity: usize,
    pub(super) entries: HashMap<String, LoggedMessage>,
    pub(super) order: VecDeque<String>,
}

impl MessageLoggerState {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub(super) fn touch(&mut self, id: &str) {
        if let Some(pos) = self.order.iter().position(|x| x == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id.to_owned());
        while self.order.len() > self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            }
        }
    }

    pub(super) fn upsert(&mut self, entry: LoggedMessage) {
        let id = entry.id.clone();
        self.entries.insert(id.clone(), entry);
        self.touch(&id);
    }
}
