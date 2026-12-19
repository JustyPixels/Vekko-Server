use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use vekko_server::{
    ServerConfig, ServerState,
    config::AuthConfig,
    db,
    email::{CapturingEmailSender, EmailTransport},
    routes::build_router,
};
use vox_protocol::{
    ApiErrorCode, ApiErrorEnvelope, AuthTokensResponse, RegisterResponse, SessionSummary,
    SmtpTestResponse, UserProfile, new_id,
};

async fn setup_test_app() -> Option<(Router, PgPool, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping auth_integration test because TEST_DATABASE_URL is not set.");
        return None;
    };

    let config = ServerConfig {
        database_url: vox_protocol::Redacted::new(db_url),
        auth: AuthConfig {
            argon2_memory_kib: 4096,
            argon2_time_cost: 1,
            argon2_parallelism: 1,
            ..AuthConfig::default()
        },
        ..ServerConfig::default()
    };

    let pool = db::create_pool(&config).await.expect("connect test DB");
    db::run_migrations(&pool).await.expect("run migrations");

    let capturer = CapturingEmailSender::new();
    let state = ServerState::with_email_transport(
        config,
        Some(pool.clone()),
        EmailTransport::Capturing(capturer.clone()),
    );

    Some((build_router(state), pool, capturer))
}

async fn json_request(
    app: &Router,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let req_body = match body {
        Some(v) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v).expect("serialize json"))
        }
        None => Body::empty(),
    };

    let resp = app
        .clone()
        .oneshot(builder.body(req_body).expect("build request"))
        .await
        .expect("execute request");

    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = to_bytes(resp.into_body(), 1024 * 256)
        .await
        .expect("read body");
    let json_val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, json_val, headers)
}

fn decode<T: DeserializeOwned>(val: Value) -> T {
    serde_json::from_value(val).expect("decode expected JSON")
}

fn extract_6_digit_code(body: &str) -> String {
    body.split(|c: char| !c.is_ascii_digit())
        .find(|s| s.len() == 6)
        .expect("email body should contain 6-digit code")
        .to_string()
}

#[tokio::test]
async fn registration_verification_lockout_login_refresh_reuse_and_recovery() {
    let Some((app, pool, capturer)) = setup_test_app().await else {
        return;
    };

    let unique = new_id().simple().to_string();
    let email = format!("alice_{unique}@example.com");
    let username = format!("alice_{}", &unique[..10]);
    let password = "correct-horse-battery-staple";

    // 1. Register
    let (status, body, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": email, "username": username, "password": password })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let reg: RegisterResponse = decode(body);
    assert!(reg.verification_required);

    // Verify plaintext code is NOT stored in DB
    let emails = capturer.sent_emails();
    assert_eq!(emails.len(), 1);
    let code1 = extract_6_digit_code(&emails[0].body);

    let stored_hmac: Vec<u8> = sqlx::query_scalar(
        "SELECT code_hmac FROM email_verification_codes evc JOIN users u ON u.id = evc.user_id WHERE u.email = $1",
    )
    .bind(&email)
    .fetch_one(&pool)
    .await
    .expect("fetch code hmac");
    assert_ne!(stored_hmac, code1.as_bytes());

    // 2. Unverified login is blocked (403 EmailNotVerified)
    let (status, body, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let err: ApiErrorEnvelope = decode(body);
    assert_eq!(err.error.code, ApiErrorCode::EmailNotVerified);

    // 3. 5 wrong verification attempts invalidate the code
    let wrong_code = if code1 == "000000" {
        "999999"
    } else {
        "000000"
    };
    for _ in 0..5 {
        let (s, _, _) = json_request(
            &app,
            Method::POST,
            "/api/v1/auth/verify-email",
            None,
            Some(json!({ "email": email, "code": wrong_code })),
        )
        .await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    // Even the real code1 is now locked out
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/verify-email",
        None,
        Some(json!({ "email": email, "code": code1 })),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // 4. Bypass cooldown in DB for test and resend verification code
    sqlx::query("DELETE FROM email_verification_codes WHERE user_id = (SELECT id FROM users WHERE email = $1)")
        .bind(&email)
        .execute(&pool)
        .await
        .expect("cleanup");

    // Verify anti-enumeration for unknown email
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/resend-verification",
        None,
        Some(json!({ "email": "nobody_unknown@example.com" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/resend-verification",
        None,
        Some(json!({ "email": email })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let code2 = extract_6_digit_code(&capturer.sent_emails().last().expect("resent").body);
    let (s, body, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/verify-email",
        None,
        Some(json!({ "email": email, "code": code2, "device_name": "Test Windows" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let tokens1: AuthTokensResponse = decode(body);
    assert!(tokens1.user.email_verified);

    // 5. Refresh rotation & reuse theft detection
    let (s, body, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        Some(json!({ "refresh_token": tokens1.refresh_token })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let tokens2: AuthTokensResponse = decode(body);
    assert_ne!(tokens2.refresh_token, tokens1.refresh_token);

    // Replay old tokens1.refresh_token -> must fail 401 AND revoke tokens2's session!
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        Some(json!({ "refresh_token": tokens1.refresh_token })),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (s, _, _) = json_request(
        &app,
        Method::GET,
        "/api/v1/users/me",
        Some(&tokens2.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // 6. Fresh login + profile update + sessions list
    let (s, body, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email, "password": password, "device_name": "Device A" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let session_a: AuthTokensResponse = decode(body);

    let (s, body, _) = json_request(
        &app,
        Method::PATCH,
        "/api/v1/users/me",
        Some(&session_a.access_token),
        Some(json!({ "display_name": "Alice Updated", "custom_status": "Testing Phase 4" })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let updated_profile: UserProfile = decode(body);
    assert_eq!(updated_profile.display_name, "Alice Updated");

    let (s, body, _) = json_request(
        &app,
        Method::GET,
        "/api/v1/sessions",
        Some(&session_a.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let sessions: Vec<SessionSummary> = decode(body);
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0].is_current);

    // 7. Admin SMTP test rejects non-admin (403) and succeeds for admin (200)
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/admin/smtp/test",
        Some(&session_a.access_token),
        Some(json!({ "recipient_email": email })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    sqlx::query("UPDATE users SET is_server_admin = TRUE WHERE id = $1")
        .bind(session_a.user.id)
        .execute(&pool)
        .await
        .expect("promote admin");

    let (s, body, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/admin/smtp/test",
        Some(&session_a.access_token),
        Some(json!({ "recipient_email": email })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let smtp_res: SmtpTestResponse = decode(body);
    assert!(smtp_res.success);

    // 8. Password recovery revokes all active sessions
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/forgot-password",
        None,
        Some(json!({ "email": email })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let reset_code =
        extract_6_digit_code(&capturer.sent_emails().last().expect("reset email").body);
    let new_password = "another-super-strong-passphrase";
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/reset-password",
        None,
        Some(json!({ "email": email, "code": reset_code, "new_password": new_password })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // Old session_a must now be revoked
    let (s, _, _) = json_request(
        &app,
        Method::GET,
        "/api/v1/users/me",
        Some(&session_a.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // Login with new password succeeds
    let (s, _, _) = json_request(
        &app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email, "password": new_password })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    // 9. Rate limiting on burst login attempts (10 allowed per 300s; we used 2 above -> 9 more hits 429)
    let mut got_429 = false;
    for _ in 0..12 {
        let (s, _, headers) = json_request(
            &app,
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "email": email, "password": "wrong-password-123" })),
        )
        .await;
        if s == StatusCode::TOO_MANY_REQUESTS {
            assert!(headers.contains_key("retry-after"));
            got_429 = true;
            break;
        }
    }
    assert!(got_429, "expected 429 Too Many Requests on login burst");
}
