use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use mimir_core::{CollectionPatch, NewCollection, new_id};
use mimir_protocol::{
    AddCollectionItemRequest, CollectionKind, CollectionSummary, CreateCollectionRequest,
    PatchField, UpdateCollectionRequest,
};

use crate::auth::AuthenticatedActor;
use crate::error::ApiError;
use crate::state::AppState;
use crate::time::now_ms;

pub async fn list(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
) -> Result<Json<Vec<CollectionSummary>>, ApiError> {
    Ok(Json(state.collections.list_collections(&actor.id).await?))
}

pub async fn create(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    body: Result<Json<CreateCollectionRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<CollectionSummary>), ApiError> {
    let Json(body) = body?;
    let name = validate_name(&body.name)?;
    let query = normalize_query(body.query);
    validate_kind_query(body.kind, query.as_deref())?;

    let created = state
        .collections
        .create_collection(NewCollection {
            id: new_id(),
            owner_id: actor.id,
            name,
            kind: body.kind,
            query,
            visibility: body.visibility,
            created_at: now_ms(),
        })
        .await?;

    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn update(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    body: Result<Json<UpdateCollectionRequest>, JsonRejection>,
) -> Result<Json<CollectionSummary>, ApiError> {
    let Json(body) = body?;
    let Some(existing) = state.collections.get_collection(&actor.id, &id).await? else {
        return Err(ApiError::not_found(format!("collection {id}")));
    };

    let name = body.name.as_deref().map(validate_name).transpose()?;
    let query = match body.query {
        PatchField::Missing => PatchField::Missing,
        PatchField::Null => PatchField::Null,
        PatchField::Value(q) => {
            normalize_query(Some(q)).map_or(PatchField::Null, PatchField::Value)
        }
    };

    let effective_query = match &query {
        PatchField::Missing => existing.query.as_deref(),
        PatchField::Null => None,
        PatchField::Value(q) => Some(q.as_str()),
    };
    validate_kind_query(existing.kind, effective_query)?;

    let updated = state
        .collections
        .update_collection(
            &actor.id,
            &id,
            CollectionPatch {
                name,
                query,
                visibility: body.visibility,
                updated_at: now_ms(),
            },
        )
        .await?;

    Ok(Json(updated))
}

pub async fn remove(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if state.collections.delete_collection(&actor.id, &id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!("collection {id}")))
    }
}

pub async fn add_item(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path(id): Path<String>,
    body: Result<Json<AddCollectionItemRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(body) = body?;
    state
        .collections
        .add_item_to_collection(&actor.id, &id, &body.item_id, now_ms())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_item(
    State(state): State<AppState>,
    AuthenticatedActor(actor): AuthenticatedActor,
    Path((id, item_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    if state
        .collections
        .remove_item_from_collection(&actor.id, &id, &item_id)
        .await?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!(
            "item {item_id} is not in collection {id}"
        )))
    }
}

fn validate_name(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApiError::bad_request("collection name must not be empty"));
    }
    Ok(trimmed.to_string())
}

fn normalize_query(query: Option<String>) -> Option<String> {
    query
        .map(|q| q.trim().to_string())
        .filter(|q| !q.is_empty())
}

fn validate_kind_query(kind: CollectionKind, query: Option<&str>) -> Result<(), ApiError> {
    match (kind, query) {
        (CollectionKind::Smart, None) => Err(ApiError::bad_request(
            "smart collections require a non-empty query",
        )),
        (CollectionKind::Manual, Some(_)) => Err(ApiError::bad_request(
            "manual collections cannot have a query",
        )),
        _ => Ok(()),
    }
}
