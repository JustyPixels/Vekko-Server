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
    config::{AttachmentConfig, AuthConfig},
    db,
    email::{CapturingEmailSender, EmailTransport},
    routes::build_router,
};
use vox_protocol::{
    AttachmentDto, AuthTokensResponse, CommunityDetails, InviteDto, MessageDto,
    MessagePageResponse, NotificationPreferencesDto, Permissions, Redacted, new_id,
};

async fn setup_app(
    max_upload_bytes: u64,
) -> Option<(Router, CapturingEmailSender, std::path::PathBuf)> {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!(
            "Skipping attachments_notifications_integration test because TEST_DATABASE_URL is not set."
        );
        return None;
    };

    let storage_dir = std::env::temp_dir().join(format!("vox_att_test_{}", new_id()));
    let config = ServerConfig {
        database_url: Redacted::new(db_url),
        auth: AuthConfig {
            argon2_memory_kib: 4096,
            argon2_time_cost: 1,
            argon2_parallelism: 1,
            ..AuthConfig::default()
        },
        attachments: AttachmentConfig {
            storage_dir: storage_dir.clone(),
            max_upload_bytes,
            allow_executables: false,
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
    Some((build_router(state), capturer, storage_dir))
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
    let bytes = to_bytes(resp.into_body(), 1024 * 512).await.expect("read");
    let val = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, val)
}

async fn multipart_upload(
    app: &Router,
    bearer: &str,
    channel_id: &str,
    filename: &str,
    content_type: &str,
    file_bytes: &[u8],
) -> (StatusCode, Value) {
    let boundary = "----VekkoTestBoundary12345";
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"channel_id\"\r\n\r\n{channel_id}\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(file_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/attachments")
        .header("authorization", format!("Bearer {bearer}"))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(Body::from(body))
        .expect("build multipart");

    let resp = app.clone().oneshot(req).await.expect("exec upload");
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 1024 * 512).await.expect("read");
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
async fn attachment_upload_magic_byte_validation_rbac_and_safe_download_headers() {
    let Some((app, capturer, storage_dir)) = setup_app(4096).await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "att_alice").await;
    let bob = register_and_login(&app, &capturer, "att_bob").await;
    let outsider = register_and_login(&app, &capturer, "att_out").await;

    let (st, comm_val) = json_req(
        &app,
        Method::POST,
        "/api/v1/communities",
        Some(&alice.access_token),
        Some(json!({ "name": "Attachment Guild" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let comm: CommunityDetails = parse(comm_val);
    let ch_id = comm.channels[0].id.to_string();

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

    // 1) Valid PNG magic-byte upload succeeds
    let png_bytes = [
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
    ];
    let (st, att_val) = multipart_upload(
        &app,
        &alice.access_token,
        &ch_id,
        "../../evil/screenshot.png",
        "image/png",
        &png_bytes,
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let att: AttachmentDto = parse(att_val);
    assert_eq!(att.mime_type, "image/png");
    assert!(att.is_inline_image);
    assert_eq!(att.original_name, "screenshot.png");
    assert_eq!(att.sha256_hex.len(), 64);

    // A partial claim must roll back both the message and the valid attachment.
    let path = format!("/api/v1/channels/{ch_id}/messages");
    let (st, _) = json_req(
        &app,
        Method::POST,
        &path,
        Some(&alice.access_token),
        Some(json!({"content":"incomplete","attachment_ids":[att.id,vox_protocol::new_id()]})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, page) = json_req(&app, Method::GET, &path, Some(&alice.access_token), None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(parse::<MessagePageResponse>(page).items.is_empty());
    // 2) Link attachment to message & verify hydration in GET messages
    let (st, msg_val) = json_req(
        &app,
        Method::POST,
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&alice.access_token),
        Some(json!({ "content": "", "attachment_ids": [att.id] })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let msg: MessageDto = parse(msg_val);
    assert_eq!(msg.attachments.len(), 1);
    assert_eq!(msg.attachments[0].id, att.id);

    let (st, page_val) = json_req(
        &app,
        Method::GET,
        &format!("/api/v1/channels/{ch_id}/messages"),
        Some(&bob.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let page: MessagePageResponse = parse(page_val);
    assert_eq!(page.items[0].attachments.len(), 1);

    // 3) Download headers: attachment default + inline=true for image + nosniff + sandbox CSP
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/attachments/{}", att.id))
                .header("authorization", format!("Bearer {}", bob.access_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(
        resp.headers().get("content-security-policy").unwrap(),
        "sandbox; default-src 'none'"
    );
    assert!(
        resp.headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );

    let resp_inline = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/attachments/{}?inline=true", att.id))
                .header("authorization", format!("Bearer {}", bob.access_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_inline.status(), StatusCode::OK);
    assert!(
        resp_inline
            .headers()
            .get("content-disposition")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("inline;")
    );

    // 4) Outsider cannot download
    let resp_out = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/attachments/{}", att.id))
                .header("authorization", format!("Bearer {}", outsider.access_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_out.status(), StatusCode::FORBIDDEN);

    // 5) Spoofed .png with PE MZ header rejected (415)
    let mut fake_pe = vec![b'M', b'Z', 0x90, 0x00];
    fake_pe.resize(64, 0);
    let (st, _) = multipart_upload(
        &app,
        &alice.access_token,
        &ch_id,
        "trojan.png",
        "image/png",
        &fake_pe,
    )
    .await;
    assert_eq!(st, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // 6) Active HTML/SVG rejected (415)
    let (st, _) = multipart_upload(
        &app,
        &alice.access_token,
        &ch_id,
        "xss.txt",
        "text/plain",
        b"<svg onload=alert(1)>",
    )
    .await;
    assert_eq!(st, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    // 7) Oversized upload rejected (413)
    let big = vec![b'a'; 5000];
    let (st, _) = multipart_upload(
        &app,
        &alice.access_token,
        &ch_id,
        "big.txt",
        "text/plain",
        &big,
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // 8) Denying ATTACH_FILES blocks Bob from uploading
    let everyone = comm.roles.iter().find(|r| r.is_default).expect("@everyone");
    let (st, _) = json_req(
        &app,
        Method::PUT,
        &format!("/api/v1/channels/{ch_id}/overwrites"),
        Some(&alice.access_token),
        Some(json!({
            "target_type": "role",
            "target_id": everyone.id,
            "allow_mask": 0,
            "deny_mask": Permissions::ATTACH_FILES.bits()
        })),
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);

    let (st, _) = multipart_upload(
        &app,
        &bob.access_token,
        &ch_id,
        "note.txt",
        "text/plain",
        b"blocked",
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    let _ = std::fs::remove_dir_all(storage_dir);
}

#[tokio::test]
async fn notification_preferences_roundtrip() {
    let Some((app, capturer, storage_dir)) = setup_app(4096).await else {
        return;
    };

    let alice = register_and_login(&app, &capturer, "ntf_alice").await;

    let (st, def_val) = json_req(
        &app,
        Method::GET,
        "/api/v1/users/me/notification-preferences",
        Some(&alice.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let defs: NotificationPreferencesDto = parse(def_val);
    assert!(defs.desktop_notifications);
    assert!(defs.show_message_previews);
    assert!(!defs.mentions_only);

    let muted_comm = new_id();
    let muted_ch = new_id();
    let updated = NotificationPreferencesDto {
        desktop_notifications: true,
        notification_sounds: false,
        show_message_previews: false,
        mentions_only: true,
        muted_community_ids: vec![muted_comm],
        muted_channel_ids: vec![muted_ch],
    };

    let (st, put_val) = json_req(
        &app,
        Method::PUT,
        "/api/v1/users/me/notification-preferences",
        Some(&alice.access_token),
        Some(serde_json::to_value(&updated).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let saved: NotificationPreferencesDto = parse(put_val);
    assert_eq!(saved, updated);

    let (st, get_val) = json_req(
        &app,
        Method::GET,
        "/api/v1/users/me/notification-preferences",
        Some(&alice.access_token),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let reloaded: NotificationPreferencesDto = parse(get_val);
    assert_eq!(reloaded, updated);

    let _ = std::fs::remove_dir_all(storage_dir);
}
