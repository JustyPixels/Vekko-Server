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
    AuthTokensResponse, CallIdData, CallInviteData, CallMediaStateData, CommunityDetails,
    GatewayClientFrame, GatewayServerEvent, GatewayServerFrame, InviteDto, Permissions, Redacted,
    SfuTokenResponse, new_id,
};

async fn setup_app() -> Option<(Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping video_media_integration test because TEST_DATABASE_URL is not set.");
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

async fn next_event<S>(
    ws: &mut S,
    mut pred: impl FnMut(&GatewayServerEvent) -> bool,
) -> GatewayServerEvent
where
    S: StreamExt<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("timed out waiting for gateway event")
            .expect("ws open")
            .expect("ws ok");
        let WsMessage::Text(txt) = msg else {
            continue;
        };
        let frame: GatewayServerFrame = serde_json::from_str(&txt).expect("parse frame");
        if let GatewayServerFrame::Dispatch { event, .. } = frame
            && pred(&event)
        {
            return event;
        }
    }
}

#[tokio::test]
async fn voice_channel_token_enforces_camera_and_screen_share_rbac() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "vid_alice").await;
    let bob = register_and_login(&app, &capturer, "vid_bob").await;

    let (st, comm_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "Video RBAC Guild" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let comm: CommunityDetails = parse(comm_val);

    let (st, vc_val) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/communities/{}/channels", comm.community.id),
        Some(&alice.access_token),
        Some(json!({ "name": "stage-video", "kind": "voice" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let vc_id = vc_val["id"].as_str().expect("vc id");

    // Strip USE_CAMERA and SHARE_SCREEN from @everyone on this voice channel via overwrites
    let everyone = comm.roles.iter().find(|r| r.is_default).expect("@everyone");
    let deny_mask = Permissions::USE_CAMERA.bits() | Permissions::SHARE_SCREEN.bits();

    let (st, _) = json_req(
        &app,
        Method::PUT,
        &format!("/api/v1/channels/{vc_id}/overwrites"),
        Some(&alice.access_token),
        Some(json!({
            "target_type": "role",
            "target_id": everyone.id,
            "allow_mask": 0,
            "deny_mask": deny_mask
        })),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    // Bob joins the community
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

    // Bob's token should allow microphone only
    let (st, bob_tok_val) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/voice/channels/{vc_id}/token"),
        Some(&bob.access_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let bob_tok: SfuTokenResponse = parse(bob_tok_val);
    assert!(bob_tok.can_publish);
    assert!(!bob_tok.can_publish_video);
    assert!(!bob_tok.can_share_screen);

    let payload = bob_tok.token.split('.').nth(1).expect("jwt payload");
    let claims: LiveKitClaims =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).expect("b64")).expect("claims");
    assert_eq!(
        claims.video.can_publish_sources,
        Some(vec!["microphone".to_string()])
    );

    // Owner Alice still has camera + screen share
    let (st, alice_tok_val) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/voice/channels/{vc_id}/token"),
        Some(&alice.access_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let alice_tok: SfuTokenResponse = parse(alice_tok_val);
    assert!(alice_tok.can_publish_video);
    assert!(alice_tok.can_share_screen);
}

#[tokio::test]
async fn prefer_sfu_call_and_three_party_screen_share_upgrade_to_livekit() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "sfu_a").await;
    let bob = register_and_login(&app, &capturer, "sfu_b").await;
    let carol = register_and_login(&app, &capturer, "sfu_c").await;

    // Create a community with Alice, Bob, Carol so all share a call-capable channel
    let (st, comm_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "Video Call Upgrade Guild" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let comm: CommunityDetails = parse(comm_val);
    let dm_id = comm.channels[0].id;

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

    for tok in [&bob.access_token, &carol.access_token] {
        let (st, _) = json_req(
            &app,
            Method::POST,
            &format!("/api/v1/invites/{}/join", inv.code),
            Some(tok),
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server_task = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });

    let mut ws_a = connect_ws(addr, &alice.access_token).await;
    let mut ws_b = connect_ws(addr, &bob.access_token).await;
    let mut ws_c = connect_ws(addr, &carol.access_token).await;

    // 1) Prefer SFU 1:1 call upgrades immediately to LiveKit SFU when accepted
    let invite_1 = GatewayClientFrame::CallInvite {
        d: CallInviteData {
            channel_id: dm_id,
            target_user_ids: vec![bob.user.id],
            routing_preference: Some("prefer_sfu".to_string()),
        },
    };
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&invite_1).unwrap().into(),
    ))
    .await
    .unwrap();

    let call_1_id = match next_event(&mut ws_b, |e| {
        matches!(e, GatewayServerEvent::CallIncoming { .. })
    })
    .await
    {
        GatewayServerEvent::CallIncoming { call, .. } => call.call_id,
        _ => unreachable!(),
    };
    let accept_1 = GatewayClientFrame::CallAccept {
        d: CallIdData { call_id: call_1_id },
    };
    ws_b.send(WsMessage::Text(
        serde_json::to_string(&accept_1).unwrap().into(),
    ))
    .await
    .unwrap();

    let upg_a = next_event(&mut ws_a, |e| {
        matches!(e, GatewayServerEvent::CallUpgradeToSfu { .. })
    })
    .await;
    let upg_b = next_event(&mut ws_b, |e| {
        matches!(e, GatewayServerEvent::CallUpgradeToSfu { .. })
    })
    .await;
    assert!(matches!(upg_a, GatewayServerEvent::CallUpgradeToSfu { .. }));
    assert!(matches!(upg_b, GatewayServerEvent::CallUpgradeToSfu { .. }));

    // Hang up first call
    let hangup_1 = GatewayClientFrame::CallHangup {
        d: CallIdData { call_id: call_1_id },
    };
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&hangup_1).unwrap().into(),
    ))
    .await
    .unwrap();
    let _ = next_event(&mut ws_b, |e| {
        matches!(e, GatewayServerEvent::CallEnded { .. })
    })
    .await;

    // 2) Automatic 3-party call starts P2P and auto-upgrades to SFU when screen_sharing = true
    let invite_2 = GatewayClientFrame::CallInvite {
        d: CallInviteData {
            channel_id: dm_id,
            target_user_ids: vec![bob.user.id, carol.user.id],
            routing_preference: Some("automatic".to_string()),
        },
    };
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&invite_2).unwrap().into(),
    ))
    .await
    .unwrap();

    let call_2_id = match next_event(&mut ws_b, |e| {
        matches!(e, GatewayServerEvent::CallIncoming { .. })
    })
    .await
    {
        GatewayServerEvent::CallIncoming { call, .. } => call.call_id,
        _ => unreachable!(),
    };
    let _ = next_event(&mut ws_c, |e| {
        matches!(e, GatewayServerEvent::CallIncoming { .. })
    })
    .await;

    let accept_2 = GatewayClientFrame::CallAccept {
        d: CallIdData { call_id: call_2_id },
    };
    ws_b.send(WsMessage::Text(
        serde_json::to_string(&accept_2).unwrap().into(),
    ))
    .await
    .unwrap();
    ws_c.send(WsMessage::Text(
        serde_json::to_string(&accept_2).unwrap().into(),
    ))
    .await
    .unwrap();

    // Wait for Carol's CallAccepted to be observed by Alice (now 3 participants in P2P)
    let _ = next_event(
        &mut ws_a,
        |e| matches!(e, GatewayServerEvent::CallAccepted { call, .. } if call.participants.len() == 3),
    )
    .await;

    // Alice enables screen sharing -> triggers SFU upgrade for 3-party call
    let share_state = GatewayClientFrame::CallMediaState {
        d: CallMediaStateData {
            call_id: call_2_id,
            muted: false,
            deafened: false,
            speaking: false,
            camera_on: false,
            screen_sharing: true,
        },
    };
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&share_state).unwrap().into(),
    ))
    .await
    .unwrap();

    let upg_2_a = next_event(&mut ws_a, |e| {
        matches!(e, GatewayServerEvent::CallUpgradeToSfu { .. })
    })
    .await;
    let upg_2_b = next_event(&mut ws_b, |e| {
        matches!(e, GatewayServerEvent::CallUpgradeToSfu { .. })
    })
    .await;
    let upg_2_c = next_event(&mut ws_c, |e| {
        matches!(e, GatewayServerEvent::CallUpgradeToSfu { .. })
    })
    .await;
    assert!(matches!(
        upg_2_a,
        GatewayServerEvent::CallUpgradeToSfu { .. }
    ));
    assert!(matches!(
        upg_2_b,
        GatewayServerEvent::CallUpgradeToSfu { .. }
    ));
    assert!(matches!(
        upg_2_c,
        GatewayServerEvent::CallUpgradeToSfu { .. }
    ));

    server_task.abort();
}
