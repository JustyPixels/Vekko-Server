use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tower::ServiceExt;
use vekko_server::{
    ServerConfig, ServerState,
    config::AuthConfig,
    db,
    email::{CapturingEmailSender, EmailTransport},
    routes::build_router,
};
use vox_protocol::{
    AuthTokensResponse, ChannelDto, ChannelPermissionsResponse, CommunityDetails, InviteDto,
    Permissions, RoleDto, new_id,
};

async fn setup_app() -> Option<(Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping communities_integration test because TEST_DATABASE_URL is not set.");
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
        Some(pool),
        EmailTransport::Capturing(capturer.clone()),
    );
    Some((build_router(state), capturer))
}

async fn json_req(
    app: &Router,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let req_body = match body {
        Some(v) => {
            builder = builder.header("content-type", "application/json");
            Body::from(serde_json::to_vec(&v).expect("serialize"))
        }
        None => Body::empty(),
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).expect("build req"))
        .await
        .expect("exec");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 256).await.expect("read");
    let val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, val)
}

fn decode<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).expect("decode")
}

async fn register_verified_user(
    app: &Router,
    capturer: &CapturingEmailSender,
    prefix: &str,
) -> AuthTokensResponse {
    let uid = new_id().simple().to_string();
    let email = format!("{prefix}_{uid}@example.com");
    let username = format!("{prefix}_{}", &uid[..10]);
    let password = "correct-horse-battery-staple";

    let (s, _) = json_req(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({ "email": email, "username": username, "password": password })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    let body = capturer.sent_emails().last().expect("email").body.clone();
    let code = body
        .split(|c: char| !c.is_ascii_digit())
        .find(|tok| tok.len() == 6)
        .expect("6-digit code")
        .to_string();

    let (s, resp) = json_req(
        app,
        Method::POST,
        "/api/v1/auth/verify-email",
        None,
        Some(json!({ "email": email, "code": code })),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    decode(resp)
}

#[tokio::test]
async fn communities_invites_rbac_overwrites_and_enforcement() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_verified_user(&app, &capturer, "alice").await;
    let bob = register_verified_user(&app, &capturer, "bob").await;
    let carol = register_verified_user(&app, &capturer, "carol").await;

    // 1. Alice creates community -> default @everyone + #general + Lounge
    let (s, body) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "Vekko Engineering", "description": "Core Rust team" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let created: CommunityDetails = decode(body);
    let comm_id = created.community.id;
    assert_eq!(created.channels.len(), 2);
    assert_eq!(created.roles.len(), 1);
    let everyone_role_id = created.roles[0].id;
    let general_channel_id = created.channels[0].id;

    // Non-member Bob gets 403 on community & channels
    let (s, _) = json_req(
        &app,
        Method::GET,
        &format!("/api/v1/communities/{comm_id}"),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // 2. Alice creates invite (max_uses = 1); Bob joins; Carol is rejected
    let (s, body) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{comm_id}/invites"),
        Some(&alice.access_token),
        Some(json!({ "max_uses": 1 })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let invite: InviteDto = decode(body);

    let (s, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/invites/{}/join", invite.code),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);

    let (s, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/invites/{}/join", invite.code),
        Some(&carol.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // 3. Server-authoritative RBAC: regular member Bob is denied admin/mod actions
    let (s, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{comm_id}/channels"),
        Some(&bob.access_token),
        Some(json!({ "name": "unauthorized", "kind": "text" })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, _) = json_req(
        &app,
        Method::PATCH,
        &format!("/api/v1/communities/{comm_id}"),
        Some(&bob.access_token),
        Some(json!({ "name": "Hacked" })),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, _) = json_req(
        &app,
        Method::DELETE,
        &format!("/api/v1/communities/{comm_id}"),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // 4. Alice creates Moderator role and assigns it to Bob
    let mod_perms = Permissions::MANAGE_CHANNELS
        .union(Permissions::MANAGE_MEMBERS)
        .bits();
    let (s, body) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{comm_id}/roles"),
        Some(&alice.access_token),
        Some(json!({ "name": "Moderator", "permissions": mod_perms })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let mod_role: RoleDto = decode(body);

    let (s, _) = json_req(
        &app,
        Method::PUT,
        &format!(
            "/api/v1/communities/{comm_id}/members/{}/roles/{}",
            bob.user.id, mod_role.id
        ),
        Some(&alice.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Bob can now create a voice channel, but still cannot delete the community or kick Alice
    let (s, body) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{comm_id}/channels"),
        Some(&bob.access_token),
        Some(json!({ "name": "Mod Room", "kind": "voice" })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);
    let created_ch: ChannelDto = decode(body);
    assert_eq!(created_ch.kind, "voice");

    let (s, _) = json_req(
        &app,
        Method::DELETE,
        &format!("/api/v1/communities/{comm_id}/members/{}", alice.user.id),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // 5. Channel permission overwrites: deny SEND_MESSAGES on @everyone, then allow for Bob
    let (s, _) = json_req(
        &app,
        Method::PUT,
        &format!("/api/v1/channels/{general_channel_id}/overwrites"),
        Some(&alice.access_token),
        Some(json!({
            "target_type": "role",
            "target_id": everyone_role_id,
            "allow_mask": 0,
            "deny_mask": Permissions::SEND_MESSAGES.bits()
        })),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let (s, body) = json_req(
        &app,
        Method::GET,
        &format!("/api/v1/channels/{general_channel_id}/permissions/me"),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let bob_perms: ChannelPermissionsResponse = decode(body);
    assert!(!Permissions::from_bits(bob_perms.permissions).contains(Permissions::SEND_MESSAGES));

    // Member-specific allow overwrite restores SEND_MESSAGES for Bob
    let (s, _) = json_req(
        &app,
        Method::PUT,
        &format!("/api/v1/channels/{general_channel_id}/overwrites"),
        Some(&alice.access_token),
        Some(json!({
            "target_type": "member",
            "target_id": bob.user.id,
            "allow_mask": Permissions::SEND_MESSAGES.bits(),
            "deny_mask": 0
        })),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let (s, body) = json_req(
        &app,
        Method::GET,
        &format!("/api/v1/channels/{general_channel_id}/permissions/me"),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let bob_perms_after: ChannelPermissionsResponse = decode(body);
    assert!(
        Permissions::from_bits(bob_perms_after.permissions).contains(Permissions::SEND_MESSAGES)
    );
}
