use axum::Json;
use axum::extract::{FromRequest, Multipart, Path, Query, RawQuery, Request, State};
use axum::http::{StatusCode, header};
use bytes::Bytes;
use mimir_core::{CoreError, DeleteMode, ItemPatch, NewBlob, NewItem, new_id, normalize_tags};
use mimir_plugin_rt::{IngestDraft, PluginError};
use mimir_protocol::{
    BlobRole, BlobSummary, CreateItemRequest, FilterTerm, ItemDetail, ItemStatus, ItemSummary,
    Page, PatchField, ReprocessRequest, SearchFilter, SearchQuery, ServerEvent, UpdateItemRequest,
    Visibility, parse_search_query,
};
use mimir_storage::{sha256_hex, storage_key_for_sha};
use serde::Deserialize;

use crate::auth::AuthenticatedActor;
use crate::error::ApiError;
use crate::pipeline::{enqueue_stage, first_stage};
use crate::routes::optional_json;
use crate::state::AppState;
use crate::time::now_ms;

const DEFAULT_MIME: &str = "application/octet-stream";

struct UploadedFile {
    filename: Option<String>,
    mime_type: String,
    bytes: Bytes,
}

struct CaptureInput {
    request: CreateItemRequest,
    files: Vec<UploadedFile>,
}

pub async fn create(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    request: Request,
) -> Result<(StatusCode, Json<ItemDetail>), ApiError> {
    let input = read_capture_input(&state, request).await?;
    let registry = state.registry();

    let draft = registry
        .run_ingest_before(IngestDraft {
            owner_id: actor.id.clone(),
            source_url: clean_text(input.request.source_url),
            raw_text: clean_text(input.request.raw_text),
            user_note: clean_text(input.request.user_note),
            user_tags: input.request.user_tags,
            visibility: input.request.visibility,
        })
        .await
        .map_err(ingest_error)?;

    let source_url = clean_text(draft.source_url);
    let raw_text = clean_text(draft.raw_text);
    if source_url.is_none() && raw_text.is_none() && input.files.is_empty() {
        return Err(ApiError::bad_request(
            "capture must include source_url, raw_text, or at least one file",
        ));
    }
    if let Some(url) = source_url.as_deref() {
        url::Url::parse(url)
            .map_err(|e| ApiError::bad_request(format!("invalid source_url: {e}")))?;
    }

    let now = now_ms();
    let user_note = clean_text(draft.user_note);
    if let Some(url) = source_url.as_deref()
        && input.files.is_empty()
        && let Some(existing) = state
            .items
            .find_active_by_source_url(&actor.id, url)
            .await?
    {
        let merged = merge_capture(
            &state,
            &actor.id,
            existing,
            user_note,
            &draft.user_tags,
            now,
        )
        .await?;
        return Ok((StatusCode::OK, Json(merged)));
    }

    let item = state
        .items
        .create_item(NewItem {
            id: new_id(),
            owner_id: actor.id.clone(),
            source_url,
            raw_text,
            user_note,
            user_tags: draft.user_tags,
            visibility: draft.visibility,
            created_at: now,
        })
        .await?;

    match persist_capture(&state, &actor.id, item, input.files, now).await {
        Ok(detail) => {
            state.events.publish(
                &actor.id,
                ServerEvent::ItemCreated {
                    item_id: detail.summary.id.clone(),
                    status: detail.summary.status,
                },
            );
            state.worker_notify.notify_one();
            Ok((StatusCode::CREATED, Json(detail)))
        }
        Err((item_id, err)) => {
            if let Err(cleanup) = state
                .items
                .delete_item(&actor.id, &item_id, DeleteMode::Hard, now)
                .await
            {
                tracing::error!(item = %item_id, error = %cleanup, "failed to roll back item");
            }
            Err(err.into())
        }
    }
}

async fn merge_capture(
    state: &AppState,
    owner_id: &str,
    existing: ItemSummary,
    note: Option<String>,
    tags: &[String],
    now: i64,
) -> Result<ItemDetail, ApiError> {
    let user_tags = normalize_tags(&[existing.user_tags.as_slice(), tags].concat());
    let patch = ItemPatch {
        user_note: merge_note(existing.user_note, note),
        user_tags: (user_tags != existing.user_tags).then_some(user_tags),
        updated_at: now,
        ..ItemPatch::default()
    };
    apply_user_patch(state, owner_id, &existing.id, patch).await?;
    load_detail(state, owner_id, &existing.id).await
}

fn merge_note(existing: Option<String>, added: Option<String>) -> PatchField<String> {
    match (clean_text(existing), added) {
        (_, None) => PatchField::Missing,
        (Some(existing), Some(added)) if existing.contains(added.trim()) => PatchField::Missing,
        (Some(existing), Some(added)) => PatchField::Value(format!("{existing}\n\n{added}")),
        (None, Some(added)) => PatchField::Value(added),
    }
}

async fn persist_capture(
    state: &AppState,
    owner_id: &str,
    item: ItemSummary,
    files: Vec<UploadedFile>,
    now: i64,
) -> Result<ItemDetail, (String, CoreError)> {
    let item_id = item.id.clone();
    let wrap = |err: CoreError| (item_id.clone(), err);

    let mut blobs = Vec::with_capacity(files.len());
    for file in files {
        blobs.push(
            store_blob(state, owner_id, &item_id, file, now)
                .await
                .map_err(wrap)?,
        );
    }

    let summary = start_pipeline(state, owner_id, item, now)
        .await
        .map_err(wrap)?;

    Ok(ItemDetail {
        summary,
        blobs,
        enrichments: Vec::new(),
    })
}

async fn start_pipeline(
    state: &AppState,
    owner_id: &str,
    item: ItemSummary,
    now: i64,
) -> Result<ItemSummary, CoreError> {
    if let Some(first) = first_stage(&state.registry(), None) {
        enqueue_stage(state, owner_id, &item.id, first, None, now).await?;
        return Ok(item);
    }
    state
        .items
        .update_item(
            owner_id,
            &item.id,
            ItemPatch {
                status: Some(ItemStatus::Ready),
                updated_at: now,
                ..ItemPatch::default()
            },
        )
        .await
}

async fn store_blob(
    state: &AppState,
    owner_id: &str,
    item_id: &str,
    file: UploadedFile,
    now: i64,
) -> Result<BlobSummary, CoreError> {
    let byte_size = file.bytes.len() as u64;
    let sha256 = sha256_hex(&file.bytes);
    let existing_key = state.items.find_blob_by_sha(owner_id, &sha256).await?;

    let storage_key = match existing_key {
        Some(key) if state.blobs.exists(&key).await? => key,
        _ => {
            let key = storage_key_for_sha(&sha256);
            state.blobs.put(&key, file.bytes).await?;
            key
        }
    };

    let stored = state
        .items
        .create_blob_meta(NewBlob {
            id: new_id(),
            owner_id: owner_id.to_string(),
            item_id: item_id.to_string(),
            role: BlobRole::Original,
            mime_type: file.mime_type,
            byte_size,
            sha256,
            filename: file.filename,
            width: None,
            height: None,
            storage_key,
            created_at: now,
        })
        .await?;

    Ok(stored.summary)
}

async fn read_capture_input(state: &AppState, request: Request) -> Result<CaptureInput, ApiError> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if content_type.starts_with("multipart/form-data") {
        let multipart = Multipart::from_request(request, state).await?;
        read_multipart(multipart, state.max_upload_bytes).await
    } else {
        let Json(body) = Json::<CreateItemRequest>::from_request(request, state).await?;
        Ok(CaptureInput {
            request: body,
            files: Vec::new(),
        })
    }
}

async fn read_multipart(
    mut multipart: Multipart,
    max_bytes: usize,
) -> Result<CaptureInput, ApiError> {
    let mut request = CreateItemRequest::default();
    let mut extra_tags: Vec<String> = Vec::new();
    let mut overrides: Vec<(String, String)> = Vec::new();
    let mut files = Vec::new();
    let mut total_bytes: usize = 0;

    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or_default().to_string();
        let filename = field.file_name().map(str::to_string);

        if filename.is_some() || name == "file" || name == "files" {
            let mime_type = field
                .content_type()
                .map_or_else(|| DEFAULT_MIME.to_string(), str::to_string);
            let bytes = field.bytes().await?;
            if bytes.is_empty() && filename.as_deref().is_none_or(str::is_empty) {
                continue;
            }
            total_bytes = total_bytes.saturating_add(bytes.len());
            if total_bytes > max_bytes {
                return Err(ApiError::payload_too_large(format!(
                    "uploaded files exceed the {max_bytes} byte limit"
                )));
            }
            files.push(UploadedFile {
                filename: filename.filter(|f| !f.is_empty()),
                mime_type,
                bytes,
            });
            continue;
        }

        let text = field.text().await?;
        match name.as_str() {
            "metadata" => {
                request = serde_json::from_str(&text)
                    .map_err(|e| ApiError::bad_request(format!("invalid metadata json: {e}")))?;
            }
            "user_tags" => extra_tags.extend(parse_tag_field(&text)?),
            "source_url" | "raw_text" | "user_note" | "visibility" => {
                overrides.push((name, text));
            }
            other => {
                return Err(ApiError::bad_request(format!(
                    "unknown multipart field: {other}"
                )));
            }
        }
    }

    for (name, value) in overrides {
        match name.as_str() {
            "source_url" => request.source_url = Some(value),
            "raw_text" => request.raw_text = Some(value),
            "user_note" => request.user_note = Some(value),
            _ => {
                request.visibility = Visibility::parse(value.trim())
                    .ok_or_else(|| ApiError::bad_request(format!("invalid visibility: {value}")))?;
            }
        }
    }
    request.user_tags.extend(extra_tags);

    Ok(CaptureInput { request, files })
}

fn parse_tag_field(raw: &str) -> Result<Vec<String>, ApiError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        serde_json::from_str(trimmed)
            .map_err(|e| ApiError::bad_request(format!("invalid user_tags json: {e}")))
    } else if trimmed.is_empty() {
        Ok(Vec::new())
    } else {
        Ok(vec![trimmed.to_string()])
    }
}

fn clean_text(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

fn clean_override(field: PatchField<String>) -> PatchField<String> {
    match field {
        PatchField::Value(value) => match value.trim() {
            "" => PatchField::Null,
            trimmed => PatchField::Value(trimmed.to_string()),
        },
        other => other,
    }
}

fn ingest_error(err: PluginError) -> ApiError {
    match err {
        PluginError::Runtime { plugin, message } => ApiError::new(
            StatusCode::BAD_REQUEST,
            "ingest_rejected",
            format!("plugin {plugin} rejected the capture: {message}"),
        ),
        other => other.into(),
    }
}

#[derive(Debug, Default)]
struct ListParams {
    q: Option<String>,
    kind: Option<String>,
    tags: Vec<String>,
    collection: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
    deleted: Option<bool>,
}

fn parse_list_params(raw: Option<&str>) -> Result<ListParams, ApiError> {
    let mut params = ListParams::default();
    let Some(raw) = raw else {
        return Ok(params);
    };

    for (key, value) in url::form_urlencoded::parse(raw.as_bytes()) {
        let value = value.into_owned();
        match key.as_ref() {
            "q" => params.q = Some(value),
            "kind" => params.kind = Some(value),
            "tag" | "tag[]" => params.tags.push(value),
            "collection" => params.collection = Some(value),
            "cursor" => params.cursor = Some(value),
            "limit" => {
                let limit = value
                    .parse::<u32>()
                    .map_err(|_| ApiError::bad_request(format!("invalid limit: {value}")))?;
                params.limit = Some(limit);
            }
            "deleted" => {
                let deleted = value
                    .parse::<bool>()
                    .map_err(|_| ApiError::bad_request(format!("invalid deleted: {value}")))?;
                params.deleted = Some(deleted);
            }
            _ => {}
        }
    }

    Ok(params)
}

pub async fn list(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    RawQuery(raw): RawQuery,
) -> Result<Json<Page<ItemSummary>>, ApiError> {
    let params = parse_list_params(raw.as_deref())?;
    let mut query = params
        .q
        .as_deref()
        .map_or_else(SearchQuery::default, parse_search_query);

    if let Some(kind) = params
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        query.filters.push(FilterTerm {
            negated: false,
            filter: SearchFilter::Kind(kind.to_ascii_lowercase()),
        });
    }
    for tag in &params.tags {
        let tag = tag.trim();
        if !tag.is_empty() {
            query.filters.push(FilterTerm {
                negated: false,
                filter: SearchFilter::Tag(tag.to_ascii_lowercase()),
            });
        }
    }
    query.collection_id = params.collection.filter(|c| !c.is_empty());
    query.cursor = params.cursor.filter(|c| !c.is_empty());
    query.limit = params.limit;
    query.deleted = params.deleted.unwrap_or_default();

    let page = state.items.search(&actor.id, query).await?;
    Ok(Json(page))
}

pub async fn get_one(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
) -> Result<Json<ItemDetail>, ApiError> {
    load_detail(&state, &actor.id, &id).await.map(Json)
}

async fn load_detail(state: &AppState, owner_id: &str, id: &str) -> Result<ItemDetail, ApiError> {
    state
        .items
        .get_item(owner_id, id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("item {id}")))
}

pub async fn update(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    body: Result<Json<UpdateItemRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<ItemSummary>, ApiError> {
    let Json(body) = body?;
    let patch = ItemPatch {
        user_note: body.user_note,
        user_title: clean_override(body.user_title),
        user_category: clean_override(body.user_category),
        user_tags: body.user_tags,
        removed_tags: body.removed_tags.as_deref().map(normalize_tags),
        visibility: body.visibility,
        status: None,
        preview_blob_id: PatchField::Missing,
        updated_at: now_ms(),
    };
    apply_user_patch(&state, &actor.id, &id, patch)
        .await
        .map(Json)
}

async fn apply_user_patch(
    state: &AppState,
    owner_id: &str,
    id: &str,
    patch: ItemPatch,
) -> Result<ItemSummary, ApiError> {
    let now = patch.updated_at;
    let affects_resolved = !patch.user_title.is_missing()
        || !patch.user_category.is_missing()
        || patch.user_tags.is_some()
        || patch.removed_tags.is_some();

    let mut summary = state.items.update_item(owner_id, id, patch).await?;
    if affects_resolved {
        summary = state
            .items
            .recompute_resolved(id, state.registry().enabled_ids(), now)
            .await?;
    }

    state.events.publish(
        owner_id,
        ServerEvent::ItemUpdated {
            item_id: summary.id.clone(),
            status: summary.status,
        },
    );
    Ok(summary)
}

#[derive(Debug, Default, Deserialize)]
pub struct DeleteParams {
    #[serde(default)]
    hard: bool,
}

pub async fn remove(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    params: Result<Query<DeleteParams>, axum::extract::rejection::QueryRejection>,
) -> Result<StatusCode, ApiError> {
    let Query(params) = params.map_err(|e| ApiError::bad_request(e.body_text()))?;
    let mode = if params.hard {
        DeleteMode::Hard
    } else {
        DeleteMode::Soft
    };

    let deleted = state
        .items
        .delete_item(&actor.id, &id, mode, now_ms())
        .await?;
    if !deleted {
        return Err(ApiError::not_found(format!("item {id}")));
    }

    state.events.publish(
        &actor.id,
        ServerEvent::ItemDeleted {
            item_id: id.clone(),
        },
    );

    let registry = state.registry();
    let owner_id = actor.id;
    tokio::spawn(async move {
        for (plugin_id, err) in registry.run_deleted_hooks(&id, &owner_id).await {
            tracing::warn!(plugin = %plugin_id, item = %id, error = %err, "item.deleted hook failed");
        }
    });

    Ok(StatusCode::NO_CONTENT)
}

pub async fn restore(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
) -> Result<Json<ItemSummary>, ApiError> {
    let now = now_ms();
    let mut summary = state
        .items
        .restore_item(&actor.id, &id, now)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("item {id}")))?;

    if matches!(summary.status, ItemStatus::Pending | ItemStatus::Processing) {
        summary = start_pipeline(&state, &actor.id, summary, now).await?;
        state.worker_notify.notify_one();
    }

    state.events.publish(
        &actor.id,
        ServerEvent::ItemUpdated {
            item_id: summary.id.clone(),
            status: summary.status,
        },
    );
    Ok(Json(summary))
}

pub async fn reprocess(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<ItemSummary>), ApiError> {
    let request: ReprocessRequest = optional_json(&body, "reprocess request")?;

    if state.items.get_item(&actor.id, &id).await?.is_none() {
        return Err(ApiError::not_found(format!("item {id}")));
    }

    let registry = state.registry();
    let plugin_id = request.plugin_id.filter(|p| !p.is_empty());
    if let Some(pid) = plugin_id.as_deref()
        && !registry.enabled_ids().iter().any(|enabled| enabled == pid)
    {
        return Err(ApiError::not_found(format!("plugin {pid} is not enabled")));
    }

    let next = first_stage(&registry, plugin_id.as_deref());
    if let (Some(pid), None) = (plugin_id.as_deref(), next) {
        return Err(ApiError::bad_request(format!(
            "plugin {pid} does not declare any pipeline stage hooks"
        )));
    }

    let now = now_ms();
    state
        .items
        .delete_enrichments(&id, plugin_id.as_deref())
        .await?;
    state
        .jobs
        .cancel_queued_for_item(&id, plugin_id.as_deref())
        .await?;
    state
        .items
        .recompute_resolved(&id, registry.enabled_ids(), now)
        .await?;

    let status = if next.is_some() {
        ItemStatus::Pending
    } else {
        ItemStatus::Ready
    };

    let summary = state
        .items
        .update_item(
            &actor.id,
            &id,
            ItemPatch {
                status: Some(status),
                updated_at: now,
                ..ItemPatch::default()
            },
        )
        .await?;

    if let Some(stage) = next {
        enqueue_stage(&state, &actor.id, &id, stage, plugin_id, now).await?;
    }

    state.events.publish(
        &actor.id,
        ServerEvent::ItemUpdated {
            item_id: summary.id.clone(),
            status: summary.status,
        },
    );
    state.worker_notify.notify_one();

    Ok((StatusCode::ACCEPTED, Json(summary)))
}
