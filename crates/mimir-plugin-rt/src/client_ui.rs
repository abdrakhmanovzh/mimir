use std::collections::HashSet;

use mimir_protocol::ItemDetail;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClientCommandsContext {
    pub query: String,
    pub selected_item: Option<ItemDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientCommandAction {
    Copy {
        text: String,
    },
    OpenUrl {
        url: String,
    },
    SetQuery {
        query: String,
    },
    Capture {
        text: Option<String>,
        note: Option<String>,
        #[serde(default)]
        tags: Vec<String>,
    },
    Notify {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientCommand {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub action: ClientCommandAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewKeyValue {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewBlock {
    Heading {
        text: String,
    },
    Text {
        text: String,
    },
    Code {
        #[serde(default)]
        language: Option<String>,
        text: String,
    },
    KeyValue {
        pairs: Vec<PreviewKeyValue>,
    },
    Badge {
        label: String,
        #[serde(default)]
        tone: Option<PreviewTone>,
    },
    Divider,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientPreviewOutput {
    #[serde(default)]
    pub title: Option<String>,
    pub blocks: Vec<PreviewBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommand {
    pub plugin_id: String,
    pub command: ClientCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginPreview {
    pub plugin_id: String,
    pub preview: ClientPreviewOutput,
}

pub(crate) fn validate_commands(commands: &[ClientCommand]) -> Result<(), String> {
    let mut seen = HashSet::with_capacity(commands.len());
    for (index, command) in commands.iter().enumerate() {
        let position = index + 1;
        if command.id.trim().is_empty() {
            return Err(format!("command {position} has an empty id"));
        }
        if command.title.trim().is_empty() {
            return Err(format!("command {position} has an empty title"));
        }
        if !seen.insert(command.id.as_str()) {
            return Err(format!("duplicate command id {:?}", command.id));
        }
    }
    Ok(())
}
