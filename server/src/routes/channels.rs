use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use uuid::Uuid;
use vox_protocol::{
    ChannelCategoryDto, ChannelDto, ChannelOverwriteRequest, ChannelPermissionsResponse,
    CreateCategoryRequest, CreateChannelRequest, Permissions, ReorderChannelsRequest,
    UpdateCategoryRequest, UpdateChannelRequest, new_id,
    validation::{
        validate_category_name, validate_channel_kind, validate_channel_name,
        validate_slowmode_seconds,
    },
};

use crate::{
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::{
        evaluate_channel_permissions, evaluate_community_permissions, record_audit_log,
        require_channel_permission, require_community_permission,
    },
    state::ServerState,
};

#[derive(sqlx::FromRow)]
struct CategoryRow {
    id: Uuid,
    community_id: Uuid,
    name: String,
    position: i32,
}

impl From<CategoryRow> for ChannelCategoryDto {
    fn from(r: CategoryRow) -> Self {
        Self {
            id: r.id,
            community_id: r.community_id,
            name: r.name,
            position: r.position,
        }
    }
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

impl From<ChannelRow> for ChannelDto {
    fn from(r: ChannelRow) -> Self {
        Self {
            id: r.id,
            community_id: r.community_id,
            category_id: r.category_id,
            name: r.name.unwrap_or_else(|| String::from("channel")),
            topic: r.topic,
            kind: r.kind,
            position: r.position,
            slowmode_seconds: r.slowmode_seconds,
        }
    }
}

pub async fn list_channels(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<Vec<ChannelDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    evaluate_community_permissions(pool, community_id, auth.user_id).await?;

    let rows: Vec<ChannelRow> = sqlx::query_as(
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

    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

pub async fn create_channel(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Json(payload): Json<CreateChannelRequest>,
) -> Result<(StatusCode, Json<ChannelDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(
        pool,
        community_id,
        auth.user_id,
        Permissions::MANAGE_CHANNELS,
    )
    .await?;

    let kind =
        validate_channel_kind(&payload.kind).map_err(|e| AppError::Validation(e.to_string()))?;
    let name = validate_channel_name(&payload.name, &kind)
        .map_err(|e| AppError::Validation(e.to_string()))?;
    let topic = payload
        .topic
        .map(|t| t.trim().chars().take(256).collect::<String>())
        .filter(|t| !t.is_empty());
    let slowmode_seconds = payload
        .slowmode_seconds
        .map(validate_slowmode_seconds)
        .transpose()
        .map_err(|e| AppError::Validation(e.to_string()))?
        .unwrap_or(0);

    if let Some(cat_id) = payload.category_id {
        let valid_cat: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM channel_categories WHERE id = $1 AND community_id = $2)",
        )
        .bind(cat_id)
        .bind(community_id)
        .fetch_one(pool)
        .await?;
        if !valid_cat {
            return Err(AppError::Validation(String::from(
                "Target category does not belong to this community.",
            )));
        }
    }

    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM channels WHERE community_id = $1",
    )
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    let channel_id = new_id();
    let row: ChannelRow = sqlx::query_as(
        r#"
        INSERT INTO channels (id, community_id, category_id, name, topic, kind, position, slowmode_seconds)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id, community_id, category_id, name, topic, kind, position, slowmode_seconds
        "#,
    )
    .bind(channel_id)
    .bind(community_id)
    .bind(payload.category_id)
    .bind(&name)
    .bind(&topic)
    .bind(&kind)
    .bind(next_pos)
    .bind(slowmode_seconds)
    .fetch_one(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "channel.create",
        Some(channel_id),
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(row.into())))
}

pub async fn update_channel(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
    Json(payload): Json<UpdateChannelRequest>,
) -> Result<Json<ChannelDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let (community_id, _) =
        require_channel_permission(pool, channel_id, auth.user_id, Permissions::MANAGE_CHANNELS)
            .await?;

    let kind: String = sqlx::query_scalar("SELECT kind FROM channels WHERE id = $1")
        .bind(channel_id)
        .fetch_one(pool)
        .await?;

    let name = match payload.name {
        Some(raw) => Some(
            validate_channel_name(&raw, &kind).map_err(|e| AppError::Validation(e.to_string()))?,
        ),
        None => None,
    };

    let has_topic = payload.topic.is_some();
    let topic = payload
        .topic
        .map(|t| t.trim().chars().take(256).collect::<String>())
        .filter(|t| !t.is_empty());
    let slowmode_seconds = payload
        .slowmode_seconds
        .map(validate_slowmode_seconds)
        .transpose()
        .map_err(|e| AppError::Validation(e.to_string()))?;

    if let Some(cat_id) = payload.category_id {
        let valid_cat: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM channel_categories WHERE id = $1 AND community_id = $2)",
        )
        .bind(cat_id)
        .bind(community_id)
        .fetch_one(pool)
        .await?;
        if !valid_cat {
            return Err(AppError::Validation(String::from(
                "Target category does not belong to this community.",
            )));
        }
    }

    let update_category = payload.clear_category.unwrap_or(false) || payload.category_id.is_some();
    let next_category_id = if payload.clear_category.unwrap_or(false) {
        None
    } else {
        payload.category_id
    };

    let row: ChannelRow = sqlx::query_as(
        r#"
        UPDATE channels
        SET
            name = COALESCE($2, name),
            topic = CASE WHEN $3 THEN $4 ELSE topic END,
            position = COALESCE($5, position),
            category_id = CASE WHEN $6 THEN $7 ELSE category_id END,
            slowmode_seconds = COALESCE($8, slowmode_seconds)
        WHERE id = $1
        RETURNING id, community_id, category_id, name, topic, kind, position, slowmode_seconds
        "#,
    )
    .bind(channel_id)
    .bind(name)
    .bind(has_topic)
    .bind(topic)
    .bind(payload.position)
    .bind(update_category)
    .bind(next_category_id)
    .bind(slowmode_seconds)
    .fetch_one(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "channel.update",
        Some(channel_id),
        None,
    )
    .await;

    Ok(Json(row.into()))
}

pub async fn delete_channel(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let (community_id, _) =
        require_channel_permission(pool, channel_id, auth.user_id, Permissions::MANAGE_CHANNELS)
            .await?;

    sqlx::query("DELETE FROM channels WHERE id = $1")
        .bind(channel_id)
        .execute(pool)
        .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "channel.delete",
        Some(channel_id),
        None,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn upsert_overwrite(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
    Json(payload): Json<ChannelOverwriteRequest>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let (community_id, perms) =
        evaluate_channel_permissions(pool, channel_id, auth.user_id).await?;
    if !perms.contains(Permissions::MANAGE_ROLES) && !perms.contains(Permissions::MANAGE_CHANNELS) {
        return Err(AppError::Forbidden(String::from(
            "MANAGE_ROLES or MANAGE_CHANNELS permission is required.",
        )));
    }

    if payload.target_type != "role" && payload.target_type != "member" {
        return Err(AppError::Validation(String::from(
            "target_type must be 'role' or 'member'.",
        )));
    }

    let allow = Permissions::from_bits(payload.allow_mask).to_i64_bits();
    let deny = Permissions::from_bits(payload.deny_mask).to_i64_bits();

    sqlx::query(
        r#"
        INSERT INTO channel_permission_overwrites (channel_id, target_type, target_id, allow_mask, deny_mask)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (channel_id, target_type, target_id)
        DO UPDATE SET allow_mask = EXCLUDED.allow_mask, deny_mask = EXCLUDED.deny_mask
        "#,
    )
    .bind(channel_id)
    .bind(&payload.target_type)
    .bind(payload.target_id)
    .bind(allow)
    .bind(deny)
    .execute(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "channel.overwrite.upsert",
        Some(channel_id),
        None,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_my_channel_permissions(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
) -> Result<Json<ChannelPermissionsResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let (_, perms) = evaluate_channel_permissions(pool, channel_id, auth.user_id).await?;
    Ok(Json(ChannelPermissionsResponse {
        channel_id,
        permissions: perms.bits(),
    }))
}

pub async fn create_category(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Json(payload): Json<CreateCategoryRequest>,
) -> Result<(StatusCode, Json<ChannelCategoryDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(
        pool,
        community_id,
        auth.user_id,
        Permissions::MANAGE_CHANNELS,
    )
    .await?;

    let name =
        validate_category_name(&payload.name).map_err(|e| AppError::Validation(e.to_string()))?;

    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM channel_categories WHERE community_id = $1",
    )
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    let category_id = new_id();
    let row: CategoryRow = sqlx::query_as(
        r#"
        INSERT INTO channel_categories (id, community_id, name, position)
        VALUES ($1, $2, $3, $4)
        RETURNING id, community_id, name, position
        "#,
    )
    .bind(category_id)
    .bind(community_id)
    .bind(&name)
    .bind(next_pos)
    .fetch_one(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "category.create",
        Some(category_id),
        Some(serde_json::json!({ "name": name })),
    )
    .await;

    Ok((StatusCode::CREATED, Json(row.into())))
}

pub async fn update_category(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(category_id): Path<Uuid>,
    Json(payload): Json<UpdateCategoryRequest>,
) -> Result<Json<ChannelCategoryDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let community_id: Option<Uuid> =
        sqlx::query_scalar("SELECT community_id FROM channel_categories WHERE id = $1")
            .bind(category_id)
            .fetch_optional(pool)
            .await?;

    let Some(community_id) = community_id else {
        return Err(AppError::NotFound);
    };

    require_community_permission(
        pool,
        community_id,
        auth.user_id,
        Permissions::MANAGE_CHANNELS,
    )
    .await?;

    let name = payload
        .name
        .map(|raw| validate_category_name(&raw))
        .transpose()
        .map_err(|e| AppError::Validation(e.to_string()))?;

    let row: CategoryRow = sqlx::query_as(
        r#"
        UPDATE channel_categories
        SET name = COALESCE($2, name), position = COALESCE($3, position)
        WHERE id = $1
        RETURNING id, community_id, name, position
        "#,
    )
    .bind(category_id)
    .bind(name)
    .bind(payload.position)
    .fetch_one(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "category.update",
        Some(category_id),
        None,
    )
    .await;

    Ok(Json(row.into()))
}

pub async fn delete_category(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(category_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let community_id: Option<Uuid> =
        sqlx::query_scalar("SELECT community_id FROM channel_categories WHERE id = $1")
            .bind(category_id)
            .fetch_optional(pool)
            .await?;

    let Some(community_id) = community_id else {
        return Err(AppError::NotFound);
    };

    require_community_permission(
        pool,
        community_id,
        auth.user_id,
        Permissions::MANAGE_CHANNELS,
    )
    .await?;

    sqlx::query("DELETE FROM channel_categories WHERE id = $1")
        .bind(category_id)
        .execute(pool)
        .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "category.delete",
        Some(category_id),
        None,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn reorder_channels(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Json(payload): Json<ReorderChannelsRequest>,
) -> Result<Json<Vec<ChannelDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(
        pool,
        community_id,
        auth.user_id,
        Permissions::MANAGE_CHANNELS,
    )
    .await?;

    if payload.items.len() > 500 {
        return Err(AppError::Validation(String::from(
            "Too many channels in reorder request.",
        )));
    }

    let mut tx = pool.begin().await?;
    for item in &payload.items {
        if let Some(cat_id) = item.category_id {
            let valid_cat: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM channel_categories WHERE id = $1 AND community_id = $2)",
            )
            .bind(cat_id)
            .bind(community_id)
            .fetch_one(&mut *tx)
            .await?;
            if !valid_cat {
                return Err(AppError::Validation(String::from(
                    "Target category does not belong to this community.",
                )));
            }
        }

        sqlx::query(
            "UPDATE channels SET category_id = $3, position = $4 WHERE id = $1 AND community_id = $2",
        )
        .bind(item.channel_id)
        .bind(community_id)
        .bind(item.category_id)
        .bind(item.position)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "channel.reorder",
        Some(community_id),
        None,
    )
    .await;

    let rows: Vec<ChannelRow> = sqlx::query_as(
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

    Ok(Json(rows.into_iter().map(Into::into).collect()))
}
