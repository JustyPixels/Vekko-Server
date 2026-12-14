use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
use vox_protocol::{
    AuditLogEntryDto, BanMemberRequest, CommunityBanDto, Permissions, TimeoutMemberRequest,
    validation::validate_timeout_seconds,
};

use crate::{
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::{evaluate_community_permissions, record_audit_log},
    state::ServerState,
};

#[derive(Debug, Deserialize)]
pub struct AuditFilterQuery {
    pub action: Option<String>,
    pub limit: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct BanRow {
    user_id: Uuid,
    username: String,
    tag: String,
    display_name: String,
    avatar_key: Option<String>,
    banned_by: Uuid,
    banned_by_name: String,
    reason: Option<String>,
    created_at: OffsetDateTime,
}

#[derive(sqlx::FromRow)]
struct AuditLogRow {
    id: Uuid,
    community_id: Option<Uuid>,
    actor_id: Uuid,
    actor_name: String,
    action: String,
    target_id: Option<Uuid>,
    metadata: Option<serde_json::Value>,
    created_at: OffsetDateTime,
}

fn fmt_ts(ts: OffsetDateTime) -> String {
    ts.format(&Rfc3339)
        .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z"))
}

pub async fn list_bans(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<Vec<CommunityBanDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms = evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::BAN_MEMBERS) && !perms.contains(Permissions::MANAGE_MEMBERS) {
        return Err(AppError::Forbidden(String::from(
            "BAN_MEMBERS or MANAGE_MEMBERS permission is required.",
        )));
    }

    let rows: Vec<BanRow> = sqlx::query_as(
        r#"
        SELECT
            b.user_id,
            u.username,
            u.tag,
            u.display_name,
            u.avatar_key,
            b.banned_by,
            COALESCE(actor.display_name, actor.username, 'Unknown') AS banned_by_name,
            b.reason,
            b.created_at
        FROM community_bans b
        JOIN users u ON u.id = b.user_id
        LEFT JOIN users actor ON actor.id = b.banned_by
        WHERE b.community_id = $1
        ORDER BY b.created_at DESC
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    Ok(Json(
        rows.into_iter()
            .map(|r| CommunityBanDto {
                user_id: r.user_id,
                username: r.username,
                tag: r.tag,
                display_name: r.display_name,
                avatar_key: r.avatar_key,
                banned_by: r.banned_by,
                banned_by_name: r.banned_by_name,
                reason: r.reason,
                created_at: fmt_ts(r.created_at),
            })
            .collect(),
    ))
}

pub async fn ban_member(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, target_user_id)): Path<(Uuid, Uuid)>,
    Json(payload): Json<BanMemberRequest>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms = evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::BAN_MEMBERS) && !perms.contains(Permissions::MANAGE_MEMBERS) {
        return Err(AppError::Forbidden(String::from(
            "BAN_MEMBERS or MANAGE_MEMBERS permission is required.",
        )));
    }

    if target_user_id == auth.user_id {
        return Err(AppError::BadRequest(String::from(
            "You cannot ban yourself.",
        )));
    }

    let owner_id: Uuid = sqlx::query_scalar("SELECT owner_id FROM communities WHERE id = $1")
        .bind(community_id)
        .fetch_one(pool)
        .await?;

    if target_user_id == owner_id {
        return Err(AppError::Forbidden(String::from(
            "Cannot ban the community owner.",
        )));
    }

    let reason = payload
        .reason
        .map(|r| r.trim().chars().take(300).collect::<String>())
        .filter(|r| !r.is_empty());

    let mut tx = pool.begin().await?;

    sqlx::query(
        r#"
        INSERT INTO community_bans (community_id, user_id, banned_by, reason)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (community_id, user_id)
        DO UPDATE SET banned_by = EXCLUDED.banned_by, reason = EXCLUDED.reason, created_at = NOW()
        "#,
    )
    .bind(community_id)
    .bind(target_user_id)
    .bind(auth.user_id)
    .bind(&reason)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM community_members WHERE community_id = $1 AND user_id = $2")
        .bind(community_id)
        .bind(target_user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "member.ban",
        Some(target_user_id),
        reason.map(|r| serde_json::json!({ "reason": r })),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn unban_member(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, target_user_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms = evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::BAN_MEMBERS) && !perms.contains(Permissions::MANAGE_MEMBERS) {
        return Err(AppError::Forbidden(String::from(
            "BAN_MEMBERS or MANAGE_MEMBERS permission is required.",
        )));
    }

    let res = sqlx::query("DELETE FROM community_bans WHERE community_id = $1 AND user_id = $2")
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
        "member.unban",
        Some(target_user_id),
        None,
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn timeout_member(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, target_user_id)): Path<(Uuid, Uuid)>,
    Json(payload): Json<TimeoutMemberRequest>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms = evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::MODERATE_MEMBERS)
        && !perms.contains(Permissions::MANAGE_MEMBERS)
    {
        return Err(AppError::Forbidden(String::from(
            "MODERATE_MEMBERS or MANAGE_MEMBERS permission is required.",
        )));
    }

    if target_user_id == auth.user_id {
        return Err(AppError::BadRequest(String::from(
            "You cannot time out yourself.",
        )));
    }

    let owner_id: Uuid = sqlx::query_scalar("SELECT owner_id FROM communities WHERE id = $1")
        .bind(community_id)
        .fetch_one(pool)
        .await?;

    if target_user_id == owner_id {
        return Err(AppError::Forbidden(String::from(
            "Cannot time out the community owner.",
        )));
    }

    let duration_secs = match payload.duration_seconds {
        Some(secs) if secs > 0 => {
            Some(validate_timeout_seconds(secs).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        Some(secs) if secs < 0 => {
            validate_timeout_seconds(secs).map_err(|e| AppError::Validation(e.to_string()))?;
            None
        }
        _ => None,
    };

    let until = duration_secs.map(|s| OffsetDateTime::now_utc() + Duration::seconds(s));

    let res = sqlx::query(
        "UPDATE community_members SET timed_out_until = $3 WHERE community_id = $1 AND user_id = $2",
    )
    .bind(community_id)
    .bind(target_user_id)
    .bind(until)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    let action = if duration_secs.is_some() {
        "member.timeout"
    } else {
        "member.timeout.clear"
    };
    let reason = payload
        .reason
        .map(|r| r.trim().chars().take(300).collect::<String>())
        .filter(|r| !r.is_empty());

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        action,
        Some(target_user_id),
        Some(serde_json::json!({
            "duration_seconds": duration_secs,
            "reason": reason,
        })),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_community_audit_logs(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Query(query): Query<AuditFilterQuery>,
) -> Result<Json<Vec<AuditLogEntryDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms = evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::VIEW_AUDIT_LOG)
        && !perms.contains(Permissions::MANAGE_SERVER)
        && !perms.contains(Permissions::MANAGE_MEMBERS)
    {
        return Err(AppError::Forbidden(String::from(
            "VIEW_AUDIT_LOG, MANAGE_SERVER, or MANAGE_MEMBERS permission is required.",
        )));
    }

    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let action_prefix = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(|a| format!("{a}%"));

    let rows: Vec<AuditLogRow> = sqlx::query_as(
        r#"
        SELECT
            a.id,
            a.community_id,
            a.actor_id,
            COALESCE(u.display_name, u.username, 'Unknown') AS actor_name,
            a.action,
            a.target_id,
            a.metadata,
            a.created_at
        FROM audit_logs a
        LEFT JOIN users u ON u.id = a.actor_id
        WHERE a.community_id = $1
          AND ($2::TEXT IS NULL OR a.action LIKE $2)
        ORDER BY a.created_at DESC
        LIMIT $3
        "#,
    )
    .bind(community_id)
    .bind(action_prefix)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    Ok(Json(
        rows.into_iter()
            .map(|r| AuditLogEntryDto {
                id: r.id,
                community_id: r.community_id,
                actor_id: r.actor_id,
                actor_name: r.actor_name,
                action: r.action,
                target_id: r.target_id,
                metadata: r.metadata,
                created_at: fmt_ts(r.created_at),
            })
            .collect(),
    ))
}
