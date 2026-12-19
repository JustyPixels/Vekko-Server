use tracing_subscriber::{EnvFilter, fmt};

use crate::config::{LogFormat, ServerConfig};

pub fn init_logging(config: &ServerConfig) {
    let env_filter = EnvFilter::try_new(&config.log_filter)
        .unwrap_or_else(|_| EnvFilter::new("vekko_server=info,tower_http=info"));

    match config.log_format {
        LogFormat::Pretty => {
            let _ = fmt().with_env_filter(env_filter).try_init();
        }
        LogFormat::Json => {
            let _ = fmt().with_env_filter(env_filter).json().try_init();
        }
    }
}
