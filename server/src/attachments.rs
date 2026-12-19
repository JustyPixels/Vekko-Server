use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::AppError;

/// Optional async/sync malware scanner hook (e.g., ClamAV `clamd` integration).
pub trait AttachmentScanner: Send + Sync {
    fn scan(&self, bytes: &[u8]) -> Result<(), String>;
}

#[derive(Debug, Default)]
pub struct NoOpScanner;

impl AttachmentScanner for NoOpScanner {
    fn scan(&self, _bytes: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "bat", "cmd", "com", "msi", "ps1", "sh", "vbs", "scr", "jar", "dll", "hta", "html",
    "htm", "xhtml", "svg", "js", "mjs",
];

const INLINE_IMAGE_MIMES: &[&str] = &["image/png", "image/jpeg", "image/webp", "image/gif"];

const ALLOWED_BINARY_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/webp",
    "image/gif",
    "application/pdf",
    "application/zip",
    "application/gzip",
    "application/x-tar",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "audio/mpeg",
    "audio/ogg",
    "audio/wav",
    "audio/flac",
    "audio/mp4",
    "audio/webm",
    "video/mp4",
    "video/webm",
    "video/quicktime",
];

const BLOCKED_EXECUTABLE_MIMES: &[&str] = &[
    "application/vnd.microsoft.portable-executable",
    "application/x-msdownload",
    "application/x-executable",
    "application/x-mach-binary",
    "application/x-elf",
    "application/x-sharedlib",
    "application/java-archive",
    "application/x-dex",
];

#[must_use]
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"' | '\0'))
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        return String::from("attachment");
    }
    let truncated: String = trimmed.chars().take(180).collect();
    if truncated.contains("..") {
        truncated.replace("..", "_")
    } else {
        truncated
    }
}

#[must_use]
pub fn is_inline_image_mime(mime: &str) -> bool {
    INLINE_IMAGE_MIMES.contains(&mime)
}

#[must_use]
pub fn is_inline_media_mime(mime: &str) -> bool {
    is_inline_image_mime(mime) || mime.starts_with("audio/") || mime.starts_with("video/")
}

#[must_use]
pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub fn storage_path(storage_dir: &Path, storage_key: &str) -> Result<PathBuf, AppError> {
    let Some(stem) = storage_key.strip_suffix(".bin") else {
        return Err(AppError::BadRequest(String::from("Invalid storage key.")));
    };
    if Uuid::parse_str(stem).is_err() || storage_key.contains(['/', '\\']) {
        return Err(AppError::BadRequest(String::from("Invalid storage key.")));
    }
    Ok(storage_dir.join(storage_key))
}

fn contains_active_markup(bytes: &[u8]) -> bool {
    let sample_len = bytes.len().min(8192);
    let Ok(text) = std::str::from_utf8(&bytes[..sample_len]) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    lower.contains("<html")
        || lower.contains("<!doctype html")
        || lower.contains("<script")
        || lower.contains("<svg")
}

/// Inspects magic bytes and filename extension to determine safe MIME type and inline eligibility.
pub fn detect_and_validate_mime(
    bytes: &[u8],
    original_name: &str,
    allow_executables: bool,
) -> Result<(String, bool), AppError> {
    if bytes.is_empty() {
        return Err(AppError::Validation(String::from(
            "Uploaded file cannot be empty.",
        )));
    }

    let ext = original_name
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .filter(|_| original_name.contains('.'));

    if !allow_executables
        && let Some(ext_str) = ext.as_deref()
        && BLOCKED_EXTENSIONS.contains(&ext_str)
    {
        return Err(AppError::UnsupportedMediaType(format!(
            "File extension '.{ext_str}' is not permitted."
        )));
    }

    if let Some(kind) = infer::get(bytes) {
        let mime = kind.mime_type();
        if !allow_executables && BLOCKED_EXECUTABLE_MIMES.contains(&mime) {
            return Err(AppError::UnsupportedMediaType(String::from(
                "Executable binary files are not permitted.",
            )));
        }
        if mime == "text/html"
            || mime == "image/svg+xml"
            || (mime == "application/xml" && contains_active_markup(bytes))
        {
            return Err(AppError::UnsupportedMediaType(String::from(
                "Active HTML/SVG documents are not permitted.",
            )));
        }
        if ALLOWED_BINARY_MIMES.contains(&mime) {
            return Ok((mime.to_string(), is_inline_image_mime(mime)));
        }
        if allow_executables {
            return Ok((mime.to_string(), false));
        }
        return Err(AppError::UnsupportedMediaType(format!(
            "Unsupported or disallowed file type: {mime}"
        )));
    }

    // No binary magic match: allow clean UTF-8 plain text / JSON without NUL bytes or HTML/SVG markup.
    if !bytes.contains(&0)
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        if contains_active_markup(bytes) {
            return Err(AppError::UnsupportedMediaType(String::from(
                "Active HTML/SVG documents are not permitted.",
            )));
        }
        if ext.as_deref() == Some("json") && serde_json::from_str::<serde_json::Value>(text).is_ok()
        {
            return Ok((String::from("application/json"), false));
        }
        return Ok((String::from("text/plain; charset=utf-8"), false));
    }

    Err(AppError::UnsupportedMediaType(String::from(
        "Unrecognized binary file format.",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_png_magic_bytes() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        let (mime, inline) = detect_and_validate_mime(&png, "photo.png", false).expect("png ok");
        assert_eq!(mime, "image/png");
        assert!(inline);
    }

    #[test]
    fn rejects_spoofed_png_with_pe_executable_magic() {
        let mut fake_png = vec![b'M', b'Z', 0x90, 0x00];
        fake_png.resize(64, 0);
        let err = detect_and_validate_mime(&fake_png, "evil.png", false).unwrap_err();
        assert!(matches!(err, AppError::UnsupportedMediaType(_)));
    }

    #[test]
    fn rejects_html_and_svg_content() {
        let html = b"<!DOCTYPE html><html><script>alert(1)</script></html>";
        let err = detect_and_validate_mime(html, "note.txt", false).unwrap_err();
        assert!(matches!(err, AppError::UnsupportedMediaType(_)));

        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
        let err = detect_and_validate_mime(svg, "icon.txt", false).unwrap_err();
        assert!(matches!(err, AppError::UnsupportedMediaType(_)));
    }

    #[test]
    fn accepts_utf8_plain_text_and_sanitizes_filenames() {
        let (mime, inline) =
            detect_and_validate_mime(b"Hello Vekko!", "readme.txt", false).expect("text ok");
        assert_eq!(mime, "text/plain; charset=utf-8");
        assert!(!inline);
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\evil\0\"name.txt"), "evilname.txt");
    }
}
