use std::{
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use sqlx::FromRow;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;
use vox_protocol::{
    CommunityEmojiDto, GatewayServerEvent, Permissions, new_id,
    validation::validate_custom_emoji_name,
};

use crate::{
    attachments::{detect_and_validate_mime, is_inline_image_mime},
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::evaluate_community_permissions,
    state::ServerState,
};

const MAX_CUSTOM_EMOJI_BYTES: usize = 512 * 1024;
const MAX_EMOJIS_PER_COMMUNITY: i64 = 50;

#[derive(Debug, FromRow)]
struct EmojiRow {
    id: Uuid,
    community_id: Uuid,
    name: String,
    uploader_id: Uuid,
    mime_type: String,
    animated: bool,
    created_at: time::OffsetDateTime,
}

impl From<EmojiRow> for CommunityEmojiDto {
    fn from(r: EmojiRow) -> Self {
        Self {
            id: r.id,
            community_id: r.community_id,
            name: r.name,
            uploader_id: r.uploader_id,
            mime_type: r.mime_type,
            animated: r.animated,
            created_at: r
                .created_at
                .format(&Rfc3339)
                .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z")),
        }
    }
}

fn emoji_storage_path(base_dir: &FsPath, storage_key: &str) -> Result<PathBuf, AppError> {
    if storage_key.is_empty()
        || storage_key.contains("..")
        || storage_key.contains('/')
        || storage_key.contains('\\')
    {
        return Err(AppError::BadRequest(String::from(
            "Invalid emoji storage key.",
        )));
    }
    Ok(base_dir.join("emojis").join(storage_key))
}

async fn broadcast_community_emojis(state: &ServerState, community_id: Uuid) {
    let Some(pool) = state.db.as_ref() else {
        return;
    };
    let member_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM community_members WHERE community_id = $1")
            .bind(community_id)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    if !member_ids.is_empty() {
        state
            .gateway
            .publish_to_users(
                &member_ids,
                GatewayServerEvent::CommunityEmojisUpdate { community_id },
            )
            .await;
    }
}

pub async fn list_community_emojis(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<Vec<CommunityEmojiDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    evaluate_community_permissions(pool, community_id, user.user_id).await?;

    let rows = sqlx::query_as::<_, EmojiRow>(
        "SELECT id, community_id, name, uploader_id, mime_type, animated, created_at
         FROM community_emojis
         WHERE community_id = $1
         ORDER BY LOWER(name) ASC",
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    Ok(Json(
        rows.into_iter().map(CommunityEmojiDto::from).collect(),
    ))
}

pub async fn upload_community_emoji(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<CommunityEmojiDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    if let Err(retry_after) =
        state
            .rate_limiter
            .check(&format!("emoji_upload:{}", user.user_id), 20, 60)
    {
        return Err(AppError::RateLimited {
            retry_after_secs: retry_after.max(1),
        });
    }

    let perms = evaluate_community_permissions(pool, community_id, user.user_id).await?;
    if !perms.contains(Permissions::MANAGE_EMOJIS) && !perms.contains(Permissions::MANAGE_SERVER) {
        return Err(AppError::Forbidden(String::from(
            "MANAGE_EMOJIS or MANAGE_SERVER permission is required.",
        )));
    }

    let existing_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM community_emojis WHERE community_id = $1")
            .bind(community_id)
            .fetch_one(pool)
            .await?;

    if existing_count >= MAX_EMOJIS_PER_COMMUNITY {
        return Err(AppError::Validation(format!(
            "Communities may have at most {MAX_EMOJIS_PER_COMMUNITY} custom emojis."
        )));
    }

    let mut raw_name: Option<String> = None;
    let mut file_name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Invalid multipart payload: {e}")))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name == "name" {
            let text = field
                .text()
                .await
                .map_err(|e| AppError::BadRequest(format!("Invalid emoji name field: {e}")))?;
            raw_name = Some(text);
        } else if field_name == "file" {
            if let Some(orig) = field.file_name() {
                file_name = Some(orig.to_string());
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|e| AppError::BadRequest(format!("Failed reading emoji bytes: {e}")))?;
            if bytes.len() > MAX_CUSTOM_EMOJI_BYTES {
                return Err(AppError::PayloadTooLarge(String::from(
                    "Custom emoji image must be 512 KB or smaller.",
                )));
            }
            file_bytes = Some(bytes.to_vec());
        }
    }

    let name = validate_custom_emoji_name(
        raw_name
            .as_deref()
            .ok_or_else(|| AppError::Validation(String::from("Emoji name is required.")))?,
    )
    .map_err(|e| AppError::Validation(e.to_string()))?;

    let bytes = file_bytes
        .ok_or_else(|| AppError::Validation(String::from("Emoji image file is required.")))?;
    let orig_name = file_name.unwrap_or_else(|| format!("{name}.png"));
    let (mime_type, _) = detect_and_validate_mime(&bytes, &orig_name, false)?;
    if !is_inline_image_mime(&mime_type) {
        return Err(AppError::UnsupportedMediaType(String::from(
            "Custom emoji must be PNG, JPEG, WebP, or GIF.",
        )));
    }

    let duplicate: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community_emojis WHERE community_id = $1 AND LOWER(name) = $2)",
    )
    .bind(community_id)
    .bind(&name)
    .fetch_one(pool)
    .await?;

    if duplicate {
        return Err(AppError::Conflict(format!(
            "An emoji named :{name}: already exists in this community."
        )));
    }

    let emoji_id = new_id();
    let ext = match mime_type.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "bin",
    };
    let storage_key = format!("{emoji_id}.{ext}");
    let dest_dir = PathBuf::from(&state.config.attachments.storage_dir).join("emojis");
    tokio::fs::create_dir_all(&dest_dir)
        .await
        .map_err(|e| AppError::Internal(format!("Failed creating emojis directory: {e}")))?;

    let dest_path = emoji_storage_path(&state.config.attachments.storage_dir, &storage_key)?;
    tokio::fs::write(&dest_path, &bytes)
        .await
        .map_err(|e| AppError::Internal(format!("Failed writing emoji file: {e}")))?;

    let animated = mime_type == "image/gif";
    let row = sqlx::query_as::<_, EmojiRow>(
        "INSERT INTO community_emojis (id, community_id, name, uploader_id, storage_key, mime_type, animated)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING id, community_id, name, uploader_id, mime_type, animated, created_at",
    )
    .bind(emoji_id)
    .bind(community_id)
    .bind(&name)
    .bind(user.user_id)
    .bind(&storage_key)
    .bind(&mime_type)
    .bind(animated)
    .fetch_one(pool)
    .await?;

    broadcast_community_emojis(&state, community_id).await;

    Ok((StatusCode::CREATED, Json(CommunityEmojiDto::from(row))))
}

pub async fn delete_community_emoji(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((community_id, emoji_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let perms = evaluate_community_permissions(pool, community_id, user.user_id).await?;
    if !perms.contains(Permissions::MANAGE_EMOJIS) && !perms.contains(Permissions::MANAGE_SERVER) {
        return Err(AppError::Forbidden(String::from(
            "MANAGE_EMOJIS or MANAGE_SERVER permission is required.",
        )));
    }

    let storage_key: Option<String> = sqlx::query_scalar(
        "DELETE FROM community_emojis
         WHERE id = $1 AND community_id = $2
         RETURNING storage_key",
    )
    .bind(emoji_id)
    .bind(community_id)
    .fetch_optional(pool)
    .await?;

    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };

    if let Ok(path) = emoji_storage_path(&state.config.attachments.storage_dir, &storage_key) {
        let _ = tokio::fs::remove_file(path).await;
    }

    broadcast_community_emojis(&state, community_id).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_emoji_image(
    State(state): State<Arc<ServerState>>,
    _user: AuthenticatedUser,
    Path(emoji_id): Path<Uuid>,
) -> Result<Response, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let row: Option<(String, String)> =
        sqlx::query_as("SELECT storage_key, mime_type FROM community_emojis WHERE id = $1")
            .bind(emoji_id)
            .fetch_optional(pool)
            .await?;

    let Some((storage_key, mime_type)) = row else {
        return Err(AppError::NotFound);
    };

    let path = emoji_storage_path(&state.config.attachments.storage_dir, &storage_key)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;

    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    if let Ok(val) = HeaderValue::from_str(&mime_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, val);
    }
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    Ok(response)
}
