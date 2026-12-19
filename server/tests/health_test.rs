use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tower::ServiceExt;
use vekko_server::{ServerConfig, ServerState, routes::build_router};
use vox_protocol::{
    ApiErrorCode, ApiErrorEnvelope, HealthResponse, ReadinessResponse, ServerInfoResponse,
};

#[tokio::test]
async fn health_live_returns_ok_json_and_request_id() {
    let app = build_router(ServerState::new(ServerConfig::default(), None));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .body(Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("service should respond");

    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().contains_key("x-request-id"));
    assert_eq!(
        response.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(response.headers().get("x-frame-options").unwrap(), "DENY");
    assert_eq!(
        response.headers().get("referrer-policy").unwrap(),
        "no-referrer"
    );

    let bytes = to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body should read");
    let payload: HealthResponse = serde_json::from_slice(&bytes).expect("valid HealthResponse");
    assert_eq!(payload.status, "ok");
    assert_eq!(payload.service, "vekko-server");
    assert_eq!(payload.protocol_version, 1);
}

#[tokio::test]
async fn health_ready_returns_503_when_db_pool_is_absent() {
    let app = build_router(ServerState::new(ServerConfig::default(), None));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("service should respond");

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let bytes = to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body should read");
    let payload: ReadinessResponse =
        serde_json::from_slice(&bytes).expect("valid ReadinessResponse");
    assert_eq!(payload.status, "degraded");
    assert_eq!(payload.checks.database.status, "error");
}

#[tokio::test]
async fn server_info_returns_v1_metadata() {
    let app = build_router(ServerState::new(ServerConfig::default(), None));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/server/info")
                .body(Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("service should respond");

    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body should read");
    let payload: ServerInfoResponse =
        serde_json::from_slice(&bytes).expect("valid ServerInfoResponse");
    assert_eq!(payload.api_version, "v1");
    assert_eq!(payload.protocol_version, 1);
    assert_eq!(payload.phase, format!("v{}", env!("CARGO_PKG_VERSION")));
    assert!(payload.registration_enabled);
    assert!(payload.sfu_enabled);
}

#[tokio::test]
async fn unknown_route_returns_structured_not_found() {
    let app = build_router(ServerState::new(ServerConfig::default(), None));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/nonexistent")
                .body(Body::empty())
                .expect("request should build"),
        )
        .await
        .expect("service should respond");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let bytes = to_bytes(response.into_body(), 1024 * 64)
        .await
        .expect("body should read");
    let payload: ApiErrorEnvelope = serde_json::from_slice(&bytes).expect("valid ApiErrorEnvelope");
    assert_eq!(payload.error.code, ApiErrorCode::NotFound);
}
