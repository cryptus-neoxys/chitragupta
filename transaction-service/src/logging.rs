//! Logging configuration module
//!
//! Configures tracing subscriber with structured JSON output and request ID propagation.


use tracing_subscriber::{
    fmt::{self, format::FmtSpan},
    layer::SubscriberExt,
    util::SubscriberInitExt,
    EnvFilter,
};

/// Initialize the tracing subscriber with JSON output
///
/// # Arguments
/// * `log_level` - The log level string (DEBUG, INFO, WARN, ERROR)
///
/// # Panics
/// Panics if the tracing subscriber cannot be initialized
pub fn init_logging(log_level: &str) {
    // Create an env filter with the configured log level
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| {
            // Set default filter based on config
            EnvFilter::new(format!(
                "transaction_service={},tower_http=debug,sqlx=warn",
                log_level.to_lowercase()
            ))
        });

    // Create the JSON formatting layer
    let json_layer = fmt::layer()
        .json()
        .with_file(true)
        .with_line_number(true)
        .with_thread_ids(true)
        .with_target(true)
        .with_span_events(FmtSpan::CLOSE)
        .flatten_event(true);

    // Initialize the subscriber
    tracing_subscriber::registry()
        .with(filter)
        .with(json_layer)
        .init();

    tracing::info!(
        log_level = log_level,
        "Logging initialized with structured JSON output"
    );
}
