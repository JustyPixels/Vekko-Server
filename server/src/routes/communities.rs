use std::sync::Arc;

use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use serde_json::json;
use sqlx::PgPool;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
use vox_protocol::{
    ChannelCategoryDto, ChannelDto, CommunityDetails, CommunitySummary, CreateCommunityRequest,
    GenericMessageResponse, MemberDto, Permissions, RoleDto, UpdateCommunityRequest, new_id,
    validation::validate_community_name,
};

use crate::{
    attachments::{detect_and_validate_mime, is_inline_image_mime, sanitize_filename},
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::{evaluate_community_permissions, record_audit_log, require_community_permission},
    state::ServerState,
};

const MAX_COMMUNITY_MEDIA_BYTES: usize = 8 * 1024 * 1024;

#[derive(sqlx::FromRow)]
struct CommunityRow {
    id: Uuid,
    name: String,
    description: Option<String>,
    icon_key: Option<String>,
    banner_key: Option<String>,
    owner_id: Uuid,
    member_count: i64,
}

#[derive(sqlx::FromRow)]
struct CategoryRow {
    id: Uuid,
    community_id: Uuid,
    name: String,
    position: i32,
}

#[derive(sqlx::FromRow)]
struct ChannelRow {
    id: Uuid,
    community_id: Option<Uuid>,
    category_id: Option<Uuid>,
    name: Option<String>,
    topic: Option<String>,
    kind: String,
    position: i32,
    slowmode_seconds: i32,
}

#[derive(sqlx::FromRow)]
struct RoleRow {
    id: Uuid,
    community_id: Uuid,
    name: String,
    color: Option<String>,
    position: i32,
    permissions: i64,
    is_default: bool,
}

#[derive(sqlx::FromRow)]
struct MemberRow {
    user_id: Uuid,
    username: String,
    tag: String,
    display_name: String,
    avatar_key: Option<String>,
    banner_key: Option<String>,
    bio: Option<String>,
    profile_style: serde_json::Value,
    nickname: Option<String>,
    status: String,
    custom_status: Option<String>,
    timed_out_until: Option<OffsetDateTime>,
}

pub async fn load_community_details(
    pool: &PgPool,
    community_id: Uuid,
    user_id: Uuid,
) -> Result<CommunityDetails, AppError> {
    let my_perms = evaluate_community_permissions(pool, community_id, user_id).await?;

    let row: CommunityRow = sqlx::query_as(
        r#"
        SELECT
            c.id,
            c.name,
            c.description,
            c.icon_key,
            c.banner_key,
            c.owner_id,
            (SELECT COUNT(*) FROM community_members cm WHERE cm.community_id = c.id) AS member_count
        FROM communities c
        WHERE c.id = $1
        "#,
    )
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    let category_rows: Vec<CategoryRow> = sqlx::query_as(
        r#"
        SELECT id, community_id, name, position
        FROM channel_categories
        WHERE community_id = $1
        ORDER BY position ASC, created_at ASC
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    let channel_rows: Vec<ChannelRow> = sqlx::query_as(
        r#"
        SELECT id, community_id, category_id, name, topic, kind, position, COALESCE(slowmode_seconds, 0) AS slowmode_seconds
        FROM channels
        WHERE community_id = $1
        ORDER BY position ASC, created_at ASC
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    let role_rows: Vec<RoleRow> = sqlx::query_as(
        r#"
        SELECT id, community_id, name, color, position, permissions, is_default
        FROM roles
        WHERE community_id = $1
        ORDER BY position DESC, created_at ASC
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    let member_rows: Vec<MemberRow> = sqlx::query_as(
        r#"
        SELECT u.id AS user_id, u.username, u.tag, u.display_name, u.avatar_key, u.banner_key, u.bio, u.profile_style, cm.nickname, u.status, u.custom_status, cm.timed_out_until
        FROM community_members cm
        JOIN users u ON u.id = cm.user_id
        WHERE cm.community_id = $1
        ORDER BY cm.joined_at ASC
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    let member_role_pairs: Vec<(Uuid, Uuid)> =
        sqlx::query_as("SELECT user_id, role_id FROM member_roles WHERE community_id = $1")
            .bind(community_id)
            .fetch_all(pool)
            .await?;

    let categories = category_rows
        .into_iter()
        .map(|cat| ChannelCategoryDto {
            id: cat.id,
            community_id: cat.community_id,
            name: cat.name,
            position: cat.position,
        })
        .collect();

    let channels = channel_rows
        .into_iter()
        .map(|c| ChannelDto {
            id: c.id,
            community_id: c.community_id,
            category_id: c.category_id,
            name: c.name.unwrap_or_else(|| String::from("channel")),
            topic: c.topic,
            kind: c.kind,
            position: c.position,
            slowmode_seconds: c.slowmode_seconds,
        })
        .collect();

    let roles = role_rows
        .into_iter()
        .map(|r| RoleDto {
            id: r.id,
            community_id: r.community_id,
            name: r.name,
            color: r.color,
            position: r.position,
            permissions: Permissions::from_i64_bits(r.permissions).bits(),
            is_default: r.is_default,
        })
        .collect();

    let owner_id = row.owner_id;
    let members = member_rows
        .into_iter()
        .map(|m| {
            let role_ids = member_role_pairs
                .iter()
                .filter(|(uid, _)| *uid == m.user_id)
                .map(|(_, rid)| *rid)
                .collect();
            MemberDto {
                user_id: m.user_id,
                username: m.username,
                tag: m.tag,
                display_name: m.display_name,
                avatar_key: m.avatar_key,
                banner_key: m.banner_key,
                bio: m.bio,
                profile_style: serde_json::from_value(m.profile_style).unwrap_or_default(),
                nickname: m.nickname,
                status: m.status,
                custom_status: m.custom_status,
                role_ids,
                is_owner: m.user_id == owner_id,
                timed_out_until: m
                    .timed_out_until
                    .filter(|ts| *ts > OffsetDateTime::now_utc())
                    .and_then(|ts| ts.format(&Rfc3339).ok()),
            }
        })
        .collect();

    Ok(CommunityDetails {
        community: CommunitySummary {
            id: row.id,
            name: row.name,
            description: row.description,
            icon_key: row.icon_key,
            banner_key: row.banner_key,
            owner_id: row.owner_id,
            my_permissions: my_perms.bits(),
            member_count: row.member_count,
        },
        categories,
        channels,
        roles,
        members,
    })
}

pub async fn list_communities(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
) -> Result<Json<Vec<CommunitySummary>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let rows: Vec<CommunityRow> = sqlx::query_as(
        r#"
        SELECT
            c.id,
            c.name,
            c.description,
            c.icon_key,
            c.banner_key,
            c.owner_id,
            (SELECT COUNT(*) FROM community_members cm2 WHERE cm2.community_id = c.id) AS member_count
        FROM communities c
        JOIN community_members cm ON cm.community_id = c.id
        WHERE cm.user_id = $1
        ORDER BY c.created_at ASC
        "#,
    )
    .bind(auth.user_id)
    .fetch_all(pool)
    .await?;

    let mut result = Vec::with_capacity(rows.len());
    for row in rows {
        let perms = evaluate_community_permissions(pool, row.id, auth.user_id).await?;
        result.push(CommunitySummary {
            id: row.id,
            name: row.name,
            description: row.description,
            icon_key: row.icon_key,
            banner_key: row.banner_key,
            owner_id: row.owner_id,
            my_permissions: perms.bits(),
            member_count: row.member_count,
        });
    }

    Ok(Json(result))
}

pub async fn create_community(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Json(payload): Json<CreateCommunityRequest>,
) -> Result<(StatusCode, Json<CommunityDetails>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let name =
        validate_community_name(&payload.name).map_err(|e| AppError::Validation(e.to_string()))?;
    let description = payload
        .description
        .map(|d| d.trim().chars().take(500).collect::<String>())
        .filter(|d| !d.is_empty());

    let community_id = new_id();
    let default_role_id = new_id();
    let general_channel_id = new_id();
    let lounge_channel_id = new_id();

    let mut tx = pool.begin().await?;

    sqlx::query(
        r#"
        INSERT INTO communities (id, name, description, owner_id)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(community_id)
    .bind(&name)
    .bind(&description)
    .bind(auth.user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("INSERT INTO community_members (community_id, user_id) VALUES ($1, $2)")
        .bind(community_id)
        .bind(auth.user_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        r#"
        INSERT INTO roles (id, community_id, name, position, permissions, is_default)
        VALUES ($1, $2, '@everyone', 0, $3, TRUE)
        "#,
    )
    .bind(default_role_id)
    .bind(community_id)
    .bind(Permissions::DEFAULT_MEMBER.to_i64_bits())
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO channels (id, community_id, name, topic, kind, position)
        VALUES ($1, $2, 'general', 'General community discussion', 'text', 0)
        "#,
    )
    .bind(general_channel_id)
    .bind(community_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"
        INSERT INTO channels (id, community_id, name, kind, position)
        VALUES ($1, $2, 'Lounge', 'voice', 1)
        "#,
    )
    .bind(lounge_channel_id)
    .bind(community_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "community.create",
        Some(community_id),
        Some(json!({ "name": name })),
    )
    .await;

    let details = load_community_details(pool, community_id, auth.user_id).await?;
    Ok((StatusCode::CREATED, Json(details)))
}

pub async fn get_community(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<CommunityDetails>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let mut details = load_community_details(pool, community_id, auth.user_id).await?;
    let member_ids: Vec<Uuid> = details.members.iter().map(|m| m.user_id).collect();
    let live_statuses = state.gateway.effective_statuses(&member_ids).await;
    for member in &mut details.members {
        if let Some(status) = live_statuses.get(&member.user_id) {
            member.status = status.clone();
        }
    }
    Ok(Json(details))
}

pub async fn update_community(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Json(payload): Json<UpdateCommunityRequest>,
) -> Result<Json<CommunityDetails>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_SERVER)
        .await?;

    let name = match payload.name {
        Some(raw) => {
            Some(validate_community_name(&raw).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        None => None,
    };

    let has_desc = payload.description.is_some();
    let desc = payload
        .description
        .map(|d| d.trim().chars().take(500).collect::<String>())
        .filter(|d| !d.is_empty());

    sqlx::query(
        r#"
        UPDATE communities
        SET
            name = COALESCE($2, name),
            description = CASE WHEN $3 THEN $4 ELSE description END,
            updated_at = NOW()
        WHERE id = $1
        "#,
    )
    .bind(community_id)
    .bind(name)
    .bind(has_desc)
    .bind(desc)
    .execute(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "community.update",
        Some(community_id),
        None,
    )
    .await;

    let mut details = load_community_details(pool, community_id, auth.user_id).await?;
    let member_ids: Vec<Uuid> = details.members.iter().map(|m| m.user_id).collect();
    let live_statuses = state.gateway.effective_statuses(&member_ids).await;
    for member in &mut details.members {
        if let Some(status) = live_statuses.get(&member.user_id) {
            member.status = status.clone();
        }
    }
    Ok(Json(details))
}

pub async fn delete_community(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let owner_id: Option<Uuid> =
        sqlx::query_scalar("SELECT owner_id FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_optional(pool)
            .await?;

    let Some(owner_id) = owner_id else {
        return Err(AppError::NotFound);
    };

    if owner_id != auth.user_id {
        return Err(AppError::Forbidden(String::from(
            "Only the community owner can delete a community.",
        )));
    }

    sqlx::query("DELETE FROM communities WHERE id = $1")
        .bind(community_id)
        .execute(pool)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn leave_community(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<GenericMessageResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let owner_id: Option<Uuid> =
        sqlx::query_scalar("SELECT owner_id FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_optional(pool)
            .await?;

    let Some(owner_id) = owner_id else {
        return Err(AppError::NotFound);
    };

    if owner_id == auth.user_id {
        return Err(AppError::BadRequest(String::from(
            "Community owners cannot leave; delete the community instead.",
        )));
    }

    let res = sqlx::query("DELETE FROM community_members WHERE community_id = $1 AND user_id = $2")
        .bind(community_id)
        .bind(auth.user_id)
        .execute(pool)
        .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::Forbidden(String::from(
            "You are not a member of this community.",
        )));
    }

    Ok(Json(GenericMessageResponse {
        message: String::from("Left community."),
    }))
}

fn community_media_path(state: &ServerState, key: &str) -> Result<std::path::PathBuf, AppError> {
    let stem = key.split('.').next().unwrap_or_default();
    if Uuid::parse_str(stem).is_err() || key.contains(['/', '\\']) {
        return Err(AppError::BadRequest(String::from("Invalid media key.")));
    }
    Ok(state
        .config
        .attachments
        .storage_dir
        .join("communities")
        .join(key))
}

async fn upload_community_media_inner(
    state: Arc<ServerState>,
    auth: AuthenticatedUser,
    community_id: Uuid,
    mut multipart: Multipart,
    kind: &str,
) -> Result<Json<CommunityDetails>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_SERVER)
        .await?;

    let mut file_name = String::from("community.png");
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
            if bytes.len() > MAX_COMMUNITY_MEDIA_BYTES {
                return Err(AppError::PayloadTooLarge(String::from(
                    "Community image exceeds maximum allowed size of 8 MiB.",
                )));
            }
            file_bytes = Some(bytes.to_vec());
        }
    }

    let bytes = file_bytes
        .filter(|b| !b.is_empty())
        .ok_or_else(|| AppError::BadRequest(String::from("Missing 'file' upload field.")))?;

    let (mime, _is_inline) = detect_and_validate_mime(&bytes, &file_name, false)?;
    if !is_inline_image_mime(&mime) {
        return Err(AppError::Validation(String::from(
            "Community icon/banner must be PNG, JPEG, GIF, or WebP.",
        )));
    }

    let ext = match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    };

    let storage_key = format!("{}.{ext}", new_id());
    let dest = community_media_path(&state, &storage_key)?;
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Internal(format!("Failed creating community media dir: {e}")))?;
    }
    tokio::fs::write(&dest, &bytes)
        .await
        .map_err(|e| AppError::Internal(format!("Failed writing community media: {e}")))?;

    let old_key: Option<String> = if kind == "icon" {
        sqlx::query_scalar("SELECT icon_key FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_one(pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT banner_key FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_one(pool)
            .await?
    };

    let sql = if kind == "icon" {
        "UPDATE communities SET icon_key = $2 WHERE id = $1"
    } else {
        "UPDATE communities SET banner_key = $2 WHERE id = $1"
    };
    sqlx::query(sql)
        .bind(community_id)
        .bind(&storage_key)
        .execute(pool)
        .await?;

    if let Some(old) = old_key
        && let Ok(old_path) = community_media_path(&state, &old)
    {
        let _ = tokio::fs::remove_file(old_path).await;
    }

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        if kind == "icon" {
            "community.icon.update"
        } else {
            "community.banner.update"
        },
        Some(community_id),
        None,
    )
    .await;

    let details = load_community_details(pool, community_id, auth.user_id).await?;
    Ok(Json(details))
}

pub async fn upload_community_icon(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    multipart: Multipart,
) -> Result<Json<CommunityDetails>, AppError> {
    upload_community_media_inner(state, auth, community_id, multipart, "icon").await
}

pub async fn upload_community_banner(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    multipart: Multipart,
) -> Result<Json<CommunityDetails>, AppError> {
    upload_community_media_inner(state, auth, community_id, multipart, "banner").await
}

async fn delete_community_media_inner(
    state: Arc<ServerState>,
    auth: AuthenticatedUser,
    community_id: Uuid,
    kind: &str,
) -> Result<Json<CommunityDetails>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_SERVER)
        .await?;

    let old_key: Option<String> = if kind == "icon" {
        sqlx::query_scalar("SELECT icon_key FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_one(pool)
            .await?
    } else {
        sqlx::query_scalar("SELECT banner_key FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_one(pool)
            .await?
    };

    let sql = if kind == "icon" {
        "UPDATE communities SET icon_key = NULL WHERE id = $1"
    } else {
        "UPDATE communities SET banner_key = NULL WHERE id = $1"
    };
    sqlx::query(sql).bind(community_id).execute(pool).await?;

    if let Some(old) = old_key
        && let Ok(old_path) = community_media_path(&state, &old)
    {
        let _ = tokio::fs::remove_file(old_path).await;
    }

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        if kind == "icon" {
            "community.icon.delete"
        } else {
            "community.banner.delete"
        },
        Some(community_id),
        None,
    )
    .await;

    let details = load_community_details(pool, community_id, auth.user_id).await?;
    Ok(Json(details))
}

pub async fn delete_community_icon(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<CommunityDetails>, AppError> {
    delete_community_media_inner(state, auth, community_id, "icon").await
}

pub async fn delete_community_banner(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<CommunityDetails>, AppError> {
    delete_community_media_inner(state, auth, community_id, "banner").await
}

pub async fn get_community_media(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, kind)): Path<(Uuid, String)>,
) -> Result<Response, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    evaluate_community_permissions(pool, community_id, auth.user_id).await?;

    let key: Option<String> = match kind.as_str() {
        "icon" => sqlx::query_scalar("SELECT icon_key FROM communities WHERE id = $1")
            .bind(community_id)
            .fetch_optional(pool)
            .await?
            .flatten(),
        "banner" => sqlx::query_scalar("SELECT banner_key FROM communities WHERE id = $1")
            .bind(community_id)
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

    let path = community_media_path(&state, &key)?;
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
