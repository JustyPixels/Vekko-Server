use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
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
    config::{AuthConfig, LiveKitConfig, TurnConfig},
    db,
    email::{CapturingEmailSender, EmailTransport},
    livekit::LiveKitClaims,
    routes::build_router,
};
use vox_protocol::{
    AuthTokensResponse, CallIdData, CallInviteData, CommunityDetails, GatewayClientFrame,
    GatewayServerEvent, GatewayServerFrame, InviteDto, Permissions, Redacted, RoleDto,
    SfuTokenResponse, VoiceChannelStateDto, new_id,
};

async fn setup_app() -> Option<(Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping sfu_voice_integration test because TEST_DATABASE_URL is not set.");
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
        turn: TurnConfig {
            p2p_allowed: true,
            ..TurnConfig::default()
        },
        sfu: vekko_server::config::SfuConfig {
            backend: vox_protocol::SfuBackendKind::Livekit,
            ..Default::default()
        },
        livekit: LiveKitConfig {
            url: Some(String::from("ws://127.0.0.1:7880")),
            api_key: Some(String::from("devkey")),
            api_secret: Some(Redacted::new(String::from(
                "dev_livekit_secret_change_in_prod",
            ))),
            token_ttl_secs: 3600,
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
async fn voice_channel_token_rbac_and_live_voice_states() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "vc_alice").await;
    let bob = register_and_login(&app, &capturer, "vc_bob").await;

    let (st, comm_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "SFU Community" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let comm: CommunityDetails = parse(comm_val);
    let voice_channel = comm
        .channels
        .iter()
        .find(|c| c.kind == "voice")
        .expect("default voice channel")
        .clone();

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

    // Mint LiveKit token for Alice -> can_publish = true
    let (st, tok_val) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/voice/channels/{}/token", voice_channel.id),
        Some(&alice.access_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tok: SfuTokenResponse = parse(tok_val);
    assert!(tok.can_publish);
    assert_eq!(tok.room_name, format!("voice_{}", voice_channel.id));

    let parts: Vec<&str> = tok.token.split('.').collect();
    let claims: LiveKitClaims =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).expect("b64")).expect("claims");
    assert_eq!(claims.video.room, tok.room_name);
    assert!(claims.video.can_publish);

    // Check community voice states shows Alice
    let (st, states_val) = json_req(
        &app,
        Method::GET,
        &format!("/api/v1/communities/{}/voice-states", comm.community.id),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let states: Vec<VoiceChannelStateDto> = parse(states_val);
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].participants[0].user_id, alice.user.id);

    // Deny CONNECT_VOICE for @everyone on this voice channel -> Bob gets 403
    let everyone_role: &RoleDto = comm
        .roles
        .iter()
        .find(|r| r.is_default)
        .expect("default role");
    let (st, _) = json_req(
        &app,
        Method::PUT,
        &format!("/api/v1/channels/{}/overwrites", voice_channel.id),
        Some(&alice.access_token),
        Some(json!({
            "target_type": "role",
            "target_id": everyone_role.id,
            "allow_mask": 0,
            "deny_mask": Permissions::CONNECT_VOICE.bits()
        })),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st_forbid, _) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/voice/channels/{}/token", voice_channel.id),
        Some(&bob.access_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st_forbid, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn four_party_call_auto_upgrades_to_livekit_sfu() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "sfu_a").await;
    let bob = register_and_login(&app, &capturer, "sfu_b").await;
    let carol = register_and_login(&app, &capturer, "sfu_c").await;
    let dave = register_and_login(&app, &capturer, "sfu_d").await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let http = reqwest::Client::new();
    let base_url = format!("http://{addr}");

    let comm: CommunityDetails = http
        .post(format!("{base_url}/api/v1/communities"))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "name": "Auto Upgrade Group" }))
        .send()
        .await
        .expect("create")
        .json()
        .await
        .expect("parse");
    let channel_id = comm.channels[0].id;

    let inv: InviteDto = http
        .post(format!(
            "{base_url}/api/v1/communities/{}/invites",
            comm.community.id
        ))
        .bearer_auth(&alice.access_token)
        .json(&json!({}))
        .send()
        .await
        .expect("inv")
        .json()
        .await
        .expect("parse");

    for tok in [&bob.access_token, &carol.access_token, &dave.access_token] {
        let r = http
            .post(format!("{base_url}/api/v1/invites/{}/join", inv.code))
            .bearer_auth(tok)
            .send()
            .await
            .expect("join");
        assert!(r.status().is_success());
    }

    let ws_url = format!("ws://{addr}/ws/v1");
    let connect_ws = |token: &str| {
        let mut req = ws_url.as_str().into_client_request().expect("ws req");
        req.headers_mut().insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).expect("hdr"),
        );
        connect_async(req)
    };

    let (mut ws_a, _) = connect_ws(&alice.access_token).await.expect("ws a");
    let (mut ws_b, _) = connect_ws(&bob.access_token).await.expect("ws b");
    let (mut ws_c, _) = connect_ws(&carol.access_token).await.expect("ws c");
    let (mut ws_d, _) = connect_ws(&dave.access_token).await.expect("ws d");

    for ws in [&mut ws_a, &mut ws_b, &mut ws_c, &mut ws_d] {
        let _ = ws.next().await.expect("hello");
    }

    let invite = serde_json::to_string(&GatewayClientFrame::CallInvite {
        d: CallInviteData {
            channel_id,
            target_user_ids: vec![bob.user.id, carol.user.id, dave.user.id],
            routing_preference: None,
        },
    })
    .expect("ser");
    ws_a.send(WsMessage::Text(invite.into()))
        .await
        .expect("send");

    let mut call_id = None;
    while let Some(Ok(WsMessage::Text(text))) = ws_b.next().await {
        if let Ok(GatewayServerFrame::Dispatch {
            event: GatewayServerEvent::CallIncoming { call, .. },
            ..
        }) = serde_json::from_str(&text)
        {
            call_id = Some(call.call_id);
            break;
        }
    }
    let call_id = call_id.expect("call_id");

    // Bob and Carol accept (3 participants)
    for ws in [&mut ws_b, &mut ws_c] {
        let acc = serde_json::to_string(&GatewayClientFrame::CallAccept {
            d: CallIdData { call_id },
        })
        .expect("ser");
        ws.send(WsMessage::Text(acc.into())).await.expect("send");
    }
    while let Some(Ok(WsMessage::Text(text))) = ws_a.next().await {
        if let Ok(GatewayServerFrame::Dispatch {
            event: GatewayServerEvent::CallAccepted { call, .. },
            ..
        }) = serde_json::from_str(&text)
            && call.participants.len() == 3
        {
            break;
        }
    }

    // 4th participant Dave accepts -> all receive CALL_UPGRADE_TO_SFU!
    let acc_d = serde_json::to_string(&GatewayClientFrame::CallAccept {
        d: CallIdData { call_id },
    })
    .expect("ser");
    ws_d.send(WsMessage::Text(acc_d.into()))
        .await
        .expect("send");

    while let Some(Ok(WsMessage::Text(text))) = ws_a.next().await {
        if let Ok(GatewayServerFrame::Dispatch {
            event:
                GatewayServerEvent::CallUpgradeToSfu {
                    call,
                    livekit_url,
                    room_name,
                    token,
                    ..
                },
            ..
        }) = serde_json::from_str(&text)
        {
            assert_eq!(call.topology, "sfu");
            assert_eq!(call.participants.len(), 4);
            assert_eq!(livekit_url, "ws://127.0.0.1:7880");
            assert_eq!(room_name, format!("call_{call_id}"));
            assert!(!token.is_empty());
            break;
        }
    }

    // Call member can mint SFU token via REST
    let sfu_resp = http
        .post(format!("{base_url}/api/v1/calls/{call_id}/sfu-token"))
        .bearer_auth(&dave.access_token)
        .json(&json!({}))
        .send()
        .await
        .expect("sfu token");
    assert_eq!(sfu_resp.status(), reqwest::StatusCode::OK);

    server_handle.abort();
}
