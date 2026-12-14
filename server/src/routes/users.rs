use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use uuid::Uuid;
use vox_protocol::{
    NotificationPreferencesDto, ProfileStyleDto, PublicUserProfile, UpdateProfileRequest,
    UserProfile, new_id,
    validation::{
        validate_bio, validate_display_name, validate_profile_style, validate_status,
        validate_user_tag, validate_username,
    },
};

use crate::{
    attachments::{detect_and_validate_mime, is_inline_image_mime, sanitize_filename},
    auth::extractor::AuthenticatedUser,
    error::AppError,
    state::ServerState,
};

const MAX_PROFILE_MEDIA_BYTES: usize = 8 * 1024 * 1024;

#[derive(sqlx::FromRow)]
pub struct UserRow {
    pub id: Uuid,
    pub email: String,
    pub username: String,
    pub tag: String,
    pub display_name: String,
    pub avatar_key: Option<String>,
    pub banner_key: Option<String>,
    pub bio: Option<String>,
    pub profile_style: serde_json::Value,
    pub email_verified: bool,
    pub status: String,
    pub custom_status: Option<String>,
    pub is_server_admin: bool,
}

impl From<UserRow> for UserProfile {
    fn from(row: UserRow) -> Self {
        let profile_style: ProfileStyleDto =
            serde_json::from_value(row.profile_style).unwrap_or_default();
        Self {
            id: row.id,
            email: row.email,
            username: row.username,
            tag: row.tag,
            display_name: row.display_name,
            avatar_key: row.avatar_key,
            banner_key: row.banner_key,
            bio: row.bio,
            profile_style,
            email_verified: row.email_verified,
            status: row.status,
            custom_status: row.custom_status,
            is_server_admin: row.is_server_admin,
        }
    }
}

#[derive(sqlx::FromRow)]
struct PublicUserRow {
    id: Uuid,
    username: String,
    tag: String,
    display_name: String,
    avatar_key: Option<String>,
    banner_key: Option<String>,
    bio: Option<String>,
    profile_style: serde_json::Value,
    custom_status: Option<String>,
}

pub async fn get_me(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
) -> Result<Json<UserProfile>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let row: UserRow = sqlx::query_as(
        r#"
        SELECT id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin
        FROM users
        WHERE id = $1
        "#,
    )
    .bind(auth.user_id)
    .fetch_one(pool)
    .await?;

    Ok(Json(row.into()))
}

pub async fn get_public_profile(
    State(state): State<Arc<ServerState>>,
    _auth: AuthenticatedUser,
    Path(user_id): Path<Uuid>,
) -> Result<Json<PublicUserProfile>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let row: PublicUserRow = sqlx::query_as(
        r#"
        SELECT id, username, tag, display_name, avatar_key, banner_key, bio, profile_style, custom_status
        FROM users
        WHERE id = $1
        "#,
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    let live_status = state.gateway.effective_status(row.id).await;
    let profile_style: ProfileStyleDto =
        serde_json::from_value(row.profile_style).unwrap_or_default();
    Ok(Json(PublicUserProfile {
        id: row.id,
        username: row.username,
        tag: row.tag,
        display_name: row.display_name,
        avatar_key: row.avatar_key,
        banner_key: row.banner_key,
        bio: row.bio,
        profile_style,
        status: live_status,
        custom_status: row.custom_status,
    }))
}

pub async fn update_me(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Json(payload): Json<UpdateProfileRequest>,
) -> Result<Json<UserProfile>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let username = match payload.username {
        Some(raw) => {
            Some(validate_username(&raw).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        None => None,
    };

    let tag = match payload.tag {
        Some(raw) => {
            Some(validate_user_tag(&raw).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        None => None,
    };

    let display_name = match payload.display_name {
        Some(raw) => {
            Some(validate_display_name(&raw).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        None => None,
    };

    let bio = match payload.bio {
        Some(raw) => Some(validate_bio(&raw).map_err(|e| AppError::Validation(e.to_string()))?),
        None => None,
    };

    let status = match payload.status {
        Some(raw) => Some(validate_status(&raw).map_err(|e| AppError::Validation(e.to_string()))?),
        None => None,
    };

    let custom_status = payload.custom_status.map(|s| {
        let trimmed = s.trim();
        trimmed.chars().take(128).collect::<String>()
    });

    let profile_style_json = match payload.profile_style {
        Some(raw) => {
            let validated =
                validate_profile_style(&raw).map_err(|e| AppError::Validation(e.to_string()))?;
            Some(
                serde_json::to_value(validated)
                    .map_err(|e| AppError::Internal(format!("Invalid profile_style: {e}")))?,
            )
        }
        None => None,
    };

    if username.is_some() || tag.is_some() {
        let (cur_username, cur_tag): (String, String) =
            sqlx::query_as("SELECT username, tag FROM users WHERE id = $1")
                .bind(auth.user_id)
                .fetch_one(pool)
                .await?;
        let next_username = username.as_deref().unwrap_or(&cur_username);
        let next_tag = tag.as_deref().unwrap_or(&cur_tag);
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM users
                WHERE LOWER(username) = LOWER($1) AND UPPER(tag) = UPPER($2) AND id <> $3
            )",
        )
        .bind(next_username)
        .bind(next_tag)
        .bind(auth.user_id)
        .fetch_one(pool)
        .await?;
        if taken {
            return Err(AppError::Conflict(String::from(
                "That Username#TAG combination is already taken.",
            )));
        }
    }

    let row: UserRow = sqlx::query_as(
        r#"
        UPDATE users
        SET
            username = COALESCE($2, username),
            tag = COALESCE($3, tag),
            display_name = COALESCE($4, display_name),
            bio = CASE WHEN $5 THEN $6 ELSE bio END,
            status = COALESCE($7, status),
            custom_status = CASE WHEN $8 THEN $9 ELSE custom_status END,
            profile_style = COALESCE($10, profile_style),
            updated_at = NOW()
        WHERE id = $1
        RETURNING id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin
        "#,
    )
    .bind(auth.user_id)
    .bind(username)
    .bind(tag)
    .bind(display_name)
    .bind(bio.is_some())
    .bind(bio.filter(|b| !b.is_empty()))
    .bind(status)
    .bind(custom_status.is_some())
    .bind(custom_status.filter(|s| !s.is_empty()))
    .bind(profile_style_json)
    .fetch_one(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) if db_err.is_unique_violation() => {
            AppError::Conflict(String::from("That Username#TAG combination is already taken."))
        }
        _ => AppError::Database(e),
    })?;

    state
        .gateway
        .set_user_presence(
            pool,
            auth.user_id,
            row.status.clone(),
            row.custom_status.clone(),
        )
        .await;

    Ok(Json(row.into()))
}

fn profile_media_path(state: &ServerState, key: &str) -> Result<std::path::PathBuf, AppError> {
    let Some(stem) = key.strip_suffix(".bin") else {
        return Err(AppError::BadRequest(String::from("Invalid media key.")));
    };
    if Uuid::parse_str(stem).is_err() || key.contains(['/', '\\']) {
        return Err(AppError::BadRequest(String::from("Invalid media key.")));
    }
    Ok(state
        .config
        .attachments
        .storage_dir
        .join("profiles")
        .join(key))
}

async fn upload_profile_media_inner(
    state: Arc<ServerState>,
    auth: AuthenticatedUser,
    mut multipart: Multipart,
    kind: &str,
) -> Result<Json<UserProfile>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    if let Err(retry_after) =
        state
            .rate_limiter
            .check(&format!("profile_media:{}", auth.user_id), 15, 60)
    {
        return Err(AppError::RateLimited {
            retry_after_secs: retry_after.max(1),
        });
    }

    let mut file_name = String::from("profile.png");
    let mut file_bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(format!("Invalid multipart payload: {e}")))?
    {
        if field.name().unwrap_or_default() == "file" {
            if let Some(raw_name) = field.file_name() {
                file_name = sanitize_filename(raw_name);
            }
            let bytes = field
                .bytes()
                .await
                .map_err(|e| AppError::BadRequest(format!("Failed reading uploaded file: {e}")))?;
            if bytes.len() > MAX_PROFILE_MEDIA_BYTES {
                return Err(AppError::PayloadTooLarge(String::from(
                    "Profile image exceeds maximum allowed size of 8 MiB.",
                )));
            }
            file_bytes = Some(bytes.to_vec());
        }
    }

    let bytes =
        file_bytes.ok_or_else(|| AppError::Validation(String::from("file field is required.")))?;
    let (mime, _) = detect_and_validate_mime(&bytes, &file_name, false)?;
    if !is_inline_image_mime(&mime) {
        return Err(AppError::UnsupportedMediaType(String::from(
            "Only PNG, JPEG, WebP, or GIF images are supported for avatars and banners.",
        )));
    }

    let key = format!("{}.bin", new_id());
    let profiles_dir = state.config.attachments.storage_dir.join("profiles");
    tokio::fs::create_dir_all(&profiles_dir)
        .await
        .map_err(|e| {
            AppError::Internal(format!("Failed creating profiles media directory: {e}"))
        })?;
    let dest = profile_media_path(&state, &key)?;
    tokio::fs::write(&dest, &bytes)
        .await
        .map_err(|e| AppError::Internal(format!("Failed storing profile media: {e}")))?;

    let old_key: Option<String> = if kind == "avatar" {
        sqlx::query_scalar("SELECT avatar_key FROM users WHERE id = $1")
            .bind(auth.user_id)
            .fetch_one(pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT banner_key FROM users WHERE id = $1")
            .bind(auth.user_id)
            .fetch_one(pool)
            .await?
    };

    let sql = if kind == "avatar" {
        "UPDATE users SET avatar_key = $2, updated_at = NOW() WHERE id = $1
         RETURNING id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin"
    } else {
        "UPDATE users SET banner_key = $2, updated_at = NOW() WHERE id = $1
         RETURNING id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin"
    };

    let row: UserRow = sqlx::query_as(sql)
        .bind(auth.user_id)
        .bind(&key)
        .fetch_one(pool)
        .await?;

    if let Some(old) = old_key
        && let Ok(old_path) = profile_media_path(&state, &old)
    {
        let _ = tokio::fs::remove_file(old_path).await;
    }

    Ok(Json(row.into()))
}

pub async fn upload_avatar(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    multipart: Multipart,
) -> Result<Json<UserProfile>, AppError> {
    upload_profile_media_inner(state, auth, multipart, "avatar").await
}

pub async fn upload_banner(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    multipart: Multipart,
) -> Result<Json<UserProfile>, AppError> {
    upload_profile_media_inner(state, auth, multipart, "banner").await
}

async fn delete_profile_media_inner(
    state: Arc<ServerState>,
    auth: AuthenticatedUser,
    kind: &str,
) -> Result<Json<UserProfile>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let old_key: Option<String> = if kind == "avatar" {
        sqlx::query_scalar("SELECT avatar_key FROM users WHERE id = $1")
            .bind(auth.user_id)
            .fetch_one(pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT banner_key FROM users WHERE id = $1")
            .bind(auth.user_id)
            .fetch_one(pool)
            .await?
    };

    let sql = if kind == "avatar" {
        "UPDATE users SET avatar_key = NULL, updated_at = NOW() WHERE id = $1
         RETURNING id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin"
    } else {
        "UPDATE users SET banner_key = NULL, updated_at = NOW() WHERE id = $1
         RETURNING id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin"
    };

    let row: UserRow = sqlx::query_as(sql)
        .bind(auth.user_id)
        .fetch_one(pool)
        .await?;

    if let Some(old) = old_key
        && let Ok(old_path) = profile_media_path(&state, &old)
    {
        let _ = tokio::fs::remove_file(old_path).await;
    }

    Ok(Json(row.into()))
}

pub async fn delete_avatar(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
) -> Result<Json<UserProfile>, AppError> {
    delete_profile_media_inner(state, auth, "avatar").await
}

pub async fn delete_banner(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
) -> Result<Json<UserProfile>, AppError> {
    delete_profile_media_inner(state, auth, "banner").await
}

pub async fn get_user_media(
    State(state): State<Arc<ServerState>>,
    _auth: AuthenticatedUser,
    Path((user_id, kind)): Path<(Uuid, String)>,
) -> Result<Response, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let key: Option<String> = match kind.as_str() {
        "avatar" => sqlx::query_scalar("SELECT avatar_key FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?
            .flatten(),
        "banner" => sqlx::query_scalar("SELECT banner_key FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?
            .flatten(),
        _ => {
            return Err(AppError::BadRequest(String::from(
                "Unsupported media kind.",
            )));
        }
    };

    let Some(key) = key else {
        return Err(AppError::NotFound);
    };

    let path = profile_media_path(&state, &key)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    let mime = infer::get(&bytes)
        .map(|k| k.mime_type())
        .filter(|m| is_inline_image_mime(m))
        .unwrap_or("application/octet-stream");

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(mime).unwrap_or_else(|_| HeaderValue::from_static("image/png")),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=300"),
    );

    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    *resp.headers_mut() = headers;
    Ok(resp)
}

pub(crate) async fn resolve_user_id_by_handle(
    pool: &sqlx::PgPool,
    raw: &str,
) -> Result<Uuid, AppError> {
    let trimmed = raw.trim().trim_start_matches('@');
    if trimmed.is_empty() {
        return Err(AppError::Validation(String::from("Username is required.")));
    }

    if let Some((uname, tag)) = trimmed.split_once('#') {
        let uname = uname.trim().to_ascii_lowercase();
        let tag = tag.trim().to_ascii_uppercase();
        if uname.is_empty() || tag.is_empty() {
            return Err(AppError::Validation(String::from(
                "Please enter a valid Username#TAG.",
            )));
        }
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM users WHERE LOWER(username) = $1 AND UPPER(tag) = $2",
        )
        .bind(&uname)
        .bind(&tag)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)
    } else {
        let uname = trimmed.to_ascii_lowercase();
        let matches: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE LOWER(username) = $1 LIMIT 2")
                .bind(&uname)
                .fetch_all(pool)
                .await?;
        match matches.as_slice() {
            [] => Err(AppError::NotFound),
            [id] => Ok(*id),
            _ => Err(AppError::Validation(String::from(
                "Multiple users share that username. Please specify Username#TAG.",
            ))),
        }
    }
}

#[derive(sqlx::FromRow)]
struct NotificationPrefsRow {
    desktop_notifications: bool,
    notification_sounds: bool,
    show_message_previews: bool,
    mentions_only: bool,
    muted_community_ids: Vec<Uuid>,
    muted_channel_ids: Vec<Uuid>,
}

impl From<NotificationPrefsRow> for NotificationPreferencesDto {
    fn from(r: NotificationPrefsRow) -> Self {
        Self {
            desktop_notifications: r.desktop_notifications,
            notification_sounds: r.notification_sounds,
            show_message_previews: r.show_message_previews,
            mentions_only: r.mentions_only,
            muted_community_ids: r.muted_community_ids,
            muted_channel_ids: r.muted_channel_ids,
        }
    }
}

pub async fn get_notification_preferences(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
) -> Result<Json<NotificationPreferencesDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let row: Option<NotificationPrefsRow> = sqlx::query_as(
        "SELECT desktop_notifications, notification_sounds, show_message_previews, mentions_only, muted_community_ids, muted_channel_ids
         FROM user_notification_preferences
         WHERE user_id = $1",
    )
    .bind(auth.user_id)
    .fetch_optional(pool)
    .await?;

    Ok(Json(row.map(Into::into).unwrap_or_default()))
}

pub async fn update_notification_preferences(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Json(payload): Json<NotificationPreferencesDto>,
) -> Result<Json<NotificationPreferencesDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    if payload.muted_community_ids.len() > 200 || payload.muted_channel_ids.len() > 500 {
        return Err(AppError::Validation(String::from(
            "Too many muted community or channel entries.",
        )));
    }

    let row: NotificationPrefsRow = sqlx::query_as(
        "INSERT INTO user_notification_preferences (
            user_id, desktop_notifications, notification_sounds, show_message_previews,
            mentions_only, muted_community_ids, muted_channel_ids, updated_at
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, NOW())
         ON CONFLICT (user_id) DO UPDATE SET
            desktop_notifications = EXCLUDED.desktop_notifications,
            notification_sounds = EXCLUDED.notification_sounds,
            show_message_previews = EXCLUDED.show_message_previews,
            mentions_only = EXCLUDED.mentions_only,
            muted_community_ids = EXCLUDED.muted_community_ids,
            muted_channel_ids = EXCLUDED.muted_channel_ids,
            updated_at = NOW()
         RETURNING desktop_notifications, notification_sounds, show_message_previews, mentions_only, muted_community_ids, muted_channel_ids",
    )
    .bind(auth.user_id)
    .bind(payload.desktop_notifications)
    .bind(payload.notification_sounds)
    .bind(payload.show_message_previews)
    .bind(payload.mentions_only)
    .bind(&payload.muted_community_ids)
    .bind(&payload.muted_channel_ids)
    .fetch_one(pool)
    .await?;

    Ok(Json(row.into()))
}
