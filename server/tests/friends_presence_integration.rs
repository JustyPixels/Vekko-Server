use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use futures_util::{SinkExt, StreamExt};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{
        Message as WsMessage,
        client::IntoClientRequest,
        http::header::{AUTHORIZATION, HeaderValue},
    },
};
use tower::ServiceExt;
use vekko_server::{
    ServerConfig, ServerState,
    config::AuthConfig,
    db,
    email::{CapturingEmailSender, EmailTransport},
    routes::build_router,
};
use vox_protocol::{
    AuthTokensResponse, FriendsOverviewResponse, GatewayClientFrame, GatewayServerEvent,
    GatewayServerFrame, PresenceUpdateData, SendFriendRequestResponse, new_id,
};

async fn setup_app() -> Option<(Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!(
            "Skipping friends_presence_integration test because TEST_DATABASE_URL is not set."
        );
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

fn parse<T: DeserializeOwned>(val: Value) -> T {
    serde_json::from_value(val).expect("valid DTO")
}

async fn register_and_login(
    app: &Router,
    capturer: &CapturingEmailSender,
    prefix: &str,
) -> AuthTokensResponse {
    let unique = new_id().simple().to_string();
    let email = format!("{prefix}_{unique}@example.com");
    let username = format!("{prefix}_{}", &unique[..10]);
    let password = "CorrectHorseBattery99!";

    let (st, _) = json_req(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
        Some(json!({
            "email": email,
            "username": username,
            "display_name": prefix,
            "password": password
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let code = capturer
        .sent_emails()
        .into_iter()
        .rev()
        .find(|m| m.to == email)
        .and_then(|m| {
            m.body
                .split_whitespace()
                .find(|w| w.len() == 6 && w.chars().all(|c| c.is_ascii_digit()))
                .map(str::to_string)
        })
        .expect("verification code captured");

    let (st, _) = json_req(
        app,
        Method::POST,
        "/api/v1/auth/verify-email",
        None,
        Some(json!({ "email": email, "code": code })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, tokens_val) = json_req(
        app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    parse(tokens_val)
}

#[tokio::test]
async fn friends_requests_reciprocal_accept_remove_and_blocking() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "fr_alice").await;
    let bob = register_and_login(&app, &capturer, "fr_bob").await;
    let carol = register_and_login(&app, &capturer, "fr_carol").await;

    // Alice sends friend request to Bob
    let (st, req_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/friends/requests",
        Some(&alice.access_token),
        Some(json!({ "username": bob.user.username })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let sent: SendFriendRequestResponse = parse(req_val);
    assert_eq!(sent.status, "pending");
    let req_id = sent.request.expect("outgoing request").id;

    // Bob lists friends and accepts
    let (st, ov_val) = json_req(
        &app,
        Method::GET,
        "/api/v1/friends",
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ov: FriendsOverviewResponse = parse(ov_val);
    assert_eq!(ov.incoming_requests.len(), 1);

    let (st, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/friends/requests/{req_id}/accept"),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Reciprocal request auto-accept: Alice -> Carol, then Carol -> Alice
    let (st, _) = json_req(
        &app,
        Method::POST,
        "/api/v1/friends/requests",
        Some(&alice.access_token),
        Some(json!({ "username": carol.user.username })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, auto_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/friends/requests",
        Some(&carol.access_token),
        Some(json!({ "username": alice.user.username })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let auto_res: SendFriendRequestResponse = parse(auto_val);
    assert_eq!(auto_res.status, "accepted");

    // Alice blocks Bob -> removes friendship, blocks DMs and future friend requests
    let (st, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/blocks/{}", bob.user.id),
        Some(&alice.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st_dm, _) = json_req(
        &app,
        Method::POST,
        "/api/v1/dms",
        Some(&bob.access_token),
        Some(json!({ "target_user_id": alice.user.id })),
    )
    .await;
    assert_eq!(st_dm, StatusCode::FORBIDDEN);

    let (st_fr, _) = json_req(
        &app,
        Method::POST,
        "/api/v1/friends/requests",
        Some(&bob.access_token),
        Some(json!({ "username": alice.user.username })),
    )
    .await;
    assert_eq!(st_fr, StatusCode::FORBIDDEN);

    // Alice unblocks Bob -> Bob can send friend request again
    let (st_unblock, _) = json_req(
        &app,
        Method::DELETE,
        &format!("/api/v1/blocks/{}", bob.user.id),
        Some(&alice.access_token),
        None,
    )
    .await;
    assert_eq!(st_unblock, StatusCode::NO_CONTENT);

    let (st_retry, _) = json_req(
        &app,
        Method::POST,
        "/api/v1/friends/requests",
        Some(&bob.access_token),
        Some(json!({ "username": alice.user.username })),
    )
    .await;
    assert_eq!(st_retry, StatusCode::CREATED);
}

#[tokio::test]
async fn gateway_live_presence_and_friend_events() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "pr_alice").await;
    let bob = register_and_login(&app, &capturer, "pr_bob").await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let http = reqwest::Client::new();
    let base_url = format!("http://{addr}");

    // Make Alice and Bob friends first
    let send_resp = http
        .post(format!("{base_url}/api/v1/friends/requests"))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "username": bob.user.username }))
        .send()
        .await
        .expect("send fr");
    assert_eq!(send_resp.status(), reqwest::StatusCode::CREATED);
    let sent: SendFriendRequestResponse = send_resp.json().await.expect("parse");
    let req_id = sent.request.expect("req").id;

    let accept_resp = http
        .post(format!(
            "{base_url}/api/v1/friends/requests/{req_id}/accept"
        ))
        .bearer_auth(&bob.access_token)
        .json(&json!({}))
        .send()
        .await
        .expect("accept");
    assert_eq!(accept_resp.status(), reqwest::StatusCode::OK);

    // Connect Alice to /ws/v1
    let ws_url = format!("ws://{addr}/ws/v1");
    let mut req_a = ws_url.as_str().into_client_request().expect("ws req");
    req_a.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", alice.access_token)).expect("hdr"),
    );
    let (mut ws_alice, _) = connect_async(req_a).await.expect("alice connect");
    let _ = ws_alice.next().await.expect("alice hello");

    // Connect Bob -> Alice receives PresenceUpdate("online")
    let mut req_b = ws_url.as_str().into_client_request().expect("ws req b");
    req_b.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", bob.access_token)).expect("hdr"),
    );
    let (mut ws_bob, _) = connect_async(req_b).await.expect("bob connect");
    let _ = ws_bob.next().await.expect("bob hello");

    while let Some(Ok(WsMessage::Text(text))) = ws_alice.next().await {
        let frame: GatewayServerFrame = serde_json::from_str(&text).expect("parse");
        if let GatewayServerFrame::Dispatch {
            event:
                GatewayServerEvent::PresenceUpdate {
                    user_id, status, ..
                },
            ..
        } = frame
            && user_id == bob.user.id
        {
            assert_eq!(status, "online");
            break;
        }
    }

    // Bob sends PRESENCE_UPDATE("dnd", "In a focus sprint") -> Alice receives it
    let update = serde_json::to_string(&GatewayClientFrame::PresenceUpdate {
        d: PresenceUpdateData {
            status: String::from("dnd"),
            custom_status: Some(String::from("In a focus sprint")),
        },
    })
    .expect("ser");
    ws_bob
        .send(WsMessage::Text(update.into()))
        .await
        .expect("send presence");

    while let Some(Ok(WsMessage::Text(text))) = ws_alice.next().await {
        let frame: GatewayServerFrame = serde_json::from_str(&text).expect("parse");
        if let GatewayServerFrame::Dispatch {
            event:
                GatewayServerEvent::PresenceUpdate {
                    user_id,
                    status,
                    custom_status,
                },
            ..
        } = frame
            && user_id == bob.user.id
        {
            assert_eq!(status, "dnd");
            assert_eq!(custom_status.as_deref(), Some("In a focus sprint"));
            break;
        }
    }

    // Bob disconnects -> Alice receives PresenceUpdate("offline")
    let _ = ws_bob.close(None).await;
    drop(ws_bob);

    while let Some(Ok(WsMessage::Text(text))) = ws_alice.next().await {
        let frame: GatewayServerFrame = serde_json::from_str(&text).expect("parse");
        if let GatewayServerFrame::Dispatch {
            event:
                GatewayServerEvent::PresenceUpdate {
                    user_id, status, ..
                },
            ..
        } = frame
            && user_id == bob.user.id
        {
            assert_eq!(status, "offline");
            break;
        }
    }

    server_handle.abort();
}
