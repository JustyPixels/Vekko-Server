use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use uuid::Uuid;
use vox_protocol::{
    CreateRoleRequest, Permissions, RoleDto, UpdateRoleRequest, new_id,
    validation::validate_role_name,
};

use crate::{
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::{evaluate_community_permissions, record_audit_log, require_community_permission},
    state::ServerState,
};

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

impl From<RoleRow> for RoleDto {
    fn from(r: RoleRow) -> Self {
        Self {
            id: r.id,
            community_id: r.community_id,
            name: r.name,
            color: r.color,
            position: r.position,
            permissions: Permissions::from_i64_bits(r.permissions).bits(),
            is_default: r.is_default,
        }
    }
}

pub async fn list_roles(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<Vec<RoleDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    evaluate_community_permissions(pool, community_id, auth.user_id).await?;

    let rows: Vec<RoleRow> = sqlx::query_as(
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

    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

pub async fn create_role(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Json(payload): Json<CreateRoleRequest>,
) -> Result<(StatusCode, Json<RoleDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_ROLES)
        .await?;

    let name =
        validate_role_name(&payload.name).map_err(|e| AppError::Validation(e.to_string()))?;
    let color = payload
        .color
        .map(|c| c.trim().chars().take(16).collect::<String>())
        .filter(|c| !c.is_empty());

    let next_pos: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(position), 0) + 1 FROM roles WHERE community_id = $1",
    )
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    let role_id = new_id();
    let row: RoleRow = sqlx::query_as(
        r#"
        INSERT INTO roles (id, community_id, name, color, position, permissions, is_default)
        VALUES ($1, $2, $3, $4, $5, $6, FALSE)
        RETURNING id, community_id, name, color, position, permissions, is_default
        "#,
    )
    .bind(role_id)
    .bind(community_id)
    .bind(&name)
    .bind(&color)
    .bind(next_pos)
    .bind(Permissions::from_bits(payload.permissions).to_i64_bits())
    .fetch_one(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "role.create",
        Some(role_id),
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(row.into())))
}

pub async fn update_role(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(role_id): Path<Uuid>,
    Json(payload): Json<UpdateRoleRequest>,
) -> Result<Json<RoleDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let community_id: Option<Uuid> =
        sqlx::query_scalar("SELECT community_id FROM roles WHERE id = $1")
            .bind(role_id)
            .fetch_optional(pool)
            .await?;

    let Some(community_id) = community_id else {
        return Err(AppError::NotFound);
    };

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_ROLES)
        .await?;

    let name = match payload.name {
        Some(raw) => {
            Some(validate_role_name(&raw).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        None => None,
    };
    let has_color = payload.color.is_some();
    let color = payload
        .color
        .map(|c| c.trim().chars().take(16).collect::<String>())
        .filter(|c| !c.is_empty());
    let perms = payload
        .permissions
        .map(|p| Permissions::from_bits(p).to_i64_bits());

    let row: RoleRow = sqlx::query_as(
        r#"
        UPDATE roles
        SET
            name = COALESCE($2, name),
            color = CASE WHEN $3 THEN $4 ELSE color END,
            position = COALESCE($5, position),
            permissions = COALESCE($6, permissions)
        WHERE id = $1
        RETURNING id, community_id, name, color, position, permissions, is_default
        "#,
    )
    .bind(role_id)
    .bind(name)
    .bind(has_color)
    .bind(color)
    .bind(payload.position)
    .bind(perms)
    .fetch_one(pool)
    .await?;

    Ok(Json(row.into()))
}

pub async fn delete_role(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(role_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let role_info: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT community_id, is_default FROM roles WHERE id = $1")
            .bind(role_id)
            .fetch_optional(pool)
            .await?;

    let Some((community_id, is_default)) = role_info else {
        return Err(AppError::NotFound);
    };

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_ROLES)
        .await?;

    if is_default {
        return Err(AppError::BadRequest(String::from(
            "Cannot delete the default @everyone role.",
        )));
    }

    sqlx::query("DELETE FROM roles WHERE id = $1")
        .bind(role_id)
        .execute(pool)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn assign_member_role(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, target_user_id, role_id)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_ROLES)
        .await?;

    let role_belongs: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM roles WHERE id = $1 AND community_id = $2)",
    )
    .bind(role_id)
    .bind(community_id)
    .fetch_one(pool)
    .await?;

    if !role_belongs {
        return Err(AppError::NotFound);
    }

    sqlx::query(
        r#"
        INSERT INTO member_roles (community_id, user_id, role_id)
        VALUES ($1, $2, $3)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(community_id)
    .bind(target_user_id)
    .bind(role_id)
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db_err) if db_err.is_foreign_key_violation() => AppError::NotFound,
        _ => AppError::Database(e),
    })?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_member_role(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, target_user_id, role_id)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_ROLES)
        .await?;

    sqlx::query(
        "DELETE FROM member_roles WHERE community_id = $1 AND user_id = $2 AND role_id = $3",
    )
    .bind(community_id)
    .bind(target_user_id)
    .bind(role_id)
    .execute(pool)
    .await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn kick_member(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, target_user_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms =
        crate::rbac::evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::KICK_MEMBERS) && !perms.contains(Permissions::MANAGE_MEMBERS) {
        return Err(AppError::Forbidden(String::from(
            "KICK_MEMBERS or MANAGE_MEMBERS permission is required.",
        )));
    }

    let owner_id: Uuid = sqlx::query_scalar("SELECT owner_id FROM communities WHERE id = $1")
        .bind(community_id)
        .fetch_one(pool)
        .await?;

    if target_user_id == owner_id {
        return Err(AppError::Forbidden(String::from(
            "Cannot kick the community owner.",
        )));
    }

    let res = sqlx::query("DELETE FROM community_members WHERE community_id = $1 AND user_id = $2")
        .bind(community_id)
        .bind(target_user_id)
        .execute(pool)
        .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "member.kick",
        Some(target_user_id),
        None,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}
