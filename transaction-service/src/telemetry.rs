//! OpenTelemetry and Prometheus Metrics Integration
//!
//! Provides distributed tracing with OpenTelemetry OTLP export
//! and Prometheus metrics exposition.

use metrics::{counter, describe_counter, describe_histogram, histogram, gauge, describe_gauge};
use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};
use opentelemetry::trace::TracerProvider as _;
use opentelemetry::KeyValue;
use opentelemetry_otlp::WithExportConfig;
use opentelemetry_sdk::trace::TracerProvider;
use std::time::Duration;
use tracing::info;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer};

use crate::config::Config;

/// Metrics handle for Prometheus exposition
pub struct MetricsHandle {
    pub prometheus_handle: PrometheusHandle,
}

/// Initialize OpenTelemetry tracing with OTLP exporter
///
/// Returns the tracer provider for later shutdown
pub fn init_otel_tracing(config: &Config) -> Option<TracerProvider> {
    if !config.otel_enabled {
        info!("OpenTelemetry tracing disabled");
        return None;
    }

    let endpoint = match &config.otel_exporter_otlp_endpoint {
        Some(endpoint) => endpoint.clone(),
        None => {
            info!("OTEL_EXPORTER_OTLP_ENDPOINT not set, skipping OpenTelemetry");
            return None;
        }
    };

    info!(endpoint = %endpoint, "Initializing OpenTelemetry OTLP exporter");

    // Create OTLP exporter
    let exporter = match opentelemetry_otlp::SpanExporter::builder()
        .with_tonic()
        .with_endpoint(&endpoint)
        .with_timeout(Duration::from_secs(3))
        .build()
    {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to create OTLP exporter");
            return None;
        }
    };

    // Create resource with service name
    let resource = opentelemetry_sdk::Resource::new(vec![
        KeyValue::new("service.name", config.service_name.clone()),
    ]);

    // Create tracer provider
    let provider = TracerProvider::builder()
        .with_batch_exporter(exporter, opentelemetry_sdk::runtime::Tokio)
        .with_resource(resource)
        .build();

    // Set as global provider
    opentelemetry::global::set_tracer_provider(provider.clone());

    info!("OpenTelemetry tracing initialized");
    Some(provider)
}

/// Initialize combined logging with optional OpenTelemetry layer
pub fn init_logging_with_otel(config: &Config) -> Option<TracerProvider> {
    // Create env filter
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(&config.log_level));

    // Base formatting layer with JSON
    let fmt_layer = tracing_subscriber::fmt::layer()
        .json()
        .with_target(true)
        .with_thread_ids(true)
        .with_file(true)
        .with_line_number(true)
        .with_filter(env_filter);

    // Initialize OTEL if enabled
    let provider = init_otel_tracing(config);
    
    if let Some(ref provider) = provider {
        // With OpenTelemetry layer
        let tracer = provider.tracer(config.service_name.clone());
        let otel_layer = tracing_opentelemetry::layer()
            .with_tracer(tracer)
            .with_filter(EnvFilter::new("INFO")); // OTEL only gets INFO+

        tracing_subscriber::registry()
            .with(fmt_layer)
            .with(otel_layer)
            .init();
    } else {
        // Without OpenTelemetry
        tracing_subscriber::registry()
            .with(fmt_layer)
            .init();
    }

    provider
}

/// Initialize Prometheus metrics
pub fn init_metrics() -> MetricsHandle {
    // Build Prometheus recorder
    let builder = PrometheusBuilder::new();
    let handle = builder
        .install_recorder()
        .expect("failed to install Prometheus recorder");

    // Describe metrics
    describe_counter!(
        "http_requests_total",
        "Total number of HTTP requests"
    );
    describe_histogram!(
        "http_request_duration_seconds",
        "HTTP request duration in seconds"
    );
    describe_gauge!(
        "active_connections",
        "Number of active connections"
    );
    describe_counter!(
        "webhook_deliveries_total",
        "Total number of webhook delivery attempts"
    );
    describe_histogram!(
        "webhook_delivery_duration_seconds",
        "Webhook delivery duration in seconds"
    );
    describe_counter!(
        "rate_limit_exceeded_total",
        "Total number of rate limit exceeded responses"
    );

    info!("Prometheus metrics initialized");

    MetricsHandle {
        prometheus_handle: handle,
    }
}

/// Record HTTP request metrics
#[allow(dead_code)]
pub fn record_http_request(method: &str, path: &str, status: u16, duration_secs: f64) {
    let labels = [
        ("method", method.to_string()),
        ("path", path.to_string()),
        ("status", status.to_string()),
    ];
    
    counter!("http_requests_total", &labels).increment(1);
    histogram!("http_request_duration_seconds", &labels).record(duration_secs);
}

/// Record webhook delivery metrics
#[allow(dead_code)]
pub fn record_webhook_delivery(status: &str, endpoint_id: &str, duration_secs: f64) {
    let labels = [
        ("status", status.to_string()),
        ("endpoint_id", endpoint_id.to_string()),
    ];
    
    counter!("webhook_deliveries_total", &labels).increment(1);
    histogram!("webhook_delivery_duration_seconds", &labels).record(duration_secs);
}

/// Record rate limit exceeded event
#[allow(dead_code)]
pub fn record_rate_limit_exceeded(api_key_id: &str) {
    let labels = [("api_key_id", api_key_id.to_string())];
    counter!("rate_limit_exceeded_total", &labels).increment(1);
}

/// Update active connections gauge
#[allow(dead_code)]
pub fn set_active_connections(count: f64) {
    gauge!("active_connections").set(count);
}

/// Shutdown OpenTelemetry tracer provider
#[allow(dead_code)]
pub fn shutdown_otel(provider: Option<TracerProvider>) {
    if let Some(provider) = provider {
        if let Err(e) = provider.shutdown() {
            tracing::warn!(error = ?e, "Error shutting down OpenTelemetry provider");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_metrics_descriptions() {
        // Metrics should be describable without panicking
        // (actual init requires a recorder which we skip in unit tests)
    }
}
