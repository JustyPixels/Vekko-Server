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
    config::{AuthConfig, TurnConfig},
    db,
    email::{CapturingEmailSender, EmailTransport},
    routes::build_router,
};
use vox_protocol::{
    AuthTokensResponse, CallIdData, CallInviteData, CallMediaStateData, CallSdpData,
    CommunityDetails, DmThreadDto, GatewayClientFrame, GatewayServerEvent, GatewayServerFrame,
    IceServersResponse, InviteDto, Redacted, new_id,
};

async fn setup_app() -> Option<(Router, CapturingEmailSender)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!(
            "Skipping voice_signaling_integration test because TEST_DATABASE_URL is not set."
        );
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
            stun_urls: vec![String::from("stun:127.0.0.1:3478")],
            turn_urls: vec![String::from("turn:127.0.0.1:3478?transport=udp")],
            turn_static_secret: Some(Redacted::new(String::from("test-coturn-secret"))),
            turn_ttl_secs: 3600,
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
async fn ice_servers_mints_ephemeral_coturn_credentials() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };
    let alice = register_and_login(&app, &capturer, "ice_alice").await;

    let (st, val) = json_req(
        &app,
        Method::POST,
        "/api/v1/calls/ice-servers",
        Some(&alice.access_token),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let resp: IceServersResponse = parse(val);
    assert!(resp.p2p_allowed);
    assert!(resp.turn_configured);
    assert_eq!(resp.ice_servers.len(), 2);
    let turn = &resp.ice_servers[1];
    assert!(
        turn.username
            .as_deref()
            .unwrap_or_default()
            .contains(&alice.user.id.to_string())
    );
    assert!(!turn.credential.as_deref().unwrap_or_default().is_empty());
}

#[tokio::test]
async fn p2p_call_signaling_and_four_party_upgrade_enforcement() {
    let Some((app, capturer)) = setup_app().await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "c_alice").await;
    let bob = register_and_login(&app, &capturer, "c_bob").await;
    let carol = register_and_login(&app, &capturer, "c_carol").await;
    let dave = register_and_login(&app, &capturer, "c_dave").await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let http = reqwest::Client::new();
    let base_url = format!("http://{addr}");

    // Create a community with Alice, Bob, Carol, Dave so all 4 share a channel
    let comm: CommunityDetails = http
        .post(format!("{base_url}/api/v1/communities"))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "name": "Voice Call Test" }))
        .send()
        .await
        .expect("create comm")
        .json()
        .await
        .expect("parse comm");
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
        .expect("invite")
        .json()
        .await
        .expect("parse inv");

    for tok in [&bob.access_token, &carol.access_token, &dave.access_token] {
        let r = http
            .post(format!("{base_url}/api/v1/invites/{}/join", inv.code))
            .bearer_auth(tok)
            .send()
            .await
            .expect("join");
        assert!(r.status().is_success());
    }

    // Also test DM open for 1:1
    let dm: DmThreadDto = http
        .post(format!("{base_url}/api/v1/dms"))
        .bearer_auth(&alice.access_token)
        .json(&json!({ "target_user_id": bob.user.id }))
        .send()
        .await
        .expect("open dm")
        .json()
        .await
        .expect("parse dm");
    assert_eq!(dm.peer_user_id, bob.user.id);

    // Connect all 4 users to /ws/v1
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

    // Alice invites Bob, Carol, Dave into a P2P call on channel_id
    let invite = serde_json::to_string(&GatewayClientFrame::CallInvite {
        d: CallInviteData {
            channel_id,
            target_user_ids: vec![bob.user.id, carol.user.id, dave.user.id],
            routing_preference: None,
        },
    })
    .expect("ser invite");
    ws_a.send(WsMessage::Text(invite.into()))
        .await
        .expect("send invite");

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
    let call_id = call_id.expect("bob received CallIncoming");

    // Bob and Carol accept -> 3 participants total (within P2P limit)
    for ws in [&mut ws_b, &mut ws_c] {
        let acc = serde_json::to_string(&GatewayClientFrame::CallAccept {
            d: CallIdData { call_id },
        })
        .expect("ser accept");
        ws.send(WsMessage::Text(acc.into()))
            .await
            .expect("send accept");
    }

    // Drain until Alice sees Bob & Carol accepted (3 participants)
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

    // Alice relays an SDP offer to Bob
    let offer = serde_json::to_string(&GatewayClientFrame::CallOffer {
        d: CallSdpData {
            call_id,
            target_user_id: bob.user.id,
            sdp: String::from("v=0\r\no=- 123 2 IN IP4 127.0.0.1\r\n"),
        },
    })
    .expect("ser offer");
    ws_a.send(WsMessage::Text(offer.into()))
        .await
        .expect("send offer");

    while let Some(Ok(WsMessage::Text(text))) = ws_b.next().await {
        if let Ok(GatewayServerFrame::Dispatch {
            event:
                GatewayServerEvent::CallOffer {
                    from_user_id, sdp, ..
                },
            ..
        }) = serde_json::from_str(&text)
        {
            assert_eq!(from_user_id, alice.user.id);
            assert!(sdp.starts_with("v=0"));
            break;
        }
    }

    // Alice updates mute state -> Bob receives CallMediaState
    let media_state = serde_json::to_string(&GatewayClientFrame::CallMediaState {
        d: CallMediaStateData {
            call_id,
            muted: true,
            deafened: false,
            speaking: false,
            camera_on: false,
            screen_sharing: false,
        },
    })
    .expect("ser media state");
    ws_a.send(WsMessage::Text(media_state.into()))
        .await
        .expect("send media state");

    while let Some(Ok(WsMessage::Text(text))) = ws_b.next().await {
        if let Ok(GatewayServerFrame::Dispatch {
            event: GatewayServerEvent::CallMediaState { user_id, muted, .. },
            ..
        }) = serde_json::from_str(&text)
            && user_id == alice.user.id
        {
            assert!(muted);
            break;
        }
    }

    // 4th participant (Dave) accepts and receives the embedded SFU room
    let acc_d = serde_json::to_string(&GatewayClientFrame::CallAccept {
        d: CallIdData { call_id },
    })
    .expect("ser acc d");
    ws_d.send(WsMessage::Text(acc_d.into()))
        .await
        .expect("send acc d");

    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while let Some(Ok(WsMessage::Text(text))) = ws_d.next().await {
            if let Ok(GatewayServerFrame::Dispatch {
                event:
                    GatewayServerEvent::CallUpgradeToSfu {
                        call,
                        sfu_backend,
                        room_name,
                        ..
                    },
                ..
            }) = serde_json::from_str(&text)
            {
                assert_eq!(sfu_backend, vox_protocol::SfuBackendKind::VoxStr0m);
                assert_eq!(call.participants.len(), 4);
                assert!(!room_name.is_empty());
                return;
            }
        }
        panic!("gateway closed before upgrade");
    })
    .await
    .expect("str0m upgrade timed out");

    server_handle.abort();
}
