use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rand::Rng;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;
use vox_protocol::{CommunityDetails, CreateInviteRequest, InviteDto, Permissions};

use crate::{
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::{evaluate_community_permissions, record_audit_log, require_community_permission},
    routes::communities::load_community_details,
    state::ServerState,
};

#[derive(sqlx::FromRow)]
struct InviteRow {
    code: String,
    community_id: Uuid,
    creator_id: Uuid,
    max_uses: Option<i32>,
    uses: i32,
    expires_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
}

fn fmt_ts(ts: OffsetDateTime) -> String {
    ts.format(&Rfc3339)
        .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z"))
}

impl From<InviteRow> for InviteDto {
    fn from(r: InviteRow) -> Self {
        Self {
            code: r.code,
            community_id: r.community_id,
            creator_id: r.creator_id,
            max_uses: r.max_uses,
            uses: r.uses,
            expires_at: r.expires_at.map(fmt_ts),
            created_at: fmt_ts(r.created_at),
        }
    }
}

fn generate_invite_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::rngs::OsRng;
    (0..8)
        .map(|_| {
            let idx = rng.gen_range(0..ALPHABET.len());
            char::from(ALPHABET[idx])
        })
        .collect()
}

pub async fn list_invites(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
) -> Result<Json<Vec<InviteDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let perms = evaluate_community_permissions(pool, community_id, auth.user_id).await?;
    if !perms.contains(Permissions::CREATE_INVITE) && !perms.contains(Permissions::MANAGE_SERVER) {
        return Err(AppError::Forbidden(String::from(
            "Permission required to view community invites.",
        )));
    }

    let rows: Vec<InviteRow> = sqlx::query_as(
        r#"
        SELECT code, community_id, creator_id, max_uses, uses, expires_at, created_at
        FROM invites
        WHERE community_id = $1
        ORDER BY created_at DESC
        "#,
    )
    .bind(community_id)
    .fetch_all(pool)
    .await?;

    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

pub async fn create_invite(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Json(payload): Json<CreateInviteRequest>,
) -> Result<(StatusCode, Json<InviteDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    if let Err(retry_after_secs) =
        state
            .rate_limiter
            .check(&format!("invite:{}", auth.user_id), 20, 60)
    {
        return Err(AppError::RateLimited { retry_after_secs });
    }

    require_community_permission(pool, community_id, auth.user_id, Permissions::CREATE_INVITE)
        .await?;

    if let Some(max_uses) = payload.max_uses
        && max_uses <= 0
    {
        return Err(AppError::Validation(String::from(
            "max_uses must be positive.",
        )));
    }

    let expires_at = payload
        .expires_in_seconds
        .filter(|&s| s > 0)
        .map(|s| OffsetDateTime::now_utc() + Duration::seconds(s));

    let code = generate_invite_code();
    let row: InviteRow = sqlx::query_as(
        r#"
        INSERT INTO invites (code, community_id, creator_id, max_uses, expires_at)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING code, community_id, creator_id, max_uses, uses, expires_at, created_at
        "#,
    )
    .bind(&code)
    .bind(community_id)
    .bind(auth.user_id)
    .bind(payload.max_uses)
    .bind(expires_at)
    .fetch_one(pool)
    .await?;

    record_audit_log(
        pool,
        Some(community_id),
        auth.user_id,
        "invite.create",
        None,
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(row.into())))
}

pub async fn revoke_invite(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path((community_id, code)): Path<(Uuid, String)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    require_community_permission(pool, community_id, auth.user_id, Permissions::MANAGE_SERVER)
        .await?;

    let res = sqlx::query("DELETE FROM invites WHERE community_id = $1 AND code = $2")
        .bind(community_id)
        .bind(code.trim().to_ascii_uppercase())
        .execute(pool)
        .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn join_by_invite(
    State(state): State<Arc<ServerState>>,
    auth: AuthenticatedUser,
    Path(code): Path<String>,
) -> Result<Json<CommunityDetails>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let normalized = code.trim().to_ascii_uppercase();
    let mut tx = pool.begin().await?;

    let invite: Option<InviteRow> = sqlx::query_as(
        r#"
        SELECT code, community_id, creator_id, max_uses, uses, expires_at, created_at
        FROM invites
        WHERE code = $1
        FOR UPDATE
        "#,
    )
    .bind(&normalized)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(invite) = invite else {
        return Err(AppError::NotFound);
    };

    if let Some(exp) = invite.expires_at
        && exp <= OffsetDateTime::now_utc()
    {
        return Err(AppError::BadRequest(String::from("Invite has expired.")));
    }

    if let Some(max) = invite.max_uses
        && invite.uses >= max
    {
        return Err(AppError::BadRequest(String::from(
            "Invite has reached its maximum uses.",
        )));
    }

    let is_banned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM community_bans WHERE community_id = $1 AND user_id = $2)",
    )
    .bind(invite.community_id)
    .bind(auth.user_id)
    .fetch_one(&mut *tx)
    .await?;
    if is_banned {
        return Err(AppError::Forbidden(String::from(
            "You are banned from this community.",
        )));
    }

    let inserted = sqlx::query(
        r#"
        INSERT INTO community_members (community_id, user_id)
        VALUES ($1, $2)
        ON CONFLICT DO NOTHING
        "#,
    )
    .bind(invite.community_id)
    .bind(auth.user_id)
    .execute(&mut *tx)
    .await?;

    if inserted.rows_affected() > 0 {
        sqlx::query("UPDATE invites SET uses = uses + 1 WHERE code = $1")
            .bind(&normalized)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;

    let details = load_community_details(pool, invite.community_id, auth.user_id).await?;
    Ok(Json(details))
}
