use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;
use vox_protocol::{
    AuthTokensResponse, ForgotPasswordRequest, GenericMessageResponse, LoginRequest, LogoutRequest,
    RefreshRequest, RegisterRequest, RegisterResponse, ResendVerificationRequest,
    ResetPasswordRequest, UserProfile, VerifyEmailRequest, new_id,
    validation::{
        normalize_email, validate_display_name, validate_password, validate_user_tag,
        validate_username, validate_verification_code,
    },
};

use crate::{
    auth::crypto::{
        Argon2Settings, compute_code_hmac, generate_6_digit_code, generate_refresh_token,
        hash_password, hash_refresh_token, verify_code_hmac, verify_password,
    },
    email::OutgoingEmail,
    error::AppError,
    routes::users::UserRow,
    state::ServerState,
};

const VERIFICATION_TTL_SECS: i64 = 600;
const PASSWORD_RESET_TTL_SECS: i64 = 900;

#[derive(sqlx::FromRow)]
struct AuthUserRow {
    id: Uuid,
    email: String,
    username: String,
    tag: String,
    display_name: String,
    avatar_key: Option<String>,
    banner_key: Option<String>,
    bio: Option<String>,
    profile_style: serde_json::Value,
    password_hash: String,
    email_verified: bool,
    status: String,
    custom_status: Option<String>,
    is_server_admin: bool,
}

impl From<AuthUserRow> for UserProfile {
    fn from(row: AuthUserRow) -> Self {
        let profile_style = serde_json::from_value(row.profile_style).unwrap_or_default();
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
struct VerificationRow {
    id: Uuid,
    code_hmac: Vec<u8>,
    attempts: i16,
    max_attempts: i16,
    expires_at: OffsetDateTime,
}

#[derive(sqlx::FromRow)]
struct RefreshSessionRow {
    id: Uuid,
    family_id: Uuid,
    user_id: Uuid,
    expires_at: OffsetDateTime,
    revoked_at: Option<OffsetDateTime>,
}

fn check_rate_limit(
    state: &ServerState,
    key: &str,
    max: usize,
    window_secs: u64,
) -> Result<(), AppError> {
    state
        .rate_limiter
        .check(key, max, window_secs)
        .map(|_| ())
        .map_err(|retry_after_secs| AppError::RateLimited { retry_after_secs })
}

fn argon2_settings(state: &ServerState) -> Argon2Settings {
    Argon2Settings {
        memory_kib: state.config.auth.argon2_memory_kib,
        time_cost: state.config.auth.argon2_time_cost,
        parallelism: state.config.auth.argon2_parallelism,
    }
}

async fn issue_verification_code(
    state: &ServerState,
    user_id: Uuid,
    purpose: &str,
    recipient_email: &str,
) -> Result<(), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    sqlx::query(
        "UPDATE email_verification_codes SET used_at = NOW() WHERE user_id = $1 AND purpose = $2 AND used_at IS NULL",
    )
    .bind(user_id)
    .bind(purpose)
    .execute(pool)
    .await?;

    let challenge_id = new_id();
    let code = generate_6_digit_code();
    let code_hmac = compute_code_hmac(state.config.auth.code_pepper.expose(), challenge_id, &code)?;
    let ttl_secs = if purpose == "password_reset" {
        PASSWORD_RESET_TTL_SECS
    } else {
        VERIFICATION_TTL_SECS
    };
    let expires_at = OffsetDateTime::now_utc() + Duration::seconds(ttl_secs);

    sqlx::query(
        r#"
        INSERT INTO email_verification_codes (id, user_id, purpose, code_hmac, expires_at)
        VALUES ($1, $2, $3, $4, $5)
        "#,
    )
    .bind(challenge_id)
    .bind(user_id)
    .bind(purpose)
    .bind(code_hmac)
    .bind(expires_at)
    .execute(pool)
    .await?;

    let (subject, body) = if purpose == "password_reset" {
        (
            format!("{} — Password Reset Code", state.config.server_name),
            format!(
                "Your Vekko password reset code is: {code}\n\nThis code expires in 15 minutes and can only be used once."
            ),
        )
    } else {
        (
            format!("{} — Email Verification Code", state.config.server_name),
            format!(
                "Your Vekko verification code is: {code}\n\nThis code expires in 10 minutes and can only be used once."
            ),
        )
    };

    state
        .email
        .send(OutgoingEmail {
            to: recipient_email.to_string(),
            subject,
            body,
        })
        .await?;

    Ok(())
}

async fn verify_and_consume_code(
    state: &ServerState,
    user_id: Uuid,
    purpose: &str,
    submitted_code: &str,
) -> Result<(), AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let row: Option<VerificationRow> = sqlx::query_as(
        r#"
        SELECT id, code_hmac, attempts, max_attempts, expires_at
        FROM email_verification_codes
        WHERE user_id = $1 AND purpose = $2 AND used_at IS NULL
        ORDER BY created_at DESC
        LIMIT 1
        "#,
    )
    .bind(user_id)
    .bind(purpose)
    .fetch_optional(pool)
    .await?;

    let Some(challenge) = row else {
        return Err(AppError::InvalidCode(String::from(
            "No active verification code found. Please request a new code.",
        )));
    };

    if challenge.expires_at <= OffsetDateTime::now_utc()
        || challenge.attempts >= challenge.max_attempts
    {
        sqlx::query("UPDATE email_verification_codes SET used_at = NOW() WHERE id = $1")
            .bind(challenge.id)
            .execute(pool)
            .await?;
        return Err(AppError::InvalidCode(String::from(
            "Verification code expired or exceeded maximum attempts. Please request a new code.",
        )));
    }

    let valid = verify_code_hmac(
        state.config.auth.code_pepper.expose(),
        challenge.id,
        submitted_code,
        &challenge.code_hmac,
    );

    if !valid {
        let new_attempts = challenge.attempts + 1;
        if new_attempts >= challenge.max_attempts {
            sqlx::query(
                "UPDATE email_verification_codes SET attempts = $2, used_at = NOW() WHERE id = $1",
            )
            .bind(challenge.id)
            .bind(new_attempts)
            .execute(pool)
            .await?;
        } else {
            sqlx::query("UPDATE email_verification_codes SET attempts = $2 WHERE id = $1")
                .bind(challenge.id)
                .bind(new_attempts)
                .execute(pool)
                .await?;
        }
        return Err(AppError::InvalidCode(String::from(
            "Incorrect verification code.",
        )));
    }

    sqlx::query("UPDATE email_verification_codes SET used_at = NOW() WHERE id = $1")
        .bind(challenge.id)
        .execute(pool)
        .await?;

    Ok(())
}

async fn create_session_tokens(
    state: &ServerState,
    user: UserProfile,
    device_name: &str,
) -> Result<AuthTokensResponse, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let session_id = new_id();
    let family_id = new_id();
    let refresh_token = generate_refresh_token();
    let refresh_hash = hash_refresh_token(&refresh_token);
    let expires_at =
        OffsetDateTime::now_utc() + Duration::days(state.config.auth.refresh_token_ttl_days);
    let safe_device = if device_name.trim().is_empty() {
        String::from("Vekko Chat")
    } else {
        device_name.trim().chars().take(64).collect()
    };

    sqlx::query(
        r#"
        INSERT INTO sessions (id, family_id, user_id, refresh_token_hash, device_name, expires_at)
        VALUES ($1, $2, $3, $4, $5, $6)
        "#,
    )
    .bind(session_id)
    .bind(family_id)
    .bind(user.id)
    .bind(refresh_hash)
    .bind(safe_device)
    .bind(expires_at)
    .execute(pool)
    .await?;

    let access_token = state.jwt.sign(user.id, session_id, user.is_server_admin)?;

    Ok(AuthTokensResponse {
        access_token,
        refresh_token,
        expires_in_seconds: state.config.auth.access_token_ttl_secs,
        session_id,
        user,
    })
}

pub async fn register(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<RegisterRequest>,
) -> Result<(StatusCode, Json<RegisterResponse>), AppError> {
    if !state.config.auth.registration_enabled {
        return Err(AppError::Forbidden(String::from(
            "Registration is disabled on this server.",
        )));
    }

    let email = normalize_email(&payload.email).map_err(|e| AppError::Validation(e.to_string()))?;
    let username =
        validate_username(&payload.username).map_err(|e| AppError::Validation(e.to_string()))?;
    validate_password(&payload.password).map_err(|e| AppError::Validation(e.to_string()))?;
    let display_name = match payload.display_name {
        Some(raw) if !raw.trim().is_empty() => {
            validate_display_name(&raw).map_err(|e| AppError::Validation(e.to_string()))?
        }
        _ => username.clone(),
    };
    check_rate_limit(&state, &format!("register:{email}"), 5, 3600)?;

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let existing: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT id, email_verified FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(pool)
            .await?;

    let requested_tag = match payload.tag {
        Some(raw) if !raw.trim().is_empty() => {
            Some(validate_user_tag(&raw).map_err(|e| AppError::Validation(e.to_string()))?)
        }
        _ => None,
    };
    let tag = if let Some(t) = requested_tag {
        t
    } else {
        use rand::Rng;
        const ALPHANUM: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut selected = String::new();
        for _attempt in 0..16 {
            let candidate: String = {
                let mut rng = rand::thread_rng();
                (0..4)
                    .map(|_| ALPHANUM[rng.gen_range(0..ALPHANUM.len())] as char)
                    .collect()
            };
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM users WHERE LOWER(username) = LOWER($1) AND UPPER(tag) = UPPER($2))",
            )
            .bind(&username)
            .bind(&candidate)
            .fetch_one(pool)
            .await?;
            if !exists {
                selected = candidate;
                break;
            }
        }
        if selected.is_empty() {
            return Err(AppError::Conflict(String::from(
                "Could not allocate a unique tag for this username. Please specify a custom #TAG.",
            )));
        }
        selected
    };

    let password_hash = hash_password(payload.password, argon2_settings(&state)).await?;

    let user_id = match existing {
        Some((_id, true)) => {
            return Err(AppError::Conflict(String::from(
                "An account with this email already exists.",
            )));
        }
        Some((id, false)) => {
            sqlx::query(
                "UPDATE users SET username = $2, tag = $3, display_name = $4, password_hash = $5, updated_at = NOW() WHERE id = $1",
            )
            .bind(id)
            .bind(&username)
            .bind(&tag)
            .bind(&display_name)
            .bind(&password_hash)
            .execute(pool)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(db_err) if db_err.is_unique_violation() => {
                    AppError::Conflict(String::from("Username#TAG is already taken."))
                }
                _ => AppError::Database(e),
            })?;
            id
        }
        None => {
            let id = new_id();
            sqlx::query(
                r#"
                INSERT INTO users (id, email, username, tag, display_name, password_hash, email_verified)
                VALUES ($1, $2, $3, $4, $5, $6, FALSE)
                "#,
            )
            .bind(id)
            .bind(&email)
            .bind(&username)
            .bind(&tag)
            .bind(&display_name)
            .bind(&password_hash)
            .execute(pool)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(db_err) if db_err.is_unique_violation() => {
                    AppError::Conflict(String::from(
                        "An account with this email or Username#TAG already exists.",
                    ))
                }
                _ => AppError::Database(e),
            })?;
            id
        }
    };

    issue_verification_code(&state, user_id, "registration", &email).await?;

    Ok((
        StatusCode::CREATED,
        Json(RegisterResponse {
            message: String::from(
                "Verification code sent. Enter the 6-digit code from your email to activate your account.",
            ),
            verification_required: true,
            code_expires_in_seconds: u64::try_from(VERIFICATION_TTL_SECS).unwrap_or(600),
        }),
    ))
}

pub async fn verify_email(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<VerifyEmailRequest>,
) -> Result<Json<AuthTokensResponse>, AppError> {
    let email = normalize_email(&payload.email).map_err(|e| AppError::Validation(e.to_string()))?;
    check_rate_limit(&state, &format!("verify:{email}"), 15, 600)?;

    let code = validate_verification_code(&payload.code)
        .map_err(|e| AppError::Validation(e.to_string()))?;

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let user: Option<UserRow> = sqlx::query_as(
        r#"
        SELECT id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin
        FROM users
        WHERE email = $1
        "#,
    )
    .bind(&email)
    .fetch_optional(pool)
    .await?;

    let Some(user) = user else {
        return Err(AppError::InvalidCode(String::from(
            "Invalid email or verification code.",
        )));
    };

    verify_and_consume_code(&state, user.id, "registration", &code).await?;

    let updated: UserRow = sqlx::query_as(
        r#"
        UPDATE users
        SET email_verified = TRUE, status = 'online', updated_at = NOW()
        WHERE id = $1
        RETURNING id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin
        "#,
    )
    .bind(user.id)
    .fetch_one(pool)
    .await?;

    let device_name = payload.device_name.as_deref().unwrap_or("Vekko Chat");
    let tokens = create_session_tokens(&state, updated.into(), device_name).await?;
    Ok(Json(tokens))
}

pub async fn resend_verification(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<ResendVerificationRequest>,
) -> Result<Json<GenericMessageResponse>, AppError> {
    let email = normalize_email(&payload.email).map_err(|e| AppError::Validation(e.to_string()))?;
    check_rate_limit(&state, &format!("resend_cooldown:{email}"), 1, 60)?;
    check_rate_limit(&state, &format!("resend_hourly:{email}"), 5, 3600)?;

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let user: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT id, email_verified FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(pool)
            .await?;

    if let Some((user_id, false)) = user {
        issue_verification_code(&state, user_id, "registration", &email).await?;
    }

    Ok(Json(GenericMessageResponse {
        message: String::from(
            "If an unverified account exists for this email, a new verification code has been sent.",
        ),
    }))
}

pub async fn login(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<LoginRequest>,
) -> Result<Json<AuthTokensResponse>, AppError> {
    let email = normalize_email(&payload.email).map_err(|e| AppError::Validation(e.to_string()))?;
    check_rate_limit(&state, &format!("login:{email}"), 10, 300)?;

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let row: Option<AuthUserRow> = sqlx::query_as(
        r#"
        SELECT id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, password_hash, email_verified, status, custom_status, is_server_admin
        FROM users
        WHERE email = $1
        "#,
    )
    .bind(&email)
    .fetch_optional(pool)
    .await?;

    let Some(user) = row else {
        return Err(AppError::InvalidCredentials);
    };

    let valid = verify_password(payload.password, user.password_hash.clone()).await?;
    if !valid {
        return Err(AppError::InvalidCredentials);
    }

    if !user.email_verified {
        return Err(AppError::EmailNotVerified);
    }

    let device_name = payload.device_name.as_deref().unwrap_or("Vekko Chat");
    let tokens = create_session_tokens(&state, user.into(), device_name).await?;
    Ok(Json(tokens))
}

pub async fn refresh(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<RefreshRequest>,
) -> Result<Json<AuthTokensResponse>, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let token_hash = hash_refresh_token(payload.refresh_token.trim());
    let session: Option<RefreshSessionRow> = sqlx::query_as(
        r#"
        SELECT id, family_id, user_id, expires_at, revoked_at
        FROM sessions
        WHERE refresh_token_hash = $1
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(pool)
    .await?;

    let Some(session) = session else {
        return Err(AppError::Unauthorized(String::from(
            "Invalid refresh token.",
        )));
    };

    // Reuse detection: if an already-revoked refresh token is replayed, revoke the entire family
    if session.revoked_at.is_some() {
        tracing::warn!(family_id = %session.family_id, "refresh token reuse detected; revoking session family");
        sqlx::query(
            "UPDATE sessions SET revoked_at = NOW() WHERE family_id = $1 AND revoked_at IS NULL",
        )
        .bind(session.family_id)
        .execute(pool)
        .await?;
        return Err(AppError::Unauthorized(String::from(
            "Refresh token reuse detected. Session family revoked.",
        )));
    }

    if session.expires_at <= OffsetDateTime::now_utc() {
        return Err(AppError::Unauthorized(String::from(
            "Refresh token has expired.",
        )));
    }

    let mut tx = pool.begin().await?;

    let revoked =
        sqlx::query("UPDATE sessions SET revoked_at = NOW() WHERE id = $1 AND revoked_at IS NULL")
            .bind(session.id)
            .execute(&mut *tx)
            .await?;

    if revoked.rows_affected() == 0 {
        tx.rollback().await?;
        return Err(AppError::Unauthorized(String::from(
            "Refresh token already rotated.",
        )));
    }

    let user: UserRow = sqlx::query_as(
        r#"
        SELECT id, email, username, tag, display_name, avatar_key, banner_key, bio, profile_style, email_verified, status, custom_status, is_server_admin
        FROM users
        WHERE id = $1
        "#,
    )
    .bind(session.user_id)
    .fetch_one(&mut *tx)
    .await?;

    if !user.email_verified {
        tx.rollback().await?;
        return Err(AppError::EmailNotVerified);
    }

    let new_session_id = new_id();
    let new_refresh = generate_refresh_token();
    let new_hash = hash_refresh_token(&new_refresh);
    let expires_at =
        OffsetDateTime::now_utc() + Duration::days(state.config.auth.refresh_token_ttl_days);

    sqlx::query(
        r#"
        INSERT INTO sessions (id, family_id, user_id, refresh_token_hash, device_name, expires_at)
        SELECT $1, family_id, user_id, $2, device_name, $3
        FROM sessions
        WHERE id = $4
        "#,
    )
    .bind(new_session_id)
    .bind(new_hash)
    .bind(expires_at)
    .bind(session.id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let access_token = state
        .jwt
        .sign(user.id, new_session_id, user.is_server_admin)?;

    Ok(Json(AuthTokensResponse {
        access_token,
        refresh_token: new_refresh,
        expires_in_seconds: state.config.auth.access_token_ttl_secs,
        session_id: new_session_id,
        user: user.into(),
    }))
}

pub async fn logout(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<LogoutRequest>,
) -> Result<StatusCode, AppError> {
    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    if let Some(refresh_token) = payload.refresh_token {
        let token_hash = hash_refresh_token(refresh_token.trim());
        sqlx::query("UPDATE sessions SET revoked_at = NOW() WHERE refresh_token_hash = $1")
            .bind(token_hash)
            .execute(pool)
            .await?;
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn forgot_password(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<ForgotPasswordRequest>,
) -> Result<Json<GenericMessageResponse>, AppError> {
    let email = normalize_email(&payload.email).map_err(|e| AppError::Validation(e.to_string()))?;
    check_rate_limit(&state, &format!("forgot:{email}"), 3, 3600)?;

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let user: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT id, email_verified FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(pool)
            .await?;

    if let Some((user_id, true)) = user {
        issue_verification_code(&state, user_id, "password_reset", &email).await?;
    }

    Ok(Json(GenericMessageResponse {
        message: String::from(
            "If an account exists for this email, a password reset code has been sent.",
        ),
    }))
}

pub async fn reset_password(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<ResetPasswordRequest>,
) -> Result<Json<GenericMessageResponse>, AppError> {
    let email = normalize_email(&payload.email).map_err(|e| AppError::Validation(e.to_string()))?;
    check_rate_limit(&state, &format!("reset:{email}"), 10, 900)?;

    let code = validate_verification_code(&payload.code)
        .map_err(|e| AppError::Validation(e.to_string()))?;
    validate_password(&payload.new_password).map_err(|e| AppError::Validation(e.to_string()))?;

    let pool = state
        .db
        .as_ref()
        .ok_or_else(|| AppError::ServiceUnavailable(String::from("Database unavailable.")))?;

    let user: Option<(Uuid, bool)> =
        sqlx::query_as("SELECT id, email_verified FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(pool)
            .await?;

    let Some((user_id, true)) = user else {
        return Err(AppError::InvalidCode(String::from(
            "Invalid email or reset code.",
        )));
    };

    verify_and_consume_code(&state, user_id, "password_reset", &code).await?;

    let new_hash = hash_password(payload.new_password, argon2_settings(&state)).await?;
    sqlx::query("UPDATE users SET password_hash = $2, updated_at = NOW() WHERE id = $1")
        .bind(user_id)
        .bind(new_hash)
        .execute(pool)
        .await?;

    // Revoke all active sessions on password reset
    sqlx::query("UPDATE sessions SET revoked_at = NOW() WHERE user_id = $1 AND revoked_at IS NULL")
        .bind(user_id)
        .execute(pool)
        .await?;

    let _ = state
        .email
        .send(OutgoingEmail {
            to: email,
            subject: format!("{} — Password Changed", state.config.server_name),
            body: String::from(
                "Your Vekko account password was recently changed and all active sessions were signed out.",
            ),
        })
        .await;

    Ok(Json(GenericMessageResponse {
        message: String::from("Password updated. Please log in with your new password."),
    }))
}
