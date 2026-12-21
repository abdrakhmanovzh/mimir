use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::model::{CollectionKind, ItemStatus, Visibility};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PatchField<T> {
    #[default]
    Missing,
    Null,
    Value(T),
}

impl<T> PatchField<T> {
    #[must_use]
    pub const fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }
}

impl<T: Serialize> Serialize for PatchField<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Missing | Self::Null => serializer.serialize_none(),
            Self::Value(v) => serializer.serialize_some(v),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for PatchField<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Option::<T>::deserialize(deserializer)? {
            Some(v) => Ok(Self::Value(v)),
            None => Ok(Self::Null),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateItemRequest {
    pub source_url: Option<String>,
    pub raw_text: Option<String>,
    pub user_note: Option<String>,
    #[serde(default)]
    pub user_tags: Vec<String>,
    #[serde(default)]
    pub visibility: Visibility,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateItemRequest {
    #[serde(default, skip_serializing_if = "PatchField::is_missing")]
    pub user_note: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_missing")]
    pub user_title: PatchField<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_missing")]
    pub user_category: PatchField<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Visibility>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReprocessRequest {
    pub plugin_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkReprocessRequest {
    #[serde(default)]
    pub q: Option<String>,
    #[serde(default)]
    pub collection_id: Option<String>,
    #[serde(default)]
    pub plugin_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkReprocessResponse {
    pub queued_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptyTrashResponse {
    pub purged: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateCollectionRequest {
    pub name: String,
    pub kind: CollectionKind,
    pub query: Option<String>,
    #[serde(default)]
    pub visibility: Visibility,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCollectionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "PatchField::is_missing")]
    pub query: PatchField<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Visibility>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddCollectionItemRequest {
    pub item_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginConfigFieldType {
    String,
    Number,
    Boolean,
    StringArray,
    Object,
}

impl PluginConfigFieldType {
    #[must_use]
    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Self::String => value.is_string(),
            Self::Number => value.is_number(),
            Self::Boolean => value.is_boolean(),
            Self::StringArray => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            Self::Object => value.is_object(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginConfigFieldSpec {
    #[serde(rename = "type")]
    pub field_type: PluginConfigFieldType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub target: String,
    pub enabled: bool,
    pub hooks: Vec<String>,
    pub permissions: Vec<String>,
    #[serde(default)]
    pub config_schema: BTreeMap<String, PluginConfigFieldSpec>,
    #[serde(default)]
    pub config: Map<String, Value>,
    #[serde(default)]
    pub configured_secrets: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePluginRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginActionRequest {
    #[serde(default)]
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginActionResponse {
    pub plugin_id: String,
    pub action: String,
    pub result: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacetCount {
    pub name: String,
    pub count: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultFacets {
    pub total: u64,
    pub trash: u64,
    pub categories: Vec<FacetCount>,
    pub tags: Vec<FacetCount>,
    pub kinds: Vec<FacetCount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub auth_plugin: String,
    pub plugins: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    ItemCreated {
        item_id: String,
        status: ItemStatus,
    },
    ItemUpdated {
        item_id: String,
        status: ItemStatus,
    },
    ItemDeleted {
        item_id: String,
    },
    JobFailed {
        item_id: String,
        plugin_id: Option<String>,
        error: String,
    },
}

impl ServerEvent {
    #[must_use]
    pub const fn event_name(&self) -> &'static str {
        match self {
            Self::ItemCreated { .. } => "item.created",
            Self::ItemUpdated { .. } => "item.updated",
            Self::ItemDeleted { .. } => "item.deleted",
            Self::JobFailed { .. } => "job.failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    mod server_event {
        use super::*;

        #[test]
        fn event_names_match_sse_event_types() {
            let names = [
                ServerEvent::ItemCreated {
                    item_id: "a".into(),
                    status: ItemStatus::Pending,
                },
                ServerEvent::ItemUpdated {
                    item_id: "a".into(),
                    status: ItemStatus::Ready,
                },
                ServerEvent::ItemDeleted {
                    item_id: "a".into(),
                },
                ServerEvent::JobFailed {
                    item_id: "a".into(),
                    plugin_id: None,
                    error: "boom".into(),
                },
            ]
            .map(|event| event.event_name());
            assert_eq!(
                names,
                ["item.created", "item.updated", "item.deleted", "job.failed"]
            );
        }
    }

    mod patch_field {
        use super::*;

        #[test]
        fn deserializes_omitted_field_as_missing() {
            let req: UpdateItemRequest = serde_json::from_str("{}").unwrap();
            assert_eq!(req.user_note, PatchField::Missing);
        }

        #[test]
        fn deserializes_explicit_null_as_null() {
            let req: UpdateItemRequest = serde_json::from_str(r#"{"user_note":null}"#).unwrap();
            assert_eq!(req.user_note, PatchField::Null);
        }

        #[test]
        fn deserializes_present_string_as_value() {
            let req: UpdateItemRequest = serde_json::from_str(r#"{"user_note":"hello"}"#).unwrap();
            assert_eq!(req.user_note, PatchField::Value("hello".into()));
        }

        #[test]
        fn omits_missing_fields_when_serializing_default_request() {
            let json = serde_json::to_string(&UpdateItemRequest::default()).unwrap();
            assert_eq!(json, "{}");
        }
    }
}
