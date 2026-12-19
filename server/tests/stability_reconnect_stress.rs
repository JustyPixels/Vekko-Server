use std::sync::Arc;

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
    AuthTokensResponse, CommunityDetails, GatewayClientFrame, GatewayResumeData,
    GatewayServerEvent, GatewayServerFrame, InviteDto, Redacted, new_id,
};

async fn setup_app() -> Option<(Arc<ServerState>, Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping stability_reconnect_stress test because TEST_DATABASE_URL is not set.");
        return None;
    };

    let config = ServerConfig {
        database_url: Redacted::new(db_url),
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
    let router = build_router(state.clone());
    Some((state, router, capturer))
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

async fn connect_ws(
    addr: std::net::SocketAddr,
    token: &str,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    let url = format!("ws://{addr}/ws/v1");
    let mut req = url.into_client_request().expect("ws req");
    req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).expect("auth header"),
    );
    let (mut ws, _) = connect_async(req).await.expect("ws connect");
    let hello = ws.next().await.expect("hello").expect("ws msg");
    let frame: GatewayServerFrame =
        serde_json::from_str(hello.to_text().expect("text")).expect("parse hello");
    assert!(matches!(frame, GatewayServerFrame::Hello { .. }));
    ws
}

#[tokio::test]
async fn gateway_reconnect_resume_replays_missed_messages_and_detects_buffer_overflow() {
    let Some((state, app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "res_alice").await;
    let bob = register_and_login(&app, &capturer, "res_bob").await;

    let (st, comm_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "Reconnect Guild" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let comm: CommunityDetails = parse(comm_val);
    let ch_id = comm.channels[0].id;

    let (st, inv_val) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{}/invites", comm.community.id),
        Some(&alice.access_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let inv: InviteDto = parse(inv_val);
    let (st, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/invites/{}/join", inv.code),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let app_clone = app.clone();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app_clone).await;
    });

    let mut ws_bob = connect_ws(addr, &bob.access_token).await;

    // 1) Bob receives initial message and records seq
    let (st, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&alice.access_token),
        Some(json!({ "content": "msg-0" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let s1 = loop {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ws_bob.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("ok");
        if let WsMessage::Text(txt) = msg
            && let Ok(GatewayServerFrame::Dispatch {
                seq,
                event: GatewayServerEvent::MessageCreate(_),
            }) = serde_json::from_str(&txt)
        {
            break seq;
        }
    };

    // Bob disconnects
    let _ = ws_bob.close(None).await;
    drop(ws_bob);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    // 2) While Bob is offline, Alice sends 25 messages
    for idx in 1..=25 {
        let (st, _) = json_req(
            &app,
            Method::POST,
            &format!("/api/v1/channels/{ch_id}/messages"),
            Some(&alice.access_token),
            Some(json!({ "content": format!("missed-{idx}") })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    // Bob reconnects and sends RESUME
    let mut ws_bob_2 = connect_ws(addr, &bob.access_token).await;
    let resume = serde_json::to_string(&GatewayClientFrame::Resume {
        d: GatewayResumeData { last_seq: s1 },
    })
    .unwrap();
    ws_bob_2.send(WsMessage::Text(resume.into())).await.unwrap();

    let mut replayed = Vec::new();
    let mut last_seq = s1;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while replayed.len() < 25 {
        let msg = tokio::time::timeout_at(deadline, ws_bob_2.next())
            .await
            .expect("timed out waiting for replayed messages")
            .expect("open")
            .expect("ok");
        if let WsMessage::Text(txt) = msg
            && let Ok(GatewayServerFrame::Dispatch {
                seq,
                event: GatewayServerEvent::MessageCreate(m),
            }) = serde_json::from_str(&txt)
        {
            assert!(seq > last_seq, "replayed seq must be strictly ascending");
            last_seq = seq;
            replayed.push(m.content);
        }
    }
    assert_eq!(replayed.len(), 25);
    assert_eq!(replayed[0], "missed-1");
    assert_eq!(replayed[24], "missed-25");

    // 3) Overflow MAX_REPLAY_BUFFER (256) while Bob is disconnected -> expect INVALID_SESSION
    let _ = ws_bob_2.close(None).await;
    drop(ws_bob_2);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    for i in 0..270 {
        state
            .gateway
            .publish_to_users(
                &[bob.user.id],
                GatewayServerEvent::TypingStart {
                    channel_id: ch_id,
                    user_id: alice.user.id,
                    display_name: format!("Alice-{i}"),
                    expires_in_ms: 1000,
                },
            )
            .await;
    }

    let mut ws_bob_3 = connect_ws(addr, &bob.access_token).await;
    let stale_resume = serde_json::to_string(&GatewayClientFrame::Resume {
        d: GatewayResumeData { last_seq },
    })
    .unwrap();
    ws_bob_3
        .send(WsMessage::Text(stale_resume.into()))
        .await
        .unwrap();

    let invalid = loop {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(5), ws_bob_3.next())
            .await
            .expect("timeout")
            .expect("open")
            .expect("ok");
        if let WsMessage::Text(txt) = msg
            && let Ok(GatewayServerFrame::InvalidSession { d }) = serde_json::from_str(&txt)
        {
            break d;
        }
    };
    assert!(invalid.resync_required);

    server_task.abort();
}

#[tokio::test]
async fn message_rate_limit_returns_429_with_retry_after() {
    let Some((_state, app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "rl_alice").await;
    let (st, comm_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "RateLimit Guild" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let comm: CommunityDetails = parse(comm_val);
    let ch_id = comm.channels[0].id;

    for i in 0..60 {
        let (st, _) = json_req(
            &app,
            Method::POST,
            &format!("/api/v1/channels/{ch_id}/messages"),
            Some(&alice.access_token),
            Some(json!({ "content": format!("burst-{i}") })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    let req_61 = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/v1/channels/{ch_id}/messages"))
        .header("authorization", format!("Bearer {}", alice.access_token))
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&json!({ "content": "burst-60" })).unwrap(),
        ))
        .unwrap();
    let resp_61 = app.oneshot(req_61).await.unwrap();
    assert_eq!(resp_61.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(resp_61.headers().contains_key("retry-after"));
}
