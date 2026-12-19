use std::{net::SocketAddr, path::PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use rand::RngCore;
use thiserror::Error;
use vox_protocol::Redacted;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("invalid VOX_BIND_ADDR '{value}': {source}")]
    InvalidBindAddr {
        value: String,
        source: std::net::AddrParseError,
    },
    #[error("VOX_SERVER_NAME cannot be empty")]
    EmptyServerName,
    #[error("invalid integer for {key} '{value}'")]
    InvalidInt { key: &'static str, value: String },
    #[error("{key} must be between {min} and {max} (got {value})")]
    OutOfRange {
        key: &'static str,
        value: u64,
        min: u64,
        max: u64,
    },
    #[error("invalid VOX_LOG_FORMAT '{0}' (expected 'pretty' or 'json')")]
    InvalidLogFormat(String),
    #[error("invalid VOX_SMTP_ENCRYPTION '{0}' (expected 'starttls', 'tls', or 'none')")]
    InvalidSmtpEncryption(String),
    #[error("invalid base64 32-byte seed for VOX_JWT_ED25519_SEED")]
    InvalidJwtSeed,
    #[error("failed to read secret file for {key}: {source}")]
    SecretFileRead {
        key: &'static str,
        source: std::io::Error,
    },
    #[error("DATABASE_URL (or DATABASE_URL_FILE) must be set and non-empty")]
    MissingDatabaseUrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    Pretty,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpEncryption {
    StartTls,
    Tls,
    None,
}

#[derive(Debug, Clone)]
pub struct AuthConfig {
    pub jwt_ed25519_seed: Redacted<[u8; 32]>,
    pub code_pepper: Redacted<String>,
    pub argon2_memory_kib: u32,
    pub argon2_time_cost: u32,
    pub argon2_parallelism: u32,
    pub registration_enabled: bool,
    pub access_token_ttl_secs: u64,
    pub refresh_token_ttl_days: i64,
}

impl Default for AuthConfig {
    fn default() -> Self {
        let mut seed = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut seed);
        Self {
            jwt_ed25519_seed: Redacted::new(seed),
            code_pepper: Redacted::new(String::from("dev-ephemeral-pepper-change-in-prod")),
            argon2_memory_kib: 65_536,
            argon2_time_cost: 3,
            argon2_parallelism: 1,
            registration_enabled: true,
            access_token_ttl_secs: 86_400,
            refresh_token_ttl_days: 365,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SmtpConfig {
    pub host: Option<String>,
    pub port: u16,
    pub encryption: SmtpEncryption,
    pub username: Option<String>,
    pub password: Option<Redacted<String>>,
    pub from_address: String,
    pub from_name: String,
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            host: None,
            port: 587,
            encryption: SmtpEncryption::StartTls,
            username: None,
            password: None,
            from_address: String::from("noreply@localhost"),
            from_name: String::from("Vekko Server"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TurnConfig {
    pub p2p_allowed: bool,
    pub stun_urls: Vec<String>,
    pub turn_urls: Vec<String>,
    pub turn_static_secret: Option<Redacted<String>>,
    pub turn_ttl_secs: u64,
}

impl Default for TurnConfig {
    fn default() -> Self {
        Self {
            p2p_allowed: true,
            stun_urls: Vec::new(),
            turn_urls: Vec::new(),
            turn_static_secret: None,
            turn_ttl_secs: 3600,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveKitConfig {
    pub url: Option<String>,
    pub api_key: Option<String>,
    pub api_secret: Option<Redacted<String>>,
    pub token_ttl_secs: u64,
}

impl Default for LiveKitConfig {
    fn default() -> Self {
        Self {
            url: None,
            api_key: None,
            api_secret: None,
            token_ttl_secs: 3600,
        }
    }
}

impl LiveKitConfig {
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.url.as_deref().is_some_and(|u| !u.trim().is_empty())
            && self
                .api_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
            && self
                .api_secret
                .as_ref()
                .is_some_and(|s| !s.expose().trim().is_empty())
    }
}

#[derive(Debug, Clone)]
pub struct SfuConfig {
    pub backend: vox_protocol::SfuBackendKind,
    pub udp_port: u16,
    pub public_ip: Option<std::net::IpAddr>,
}

impl Default for SfuConfig {
    fn default() -> Self {
        Self {
            backend: vox_protocol::SfuBackendKind::VoxStr0m,
            udp_port: 7884,
            public_ip: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AttachmentConfig {
    pub storage_dir: PathBuf,
    pub max_upload_bytes: u64,
    pub allow_executables: bool,
}

impl Default for AttachmentConfig {
    fn default() -> Self {
        Self {
            storage_dir: PathBuf::from("./data/attachments"),
            max_upload_bytes: 25 * 1024 * 1024,
            allow_executables: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GifConfig {
    pub klipy_api_key: Option<Redacted<String>>,
    pub giphy_api_key: Option<Redacted<String>>,
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: SocketAddr,
    pub server_name: String,
    pub public_url: Option<String>,
    pub database_url: Redacted<String>,
    pub db_max_connections: u32,
    pub db_connect_timeout_secs: u64,
    pub auto_migrate: bool,
    pub log_filter: String,
    pub log_format: LogFormat,
    pub cors_allowed_origins: Vec<String>,
    pub auth: AuthConfig,
    pub smtp: SmtpConfig,
    pub turn: TurnConfig,
    pub livekit: LiveKitConfig,
    pub sfu: SfuConfig,
    pub attachments: AttachmentConfig,
    pub gifs: GifConfig,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 8080)),
            server_name: String::from("Vekko Self-Hosted Server"),
            public_url: None,
            database_url: Redacted::new(String::new()),
            db_max_connections: 16,
            db_connect_timeout_secs: 5,
            auto_migrate: true,
            log_filter: String::from("vekko_server=info,tower_http=info,sqlx::query=warn"),
            log_format: LogFormat::Pretty,
            cors_allowed_origins: Vec::new(),
            auth: AuthConfig::default(),
            smtp: SmtpConfig::default(),
            turn: TurnConfig::default(),
            livekit: LiveKitConfig::default(),
            sfu: SfuConfig::default(),
            attachments: AttachmentConfig::default(),
            gifs: GifConfig::default(),
        }
    }
}

impl ServerConfig {
    pub fn from_env() -> Result<Self, ConfigError> {
        let default = Self::default();

        let bind_addr = match std::env::var("VOX_BIND_ADDR") {
            Ok(raw) => raw
                .parse::<SocketAddr>()
                .map_err(|source| ConfigError::InvalidBindAddr { value: raw, source })?,
            Err(_) => default.bind_addr,
        };

        let server_name = match std::env::var("VOX_SERVER_NAME") {
            Ok(raw) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    return Err(ConfigError::EmptyServerName);
                }
                trimmed
            }
            Err(_) => default.server_name,
        };

        let public_url = std::env::var("VOX_PUBLIC_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let database_url = Redacted::new(read_env_or_file("DATABASE_URL")?.unwrap_or_default());

        let db_max_connections =
            parse_bounded_u32("VOX_DB_MAX_CONNECTIONS", default.db_max_connections, 1, 200)?;

        let db_connect_timeout_secs = parse_bounded_u64(
            "VOX_DB_CONNECT_TIMEOUT_SECS",
            default.db_connect_timeout_secs,
            1,
            60,
        )?;

        let auto_migrate = match std::env::var("VOX_AUTO_MIGRATE") {
            Ok(raw) => !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no"
            ),
            Err(_) => default.auto_migrate,
        };

        let log_filter = std::env::var("VOX_LOG").unwrap_or(default.log_filter);

        let log_format = match std::env::var("VOX_LOG_FORMAT") {
            Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "pretty" => LogFormat::Pretty,
                "json" => LogFormat::Json,
                other => return Err(ConfigError::InvalidLogFormat(other.to_string())),
            },
            Err(_) => default.log_format,
        };

        let cors_allowed_origins = std::env::var("VOX_CORS_ORIGINS")
            .map(|raw| {
                raw.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let jwt_ed25519_seed = match read_env_or_file("VOX_JWT_ED25519_SEED")? {
            Some(b64) if !b64.is_empty() => {
                let bytes = BASE64_STANDARD
                    .decode(b64)
                    .map_err(|_| ConfigError::InvalidJwtSeed)?;
                let arr: [u8; 32] = bytes.try_into().map_err(|_| ConfigError::InvalidJwtSeed)?;
                Redacted::new(arr)
            }
            _ => default.auth.jwt_ed25519_seed,
        };

        let code_pepper = match read_env_or_file("VOX_CODE_PEPPER")? {
            Some(p) if !p.is_empty() => Redacted::new(p),
            _ => default.auth.code_pepper,
        };

        let argon2_memory_kib = parse_bounded_u32(
            "VOX_ARGON2_MEMORY_KIB",
            default.auth.argon2_memory_kib,
            19_456,
            1_048_576,
        )?;
        let argon2_time_cost =
            parse_bounded_u32("VOX_ARGON2_TIME_COST", default.auth.argon2_time_cost, 2, 16)?;
        let argon2_parallelism = parse_bounded_u32(
            "VOX_ARGON2_PARALLELISM",
            default.auth.argon2_parallelism,
            1,
            8,
        )?;

        let registration_enabled = match std::env::var("VOX_REGISTRATION_ENABLED") {
            Ok(raw) => !matches!(
                raw.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "no"
            ),
            Err(_) => default.auth.registration_enabled,
        };

        let smtp_host = std::env::var("VOX_SMTP_HOST")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let smtp_port =
            u16::try_from(parse_bounded_u64("VOX_SMTP_PORT", 587, 1, 65535)?).map_err(|_| {
                ConfigError::InvalidInt {
                    key: "VOX_SMTP_PORT",
                    value: String::from("overflow"),
                }
            })?;
        let smtp_encryption = match std::env::var("VOX_SMTP_ENCRYPTION") {
            Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                "starttls" => SmtpEncryption::StartTls,
                "tls" => SmtpEncryption::Tls,
                "none" => SmtpEncryption::None,
                other => return Err(ConfigError::InvalidSmtpEncryption(other.to_string())),
            },
            Err(_) => SmtpEncryption::StartTls,
        };
        let smtp_username = std::env::var("VOX_SMTP_USERNAME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        let smtp_password = read_env_or_file("VOX_SMTP_PASSWORD")?
            .filter(|v| !v.is_empty())
            .map(Redacted::new);
        let smtp_from_address = std::env::var("VOX_SMTP_FROM_ADDRESS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(default.smtp.from_address);
        let smtp_from_name = std::env::var("VOX_SMTP_FROM_NAME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(default.smtp.from_name);

        Ok(Self {
            bind_addr,
            server_name,
            public_url,
            database_url,
            db_max_connections,
            db_connect_timeout_secs,
            auto_migrate,
            log_filter,
            log_format,
            cors_allowed_origins,
            auth: AuthConfig {
                jwt_ed25519_seed,
                code_pepper,
                argon2_memory_kib,
                argon2_time_cost,
                argon2_parallelism,
                registration_enabled,
                ..default.auth
            },
            smtp: SmtpConfig {
                host: smtp_host,
                port: smtp_port,
                encryption: smtp_encryption,
                username: smtp_username,
                password: smtp_password,
                from_address: smtp_from_address,
                from_name: smtp_from_name,
            },
            turn: TurnConfig {
                p2p_allowed: parse_bool("VOX_P2P_ALLOWED", default.turn.p2p_allowed),
                stun_urls: parse_csv_env("VOX_STUN_URLS"),
                turn_urls: parse_csv_env("VOX_TURN_URLS"),
                turn_static_secret: read_env_or_file("VOX_TURN_STATIC_SECRET")?
                    .filter(|v| !v.is_empty())
                    .map(Redacted::new),
                turn_ttl_secs: parse_bounded_u64(
                    "VOX_TURN_TTL_SECS",
                    default.turn.turn_ttl_secs,
                    60,
                    86_400,
                )?,
            },
            livekit: LiveKitConfig {
                url: std::env::var("VOX_LIVEKIT_URL")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty()),
                api_key: std::env::var("VOX_LIVEKIT_API_KEY")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty()),
                api_secret: read_env_or_file("VOX_LIVEKIT_API_SECRET")?
                    .filter(|v| !v.is_empty())
                    .map(Redacted::new),
                token_ttl_secs: parse_bounded_u64(
                    "VOX_LIVEKIT_TOKEN_TTL_SECS",
                    default.livekit.token_ttl_secs,
                    60,
                    86_400,
                )?,
            },
            sfu: SfuConfig {
                backend: match std::env::var("VOX_SFU_BACKEND") {
                    Ok(raw) if raw.trim().eq_ignore_ascii_case("livekit") => {
                        vox_protocol::SfuBackendKind::Livekit
                    }
                    _ => vox_protocol::SfuBackendKind::VoxStr0m,
                },
                udp_port: u16::try_from(parse_bounded_u64(
                    "VOX_SFU_UDP_PORT",
                    u64::from(default.sfu.udp_port),
                    1024,
                    65535,
                )?)
                .unwrap_or(default.sfu.udp_port),
                public_ip: std::env::var("VOX_SFU_PUBLIC_IP")
                    .ok()
                    .and_then(|v| v.trim().parse().ok()),
            },
            attachments: AttachmentConfig {
                storage_dir: std::env::var("VOX_ATTACHMENTS_DIR")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or(default.attachments.storage_dir),
                max_upload_bytes: parse_bounded_u64(
                    "VOX_MAX_UPLOAD_BYTES",
                    default.attachments.max_upload_bytes,
                    1024,
                    104_857_600,
                )?,
                allow_executables: parse_bool(
                    "VOX_ALLOW_EXECUTABLES",
                    default.attachments.allow_executables,
                ),
            },
            gifs: GifConfig {
                klipy_api_key: read_env_or_file("VOX_KLIPY_API_KEY")?
                    .filter(|s| !s.is_empty())
                    .map(Redacted::new),
                giphy_api_key: read_env_or_file("VOX_GIPHY_API_KEY")?
                    .filter(|s| !s.is_empty())
                    .map(Redacted::new),
            },
        })
    }

    pub fn require_database_url(&self) -> Result<&str, ConfigError> {
        let url = self.database_url.expose().trim();
        if url.is_empty() {
            return Err(ConfigError::MissingDatabaseUrl);
        }
        Ok(url)
    }
}

fn parse_bool(key: &'static str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => default,
        },
        Err(_) => default,
    }
}

fn parse_csv_env(key: &'static str) -> Vec<String> {
    std::env::var(key)
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn read_env_or_file(key: &'static str) -> Result<Option<String>, ConfigError> {
    let file_key = format!("{key}_FILE");
    if let Ok(path) = std::env::var(&file_key) {
        let trimmed_path = path.trim();
        if !trimmed_path.is_empty() {
            let contents = std::fs::read_to_string(trimmed_path)
                .map_err(|source| ConfigError::SecretFileRead { key, source })?;
            return Ok(Some(contents.trim().to_string()));
        }
    }
    Ok(std::env::var(key).ok().map(|v| v.trim().to_string()))
}

fn parse_bounded_u32(
    key: &'static str,
    default: u32,
    min: u32,
    max: u32,
) -> Result<u32, ConfigError> {
    match std::env::var(key) {
        Ok(raw) => {
            let val = raw
                .trim()
                .parse::<u32>()
                .map_err(|_| ConfigError::InvalidInt { key, value: raw })?;
            if val < min || val > max {
                return Err(ConfigError::OutOfRange {
                    key,
                    value: u64::from(val),
                    min: u64::from(min),
                    max: u64::from(max),
                });
            }
            Ok(val)
        }
        Err(_) => Ok(default),
    }
}

fn parse_bounded_u64(
    key: &'static str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, ConfigError> {
    match std::env::var(key) {
        Ok(raw) => {
            let val = raw
                .trim()
                .parse::<u64>()
                .map_err(|_| ConfigError::InvalidInt { key, value: raw })?;
            if val < min || val > max {
                return Err(ConfigError::OutOfRange {
                    key,
                    value: val,
                    min,
                    max,
                });
            }
            Ok(val)
        }
        Err(_) => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_all_sensitive_credentials() {
        let cfg = ServerConfig {
            database_url: Redacted::new(String::from(
                "postgres://vox:super_secret_password@postgres:5432/vox",
            )),
            auth: AuthConfig {
                code_pepper: Redacted::new(String::from("my-top-secret-pepper")),
                ..AuthConfig::default()
            },
            smtp: SmtpConfig {
                password: Some(Redacted::new(String::from("smtp-app-password-xyz"))),
                ..SmtpConfig::default()
            },
            ..ServerConfig::default()
        };

        let debug_output = format!("{cfg:?}");
        assert!(debug_output.contains("[REDACTED]"));
        assert!(!debug_output.contains("super_secret_password"));
        assert!(!debug_output.contains("my-top-secret-pepper"));
        assert!(!debug_output.contains("smtp-app-password-xyz"));
    }

    #[test]
    fn require_database_url_rejects_empty() {
        let cfg = ServerConfig::default();
        assert!(matches!(
            cfg.require_database_url(),
            Err(ConfigError::MissingDatabaseUrl)
        ));
    }
}
