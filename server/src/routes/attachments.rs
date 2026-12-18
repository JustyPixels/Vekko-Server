use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use serde::Deserialize;
use sqlx::FromRow;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;
use vox_protocol::{AttachmentDto, Permissions, new_id};

use crate::{
    attachments::{
        AttachmentScanner, NoOpScanner, compute_sha256_hex, detect_and_validate_mime,
        is_inline_image_mime, is_inline_media_mime, sanitize_filename, storage_path,
    },
    auth::extractor::AuthenticatedUser,
    error::AppError,
    routes::messages::authorize_channel,
    state::ServerState,
};

#[derive(Debug, Deserialize)]
pub struct DownloadAttachmentQuery {
    pub inline: Option<bool>,
}

#[derive(Debug, FromRow)]
pub(crate) struct AttachmentRow {
    pub id: Uuid,
    pub message_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub uploader_id: Uuid,
    pub storage_key: String,
    pub original_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub sha256_hex: String,
    pub created_at: time::OffsetDateTime,
}

impl From<AttachmentRow> for AttachmentDto {
    fn from(r: AttachmentRow) -> Self {
        let is_inline_image = is_inline_image_mime(&r.mime_type);
        Self {
            id: r.id,
            message_id: r.message_id,
            uploader_id: r.uploader_id,
            original_name: r.original_name,
            mime_type: r.mime_type,
            size_bytes: r.size_bytes,
            sha256_hex: r.sha256_hex,
            is_inline_image,
            created_at: r
                .created_at
                .format(&Rfc3339)
                .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z")),
        }
    }
}

pub async fn upload_attachment(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<AttachmentDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    if let Err(retry_after) = state
        .rate_limiter
        .check(&format!("upload:{}", user.user_id), 20, 60)
    {
        return Err(AppError::RateLimited {
            retry_after_secs: retry_after.max(1),
        });
    }

    let mut channel_id: Option<Uuid> = None;
    let mut file_name: Option<String> = None;
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Invalid multipart payload: {e}")))?
    {
        let name = field.name().unwrap_or_default().to_string();
        if name == "channel_id" {
            let txt = field
                .text()
                .await
                .map_err(|e| AppError::BadRequest(format!("Invalid channel_id field: {e}")))?;
            channel_id = Some(
                Uuid::parse_str(txt.trim())
                    .map_err(|_| AppError::Validation(String::from("Invalid channel_id UUID.")))?,
            );
        } else if name == "file" {
            if let Some(raw_name) = field.file_name() {
                file_name = Some(sanitize_filename(raw_name));
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|e| AppError::BadRequest(format!("Failed reading uploaded file: {e}")))?;
            if bytes.len() as u64 > state.config.attachments.max_upload_bytes {
                return Err(AppError::PayloadTooLarge(format!(
                    "File exceeds maximum allowed size of {} bytes.",
                    state.config.attachments.max_upload_bytes
                )));
            }
            file_bytes = Some(bytes.to_vec());
        }
    }

    let channel_id = channel_id
        .ok_or_else(|| AppError::Validation(String::from("channel_id field is required.")))?;
    let bytes =
        file_bytes.ok_or_else(|| AppError::Validation(String::from("file field is required.")))?;
    let original_name = file_name.unwrap_or_else(|| String::from("attachment"));

    let _ = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::SEND_MESSAGES.union(Permissions::ATTACH_FILES)),
        true,
    )
    .await?;

    let (mime_type, _is_inline) = detect_and_validate_mime(
        &bytes,
        &original_name,
        state.config.attachments.allow_executables,
    )?;

    NoOpScanner.scan(&bytes).map_err(|reason| {
        AppError::UnsupportedMediaType(format!("Scanner rejected file: {reason}"))
    })?;

    let attachment_id = new_id();
    let storage_key = format!("{attachment_id}.bin");
    let dest_path = storage_path(&state.config.attachments.storage_dir, &storage_key)?;
    let sha256_hex = compute_sha256_hex(&bytes);
    let size_bytes = i64::try_from(bytes.len())
        .map_err(|_| AppError::PayloadTooLarge(String::from("File too large.")))?;

    tokio::fs::create_dir_all(&state.config.attachments.storage_dir)
        .await
        .map_err(|e| AppError::Internal(format!("Failed creating attachments directory: {e}")))?;

    tokio::fs::write(&dest_path, &bytes)
        .await
        .map_err(|e| AppError::Internal(format!("Failed storing uploaded attachment: {e}")))?;

    let row: AttachmentRow = sqlx::query_as(
        "INSERT INTO attachments (id, message_id, channel_id, uploader_id, storage_key, original_name, mime_type, size_bytes, sha256_hex)
         VALUES ($1, NULL, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, message_id, channel_id, uploader_id, storage_key, original_name, mime_type, size_bytes, sha256_hex, created_at",
    )
    .bind(attachment_id)
    .bind(channel_id)
    .bind(user.user_id)
    .bind(&storage_key)
    .bind(&original_name)
    .bind(&mime_type)
    .bind(size_bytes)
    .bind(&sha256_hex)
    .fetch_one(pool)
    .await?;

    Ok((StatusCode::CREATED, Json(row.into())))
}

pub async fn download_attachment(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(attachment_id): Path<Uuid>,
    Query(query): Query<DownloadAttachmentQuery>,
) -> Result<Response, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let row: AttachmentRow = sqlx::query_as(
        "SELECT id, message_id, channel_id, uploader_id, storage_key, original_name, mime_type, size_bytes, sha256_hex, created_at
         FROM attachments
         WHERE id = $1",
    )
    .bind(attachment_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    if let Some(ch_id) = row.channel_id {
        let _ = authorize_channel(
            pool,
            ch_id,
            user.user_id,
            Some(Permissions::READ_MESSAGE_HISTORY),
            false,
        )
        .await?;
    } else if row.uploader_id != user.user_id {
        return Err(AppError::Forbidden(String::from(
            "You do not have permission to access this attachment.",
        )));
    }

    let path = storage_path(&state.config.attachments.storage_dir, &row.storage_key)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;

    let safe_name = sanitize_filename(&row.original_name);
    let inline_allowed = query.inline.unwrap_or(false) && is_inline_media_mime(&row.mime_type);
    let disposition = if inline_allowed {
        format!("inline; filename=\"{safe_name}\"")
    } else {
        format!("attachment; filename=\"{safe_name}\"")
    };

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&row.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&disposition)
            .unwrap_or_else(|_| HeaderValue::from_static("attachment")),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );

    let mut resp = Response::new(Body::from(bytes));
    *resp.headers_mut() = headers;
    Ok(resp)
}
