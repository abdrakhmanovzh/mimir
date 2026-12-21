use std::collections::{BTreeSet, HashSet};

use mimir_client_sdk::{ClientResult, MimirClient};
use mimir_platform::{
    AiClassifierSettings, DEFAULT_GARDENER_BASE_URL, DEFAULT_GARDENER_MODEL, TagDescription,
};
use mimir_protocol::{
    CollectionKind, CreateCollectionRequest, PluginInfo, UpdatePluginRequest, Visibility,
};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::error::{MimirError, MimirResult};
pub use crate::plugin_settings::{CLASSIFIER_PLUGIN, GARDENER_PLUGIN};
use crate::plugin_settings::{
    SavedClassifier, classifier_settings, server_plugin, taxonomy_request, update_plugin,
};

pub mod commands;
pub mod draft;

const PROPOSE_ACTION: &str = "propose";
pub const NOTHING_TO_SUGGEST: &str = "Your taxonomy looks good — no changes suggested.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GardenerPreset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub model: &'static str,
    pub needs_key: bool,
}

pub const GARDENER_PRESETS: [GardenerPreset; 4] = [
    GardenerPreset {
        name: "Gemini",
        base_url: DEFAULT_GARDENER_BASE_URL,
        model: DEFAULT_GARDENER_MODEL,
        needs_key: true,
    },
    GardenerPreset {
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: "gpt-4.1-mini",
        needs_key: true,
    },
    GardenerPreset {
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        model: "google/gemini-2.5-flash",
        needs_key: true,
    },
    GardenerPreset {
        name: "Ollama",
        base_url: "http://localhost:11434/v1",
        model: "qwen3:8b",
        needs_key: false,
    },
];

#[must_use]
pub fn matching_gardener_preset(base_url: &str) -> Option<GardenerPreset> {
    let base_url = base_url.trim().trim_end_matches('/');
    GARDENER_PRESETS
        .into_iter()
        .find(|preset| preset.base_url == base_url)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedTag {
    pub name: String,
    pub true_description: String,
    pub false_description: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default, deserialize_with = "list")]
    pub matching_item_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImprovedTag {
    pub name: String,
    pub true_description: String,
    pub false_description: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedCollection {
    pub name: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default, deserialize_with = "list")]
    pub matching_item_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GardenProposal {
    pub analyzed_count: usize,
    pub untagged_count: usize,
    pub model: String,
    #[serde(default, deserialize_with = "list")]
    pub new_tags: Vec<ProposedTag>,
    #[serde(default, deserialize_with = "list")]
    pub improved_tags: Vec<ImprovedTag>,
    #[serde(default, deserialize_with = "list")]
    pub new_collections: Vec<ProposedCollection>,
}

fn list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(Vec::new()),
        Value::Object(fields) if fields.is_empty() => Ok(Vec::new()),
        entries => serde_json::from_value(entries).map_err(D::Error::custom),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Suggestion {
    NewTag(usize),
    ImprovedTag(usize),
    NewCollection(usize),
}

impl GardenProposal {
    #[must_use]
    pub fn suggestions(&self) -> Vec<Suggestion> {
        let new_tags = (0..self.new_tags.len()).map(Suggestion::NewTag);
        let improved_tags = (0..self.improved_tags.len()).map(Suggestion::ImprovedTag);
        let new_collections = (0..self.new_collections.len()).map(Suggestion::NewCollection);
        new_tags
            .chain(improved_tags)
            .chain(new_collections)
            .collect()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        !self.changes_tags() && self.new_collections.is_empty()
    }

    const fn changes_tags(&self) -> bool {
        !self.new_tags.is_empty() || !self.improved_tags.is_empty()
    }

    fn matching_item_ids(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let tagged = self.new_tags.iter().map(|tag| &tag.matching_item_ids);
        let filed = self
            .new_collections
            .iter()
            .map(|collection| &collection.matching_item_ids);
        tagged
            .chain(filed)
            .flatten()
            .filter(|id| seen.insert(id.as_str()))
            .cloned()
            .collect()
    }

    fn merge_tags_into(&self, settings: &mut AiClassifierSettings) {
        for tag in &self.new_tags {
            if !settings.tags.contains(&tag.name) {
                settings.tags.push(tag.name.clone());
            }
        }
        let new = self
            .new_tags
            .iter()
            .map(|tag| (&tag.name, &tag.true_description, &tag.false_description));
        let improved = self
            .improved_tags
            .iter()
            .map(|tag| (&tag.name, &tag.true_description, &tag.false_description));
        for (name, true_description, false_description) in new.chain(improved) {
            settings.tag_descriptions.insert(
                name.clone(),
                TagDescription {
                    true_description: true_description.clone(),
                    false_description: false_description.clone(),
                },
            );
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GardenSelection(BTreeSet<Suggestion>);

impl GardenSelection {
    #[must_use]
    pub fn all(proposal: &GardenProposal) -> Self {
        Self(proposal.suggestions().into_iter().collect())
    }

    #[must_use]
    pub fn contains(&self, suggestion: Suggestion) -> bool {
        self.0.contains(&suggestion)
    }

    pub fn toggle(&mut self, suggestion: Suggestion) {
        if !self.0.remove(&suggestion) {
            self.0.insert(suggestion);
        }
    }

    #[must_use]
    pub fn accepted(&self, proposal: &GardenProposal) -> GardenProposal {
        GardenProposal {
            new_tags: self.keep(&proposal.new_tags, Suggestion::NewTag),
            improved_tags: self.keep(&proposal.improved_tags, Suggestion::ImprovedTag),
            new_collections: self.keep(&proposal.new_collections, Suggestion::NewCollection),
            ..proposal.clone()
        }
    }

    fn keep<T: Clone>(&self, entries: &[T], suggestion: fn(usize) -> Suggestion) -> Vec<T> {
        entries
            .iter()
            .enumerate()
            .filter(|(index, _)| self.contains(suggestion(*index)))
            .map(|(_, entry)| entry.clone())
            .collect()
    }
}

pub async fn propose_on_server(client: &MimirClient) -> MimirResult<GardenProposal> {
    let classifier = server_plugin(client, CLASSIFIER_PLUGIN).await?;
    propose(client, &classifier_settings(&classifier).settings).await
}

pub async fn propose(
    client: &MimirClient,
    taxonomy: &AiClassifierSettings,
) -> MimirResult<GardenProposal> {
    let descriptions: serde_json::Map<String, Value> = taxonomy
        .tag_descriptions
        .iter()
        .map(|(tag, description)| {
            let description = json!({
                "true_description": description.true_description,
                "false_description": description.false_description,
            });
            (tag.clone(), description)
        })
        .collect();
    let input = json!({
        "tags": taxonomy.tags,
        "tag_descriptions": descriptions,
    });
    let response = client
        .run_plugin_action(GARDENER_PLUGIN, PROPOSE_ACTION, &input)
        .await
        .map_err(|err| {
            if err.is_not_found() {
                MimirError::GardenerUnavailable
            } else {
                err.into()
            }
        })?;
    serde_json::from_value(response.result).map_err(|err| {
        MimirError::Rejected(format!("the gardener gave an unexpected answer: {err}"))
    })
}

pub async fn create_collections(client: &MimirClient, names: &[String]) -> ClientResult<usize> {
    let mut existing: HashSet<String> = client
        .list_collections()
        .await?
        .into_iter()
        .map(|collection| collection.name.trim().to_lowercase())
        .collect();
    let mut created = 0;
    for name in names {
        if existing.insert(name.trim().to_lowercase()) {
            client
                .create_collection(&CreateCollectionRequest {
                    name: name.clone(),
                    kind: CollectionKind::Manual,
                    query: None,
                    visibility: Visibility::default(),
                })
                .await?;
            created += 1;
        }
    }
    Ok(created)
}

pub async fn reprocess_items(client: &MimirClient, item_ids: &[String]) -> ClientResult<usize> {
    let has_classifier = client
        .list_plugins()
        .await?
        .iter()
        .any(|plugin| plugin.enabled && plugin.id == CLASSIFIER_PLUGIN);
    let plugin_id = has_classifier.then_some(CLASSIFIER_PLUGIN);
    let mut queued = 0;
    for item_id in item_ids {
        match client.reprocess_item(item_id, plugin_id).await {
            Ok(_) => queued += 1,
            Err(err) if err.is_not_found() => {
                tracing::debug!(item_id, "item was deleted before it could be reprocessed");
            }
            Err(err) => return Err(err),
        }
    }
    Ok(queued)
}

pub trait GardenTarget {
    fn taxonomy(&mut self) -> impl Future<Output = MimirResult<SavedClassifier>>;
    fn update_classifier(
        &mut self,
        request: UpdatePluginRequest,
    ) -> impl Future<Output = MimirResult<PluginInfo>>;
    fn create_collections(
        &mut self,
        names: Vec<String>,
    ) -> impl Future<Output = MimirResult<usize>>;
    fn reprocess(&mut self, item_ids: Vec<String>) -> impl Future<Output = MimirResult<usize>>;
}

pub(crate) struct ClientGarden<'a>(pub &'a MimirClient);

impl GardenTarget for ClientGarden<'_> {
    async fn taxonomy(&mut self) -> MimirResult<SavedClassifier> {
        let classifier = server_plugin(self.0, CLASSIFIER_PLUGIN).await?;
        Ok(classifier_settings(&classifier))
    }

    async fn update_classifier(&mut self, request: UpdatePluginRequest) -> MimirResult<PluginInfo> {
        update_plugin(self.0, CLASSIFIER_PLUGIN, &request).await
    }

    async fn create_collections(&mut self, names: Vec<String>) -> MimirResult<usize> {
        Ok(create_collections(self.0, &names).await?)
    }

    async fn reprocess(&mut self, item_ids: Vec<String>) -> MimirResult<usize> {
        Ok(reprocess_items(self.0, &item_ids).await?)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ApplyReport {
    pub tags: usize,
    pub collections: usize,
    pub reprocessed: usize,
    pub notices: Vec<String>,
}

impl ApplyReport {
    #[must_use]
    pub fn summary(&self) -> String {
        let parts: Vec<_> = [
            (self.tags, "tag", "updated"),
            (self.collections, "collection", "created"),
            (self.reprocessed, "item", "queued"),
        ]
        .into_iter()
        .filter(|(count, ..)| *count > 0)
        .map(|(count, noun, change)| format!("{} {change}", counted(count, noun)))
        .collect();
        if parts.is_empty() {
            return "Everything was already in place".to_string();
        }
        format!("Applied: {}", parts.join(", "))
    }
}

#[must_use]
pub fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

pub async fn apply_proposal(
    accepted: &GardenProposal,
    reprocesses: bool,
    target: &mut impl GardenTarget,
) -> MimirResult<ApplyReport> {
    let mut report = ApplyReport::default();
    if accepted.changes_tags() {
        let mut taxonomy = target.taxonomy().await?.settings;
        accepted.merge_tags_into(&mut taxonomy);
        let classifier = target
            .update_classifier(taxonomy_request(&taxonomy))
            .await?;
        report.tags = accepted.new_tags.len() + accepted.improved_tags.len();
        if !classifier.enabled {
            report.notices.push(
                "The System 1 classifier is off, so the tags wait until you turn it on".to_string(),
            );
        }
    }

    if !accepted.new_collections.is_empty() {
        let names = accepted
            .new_collections
            .iter()
            .map(|collection| collection.name.clone());
        report.collections = target.create_collections(names.collect()).await?;
    }

    let item_ids = accepted.matching_item_ids();
    if reprocesses && !item_ids.is_empty() {
        report.reprocessed = target.reprocess(item_ids).await?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_suggestions_are_merged_and_empty_lists_may_be_objects() {
        let described = |name: &str, ids: Value| {
            json!({
                "name": name,
                "true_description": format!("about {name}"),
                "false_description": format!("not about {name}"),
                "reason": "often seen",
                "matching_item_ids": ids,
            })
        };
        let proposal: GardenProposal = serde_json::from_value(json!({
            "analyzed_count": 3,
            "untagged_count": 2,
            "model": "thinker",
            "new_tags": [described("tea", json!(["a", "b"])), described("jazz", json!({}))],
            "improved_tags": [described("rust", Value::Null)],
            "new_collections": [{ "name": "Kitchen", "matching_item_ids": ["b", "c"] }],
        }))
        .unwrap();
        assert_eq!(proposal.matching_item_ids(), ["a", "b", "c"]);

        let mut selection = GardenSelection::all(&proposal);
        assert_eq!(selection.accepted(&proposal), proposal);
        selection.toggle(Suggestion::NewTag(1));
        selection.toggle(Suggestion::NewCollection(0));
        let accepted = selection.accepted(&proposal);
        assert_eq!(accepted.matching_item_ids(), ["a", "b"]);

        let mut settings = AiClassifierSettings {
            tags: vec!["rust".into(), "ai".into()],
            tag_descriptions: [("ai".to_string(), TagDescription::default())].into(),
            ..AiClassifierSettings::default()
        };
        accepted.merge_tags_into(&mut settings);
        accepted.merge_tags_into(&mut settings);
        assert_eq!(settings.tags, ["rust", "ai", "tea"]);
        let described: Vec<_> = settings
            .tag_descriptions
            .iter()
            .map(|(tag, description)| (tag.as_str(), description.true_description.as_str()))
            .collect();
        assert_eq!(
            described,
            [("ai", ""), ("rust", "about rust"), ("tea", "about tea")]
        );

        for suggestion in proposal.suggestions() {
            if selection.contains(suggestion) {
                selection.toggle(suggestion);
            }
        }
        assert!(selection.accepted(&proposal).is_empty());
        let empty = json!({
            "analyzed_count": 0,
            "untagged_count": 0,
            "model": "thinker",
            "new_tags": {},
            "improved_tags": [],
        });
        let empty: GardenProposal = serde_json::from_value(empty).unwrap();
        assert!(empty.is_empty() && empty.suggestions().is_empty());
    }
}
