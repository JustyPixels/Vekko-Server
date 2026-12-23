use std::{sync::Arc, time::Duration};

use axum::{
    Json,
    extract::{Query, State},
};
use serde::Deserialize;
use vox_protocol::{GifItemDto, GifSearchResponse};

use crate::{auth::extractor::AuthenticatedUser, error::AppError, state::ServerState};

const GIF_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Deserialize)]
pub struct GifSearchQuery {
    pub q: Option<String>,
    pub limit: Option<u32>,
}

pub async fn trending_gifs(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
) -> Result<Json<GifSearchResponse>, AppError> {
    search_gifs_inner(&state, user.user_id, None, 24).await
}

pub async fn search_gifs(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Query(query): Query<GifSearchQuery>,
) -> Result<Json<GifSearchResponse>, AppError> {
    let limit = query.limit.unwrap_or(24).clamp(1, 36);
    let q = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());
    search_gifs_inner(&state, user.user_id, q, limit).await
}

async fn search_gifs_inner(
    state: &ServerState,
    user_id: uuid::Uuid,
    query: Option<String>,
    limit: u32,
) -> Result<Json<GifSearchResponse>, AppError> {
    if let Err(retry_after) = state.rate_limiter.check(&format!("gifs:{user_id}"), 30, 60) {
        return Err(AppError::RateLimited {
            retry_after_secs: retry_after.max(1),
        });
    }

    if let Some(key) = state
        .config
        .gifs
        .klipy_api_key
        .as_ref()
        .map(|k| k.expose().trim())
        .filter(|k| !k.is_empty())
    {
        let items = fetch_klipy(key, query.as_deref(), limit).await?;
        return Ok(Json(GifSearchResponse {
            provider: String::from("klipy"),
            configured: true,
            items,
        }));
    }

    if let Some(key) = state
        .config
        .gifs
        .giphy_api_key
        .as_ref()
        .map(|k| k.expose().trim())
        .filter(|k| !k.is_empty())
    {
        let items = fetch_giphy(key, query.as_deref(), limit).await?;
        return Ok(Json(GifSearchResponse {
            provider: String::from("giphy"),
            configured: true,
            items,
        }));
    }

    Ok(Json(GifSearchResponse {
        provider: String::from("none"),
        configured: false,
        items: Vec::new(),
    }))
}

async fn fetch_klipy(
    api_key: &str,
    query: Option<&str>,
    limit: u32,
) -> Result<Vec<GifItemDto>, AppError> {
    let client = reqwest::Client::builder()
        .timeout(GIF_TIMEOUT)
        .user_agent("VekkoBot/0.4 (+https://github.com/JustyPixels/Vekko-Chat)")
        .build()
        .map_err(|e| AppError::Internal(format!("HTTP client error: {e}")))?;

    let mut url = if query.is_some() {
        reqwest::Url::parse(&format!(
            "https://api.klipy.com/api/v1/{api_key}/gifs/search"
        ))
    } else {
        reqwest::Url::parse(&format!(
            "https://api.klipy.com/api/v1/{api_key}/gifs/trending"
        ))
    }
    .map_err(|e| AppError::Internal(format!("Invalid Klipy URL: {e}")))?;

    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("per_page", &limit.to_string());
        if let Some(q) = query {
            pairs.append_pair("q", q);
        }
    }

    let resp = client.get(url).send().await.map_err(|e| {
        AppError::BadRequest(format!("GIF search upstream error: {}", e.without_url()))
    })?;
    if !resp.status().is_success() {
        return Err(AppError::BadRequest(format!(
            "GIF provider returned status {}",
            resp.status()
        )));
    }

    let json: serde_json::Value = resp.json().await.map_err(|e| {
        AppError::BadRequest(format!("Invalid GIF JSON response: {}", e.without_url()))
    })?;

    let raw_items = json
        .get("data")
        .and_then(|d| d.get("data"))
        .and_then(|d| d.as_array())
        .or_else(|| json.get("data").and_then(|d| d.as_array()))
        .cloned()
        .unwrap_or_default();

    let mut out = Vec::new();
    for item in raw_items {
        let id = item
            .get("id")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            })
            .unwrap_or_default();
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("GIF")
            .to_string();
        let file = item.get("file");
        let hd_gif = file
            .and_then(|f| f.get("hd"))
            .and_then(|h| h.get("gif"))
            .or_else(|| file.and_then(|f| f.get("md")).and_then(|m| m.get("gif")));
        let sm_gif = file
            .and_then(|f| f.get("sm"))
            .and_then(|s| s.get("gif"))
            .or(hd_gif);
        let url = hd_gif
            .and_then(|g| g.get("url"))
            .and_then(|u| u.as_str())
            .unwrap_or_default()
            .to_string();
        let preview_url = sm_gif
            .and_then(|g| g.get("url"))
            .and_then(|u| u.as_str())
            .unwrap_or(&url)
            .to_string();
        if url.starts_with("https://") && preview_url.starts_with("https://") {
            let width = hd_gif
                .and_then(|g| g.get("width"))
                .and_then(|w| w.as_u64())
                .and_then(|w| u32::try_from(w).ok());
            let height = hd_gif
                .and_then(|g| g.get("height"))
                .and_then(|h| h.as_u64())
                .and_then(|h| u32::try_from(h).ok());
            out.push(GifItemDto {
                id: if id.is_empty() { url.clone() } else { id },
                title,
                preview_url,
                url,
                width,
                height,
            });
        }
    }
    Ok(out)
}

async fn fetch_giphy(
    api_key: &str,
    query: Option<&str>,
    limit: u32,
) -> Result<Vec<GifItemDto>, AppError> {
    let client = reqwest::Client::builder()
        .timeout(GIF_TIMEOUT)
        .user_agent("VekkoBot/0.4 (+https://github.com/JustyPixels/Vekko-Chat)")
        .build()
        .map_err(|e| AppError::Internal(format!("HTTP client error: {e}")))?;

    let endpoint = if query.is_some() {
        "https://api.giphy.com/v1/gifs/search"
    } else {
        "https://api.giphy.com/v1/gifs/trending"
    };
    let mut url = reqwest::Url::parse(endpoint)
        .map_err(|e| AppError::Internal(format!("Invalid Giphy URL: {e}")))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("api_key", api_key);
        pairs.append_pair("limit", &limit.to_string());
        pairs.append_pair("rating", "pg-13");
        if let Some(q) = query {
            pairs.append_pair("q", q);
        }
    }

    let resp = client.get(url).send().await.map_err(|e| {
        AppError::BadRequest(format!("GIF search upstream error: {}", e.without_url()))
    })?;
    if !resp.status().is_success() {
        return Err(AppError::BadRequest(format!(
            "GIF provider returned status {}",
            resp.status()
        )));
    }

    let json: serde_json::Value = resp.json().await.map_err(|e| {
        AppError::BadRequest(format!("Invalid GIF JSON response: {}", e.without_url()))
    })?;

    let raw_items = json
        .get("data")
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();

    let mut out = Vec::new();
    for item in raw_items {
        let id = item
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("GIF")
            .to_string();
        let images = item.get("images");
        let fixed_height = images.and_then(|im| im.get("fixed_height"));
        let fixed_small = images
            .and_then(|im| im.get("fixed_height_small"))
            .or(fixed_height);
        let url = fixed_height
            .and_then(|g| g.get("url"))
            .and_then(|u| u.as_str())
            .unwrap_or_default()
            .to_string();
        let preview_url = fixed_small
            .and_then(|g| g.get("url"))
            .and_then(|u| u.as_str())
            .unwrap_or(&url)
            .to_string();
        if url.starts_with("https://") && preview_url.starts_with("https://") {
            let width = fixed_height
                .and_then(|g| g.get("width"))
                .and_then(|w| w.as_str())
                .and_then(|s| s.parse::<u32>().ok());
            let height = fixed_height
                .and_then(|g| g.get("height"))
                .and_then(|h| h.as_str())
                .and_then(|s| s.parse::<u32>().ok());
            out.push(GifItemDto {
                id: if id.is_empty() { url.clone() } else { id },
                title,
                preview_url,
                url,
                width,
                height,
            });
        }
    }
    Ok(out)
}
