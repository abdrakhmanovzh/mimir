use mimir_protocol::{ItemSummary, PatchField, UpdateItemRequest};

use crate::capture::non_blank;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub note: String,
}

impl From<&ItemSummary> for Details {
    fn from(item: &ItemSummary) -> Self {
        Self {
            title: item.user_title.clone().unwrap_or_default(),
            note: item.user_note.clone().unwrap_or_default(),
        }
    }
}

impl Details {
    #[must_use]
    pub fn changes_to(&self, edited: &Self) -> Option<UpdateItemRequest> {
        (self != edited).then(|| UpdateItemRequest {
            user_title: edited_text(&self.title, &edited.title),
            user_note: edited_text(&self.note, &edited.note),
            ..UpdateItemRequest::default()
        })
    }
}

fn edited_text(current: &str, edited: &str) -> PatchField<String> {
    if edited == current {
        PatchField::Missing
    } else {
        non_blank(edited).map_or(PatchField::Null, PatchField::Value)
    }
}

#[must_use]
pub fn add_tags(item: &ItemSummary, tags: &[String]) -> Option<UpdateItemRequest> {
    let mut user_tags = item.user_tags.clone();
    for tag in tags {
        if !user_tags.contains(tag) {
            user_tags.push(tag.clone());
        }
    }
    let mut removed_tags = item.removed_tags.clone();
    removed_tags.retain(|tag| !tags.contains(tag));
    tag_changes(item, user_tags, removed_tags)
}

#[must_use]
pub fn remove_tag(item: &ItemSummary, tag: &str) -> Option<UpdateItemRequest> {
    let mut user_tags = item.user_tags.clone();
    user_tags.retain(|kept| kept != tag);
    let mut removed_tags = item.removed_tags.clone();
    if !removed_tags.iter().any(|removed| removed == tag) {
        removed_tags.push(tag.to_string());
    }
    tag_changes(item, user_tags, removed_tags)
}

#[must_use]
pub fn retag(item: &ItemSummary, add: &[String], remove: &[String]) -> Option<UpdateItemRequest> {
    let mut user_tags = item.user_tags.clone();
    let mut removed_tags = item.removed_tags.clone();
    for tag in add {
        if !user_tags.contains(tag) {
            user_tags.push(tag.clone());
        }
        removed_tags.retain(|removed| removed != tag);
    }
    for tag in remove {
        user_tags.retain(|kept| kept != tag);
        if item.resolved_tags.contains(tag) && !removed_tags.contains(tag) {
            removed_tags.push(tag.clone());
        }
    }
    tag_changes(item, user_tags, removed_tags)
}

fn tag_changes(
    item: &ItemSummary,
    user_tags: Vec<String>,
    removed_tags: Vec<String>,
) -> Option<UpdateItemRequest> {
    let request = UpdateItemRequest {
        user_tags: (user_tags != item.user_tags).then_some(user_tags),
        removed_tags: (removed_tags != item.removed_tags).then_some(removed_tags),
        ..UpdateItemRequest::default()
    };
    (request != UpdateItemRequest::default()).then_some(request)
}

pub fn preview_tags(item: &mut ItemSummary, request: &UpdateItemRequest) {
    if let Some(user_tags) = &request.user_tags {
        item.user_tags.clone_from(user_tags);
    }
    if let Some(removed_tags) = &request.removed_tags {
        item.removed_tags.clone_from(removed_tags);
    }
    let mut resolved = item.user_tags.clone();
    for tag in item.resolved_tags.drain(..) {
        if !resolved.contains(&tag) && !item.removed_tags.contains(&tag) {
            resolved.push(tag);
        }
    }
    item.resolved_tags = resolved;
}
