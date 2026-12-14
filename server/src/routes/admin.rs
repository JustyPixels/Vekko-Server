use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State},
};
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
use vox_protocol::{
    AdminCommunityRowDto, AuditLogEntryDto, ServerAdminOverviewDto, SmtpTestRequest,
    SmtpTestResponse, validation::normalize_email,
};

use crate::{auth::extractor::AuthenticatedUser, error::AppError, state::ServerState};

#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    pub limit: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct AdminCommunityRow {
    id: Uuid,
    name: String,
    owner_username: String,
    member_count: i64,
    channel_count: i64,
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

pub async fn get_admin_overview(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
) -> Result<Json<ServerAdminOverviewDto>, AppError> {
    if !auth.is_server_admin {
        return Err(AppError::Forbidden(String::from(
            "Server administrator privileges are required.",
        )));
    }

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await?;
    let verified_user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE email_verified = TRUE")
            .fetch_one(pool)
            .await?;
    let community_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM communities")
        .fetch_one(pool)
        .await?;
    let channel_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM channels WHERE community_id IS NOT NULL")
            .fetch_one(pool)
            .await?;
    let message_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM messages WHERE deleted_at IS NULL")
            .fetch_one(pool)
            .await?;
    let active_sessions_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sessions WHERE revoked_at IS NULL AND expires_at > NOW()",
    )
    .fetch_one(pool)
    .await?;

    let rows: Vec<AdminCommunityRow> = sqlx::query_as(
        r#"
        SELECT
            c.id,
            c.name,
            u.username AS owner_username,
            (SELECT COUNT(*) FROM community_members cm WHERE cm.community_id = c.id) AS member_count,
            (SELECT COUNT(*) FROM channels ch WHERE ch.community_id = c.id) AS channel_count,
            c.created_at
        FROM communities c
        JOIN users u ON u.id = c.owner_id
        ORDER BY c.created_at DESC
        LIMIT 100
        "#,
    )
    .fetch_all(pool)
    .await?;

    let online_users_count = state.gateway.online_user_count().await;

    Ok(Json(ServerAdminOverviewDto {
        server_version: String::from(env!("CARGO_PKG_VERSION")),
        user_count,
        verified_user_count,
        community_count,
        channel_count,
        message_count,
        active_sessions_count,
        online_users_count,
        communities: rows
            .into_iter()
            .map(|r| AdminCommunityRowDto {
                id: r.id,
                name: r.name,
                owner_username: r.owner_username,
                member_count: r.member_count,
                channel_count: r.channel_count,
                created_at: fmt_ts(r.created_at),
            })
            .collect(),
    }))
}

pub async fn list_admin_audit_logs(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Query(query): Query<AuditQuery>,
) -> Result<Json<Vec<AuditLogEntryDto>>, AppError> {
    if !auth.is_server_admin {
        return Err(AppError::Forbidden(String::from(
            "Server administrator privileges are required.",
        )));
    }

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let limit = query.limit.unwrap_or(50).clamp(1, 100);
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
        ORDER BY a.created_at DESC
        LIMIT $1
        "#,
    )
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

pub async fn test_smtp(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Json(payload): Json<SmtpTestRequest>,
) -> Result<Json<SmtpTestResponse>, AppError> {
    if !auth.is_server_admin {
        return Err(AppError::Forbidden(String::from(
            "Server administrator privileges are required.",
        )));
    }

    let recipient = normalize_email(&payload.recipient_email)
        .map_err(|e| AppError::Validation(e.to_string()))?;

    let message = state.email.test_connection(&recipient).await?;

    Ok(Json(SmtpTestResponse {
        success: true,
        message,
    }))
}
