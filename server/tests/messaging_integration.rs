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
    AuthTokensResponse, CommunityDetails, DmThreadDto, GatewayClientFrame, GatewayResumeData,
    GatewayServerEvent, GatewayServerFrame, InviteDto, MessageDto, MessagePageResponse,
    ReadStateDto, new_id,
};

async fn setup_app() -> Option<(Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping messaging_integration test because TEST_DATABASE_URL is not set.");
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

async fn json_req_with_headers(
    app: &Router,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    idempotency_key: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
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

    let (st, _) = json_req_with_headers(
        app,
        Method::POST,
        "/api/v1/auth/register",
        None,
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

    let (st, _) = json_req_with_headers(
        app,
        Method::POST,
        "/api/v1/auth/verify-email",
        None,
        None,
        Some(json!({ "email": email, "code": code })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, tokens_val) = json_req_with_headers(
        app,
        Method::POST,
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    parse(tokens_val)
}

#[tokio::test]
async fn messaging_idempotency_pagination_edit_delete_reactions_and_read_states() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "msg_alice").await;
    let bob = register_and_login(&app, &capturer, "msg_bob").await;

    let (st, comm_val) = json_req_with_headers(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        None,
        Some(json!({ "name": "Messaging Guild" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let community: CommunityDetails = parse(comm_val);
    let channel_id = community.channels[0].id;

    let (st, inv_val) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{}/invites", community.community.id),
        Some(&alice.access_token),
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let invite: InviteDto = parse(inv_val);

    let (st, _) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/invites/{}/join", invite.code),
        Some(&bob.access_token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Idempotent send
    let nonce = new_id().to_string();
    let (st, m1_val) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{channel_id}/messages"),
        Some(&alice.access_token),
        Some(&nonce),
        Some(json!({ "content": "First message" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let m1: MessageDto = parse(m1_val);

    let (st_dup, m1_dup_val) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{channel_id}/messages"),
        Some(&alice.access_token),
        Some(&nonce),
        Some(json!({ "content": "First message" })),
    )
    .await;
    assert_eq!(st_dup, StatusCode::OK);
    let m1_dup: MessageDto = parse(m1_dup_val);
    assert_eq!(m1.id, m1_dup.id);

    let (st, m2_val) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{channel_id}/messages"),
        Some(&bob.access_token),
        None,
        Some(json!({ "content": "Second reply", "reply_to_id": m1.id })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let m2: MessageDto = parse(m2_val);
    assert_eq!(m2.reply_to_id, Some(m1.id));

    let (st, m3_val) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{channel_id}/messages"),
        Some(&alice.access_token),
        None,
        Some(json!({ "content": "Third message" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let m3: MessageDto = parse(m3_val);

    // Keyset pagination: limit=2 returns [m2, m3] with has_more=true
    let (st, page1_val) = json_req_with_headers(
        &app,
        Method::GET,
        &format!("/api/v1/channels/{channel_id}/messages?limit=2"),
        Some(&bob.access_token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let page1: MessagePageResponse = parse(page1_val);
    assert!(page1.has_more);
    assert_eq!(page1.items.len(), 2);
    assert_eq!(page1.items[0].id, m2.id);
    assert_eq!(page1.items[1].id, m3.id);

    let (st, page2_val) = json_req_with_headers(
        &app,
        Method::GET,
        &format!(
            "/api/v1/channels/{channel_id}/messages?limit=2&before={}",
            page1.items[0].id
        ),
        Some(&bob.access_token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let page2: MessagePageResponse = parse(page2_val);
    assert!(!page2.has_more);
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].id, m1.id);

    // Edit & Delete RBAC
    let (st_forbid, _) = json_req_with_headers(
        &app,
        Method::PATCH,
        &format!("/api/v1/channels/{channel_id}/messages/{}", m1.id),
        Some(&bob.access_token),
        None,
        Some(json!({ "content": "Bob hijack" })),
    )
    .await;
    assert_eq!(st_forbid, StatusCode::FORBIDDEN);

    let (st_edit, edited_val) = json_req_with_headers(
        &app,
        Method::PATCH,
        &format!("/api/v1/channels/{channel_id}/messages/{}", m1.id),
        Some(&alice.access_token),
        None,
        Some(json!({ "content": "First message edited" })),
    )
    .await;
    assert_eq!(st_edit, StatusCode::OK);
    let edited: MessageDto = parse(edited_val);
    assert_eq!(edited.content, "First message edited");
    assert!(edited.edited_at.is_some());

    // Reactions
    let (st, _) = json_req_with_headers(
        &app,
        Method::PUT,
        &format!(
            "/api/v1/channels/{channel_id}/messages/{}/reactions/+1",
            m1.id
        ),
        Some(&bob.access_token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // Read states
    let (st, rs_val) = json_req_with_headers(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{channel_id}/read"),
        Some(&bob.access_token),
        None,
        Some(json!({ "last_read_msg_id": m3.id })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let rs: ReadStateDto = parse(rs_val);
    assert_eq!(rs.unread_count, 0);

    // Delete by bob on alice's message -> 403; delete by alice -> 204
    let (st, _) = json_req_with_headers(
        &app,
        Method::DELETE,
        &format!("/api/v1/channels/{channel_id}/messages/{}", m3.id),
        Some(&bob.access_token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let (st, _) = json_req_with_headers(
        &app,
        Method::DELETE,
        &format!("/api/v1/channels/{channel_id}/messages/{}", m3.id),
        Some(&alice.access_token),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let pool = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").expect("test db"))
        .await
        .expect("connect");
    sqlx::query("UPDATE roles SET permissions = $1 WHERE community_id = $2 AND is_default")
        .bind(vox_protocol::Permissions::SEND_MESSAGES.to_i64_bits())
        .bind(community.community.id)
        .execute(&pool)
        .await
        .expect("restrict member");
    let path = format!("/api/v1/channels/{channel_id}/messages");
    for (method, url) in [
        (Method::GET, path.clone()),
        (Method::PUT, format!("{path}/{}/reactions/+1", m1.id)),
    ] {
        let (status, _) =
            json_req_with_headers(&app, method, &url, Some(&bob.access_token), None, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, val) = json_req_with_headers(
        &app,
        Method::POST,
        &path,
        Some(&bob.access_token),
        None,
        Some(json!({"content":"https://example.org"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(val["embeds_allowed"], false);
}

#[tokio::test]
async fn dm_threads_and_gateway_live_dispatch_and_resume() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "ws_alice").await;
    let bob = register_and_login(&app, &capturer, "ws_bob").await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let http = reqwest::Client::new();
    let base_url = format!("http://{addr}");

    // Open DM between Alice and Bob
    let dm_resp = http
        .post(format!("{base_url}/api/v1/dms"))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "target_user_id": bob.user.id }))
        .send()
        .await
        .expect("open dm");
    assert!(dm_resp.status().is_success());
    let dm: DmThreadDto = dm_resp.json().await.expect("parse DmThreadDto");

    // Connect Bob to /ws/v1
    let ws_url = format!("ws://{addr}/ws/v1");
    let mut req = ws_url.as_str().into_client_request().expect("ws req");
    req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", bob.access_token)).expect("hdr"),
    );
    let (mut ws_stream, _) = connect_async(req).await.expect("ws connect");

    // Expect Hello
    let hello_msg = ws_stream.next().await.expect("hello frame").expect("ws ok");
    let WsMessage::Text(hello_text) = hello_msg else {
        panic!("expected text Hello frame");
    };
    let hello_frame: GatewayServerFrame = serde_json::from_str(&hello_text).expect("parse Hello");
    assert!(matches!(hello_frame, GatewayServerFrame::Hello { .. }));

    // Send Heartbeat -> expect HeartbeatAck
    let hb = serde_json::to_string(&GatewayClientFrame::Heartbeat { d: None }).expect("ser hb");
    ws_stream
        .send(WsMessage::Text(hb.into()))
        .await
        .expect("send hb");
    let ack_msg = ws_stream.next().await.expect("ack").expect("ws ok");
    let WsMessage::Text(ack_text) = ack_msg else {
        panic!("expected text HeartbeatAck frame");
    };
    let ack_frame: GatewayServerFrame = serde_json::from_str(&ack_text).expect("parse ack");
    assert!(matches!(ack_frame, GatewayServerFrame::HeartbeatAck));

    // Alice sends DM -> Bob receives MESSAGE_CREATE
    let msg_resp = http
        .post(format!(
            "{base_url}/api/v1/channels/{}/messages",
            dm.channel_id
        ))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "content": "Hello Bob over WS!" }))
        .send()
        .await
        .expect("send dm");
    assert_eq!(msg_resp.status(), reqwest::StatusCode::CREATED);

    let mut received_seq = 0;
    while let Some(Ok(WsMessage::Text(text))) = ws_stream.next().await {
        let frame: GatewayServerFrame = serde_json::from_str(&text).expect("parse frame");
        if let GatewayServerFrame::Dispatch {
            seq,
            event: GatewayServerEvent::MessageCreate(msg),
        } = frame
        {
            assert_eq!(msg.content, "Hello Bob over WS!");
            received_seq = seq;
            break;
        }
    }
    assert!(received_seq > 0);

    // Disconnect Bob, Alice sends another message, Bob reconnects and sends RESUME
    let _ = ws_stream.close(None).await;
    drop(ws_stream);

    let msg2_resp = http
        .post(format!(
            "{base_url}/api/v1/channels/{}/messages",
            dm.channel_id
        ))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "content": "Missed while offline!" }))
        .send()
        .await
        .expect("send dm 2");
    assert_eq!(msg2_resp.status(), reqwest::StatusCode::CREATED);

    let mut req2 = ws_url.as_str().into_client_request().expect("ws req2");
    req2.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", bob.access_token)).expect("hdr2"),
    );
    let (mut ws2, _) = connect_async(req2).await.expect("ws reconnect");
    let _hello2 = ws2.next().await.expect("hello2").expect("ws ok");

    let resume = serde_json::to_string(&GatewayClientFrame::Resume {
        d: GatewayResumeData {
            last_seq: received_seq,
        },
    })
    .expect("ser resume");
    ws2.send(WsMessage::Text(resume.into()))
        .await
        .expect("send resume");

    let replayed = ws2.next().await.expect("replayed").expect("ws ok");
    let WsMessage::Text(replayed_text) = replayed else {
        panic!("expected replayed text frame");
    };
    let replayed_frame: GatewayServerFrame =
        serde_json::from_str(&replayed_text).expect("parse replayed");
    match replayed_frame {
        GatewayServerFrame::Dispatch {
            seq,
            event: GatewayServerEvent::MessageCreate(msg),
        } => {
            assert_eq!(seq, received_seq + 1);
            assert_eq!(msg.content, "Missed while offline!");
        }
        other => panic!("unexpected frame on resume: {other:?}"),
    }

    server_handle.abort();
}
