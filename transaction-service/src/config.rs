//! Application configuration module
//!
//! Loads and validates environment variables for the transaction service.

use std::env;
use std::time::Duration;

/// Application configuration loaded from environment variables
#[derive(Debug, Clone)]
pub struct Config {
    /// Database connection URL
    pub database_url: String,
    /// Redis connection URL
    pub redis_url: String,
    /// API server port
    pub api_port: u16,
    /// Log level (DEBUG, INFO, WARN, ERROR)
    pub log_level: String,
    /// Allow HTTP webhooks (for development only)
    pub allow_http_webhooks: bool,
    /// Rate limit per minute per API key
    pub rate_limit_per_minute: u32,
    /// Request timeout in seconds
    pub request_timeout: Duration,
    /// Maximum request body size in bytes
    pub max_body_size: usize,
    /// Database connection pool minimum connections
    pub db_min_connections: u32,
    /// Database connection pool maximum connections
    pub db_max_connections: u32,
    /// Database connection timeout in seconds
    pub db_connect_timeout: Duration,
    /// Database idle connection timeout in seconds
    pub db_idle_timeout: Duration,
    /// Database statement timeout in seconds
    pub db_statement_timeout: Duration,
    /// CORS allowed origins (comma-separated)
    pub cors_allowed_origins: Vec<String>,
    /// OpenTelemetry OTLP endpoint (optional)
    pub otel_exporter_otlp_endpoint: Option<String>,
    /// Enable OpenTelemetry tracing
    pub otel_enabled: bool,
    /// Service name for telemetry
    pub service_name: String,
}

impl Config {
    /// Load configuration from environment variables
    ///
    /// # Errors
    /// Returns an error if required environment variables are missing or invalid
    pub fn from_env() -> Result<Self, ConfigError> {
        // Load .env file if present (ignore errors if not found)
        dotenvy::dotenv().ok();

        let database_url = env::var("DATABASE_URL")
            .map_err(|_| ConfigError::MissingEnvVar("DATABASE_URL".to_string()))?;

        let redis_url = env::var("REDIS_URL")
            .map_err(|_| ConfigError::MissingEnvVar("REDIS_URL".to_string()))?;

        let api_port = env::var("API_PORT")
            .unwrap_or_else(|_| "8080".to_string())
            .parse::<u16>()
            .map_err(|_| ConfigError::InvalidValue("API_PORT".to_string(), "must be a valid port number".to_string()))?;

        let log_level = env::var("LOG_LEVEL").unwrap_or_else(|_| "INFO".to_string());
        validate_log_level(&log_level)?;

        let allow_http_webhooks = env::var("ALLOW_HTTP_WEBHOOKS")
            .unwrap_or_else(|_| "false".to_string())
            .parse::<bool>()
            .unwrap_or(false);

        let rate_limit_per_minute = env::var("RATE_LIMIT_PER_MINUTE")
            .unwrap_or_else(|_| "100".to_string())
            .parse::<u32>()
            .map_err(|_| ConfigError::InvalidValue("RATE_LIMIT_PER_MINUTE".to_string(), "must be a positive integer".to_string()))?;

        let request_timeout_secs = env::var("REQUEST_TIMEOUT_SECS")
            .unwrap_or_else(|_| "30".to_string())
            .parse::<u64>()
            .map_err(|_| ConfigError::InvalidValue("REQUEST_TIMEOUT_SECS".to_string(), "must be a positive integer".to_string()))?;

        let max_body_size = env::var("MAX_BODY_SIZE")
            .unwrap_or_else(|_| "1048576".to_string()) // 1MB default
            .parse::<usize>()
            .map_err(|_| ConfigError::InvalidValue("MAX_BODY_SIZE".to_string(), "must be a positive integer".to_string()))?;

        let db_min_connections = env::var("DB_MIN_CONNECTIONS")
            .unwrap_or_else(|_| "5".to_string())
            .parse::<u32>()
            .map_err(|_| ConfigError::InvalidValue("DB_MIN_CONNECTIONS".to_string(), "must be a positive integer".to_string()))?;

        let db_max_connections = env::var("DB_MAX_CONNECTIONS")
            .unwrap_or_else(|_| "20".to_string())
            .parse::<u32>()
            .map_err(|_| ConfigError::InvalidValue("DB_MAX_CONNECTIONS".to_string(), "must be a positive integer".to_string()))?;

        let db_connect_timeout_secs = env::var("DB_CONNECT_TIMEOUT_SECS")
            .unwrap_or_else(|_| "10".to_string())
            .parse::<u64>()
            .map_err(|_| ConfigError::InvalidValue("DB_CONNECT_TIMEOUT_SECS".to_string(), "must be a positive integer".to_string()))?;

        let db_idle_timeout_secs = env::var("DB_IDLE_TIMEOUT_SECS")
            .unwrap_or_else(|_| "300".to_string())
            .parse::<u64>()
            .map_err(|_| ConfigError::InvalidValue("DB_IDLE_TIMEOUT_SECS".to_string(), "must be a positive integer".to_string()))?;

        let db_statement_timeout_secs = env::var("DB_STATEMENT_TIMEOUT_SECS")
            .unwrap_or_else(|_| "10".to_string())
            .parse::<u64>()
            .map_err(|_| ConfigError::InvalidValue("DB_STATEMENT_TIMEOUT_SECS".to_string(), "must be a positive integer".to_string()))?;

        let cors_allowed_origins = env::var("CORS_ALLOWED_ORIGINS")
            .unwrap_or_else(|_| "http://localhost:3000".to_string())
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        // OpenTelemetry config
        let otel_exporter_otlp_endpoint = env::var("OTEL_EXPORTER_OTLP_ENDPOINT").ok();
        let otel_enabled = env::var("OTEL_ENABLED")
            .unwrap_or_else(|_| "false".to_string())
            .parse::<bool>()
            .unwrap_or(false);
        let service_name = env::var("OTEL_SERVICE_NAME")
            .unwrap_or_else(|_| "transaction-service".to_string());

        Ok(Config {
            database_url,
            redis_url,
            api_port,
            log_level,
            allow_http_webhooks,
            rate_limit_per_minute,
            request_timeout: Duration::from_secs(request_timeout_secs),
            max_body_size,
            db_min_connections,
            db_max_connections,
            db_connect_timeout: Duration::from_secs(db_connect_timeout_secs),
            db_idle_timeout: Duration::from_secs(db_idle_timeout_secs),
            db_statement_timeout: Duration::from_secs(db_statement_timeout_secs),
            cors_allowed_origins,
            otel_exporter_otlp_endpoint,
            otel_enabled,
            service_name,
        })
    }
}

/// Validate that the log level is one of the supported values
fn validate_log_level(level: &str) -> Result<(), ConfigError> {
    let valid_levels = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];
    let upper = level.to_uppercase();
    if !valid_levels.contains(&upper.as_str()) {
        return Err(ConfigError::InvalidValue(
            "LOG_LEVEL".to_string(),
            format!("must be one of: {}", valid_levels.join(", ")),
        ));
    }
    Ok(())
}

/// Configuration errors
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Missing required environment variable: {0}")]
    MissingEnvVar(String),

    #[error("Invalid value for {0}: {1}")]
    InvalidValue(String, String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_log_level_valid() {
        assert!(validate_log_level("DEBUG").is_ok());
        assert!(validate_log_level("INFO").is_ok());
        assert!(validate_log_level("WARN").is_ok());
        assert!(validate_log_level("ERROR").is_ok());
        assert!(validate_log_level("TRACE").is_ok());
        // Case insensitive
        assert!(validate_log_level("info").is_ok());
        assert!(validate_log_level("Debug").is_ok());
    }

    #[test]
    fn test_validate_log_level_invalid() {
        assert!(validate_log_level("INVALID").is_err());
        assert!(validate_log_level("").is_err());
    }
}
