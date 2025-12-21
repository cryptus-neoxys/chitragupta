//! Webhook delivery worker
//!
//! Background task that polls for pending webhook events and delivers them
//! to registered endpoints with retry logic.

use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use reqwest::Client;
use sha2::Sha256;
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::time::{interval, Duration as TokioDuration};
use tracing::{debug, error, info, warn, instrument};

use crate::domain::models::{WebhookEndpoint, WebhookEvent, WebhookEventStatus};
use crate::infra::repositories;
use crate::telemetry;

/// Maximum number of delivery attempts before marking as failed
const MAX_ATTEMPTS: i32 = 3;

/// Polling interval in seconds
const POLL_INTERVAL_SECS: u64 = 5;

/// HTTP request timeout in seconds
const HTTP_TIMEOUT_SECS: u64 = 5;

/// HTTP connection timeout in seconds
const CONNECT_TIMEOUT_SECS: u64 = 2;

/// Base retry delay in seconds (will be multiplied by 2^attempt)
const BASE_RETRY_DELAY_SECS: i64 = 30;

/// Jitter range for retry delay (±50%)
const JITTER_FACTOR: f64 = 0.5;

type HmacSha256 = Hmac<Sha256>;

/// Webhook worker configuration
pub struct WebhookWorkerConfig {
    pub poll_interval: TokioDuration,
    pub batch_size: i32,
}

impl Default for WebhookWorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: TokioDuration::from_secs(POLL_INTERVAL_SECS),
            batch_size: 10,
        }
    }
}

/// Start the webhook worker background task
///
/// This function spawns a background task that continuously polls for pending
/// webhook events and attempts to deliver them. Returns a shutdown handle.
#[instrument(name = "webhook_worker", skip_all)]
pub async fn start_webhook_worker(
    pool: PgPool,
    shutdown: Arc<AtomicBool>,
) {
    let config = WebhookWorkerConfig::default();
    let client = Client::builder()
        .timeout(TokioDuration::from_secs(HTTP_TIMEOUT_SECS))
        .connect_timeout(TokioDuration::from_secs(CONNECT_TIMEOUT_SECS))
        .user_agent("ChitraguptaWebhook/1.0")
        .build()
        .expect("Failed to create HTTP client");

    info!("Webhook worker started");

    let mut poll_interval = interval(config.poll_interval);

    loop {
        poll_interval.tick().await;

        // Check for shutdown signal
        if shutdown.load(Ordering::Relaxed) {
            info!("Webhook worker received shutdown signal");
            break;
        }

        // Poll and deliver events
        if let Err(e) = poll_and_deliver(&pool, &client, config.batch_size).await {
            error!(error = %e, "Error in webhook polling loop");
        }
    }

    info!("Webhook worker stopped");
}

/// Poll for pending events and attempt delivery
#[instrument(name = "webhook_poll", skip_all, fields(batch_size = batch_size))]
async fn poll_and_deliver(
    pool: &PgPool,
    client: &Client,
    batch_size: i32,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Fetch pending events (uses FOR UPDATE SKIP LOCKED for concurrency safety)
    let events = repositories::get_pending_webhook_events(pool, batch_size).await?;

    if events.is_empty() {
        return Ok(());
    }

    debug!(count = events.len(), "Processing webhook events");

    for event in events {
        // Get the endpoint for this event
        let endpoint = match repositories::get_webhook_endpoint(pool, event.endpoint_id).await? {
            Some(endpoint) if endpoint.is_active => endpoint,
            Some(_) => {
                // Endpoint is deactivated, mark event as failed
                warn!(
                    event_id = %event.id,
                    endpoint_id = %event.endpoint_id,
                    "Webhook endpoint is deactivated"
                );
                repositories::update_webhook_event_status(
                    pool,
                    event.id,
                    WebhookEventStatus::Failed,
                    event.attempt_count + 1,
                    None,
                )
                .await?;
                continue;
            }
            None => {
                // Endpoint deleted, mark event as failed
                warn!(
                    event_id = %event.id,
                    endpoint_id = %event.endpoint_id,
                    "Webhook endpoint not found"
                );
                repositories::update_webhook_event_status(
                    pool,
                    event.id,
                    WebhookEventStatus::Failed,
                    event.attempt_count + 1,
                    None,
                )
                .await?;
                continue;
            }
        };

        // Attempt delivery with timing
        let start = std::time::Instant::now();
        let result = deliver_webhook(client, &endpoint, &event).await;
        let duration_secs = start.elapsed().as_secs_f64();
        let new_attempt = event.attempt_count + 1;

        match result {
            Ok(()) => {
                // Record successful delivery metric
                telemetry::record_webhook_delivery("success", &endpoint.id.to_string(), duration_secs);
                info!(
                    event_id = %event.id,
                    endpoint_id = %endpoint.id,
                    url = %endpoint.url,
                    attempt = new_attempt,
                    duration_ms = duration_secs * 1000.0,
                    "Webhook delivered successfully"
                );
                repositories::update_webhook_event_status(
                    pool,
                    event.id,
                    WebhookEventStatus::Delivered,
                    new_attempt,
                    None,
                )
                .await?;
            }
            Err(e) => {
                // Record failed delivery metric
                telemetry::record_webhook_delivery("failure", &endpoint.id.to_string(), duration_secs);
                let error_msg = format!("{}", e);
                warn!(
                    event_id = %event.id,
                    endpoint_id = %endpoint.id,
                    url = %endpoint.url,
                    attempt = new_attempt,
                    max_attempts = MAX_ATTEMPTS,
                    duration_ms = duration_secs * 1000.0,
                    error = %error_msg,
                    "Webhook delivery failed"
                );

                if new_attempt >= MAX_ATTEMPTS {
                    // Max attempts reached, mark as failed
                    error!(
                        event_id = %event.id,
                        endpoint_id = %endpoint.id,
                        "Webhook delivery permanently failed after {} attempts",
                        new_attempt
                    );
                    repositories::update_webhook_event_status(
                        pool,
                        event.id,
                        WebhookEventStatus::Failed,
                        new_attempt,
                        None,
                    )
                    .await?;
                } else {
                    // Schedule retry with exponential backoff + jitter
                    let next_retry = calculate_next_retry(new_attempt);
                    debug!(
                        event_id = %event.id,
                        next_retry = %next_retry,
                        "Scheduling webhook retry"
                    );
                    repositories::update_webhook_event_status(
                        pool,
                        event.id,
                        WebhookEventStatus::Pending,
                        new_attempt,
                        Some(next_retry),
                    )
                    .await?;
                }
            }
        }
    }

    Ok(())
}

/// Deliver a webhook event to an endpoint
#[instrument(
    name = "webhook_delivery",
    skip(client, endpoint, event),
    fields(
        event_id = %event.id,
        endpoint_id = %endpoint.id,
        event_type = %event.event_type,
        attempt = event.attempt_count + 1
    )
)]
async fn deliver_webhook(
    client: &Client,
    endpoint: &WebhookEndpoint,
    event: &WebhookEvent,
) -> Result<(), WebhookDeliveryError> {
    // Serialize the payload
    let payload_json = serde_json::to_string(&event.payload)
        .map_err(|e| WebhookDeliveryError::Serialization(e.to_string()))?;

    // Generate HMAC-SHA256 signature
    let signature = generate_signature(&payload_json, &endpoint.secret)?;

    // Build and send request
    let timestamp = Utc::now().timestamp();
    let response = client
        .post(&endpoint.url)
        .header("Content-Type", "application/json")
        .header("X-Webhook-Signature", format!("t={},v1={}", timestamp, signature))
        .header("X-Webhook-Event-Id", event.id.to_string())
        .header("X-Webhook-Event-Type", &event.event_type)
        .body(payload_json)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                WebhookDeliveryError::Timeout
            } else if e.is_connect() {
                WebhookDeliveryError::Connection(e.to_string())
            } else {
                WebhookDeliveryError::Request(e.to_string())
            }
        })?;

    let status = response.status();
    
    if status.is_success() {
        Ok(())
    } else {
        // Read response body (truncate to 1KB for logging)
        let body = response. text().await.unwrap_or_default();
        let truncated_body = if body.len() > 1024 {
            format!("{}... (truncated)", &body[..1024])
        } else {
            body
        };
        
        Err(WebhookDeliveryError::HttpStatus(
            status.as_u16(),
            truncated_body,
        ))
    }
}

/// Generate HMAC-SHA256 signature for webhook payload
fn generate_signature(payload: &str, secret: &str) -> Result<String, WebhookDeliveryError> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|e| WebhookDeliveryError::Signature(e.to_string()))?;
    mac.update(payload.as_bytes());
    let result = mac.finalize();
    Ok(hex::encode(result.into_bytes()))
}

/// Calculate next retry time with exponential backoff and jitter
fn calculate_next_retry(attempt: i32) -> DateTime<Utc> {
    use rand::Rng;
    
    // Exponential backoff: base_delay * 2^(attempt-1)
    let delay_secs = BASE_RETRY_DELAY_SECS * (1 << (attempt - 1).min(5));
    
    // Add jitter: ±50% of the delay
    let mut rng = rand::rng();
    let jitter_range = (delay_secs as f64 * JITTER_FACTOR) as i64;
    let jitter = rng.random_range(-jitter_range..=jitter_range);
    
    let total_delay = (delay_secs + jitter).max(10); // Minimum 10 second delay
    
    Utc::now() + Duration::seconds(total_delay)
}

/// Webhook delivery errors
#[derive(Debug, thiserror::Error)]
pub enum WebhookDeliveryError {
    #[error("Serialization error: {0}")]
    Serialization(String),
    
    #[error("Signature generation error: {0}")]
    Signature(String),
    
    #[error("Request timeout")]
    Timeout,
    
    #[error("Connection error: {0}")]
    Connection(String),
    
    #[error("Request error: {0}")]
    Request(String),
    
    #[error("HTTP {0}: {1}")]
    HttpStatus(u16, String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_signature() {
        let payload = r#"{"event_type":"transaction.created","amount":100}"#;
        let secret = "whsec_testsecret123";
        
        let signature = generate_signature(payload, secret).unwrap();
        
        // Verify signature is hex-encoded and 64 chars (SHA256 = 32 bytes = 64 hex chars)
        assert_eq!(signature.len(), 64);
        assert!(signature.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_calculate_next_retry_backoff() {
        let now = Utc::now();
        
        // First retry should be ~30 seconds
        let retry1 = calculate_next_retry(1);
        assert!(retry1 > now);
        
        // Second retry should be longer (exponential)
        let retry2 = calculate_next_retry(2);
        assert!(retry2 > retry1);
        
        // Third retry should be even longer
        let retry3 = calculate_next_retry(3);
        assert!(retry3 > retry2);
    }
}
