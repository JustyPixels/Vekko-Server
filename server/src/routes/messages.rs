use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::Deserialize;
use sqlx::{FromRow, PgPool};
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;
use vox_protocol::{
    AttachmentDto, CreateMessageRequest, EditMessageRequest, GatewayServerEvent, MarkReadRequest,
    MessageDto, MessagePageResponse, MessageReactionDto, MessageReplyPreview,
    MessageSearchResponse, Permissions, ReadStateDto, ThreadResponse, new_id,
    validation::{validate_emoji, validate_message_content},
};

use crate::{
    auth::extractor::AuthenticatedUser,
    error::AppError,
    rbac::{evaluate_channel_permissions, evaluate_community_permissions},
    routes::attachments::AttachmentRow,
    state::ServerState,
};

#[derive(Debug, Deserialize)]
pub struct ListMessagesQuery {
    pub before: Option<Uuid>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct SearchMessagesQuery {
    pub q: String,
    pub author_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub has_attachments: Option<bool>,
    pub limit: Option<i64>,
}

#[derive(Debug, FromRow)]
struct MessageRow {
    id: Uuid,
    channel_id: Uuid,
    author_id: Uuid,
    author_username: String,
    author_tag: String,
    author_display_name: String,
    author_avatar_key: Option<String>,
    reply_to_id: Option<Uuid>,
    client_nonce: Option<Uuid>,
    content: String,
    embeds_allowed: bool,
    pinned_at: Option<time::OffsetDateTime>,
    pinned_by: Option<Uuid>,
    thread_root_id: Option<Uuid>,
    edited_at: Option<time::OffsetDateTime>,
    deleted_at: Option<time::OffsetDateTime>,
    created_at: time::OffsetDateTime,
}

#[derive(Debug, FromRow)]
struct ReactionRow {
    message_id: Uuid,
    user_id: Uuid,
    emoji: String,
}

#[derive(Debug, FromRow)]
struct ReplyRow {
    id: Uuid,
    author_id: Uuid,
    author_display_name: String,
    content: String,
    deleted_at: Option<time::OffsetDateTime>,
}

pub(crate) async fn authorize_channel(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    required: Option<Permissions>,
    check_dm_block: bool,
) -> Result<(Option<Uuid>, Permissions), AppError> {
    let channel = sqlx::query_as::<_, (Option<Uuid>, String)>(
        "SELECT community_id, kind FROM channels WHERE id = $1",
    )
    .bind(channel_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    match channel.0 {
        Some(cid) => {
            let (_, perms) = evaluate_channel_permissions(pool, channel_id, user_id).await?;
            if let Some(req) = required
                && !perms.contains(req)
            {
                return Err(AppError::Forbidden(String::from(
                    "Missing required channel permission.",
                )));
            }
            Ok((Some(cid), perms))
        }
        None => {
            let is_participant: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM dm_participants WHERE channel_id = $1 AND user_id = $2)",
            )
            .bind(channel_id)
            .bind(user_id)
            .fetch_one(pool)
            .await?;

            if !is_participant {
                return Err(AppError::Forbidden(String::from(
                    "You are not a participant in this direct message.",
                )));
            }

            if check_dm_block && channel.1 == "dm" {
                let blocked: bool = sqlx::query_scalar(
                    "SELECT EXISTS(
                        SELECT 1
                        FROM dm_participants p_peer
                        JOIN user_blocks ub
                          ON (ub.blocker_id = $2 AND ub.blocked_id = p_peer.user_id)
                          OR (ub.blocker_id = p_peer.user_id AND ub.blocked_id = $2)
                        WHERE p_peer.channel_id = $1 AND p_peer.user_id <> $2
                    )",
                )
                .bind(channel_id)
                .bind(user_id)
                .fetch_one(pool)
                .await?;
                if blocked {
                    return Err(AppError::Forbidden(String::from(
                        "Direct messages are blocked between these users.",
                    )));
                }
            }

            let dm_perms = Permissions::SEND_MESSAGES
                .union(Permissions::EDIT_OWN_MESSAGES)
                .union(Permissions::DELETE_MESSAGES)
                .union(Permissions::ATTACH_FILES)
                .union(Permissions::EMBED_LINKS);
            Ok((None, dm_perms))
        }
    }
}

fn extract_mention_usernames(content: &str) -> Vec<String> {
    let mut usernames = HashSet::new();
    for token in content.split_whitespace() {
        if let Some(rest) = token.strip_prefix('@') {
            let cleaned: String = rest
                .trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
                .to_ascii_lowercase();
            if cleaned != "everyone" && (3..=32).contains(&cleaned.len()) {
                usernames.insert(cleaned);
            }
        }
    }
    usernames.into_iter().collect()
}

async fn hydrate_messages(
    pool: &PgPool,
    viewer_id: Uuid,
    community_id: Option<Uuid>,
    rows: Vec<MessageRow>,
) -> Result<Vec<MessageDto>, AppError> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let message_ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let reaction_rows = sqlx::query_as::<_, ReactionRow>(
        "SELECT message_id, user_id, emoji
         FROM message_reactions
         WHERE message_id = ANY($1)
         ORDER BY created_at ASC",
    )
    .bind(&message_ids)
    .fetch_all(pool)
    .await?;

    let mut reactions_by_msg: HashMap<Uuid, Vec<(String, usize, bool)>> = HashMap::new();
    for rr in reaction_rows {
        let entry = reactions_by_msg.entry(rr.message_id).or_default();
        if let Some(existing) = entry.iter_mut().find(|(emoji, _, _)| emoji == &rr.emoji) {
            existing.1 += 1;
            if rr.user_id == viewer_id {
                existing.2 = true;
            }
        } else {
            entry.push((rr.emoji, 1, rr.user_id == viewer_id));
        }
    }

    let reply_ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.reply_to_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let mut replies_by_id: HashMap<Uuid, MessageReplyPreview> = HashMap::new();
    if !reply_ids.is_empty() {
        let reply_rows = sqlx::query_as::<_, ReplyRow>(
            "SELECT m.id, m.author_id, u.display_name AS author_display_name, m.content, m.deleted_at
             FROM messages m
             JOIN users u ON u.id = m.author_id
             WHERE m.id = ANY($1)",
        )
        .bind(&reply_ids)
        .fetch_all(pool)
        .await?;

        for rr in reply_rows {
            let deleted = rr.deleted_at.is_some();
            let content_preview = if deleted {
                String::from("[deleted message]")
            } else {
                rr.content.chars().take(120).collect()
            };
            replies_by_id.insert(
                rr.id,
                MessageReplyPreview {
                    id: rr.id,
                    author_id: rr.author_id,
                    author_display_name: rr.author_display_name,
                    content_preview,
                    deleted,
                },
            );
        }
    }

    let mut all_usernames = HashSet::new();
    for r in &rows {
        for uname in extract_mention_usernames(&r.content) {
            all_usernames.insert(uname);
        }
    }
    let username_vec: Vec<String> = all_usernames.into_iter().collect();
    let mut user_id_by_username: HashMap<String, Uuid> = HashMap::new();
    if !username_vec.is_empty() {
        let matched = sqlx::query_as::<_, (Uuid, String)>(
            "SELECT id, LOWER(username) FROM users WHERE LOWER(username) = ANY($1)",
        )
        .bind(&username_vec)
        .fetch_all(pool)
        .await?;
        for (uid, uname) in matched {
            user_id_by_username.insert(uname, uid);
        }
    }

    let attachment_rows = sqlx::query_as::<_, AttachmentRow>(
        "SELECT id, message_id, channel_id, uploader_id, storage_key, original_name, mime_type, size_bytes, sha256_hex, created_at
         FROM attachments
         WHERE message_id = ANY($1)
         ORDER BY created_at ASC",
    )
    .bind(&message_ids)
    .fetch_all(pool)
    .await?;

    let mut attachments_by_msg: HashMap<Uuid, Vec<AttachmentDto>> = HashMap::new();
    for att in attachment_rows {
        if let Some(msg_id) = att.message_id {
            attachments_by_msg
                .entry(msg_id)
                .or_default()
                .push(att.into());
        }
    }

    let thread_stats = sqlx::query_as::<_, (Uuid, i64, Option<time::OffsetDateTime>)>(
        "SELECT thread_root_id, COUNT(*), MAX(created_at)
         FROM messages
         WHERE thread_root_id = ANY($1) AND deleted_at IS NULL
         GROUP BY thread_root_id",
    )
    .bind(&message_ids)
    .fetch_all(pool)
    .await?;

    let mut thread_stats_by_root: HashMap<Uuid, (i64, Option<String>)> = HashMap::new();
    for (root_id, count, last_at) in thread_stats {
        thread_stats_by_root.insert(
            root_id,
            (count, last_at.and_then(|t| t.format(&Rfc3339).ok())),
        );
    }

    let mut dtos = Vec::with_capacity(rows.len());
    for r in rows {
        let reactions = reactions_by_msg
            .remove(&r.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(emoji, count, reacted_by_me)| MessageReactionDto {
                emoji,
                count,
                reacted_by_me,
            })
            .collect();
        let attachments = attachments_by_msg.remove(&r.id).unwrap_or_default();
        let (thread_reply_count, thread_last_reply_at) =
            thread_stats_by_root.remove(&r.id).unwrap_or((0, None));

        let mentioned_user_ids = extract_mention_usernames(&r.content)
            .into_iter()
            .filter_map(|u| user_id_by_username.get(&u).copied())
            .collect();

        let mentions_everyone = r
            .content
            .split_whitespace()
            .any(|token| token == "@everyone");

        dtos.push(MessageDto {
            id: r.id,
            channel_id: r.channel_id,
            community_id,
            author_id: r.author_id,
            author_username: r.author_username,
            author_tag: r.author_tag,
            author_display_name: r.author_display_name,
            author_avatar_key: r.author_avatar_key,
            reply_to_id: r.reply_to_id,
            reply_preview: r.reply_to_id.and_then(|id| replies_by_id.get(&id).cloned()),
            client_nonce: r.client_nonce,
            content: r.content,
            embeds_allowed: r.embeds_allowed,
            mentions_everyone,
            mentioned_user_ids,
            reactions,
            attachments,
            pinned_at: r.pinned_at.and_then(|t| t.format(&Rfc3339).ok()),
            pinned_by: r.pinned_by,
            thread_root_id: r.thread_root_id,
            thread_reply_count,
            thread_last_reply_at,
            edited_at: r.edited_at.and_then(|t| t.format(&Rfc3339).ok()),
            deleted_at: r.deleted_at.and_then(|t| t.format(&Rfc3339).ok()),
            created_at: r
                .created_at
                .format(&Rfc3339)
                .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z")),
        });
    }

    Ok(dtos)
}

async fn load_single_message(
    pool: &PgPool,
    message_id: Uuid,
    viewer_id: Uuid,
    community_id: Option<Uuid>,
) -> Result<MessageDto, AppError> {
    let row = sqlx::query_as::<_, MessageRow>(
        "SELECT
            m.id, m.channel_id, m.author_id,
            u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
            m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
            m.pinned_at, m.pinned_by, m.thread_root_id,
            m.edited_at, m.deleted_at, m.created_at
         FROM messages m
         JOIN users u ON u.id = m.author_id
         WHERE m.id = $1",
    )
    .bind(message_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    let mut hydrated = hydrate_messages(pool, viewer_id, community_id, vec![row]).await?;
    hydrated.pop().ok_or(AppError::NotFound)
}

pub async fn list_messages(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
    Query(query): Query<ListMessagesQuery>,
) -> Result<Json<MessagePageResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, _) = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::READ_MESSAGE_HISTORY),
        false,
    )
    .await?;

    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let fetch_limit = limit + 1;

    let (mut rows, reversed) = if let Some(after) = query.after {
        let rows = sqlx::query_as::<_, MessageRow>(
            "SELECT
                m.id, m.channel_id, m.author_id,
                u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
                m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
                m.pinned_at, m.pinned_by, m.thread_root_id,
                m.edited_at, m.deleted_at, m.created_at
             FROM messages m
             JOIN users u ON u.id = m.author_id
             WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.thread_root_id IS NULL AND m.id > $2
             ORDER BY m.id ASC
             LIMIT $3",
        )
        .bind(channel_id)
        .bind(after)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?;
        (rows, false)
    } else if let Some(before) = query.before {
        let rows = sqlx::query_as::<_, MessageRow>(
            "SELECT
                m.id, m.channel_id, m.author_id,
                u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
                m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
                m.pinned_at, m.pinned_by, m.thread_root_id,
                m.edited_at, m.deleted_at, m.created_at
             FROM messages m
             JOIN users u ON u.id = m.author_id
             WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.thread_root_id IS NULL AND m.id < $2
             ORDER BY m.id DESC
             LIMIT $3",
        )
        .bind(channel_id)
        .bind(before)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?;
        (rows, true)
    } else {
        let rows = sqlx::query_as::<_, MessageRow>(
            "SELECT
                m.id, m.channel_id, m.author_id,
                u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
                m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
                m.pinned_at, m.pinned_by, m.thread_root_id,
                m.edited_at, m.deleted_at, m.created_at
             FROM messages m
             JOIN users u ON u.id = m.author_id
             WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.thread_root_id IS NULL
             ORDER BY m.id DESC
             LIMIT $2",
        )
        .bind(channel_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?;
        (rows, true)
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }
    if reversed {
        rows.reverse();
    }

    let items = hydrate_messages(pool, user.user_id, community_id, rows).await?;
    Ok(Json(MessagePageResponse { items, has_more }))
}

pub async fn create_message(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
    headers: HeaderMap,
    Json(payload): Json<CreateMessageRequest>,
) -> Result<(StatusCode, Json<MessageDto>), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    if let Err(retry_after_secs) =
        state
            .rate_limiter
            .check(&format!("msg:{}", user.user_id), 60, 60)
    {
        return Err(AppError::RateLimited { retry_after_secs });
    }

    let (community_id, perms) = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::SEND_MESSAGES),
        true,
    )
    .await?;

    let header_nonce = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| Uuid::parse_str(s.trim()).ok());
    let client_nonce = header_nonce.or(payload.client_nonce);

    if let Some(nonce) = client_nonce
        && let Some(existing_id) = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM messages
             WHERE channel_id = $1 AND author_id = $2 AND client_nonce = $3",
        )
        .bind(channel_id)
        .bind(user.user_id)
        .bind(nonce)
        .fetch_optional(pool)
        .await?
    {
        let dto = load_single_message(pool, existing_id, user.user_id, community_id).await?;
        return Ok((StatusCode::OK, Json(dto)));
    }

    if let Some(cid) = community_id {
        if !perms.contains(Permissions::ADMINISTRATOR) {
            let timed_out: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM community_members
                    WHERE community_id = $1 AND user_id = $2 AND timed_out_until > NOW()
                )",
            )
            .bind(cid)
            .bind(user.user_id)
            .fetch_one(pool)
            .await?;
            if timed_out {
                return Err(AppError::Forbidden(String::from(
                    "You are currently timed out in this community.",
                )));
            }
        }

        if !perms.contains(Permissions::MANAGE_CHANNELS)
            && !perms.contains(Permissions::MANAGE_MESSAGES)
        {
            let slowmode: i32 = sqlx::query_scalar(
                "SELECT COALESCE(slowmode_seconds, 0) FROM channels WHERE id = $1",
            )
            .bind(channel_id)
            .fetch_one(pool)
            .await?;

            if slowmode > 0 {
                let last_sent: Option<time::OffsetDateTime> = sqlx::query_scalar(
                    "SELECT created_at FROM messages
                     WHERE channel_id = $1 AND author_id = $2 AND deleted_at IS NULL
                     ORDER BY id DESC LIMIT 1",
                )
                .bind(channel_id)
                .bind(user.user_id)
                .fetch_optional(pool)
                .await?;

                if let Some(ts) = last_sent {
                    let elapsed = (time::OffsetDateTime::now_utc() - ts).whole_seconds();
                    if elapsed < i64::from(slowmode) {
                        let retry_after_secs =
                            u64::try_from(i64::from(slowmode) - elapsed).unwrap_or(1);
                        return Err(AppError::RateLimited { retry_after_secs });
                    }
                }
            }
        }
    }

    if payload.attachment_ids.len() > 10 {
        return Err(AppError::Validation(String::from(
            "A message may include at most 10 attachments.",
        )));
    }

    let unique_attachment_ids: Vec<Uuid> = payload
        .attachment_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let content = if !unique_attachment_ids.is_empty() && !perms.contains(Permissions::ATTACH_FILES)
    {
        return Err(AppError::Forbidden(String::from(
            "Missing ATTACH_FILES permission in this channel.",
        )));
    } else if !unique_attachment_ids.is_empty() && payload.content.trim().is_empty() {
        String::new()
    } else {
        validate_message_content(&payload.content)
            .map_err(|e| AppError::Validation(e.to_string()))?
    };

    if let Some(reply_to_id) = payload.reply_to_id {
        let valid_reply: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM messages
                WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL
            )",
        )
        .bind(reply_to_id)
        .bind(channel_id)
        .fetch_one(pool)
        .await?;
        if !valid_reply {
            return Err(AppError::Validation(String::from(
                "Reply target message does not exist in this channel.",
            )));
        }
    }

    if let Some(thread_root_id) = payload.thread_root_id {
        let valid_root: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM messages
                WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL AND thread_root_id IS NULL
            )",
        )
        .bind(thread_root_id)
        .bind(channel_id)
        .fetch_one(pool)
        .await?;
        if !valid_root {
            return Err(AppError::Validation(String::from(
                "Thread root message does not exist in this channel.",
            )));
        }
    }

    let message_id = new_id();
    let mut tx = pool.begin().await?;
    let insert_result = sqlx::query(
        "INSERT INTO messages (id, channel_id, author_id, reply_to_id, client_nonce, content, thread_root_id, embeds_allowed)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(message_id)
    .bind(channel_id)
    .bind(user.user_id)
    .bind(payload.reply_to_id)
    .bind(client_nonce)
    .bind(&content)
    .bind(payload.thread_root_id)
    .bind(perms.contains(Permissions::EMBED_LINKS))
    .execute(&mut *tx)
    .await;

    if let Err(err) = insert_result {
        tx.rollback().await?;
        if let Some(nonce) = client_nonce
            && let Some(existing_id) = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM messages
                 WHERE channel_id = $1 AND author_id = $2 AND client_nonce = $3",
            )
            .bind(channel_id)
            .bind(user.user_id)
            .bind(nonce)
            .fetch_optional(pool)
            .await?
        {
            let dto = load_single_message(pool, existing_id, user.user_id, community_id).await?;
            return Ok((StatusCode::OK, Json(dto)));
        }
        return Err(AppError::Database(err));
    }

    if !unique_attachment_ids.is_empty() {
        let assigned = sqlx::query(
            "UPDATE attachments
             SET message_id = $1
             WHERE id = ANY($2) AND uploader_id = $3 AND channel_id = $4 AND message_id IS NULL",
        )
        .bind(message_id)
        .bind(&unique_attachment_ids)
        .bind(user.user_id)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;
        if assigned.rows_affected() != unique_attachment_ids.len() as u64 {
            tx.rollback().await?;
            return Err(AppError::BadRequest(
                "Attachment no longer available.".into(),
            ));
        }
    }
    tx.commit().await?;

    let mut dto = load_single_message(pool, message_id, user.user_id, community_id).await?;
    if community_id.is_some() && !perms.contains(Permissions::MENTION_EVERYONE) {
        dto.mentions_everyone = false;
    }

    // Increment mention_count for mentioned users (or @everyone if permitted).
    if dto.mentions_everyone {
        let _ = sqlx::query(
            "INSERT INTO read_states (user_id, channel_id, mention_count)
             SELECT cm.user_id, $1, 1
             FROM community_members cm
             WHERE cm.community_id = $2 AND cm.user_id <> $3
             ON CONFLICT (user_id, channel_id)
             DO UPDATE SET mention_count = read_states.mention_count + 1",
        )
        .bind(channel_id)
        .bind(community_id)
        .bind(user.user_id)
        .execute(pool)
        .await;
    } else if !dto.mentioned_user_ids.is_empty() {
        let targets: Vec<Uuid> = dto
            .mentioned_user_ids
            .iter()
            .copied()
            .filter(|id| *id != user.user_id)
            .collect();
        if !targets.is_empty() {
            let _ = sqlx::query(
                "INSERT INTO read_states (user_id, channel_id, mention_count)
                 SELECT u_id, $1, 1
                 FROM UNNEST($2::uuid[]) AS u_id
                 ON CONFLICT (user_id, channel_id)
                 DO UPDATE SET mention_count = read_states.mention_count + 1",
            )
            .bind(channel_id)
            .bind(&targets)
            .execute(pool)
            .await;
        }
    }

    state
        .gateway
        .broadcast_to_channel(
            pool,
            channel_id,
            GatewayServerEvent::MessageCreate(Box::new(dto.clone())),
        )
        .await;

    Ok((StatusCode::CREATED, Json(dto)))
}

pub async fn edit_message(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id)): Path<(Uuid, Uuid)>,
    Json(payload): Json<EditMessageRequest>,
) -> Result<Json<MessageDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, perms) = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::EDIT_OWN_MESSAGES),
        false,
    )
    .await?;

    let content = validate_message_content(&payload.content)
        .map_err(|e| AppError::Validation(e.to_string()))?;

    let author_id: Uuid = sqlx::query_scalar(
        "SELECT author_id FROM messages WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .bind(channel_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    if author_id != user.user_id {
        return Err(AppError::Forbidden(String::from(
            "You can only edit your own messages.",
        )));
    }

    sqlx::query(
        "UPDATE messages SET content = $1, edited_at = now(), embeds_allowed = $3 WHERE id = $2",
    )
    .bind(&content)
    .bind(message_id)
    .bind(perms.contains(Permissions::EMBED_LINKS))
    .execute(pool)
    .await?;

    let mut dto = load_single_message(pool, message_id, user.user_id, community_id).await?;
    if community_id.is_some() && !perms.contains(Permissions::MENTION_EVERYONE) {
        dto.mentions_everyone = false;
    }

    state
        .gateway
        .broadcast_to_channel(
            pool,
            channel_id,
            GatewayServerEvent::MessageUpdate(Box::new(dto.clone())),
        )
        .await;

    Ok(Json(dto))
}

pub async fn delete_message(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (_community_id, perms) =
        authorize_channel(pool, channel_id, user.user_id, None, false).await?;

    let author_id: Uuid = sqlx::query_scalar(
        "SELECT author_id FROM messages WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .bind(channel_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;

    let can_delete = author_id == user.user_id
        || perms.contains(Permissions::DELETE_MESSAGES)
        || perms.contains(Permissions::MANAGE_MESSAGES);
    if !can_delete {
        return Err(AppError::Forbidden(String::from(
            "Missing permission to delete this message.",
        )));
    }

    let deleted_at = sqlx::query_scalar::<_, time::OffsetDateTime>(
        "UPDATE messages SET deleted_at = now() WHERE id = $1 RETURNING deleted_at",
    )
    .bind(message_id)
    .fetch_one(pool)
    .await?;

    let deleted_at_str = deleted_at
        .format(&Rfc3339)
        .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z"));

    state
        .gateway
        .broadcast_to_channel(
            pool,
            channel_id,
            GatewayServerEvent::MessageDelete {
                id: message_id,
                channel_id,
                deleted_at: deleted_at_str,
            },
        )
        .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn add_reaction(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id, emoji)): Path<(Uuid, Uuid, String)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::ADD_REACTIONS),
        true,
    )
    .await?;

    let valid_emoji = validate_emoji(&emoji).map_err(|e| AppError::Validation(e.to_string()))?;

    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL)",
    )
    .bind(message_id)
    .bind(channel_id)
    .fetch_one(pool)
    .await?;
    if !exists {
        return Err(AppError::NotFound);
    }

    let result = sqlx::query(
        "INSERT INTO message_reactions (message_id, user_id, emoji)
         VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(message_id)
    .bind(user.user_id)
    .bind(&valid_emoji)
    .execute(pool)
    .await?;

    if result.rows_affected() > 0 {
        state
            .gateway
            .broadcast_to_channel(
                pool,
                channel_id,
                GatewayServerEvent::ReactionAdd {
                    channel_id,
                    message_id,
                    user_id: user.user_id,
                    emoji: valid_emoji,
                },
            )
            .await;
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove_reaction(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id, emoji)): Path<(Uuid, Uuid, String)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    authorize_channel(pool, channel_id, user.user_id, None, false).await?;

    let valid_emoji = validate_emoji(&emoji).map_err(|e| AppError::Validation(e.to_string()))?;

    let result = sqlx::query(
        "DELETE FROM message_reactions
         WHERE message_id = $1 AND user_id = $2 AND emoji = $3",
    )
    .bind(message_id)
    .bind(user.user_id)
    .bind(&valid_emoji)
    .execute(pool)
    .await?;

    if result.rows_affected() > 0 {
        state
            .gateway
            .broadcast_to_channel(
                pool,
                channel_id,
                GatewayServerEvent::ReactionRemove {
                    channel_id,
                    message_id,
                    user_id: user.user_id,
                    emoji: valid_emoji,
                },
            )
            .await;
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn send_typing(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::SEND_MESSAGES),
        true,
    )
    .await?;

    let key = format!("typing:{}:{channel_id}", user.user_id);
    if state.rate_limiter.check(&key, 1, 3).is_err() {
        return Ok(StatusCode::NO_CONTENT);
    }

    let display_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(user.user_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or_else(|| String::from("User"));

    state
        .gateway
        .broadcast_to_channel(
            pool,
            channel_id,
            GatewayServerEvent::TypingStart {
                channel_id,
                user_id: user.user_id,
                display_name,
                expires_in_ms: 5000,
            },
        )
        .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn mark_read(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
    Json(payload): Json<MarkReadRequest>,
) -> Result<Json<ReadStateDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::READ_MESSAGE_HISTORY),
        false,
    )
    .await?;

    sqlx::query(
        "INSERT INTO read_states (user_id, channel_id, last_read_msg_id, mention_count)
         VALUES ($1, $2, $3, 0)
         ON CONFLICT (user_id, channel_id)
         DO UPDATE SET
            last_read_msg_id = GREATEST(
                COALESCE(read_states.last_read_msg_id, '00000000-0000-0000-0000-000000000000'::uuid),
                EXCLUDED.last_read_msg_id
            ),
            mention_count = 0",
    )
    .bind(user.user_id)
    .bind(channel_id)
    .bind(payload.last_read_msg_id)
    .execute(pool)
    .await?;

    let (effective_last_read, unread_count): (Option<Uuid>, i64) = sqlx::query_as(
        "SELECT
            rs.last_read_msg_id,
            (
                SELECT COUNT(*)
                FROM messages m
                WHERE m.channel_id = $2
                  AND m.deleted_at IS NULL
                  AND m.author_id <> $1
                  AND m.id > COALESCE(rs.last_read_msg_id, '00000000-0000-0000-0000-000000000000'::uuid)
            )
         FROM read_states rs
         WHERE rs.user_id = $1 AND rs.channel_id = $2",
    )
    .bind(user.user_id)
    .bind(channel_id)
    .fetch_one(pool)
    .await?;

    let last_read_id = effective_last_read.unwrap_or(payload.last_read_msg_id);
    state
        .gateway
        .publish_to_users(
            &[user.user_id],
            GatewayServerEvent::ChannelReadUpdate {
                channel_id,
                last_read_msg_id: last_read_id,
                unread_count,
                mention_count: 0,
            },
        )
        .await;

    Ok(Json(ReadStateDto {
        channel_id,
        last_read_msg_id: Some(last_read_id),
        unread_count,
        mention_count: 0,
    }))
}

pub async fn list_read_states(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
) -> Result<Json<Vec<ReadStateDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let channel_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id
         FROM channels c
         LEFT JOIN community_members cm
           ON cm.community_id = c.community_id AND cm.user_id = $1
         LEFT JOIN dm_participants dp
           ON dp.channel_id = c.id AND dp.user_id = $1
         WHERE cm.user_id IS NOT NULL OR dp.user_id IS NOT NULL",
    )
    .bind(user.user_id)
    .fetch_all(pool)
    .await?;

    let mut result = Vec::new();
    for channel_id in channel_ids {
        if authorize_channel(
            pool,
            channel_id,
            user.user_id,
            Some(Permissions::READ_MESSAGE_HISTORY),
            false,
        )
        .await
        .is_err()
        {
            continue;
        }
        let row: (Option<Uuid>, i32, i64) = sqlx::query_as(
            "SELECT
                rs.last_read_msg_id,
                COALESCE(rs.mention_count, 0),
                (
                    SELECT COUNT(*)
                    FROM messages m
                    WHERE m.channel_id = $2
                      AND m.deleted_at IS NULL
                      AND m.author_id <> $1
                      AND m.id > COALESCE(rs.last_read_msg_id, '00000000-0000-0000-0000-000000000000'::uuid)
                )
             FROM (SELECT 1) AS dummy
             LEFT JOIN read_states rs ON rs.user_id = $1 AND rs.channel_id = $2",
        )
        .bind(user.user_id)
        .bind(channel_id)
        .fetch_one(pool)
        .await?;

        result.push(ReadStateDto {
            channel_id,
            last_read_msg_id: row.0,
            unread_count: row.2,
            mention_count: row.1,
        });
    }

    Ok(Json(result))
}

pub async fn list_pinned_messages(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
) -> Result<Json<Vec<MessageDto>>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, _) = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::READ_MESSAGE_HISTORY),
        false,
    )
    .await?;

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT
            m.id, m.channel_id, m.author_id,
            u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
            m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
            m.pinned_at, m.pinned_by, m.thread_root_id,
            m.edited_at, m.deleted_at, m.created_at
         FROM messages m
         JOIN users u ON u.id = m.author_id
         WHERE m.channel_id = $1 AND m.pinned_at IS NOT NULL AND m.deleted_at IS NULL
         ORDER BY m.pinned_at DESC
         LIMIT 50",
    )
    .bind(channel_id)
    .fetch_all(pool)
    .await?;

    let items = hydrate_messages(pool, user.user_id, community_id, rows).await?;
    Ok(Json(items))
}

pub async fn pin_message(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<MessageDto>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, perms) =
        authorize_channel(pool, channel_id, user.user_id, None, true).await?;
    if community_id.is_some() && !perms.contains(Permissions::MANAGE_MESSAGES) {
        return Err(AppError::Forbidden(String::from(
            "Missing MANAGE_MESSAGES permission to pin messages.",
        )));
    }

    let pin_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM messages
         WHERE channel_id = $1 AND pinned_at IS NOT NULL AND deleted_at IS NULL",
    )
    .bind(channel_id)
    .fetch_one(pool)
    .await?;

    if pin_count >= 50 {
        return Err(AppError::Validation(String::from(
            "A channel can have at most 50 pinned messages.",
        )));
    }

    let updated: Option<time::OffsetDateTime> = sqlx::query_scalar(
        "UPDATE messages
         SET pinned_at = COALESCE(pinned_at, NOW()),
             pinned_by = COALESCE(pinned_by, $3)
         WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL
         RETURNING pinned_at",
    )
    .bind(message_id)
    .bind(channel_id)
    .bind(user.user_id)
    .fetch_optional(pool)
    .await?;

    let Some(pinned_ts) = updated else {
        return Err(AppError::NotFound);
    };

    let dto = load_single_message(pool, message_id, user.user_id, community_id).await?;
    state
        .gateway
        .broadcast_to_channel(
            pool,
            channel_id,
            GatewayServerEvent::MessagePinUpdate {
                channel_id,
                message_id,
                pinned_at: pinned_ts.format(&Rfc3339).ok(),
                pinned_by: dto.pinned_by,
            },
        )
        .await;

    Ok(Json(dto))
}

pub async fn unpin_message(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, perms) =
        authorize_channel(pool, channel_id, user.user_id, None, true).await?;
    if community_id.is_some() && !perms.contains(Permissions::MANAGE_MESSAGES) {
        return Err(AppError::Forbidden(String::from(
            "Missing MANAGE_MESSAGES permission to unpin messages.",
        )));
    }

    let result = sqlx::query(
        "UPDATE messages
         SET pinned_at = NULL, pinned_by = NULL
         WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .bind(channel_id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }

    state
        .gateway
        .broadcast_to_channel(
            pool,
            channel_id,
            GatewayServerEvent::MessagePinUpdate {
                channel_id,
                message_id,
                pinned_at: None,
                pinned_by: None,
            },
        )
        .await;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_thread(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path((channel_id, message_id)): Path<(Uuid, Uuid)>,
    Query(query): Query<ListMessagesQuery>,
) -> Result<Json<ThreadResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, _) = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::READ_MESSAGE_HISTORY),
        false,
    )
    .await?;

    let root = load_single_message(pool, message_id, user.user_id, community_id).await?;
    if root.channel_id != channel_id || root.deleted_at.is_some() || root.thread_root_id.is_some() {
        return Err(AppError::NotFound);
    }

    let limit = query.limit.unwrap_or(50).clamp(1, 100);
    let fetch_limit = limit + 1;

    let mut rows = if let Some(before) = query.before {
        let mut r = sqlx::query_as::<_, MessageRow>(
            "SELECT
                m.id, m.channel_id, m.author_id,
                u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
                m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
                m.pinned_at, m.pinned_by, m.thread_root_id,
                m.edited_at, m.deleted_at, m.created_at
             FROM messages m
             JOIN users u ON u.id = m.author_id
             WHERE m.channel_id = $1 AND m.thread_root_id = $2 AND m.deleted_at IS NULL AND m.id < $3
             ORDER BY m.id DESC
             LIMIT $4",
        )
        .bind(channel_id)
        .bind(message_id)
        .bind(before)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?;
        r.reverse();
        r
    } else {
        sqlx::query_as::<_, MessageRow>(
            "SELECT
                m.id, m.channel_id, m.author_id,
                u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
                m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
                m.pinned_at, m.pinned_by, m.thread_root_id,
                m.edited_at, m.deleted_at, m.created_at
             FROM messages m
             JOIN users u ON u.id = m.author_id
             WHERE m.channel_id = $1 AND m.thread_root_id = $2 AND m.deleted_at IS NULL
             ORDER BY m.id ASC
             LIMIT $3",
        )
        .bind(channel_id)
        .bind(message_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?
    };

    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.truncate(limit as usize);
    }

    let replies = hydrate_messages(pool, user.user_id, community_id, rows).await?;
    Ok(Json(ThreadResponse {
        root,
        replies,
        has_more,
    }))
}

fn validate_search_term(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=120).contains(&len) {
        return Err(AppError::Validation(String::from(
            "Search query must be between 1 and 120 characters.",
        )));
    }
    Ok(trimmed.to_string())
}

pub async fn search_channel_messages(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(channel_id): Path<Uuid>,
    Query(query): Query<SearchMessagesQuery>,
) -> Result<Json<MessageSearchResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    let (community_id, _) = authorize_channel(
        pool,
        channel_id,
        user.user_id,
        Some(Permissions::READ_MESSAGE_HISTORY),
        false,
    )
    .await?;
    let term = validate_search_term(&query.q)?;
    let ilike_pat = format!("%{}%", term.replace('%', "\\%").replace('_', "\\_"));
    let limit = query.limit.unwrap_or(25).clamp(1, 50);

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT
            m.id, m.channel_id, m.author_id,
            u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
            m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
            m.pinned_at, m.pinned_by, m.thread_root_id,
            m.edited_at, m.deleted_at, m.created_at
         FROM messages m
         JOIN users u ON u.id = m.author_id
         WHERE m.channel_id = $1
           AND m.deleted_at IS NULL
           AND (
               to_tsvector('english', m.content) @@ websearch_to_tsquery('english', $2)
               OR m.content ILIKE $3 ESCAPE '\\'
           )
           AND ($4::uuid IS NULL OR m.author_id = $4)
           AND (
               $5::boolean IS DISTINCT FROM TRUE
               OR EXISTS(SELECT 1 FROM attachments a WHERE a.message_id = m.id)
           )
         ORDER BY m.id DESC
         LIMIT $6",
    )
    .bind(channel_id)
    .bind(&term)
    .bind(&ilike_pat)
    .bind(query.author_id)
    .bind(query.has_attachments)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let items = hydrate_messages(pool, user.user_id, community_id, rows).await?;
    let total_estimate = items.len() as i64;
    Ok(Json(MessageSearchResponse {
        items,
        total_estimate,
    }))
}

pub async fn search_community_messages(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Path(community_id): Path<Uuid>,
    Query(query): Query<SearchMessagesQuery>,
) -> Result<Json<MessageSearchResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database is not configured")))?;

    evaluate_community_permissions(pool, community_id, user.user_id).await?;
    let term = validate_search_term(&query.q)?;
    let ilike_pat = format!("%{}%", term.replace('%', "\\%").replace('_', "\\_"));
    let limit = query.limit.unwrap_or(25).clamp(1, 50);

    let channel_ids: Vec<Uuid> = if let Some(cid) = query.channel_id {
        if authorize_channel(
            pool,
            cid,
            user.user_id,
            Some(Permissions::READ_MESSAGE_HISTORY),
            false,
        )
        .await?
        .0 != Some(community_id)
        {
            return Err(AppError::Forbidden(String::from(
                "Channel does not belong to this community.",
            )));
        }
        vec![cid]
    } else {
        let all_ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM channels WHERE community_id = $1 AND kind = 'text'")
                .bind(community_id)
                .fetch_all(pool)
                .await?;
        let mut allowed = Vec::new();
        for cid in all_ids {
            if authorize_channel(
                pool,
                cid,
                user.user_id,
                Some(Permissions::READ_MESSAGE_HISTORY),
                false,
            )
            .await
            .is_ok()
            {
                allowed.push(cid);
            }
        }
        allowed
    };

    if channel_ids.is_empty() {
        return Ok(Json(MessageSearchResponse {
            items: Vec::new(),
            total_estimate: 0,
        }));
    }

    let rows = sqlx::query_as::<_, MessageRow>(
        "SELECT
            m.id, m.channel_id, m.author_id,
            u.username AS author_username, u.tag AS author_tag, u.display_name AS author_display_name, u.avatar_key AS author_avatar_key,
            m.reply_to_id, m.client_nonce, m.content, m.embeds_allowed,
            m.pinned_at, m.pinned_by, m.thread_root_id,
            m.edited_at, m.deleted_at, m.created_at
         FROM messages m
         JOIN users u ON u.id = m.author_id
         WHERE m.channel_id = ANY($1)
           AND m.deleted_at IS NULL
           AND (
               to_tsvector('english', m.content) @@ websearch_to_tsquery('english', $2)
               OR m.content ILIKE $3 ESCAPE '\\'
           )
           AND ($4::uuid IS NULL OR m.author_id = $4)
           AND (
               $5::boolean IS DISTINCT FROM TRUE
               OR EXISTS(SELECT 1 FROM attachments a WHERE a.message_id = m.id)
           )
         ORDER BY m.id DESC
         LIMIT $6",
    )
    .bind(&channel_ids)
    .bind(&term)
    .bind(&ilike_pat)
    .bind(query.author_id)
    .bind(query.has_attachments)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let items = hydrate_messages(pool, user.user_id, Some(community_id), rows).await?;
    let total_estimate = items.len() as i64;
    Ok(Json(MessageSearchResponse {
        items,
        total_estimate,
    }))
}
