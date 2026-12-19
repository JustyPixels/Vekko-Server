use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use vox_protocol::{HealthResponse, PROTOCOL_VERSION, ReadinessChecks, ReadinessResponse};

use crate::{db, state::ServerState};

fn now_utc_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| String::from("1970-01-01T00:00:00Z"))
}

pub async fn health_live() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: String::from("ok"),
        service: String::from("vekko-server"),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol_version: PROTOCOL_VERSION,
        timestamp_utc: now_utc_rfc3339(),
    })
}

pub async fn health_ready(
    State(state): State<Arc<ServerState>>,
) -> (StatusCode, Json<ReadinessResponse>) {
    let db_health = db::check_health(state.db.as_ref()).await;
    let is_ready = db_health.status == "ok";

    let status_code = if is_ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };

    let body = ReadinessResponse {
        status: if is_ready {
            String::from("ready")
        } else {
            String::from("degraded")
        },
        service: String::from("vekko-server"),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocol_version: PROTOCOL_VERSION,
        timestamp_utc: now_utc_rfc3339(),
        checks: ReadinessChecks {
            database: db_health,
        },
    };

    (status_code, Json(body))
}
