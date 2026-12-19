use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json,
    body::Body,
    extract::{Query, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use serde::Deserialize;
use vox_protocol::LinkEmbedDto;

use crate::{
    attachments::is_inline_image_mime, auth::extractor::AuthenticatedUser, error::AppError,
    state::ServerState,
};

const EMBED_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const EMBED_CACHE_MAX_ENTRIES: usize = 500;
const MAX_HTML_BYTES: usize = 256 * 1024;
const MAX_EMBED_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_REDIRECTS: usize = 2;

#[derive(Debug, Deserialize)]
pub struct EmbedQuery {
    pub url: String,
}

#[must_use]
pub fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_disallowed_ipv4(mapped);
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || ((v6.segments()[0] & 0xfe00) == 0xfc00) // Unique local fc00::/7
                || ((v6.segments()[0] & 0xffc0) == 0xfe80) // Link-local fe80::/10
        }
    }
}

fn is_disallowed_ipv4(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || v4.is_multicast()
        || o[0] == 0
        || (o[0] == 100 && (64..=127).contains(&o[1])) // CGNAT 100.64.0.0/10
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // Benchmarking 198.18.0.0/15
}

async fn validate_public_url(raw: &str) -> Result<(reqwest::Url, Vec<SocketAddr>), AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 {
        return Err(AppError::Validation(String::from(
            "URL must be between 1 and 1024 characters.",
        )));
    }

    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| AppError::Validation(String::from("Invalid URL.")))?;

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(AppError::Validation(String::from(
            "Only http and https URLs are supported.",
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::Validation(String::from(
            "URLs with embedded credentials are not allowed.",
        )));
    }

    let host = parsed
        .host_str()
        .ok_or_else(|| AppError::Validation(String::from("URL must include a host.")))?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| AppError::Validation(String::from("URL must include a valid port.")))?;

    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_disallowed_ip(ip) {
            return Err(AppError::Forbidden(String::from(
                "Private or loopback addresses are not allowed for link previews.",
            )));
        }
        return Ok((parsed, vec![SocketAddr::new(ip, port)]));
    }

    if let Ok(ip6) = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<Ipv6Addr>()
    {
        let ip = IpAddr::V6(ip6);
        if is_disallowed_ip(ip) {
            return Err(AppError::Forbidden(String::from(
                "Private or loopback addresses are not allowed for link previews.",
            )));
        }
        return Ok((parsed, vec![SocketAddr::new(ip, port)]));
    }

    let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| AppError::BadRequest(String::from("Unable to resolve preview host.")))?
        .collect();

    if resolved.is_empty() {
        return Err(AppError::BadRequest(String::from(
            "Preview host resolved to no addresses.",
        )));
    }
    if resolved.iter().any(|addr| is_disallowed_ip(addr.ip())) {
        return Err(AppError::Forbidden(String::from(
            "Preview host resolved to a disallowed internal address.",
        )));
    }

    Ok((parsed, resolved))
}

async fn fetch_validated(
    initial_url: &str,
    accept: &str,
    max_bytes: usize,
) -> Result<(reqwest::Url, String, Vec<u8>), AppError> {
    let mut current_url = initial_url.to_string();

    for _hop in 0..=MAX_REDIRECTS {
        let (parsed, addrs) = validate_public_url(&current_url).await?;
        let host = parsed
            .host_str()
            .ok_or_else(|| AppError::BadRequest(String::from("Missing host.")))?
            .to_string();

        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("VekkoBot/0.3 (+https://github.com/JustyPixels/Vekko-Chat)")
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(|e| AppError::Internal(format!("HTTP client build error: {e}")))?;

        let mut resp = client
            .get(parsed.clone())
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await
            .map_err(|e| AppError::BadRequest(format!("Failed fetching URL: {e}")))?;

        if resp.status().is_redirection() {
            let Some(loc) = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
            else {
                return Err(AppError::BadRequest(String::from(
                    "Redirect without Location header.",
                )));
            };
            let next_url = parsed
                .join(loc)
                .map_err(|_| AppError::BadRequest(String::from("Invalid redirect URL.")))?;
            current_url = next_url.to_string();
            continue;
        }

        if !resp.status().is_success() {
            return Err(AppError::BadRequest(format!(
                "Upstream returned status {}",
                resp.status()
            )));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .split(';')
            .next()
            .unwrap_or("application/octet-stream")
            .trim()
            .to_ascii_lowercase();

        let mut buf = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| AppError::BadRequest(format!("Error reading response body: {e}")))?
        {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                let remaining = max_bytes.saturating_sub(buf.len());
                buf.extend_from_slice(&chunk[..remaining]);
                break;
            }
            buf.extend_from_slice(&chunk);
        }

        return Ok((parsed, content_type, buf));
    }

    Err(AppError::BadRequest(String::from("Too many redirects.")))
}

fn decode_basic_entities(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
}

fn extract_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    for quote in ['"', '\''] {
        let needle = format!("{attr_name}={quote}");
        if let Some(pos) = lower.find(&needle) {
            let start = pos + needle.len();
            if let Some(end_rel) = tag[start..].find(quote) {
                let val = decode_basic_entities(tag[start..start + end_rel].trim());
                if !val.is_empty() {
                    return Some(val);
                }
            }
        }
    }
    None
}

pub fn extract_og_metadata(html: &str, base_url: &reqwest::Url) -> LinkEmbedDto {
    let mut site_name: Option<String> = None;
    let mut og_title: Option<String> = None;
    let mut og_desc: Option<String> = None;
    let mut meta_desc: Option<String> = None;
    let mut og_image: Option<String> = None;

    let mut rest = html;
    while let Some(meta_start) = rest.to_ascii_lowercase().find("<meta") {
        let after = &rest[meta_start..];
        let Some(meta_end) = after.find('>') else {
            break;
        };
        let tag = &after[..=meta_end];
        let prop = extract_attr(tag, "property")
            .or_else(|| extract_attr(tag, "name"))
            .map(|s| s.to_ascii_lowercase());
        let content = extract_attr(tag, "content");

        if let (Some(prop), Some(content)) = (prop, content) {
            match prop.as_str() {
                "og:site_name" if site_name.is_none() => site_name = Some(content),
                "og:title" | "twitter:title" if og_title.is_none() => og_title = Some(content),
                "og:description" | "twitter:description" if og_desc.is_none() => {
                    og_desc = Some(content)
                }
                "description" if meta_desc.is_none() => meta_desc = Some(content),
                "og:image" | "twitter:image" if og_image.is_none() => {
                    if let Ok(resolved) = base_url.join(&content)
                        && (resolved.scheme() == "http" || resolved.scheme() == "https")
                    {
                        og_image = Some(resolved.to_string());
                    }
                }
                _ => {}
            }
        }
        rest = &after[meta_end + 1..];
    }

    let title_tag = {
        let lower = html.to_ascii_lowercase();
        if let Some(s) = lower.find("<title")
            && let Some(open_end) = html[s..].find('>')
        {
            let content_start = s + open_end + 1;
            if let Some(close_rel) = lower[content_start..].find("</title>") {
                let raw =
                    decode_basic_entities(html[content_start..content_start + close_rel].trim());
                if raw.is_empty() { None } else { Some(raw) }
            } else {
                None
            }
        } else {
            None
        }
    };

    let clip = |s: String, max_chars: usize| -> String { s.chars().take(max_chars).collect() };

    LinkEmbedDto {
        url: base_url.to_string(),
        site_name: site_name
            .or_else(|| base_url.host_str().map(str::to_string))
            .map(|s| clip(s, 80)),
        title: og_title.or(title_tag).map(|s| clip(s, 200)),
        description: og_desc.or(meta_desc).map(|s| clip(s, 360)),
        image_url: og_image,
        content_type: String::from("text/html"),
    }
}

pub async fn fetch_link_preview(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Query(query): Query<EmbedQuery>,
) -> Result<Json<LinkEmbedDto>, AppError> {
    if let Err(retry_after) =
        state
            .rate_limiter
            .check(&format!("embed_preview:{}", user.user_id), 30, 60)
    {
        return Err(AppError::RateLimited {
            retry_after_secs: retry_after.max(1),
        });
    }

    let cache_key = query.url.trim().to_string();
    {
        let cache = state.embed_cache.read().await;
        if let Some((inserted_at, dto)) = cache.get(&cache_key)
            && inserted_at.elapsed() < EMBED_CACHE_TTL
        {
            return Ok(Json(dto.clone()));
        }
    }

    let (final_url, content_type, body) = fetch_validated(
        &cache_key,
        "text/html,application/xhtml+xml,image/*;q=0.8",
        MAX_HTML_BYTES,
    )
    .await?;

    let dto = if content_type.starts_with("image/") {
        LinkEmbedDto {
            url: final_url.to_string(),
            site_name: final_url.host_str().map(str::to_string),
            title: None,
            description: None,
            image_url: Some(final_url.to_string()),
            content_type,
        }
    } else if content_type.contains("html") {
        let html = String::from_utf8_lossy(&body);
        extract_og_metadata(&html, &final_url)
    } else {
        LinkEmbedDto {
            url: final_url.to_string(),
            site_name: final_url.host_str().map(str::to_string),
            title: final_url.host_str().map(str::to_string),
            description: None,
            image_url: None,
            content_type,
        }
    };

    {
        let mut cache = state.embed_cache.write().await;
        if cache.len() >= EMBED_CACHE_MAX_ENTRIES {
            cache.retain(|_, (ts, _)| ts.elapsed() < EMBED_CACHE_TTL);
            if cache.len() >= EMBED_CACHE_MAX_ENTRIES {
                cache.clear();
            }
        }
        cache.insert(cache_key, (Instant::now(), dto.clone()));
    }

    Ok(Json(dto))
}

pub async fn proxy_embed_image(
    State(state): State<Arc<ServerState>>,
    user: AuthenticatedUser,
    Query(query): Query<EmbedQuery>,
) -> Result<Response, AppError> {
    if let Err(retry_after) =
        state
            .rate_limiter
            .check(&format!("embed_image:{}", user.user_id), 60, 60)
    {
        return Err(AppError::RateLimited {
            retry_after_secs: retry_after.max(1),
        });
    }

    let (_, _, bytes) = fetch_validated(
        query.url.trim(),
        "image/png,image/jpeg,image/webp,image/gif,*/*;q=0.5",
        MAX_EMBED_IMAGE_BYTES,
    )
    .await?;

    let detected = infer::get(&bytes)
        .map(|k| k.mime_type().to_string())
        .ok_or_else(|| {
            AppError::UnsupportedMediaType(String::from("Unable to detect image format."))
        })?;

    if !is_inline_image_mime(&detected) {
        return Err(AppError::UnsupportedMediaType(String::from(
            "Only PNG, JPEG, WebP, and GIF images are supported in link embeds.",
        )));
    }

    let mut response = Response::new(Body::from(bytes));
    *response.status_mut() = StatusCode::OK;
    if let Ok(val) = HeaderValue::from_str(&detected) {
        response.headers_mut().insert(header::CONTENT_TYPE, val);
    }
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_loopback_private_and_metadata_ips() {
        assert!(is_disallowed_ip("127.0.0.1".parse().expect("ip")));
        assert!(is_disallowed_ip("10.0.0.5".parse().expect("ip")));
        assert!(is_disallowed_ip("172.16.0.1".parse().expect("ip")));
        assert!(is_disallowed_ip("192.168.1.1".parse().expect("ip")));
        assert!(is_disallowed_ip("169.254.169.254".parse().expect("ip")));
        assert!(is_disallowed_ip("100.64.0.1".parse().expect("ip")));
        assert!(is_disallowed_ip("::1".parse().expect("ip")));
        assert!(is_disallowed_ip("fe80::1".parse().expect("ip")));
        assert!(is_disallowed_ip("fc00::1".parse().expect("ip")));
        assert!(!is_disallowed_ip("93.184.216.34".parse().expect("ip")));
        assert!(!is_disallowed_ip(
            "2606:4700:4700::1111".parse().expect("ip")
        ));
    }

    #[test]
    fn extracts_opengraph_metadata_safely() {
        let html = r#"
            <html><head>
              <title>Fallback Title</title>
              <meta property="og:site_name" content="Vekko Docs" />
              <meta property="og:title" content="Self-Hosting &amp; Setup" />
              <meta property="og:description" content="Deploy Vekko with Docker." />
              <meta property="og:image" content="/assets/og.png" />
            </head></html>
        "#;
        let base = reqwest::Url::parse("https://vekko.example.com/guide").expect("url");
        let dto = extract_og_metadata(html, &base);
        assert_eq!(dto.site_name.as_deref(), Some("Vekko Docs"));
        assert_eq!(dto.title.as_deref(), Some("Self-Hosting & Setup"));
        assert_eq!(
            dto.description.as_deref(),
            Some("Deploy Vekko with Docker.")
        );
        assert_eq!(
            dto.image_url.as_deref(),
            Some("https://vekko.example.com/assets/og.png")
        );
    }
}
