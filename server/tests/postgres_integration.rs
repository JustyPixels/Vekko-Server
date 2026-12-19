use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::json;
use tower::ServiceExt;
use vekko_server::{
    ServerConfig, ServerState, db, repositories::server_config::ServerConfigRepository,
    routes::build_router,
};
use vox_protocol::{ReadinessResponse, Redacted};

#[tokio::test]
async fn postgres_migrations_readiness_and_config_repo() {
    let Ok(db_url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("Skipping postgres_integration test because TEST_DATABASE_URL is not set.");
        return;
    };

    let config = ServerConfig {
        database_url: Redacted::new(db_url),
        ..ServerConfig::default()
    };

    let pool = db::create_pool(&config)
        .await
        .expect("should connect to TEST_DATABASE_URL");

    // Verify migrations run cleanly and are idempotent
    db::run_migrations(&pool)
        .await
        .expect("first migration run should succeed");
    db::run_migrations(&pool)
        .await
        .expect("second migration run should be idempotent");

    // Verify all 20 initial schema tables exist
    let expected_tables = [
        "users",
        "email_verification_codes",
        "sessions",
        "communities",
        "community_members",
        "roles",
        "member_roles",
        "channels",
        "channel_permission_overwrites",
        "invites",
        "dm_participants",
        "messages",
        "message_reactions",
        "attachments",
        "friend_requests",
        "friendships",
        "user_blocks",
        "read_states",
        "server_config",
        "audit_logs",
    ];

    let actual_tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public'",
    )
    .fetch_all(&pool)
    .await
    .expect("should list public tables");

    for table in expected_tables {
        assert!(
            actual_tables.iter().any(|t| t == table),
            "missing expected table '{table}' in public schema"
        );
    }

    // Verify ServerConfigRepository upsert + get round-trip
    let sample_val = json!({ "registration_open": false, "max_upload_mib": 25 });
    ServerConfigRepository::upsert(&pool, "phase3_test_key", &sample_val)
        .await
        .expect("upsert should succeed");
    let loaded = ServerConfigRepository::get(&pool, "phase3_test_key")
        .await
        .expect("get should succeed");
    assert_eq!(loaded, Some(sample_val));

    // Verify GET /health/ready returns 200 OK with database ok
    let app = build_router(ServerState::new(config, Some(pool)));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("service should respond");

    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body should read");
    let readiness: ReadinessResponse =
        serde_json::from_slice(&bytes).expect("valid ReadinessResponse");
    assert_eq!(readiness.status, "ready");
    assert_eq!(readiness.checks.database.status, "ok");
}
