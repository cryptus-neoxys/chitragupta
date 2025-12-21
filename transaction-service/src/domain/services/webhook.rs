//! Webhook Service
//!
//! Service layer for webhook operations including enqueuing events
//! for delivery by the background worker.

use chrono::Utc;
use serde_json::json;
use sqlx::PgPool;
use tracing::{debug, error, info};

use crate::domain::models::Transaction;
use crate::infra::repositories;

/// Event types for webhooks
pub const EVENT_TRANSACTION_CREATED: &str = "transaction.created";

/// Enqueue webhook events for a transaction
///
/// This function finds all active webhooks for the business and enqueues
/// events for each. It's designed to be called after a transaction commits.
/// Failures are logged but don't propagate - webhook delivery is best-effort.
pub async fn enqueue_transaction_event(
    pool: &PgPool,
    transaction: &Transaction,
) {
    // Get all active webhooks for this business
    let endpoints = match repositories::list_active_webhooks_for_business(pool, transaction.business_id).await {
        Ok(endpoints) => endpoints,
        Err(e) => {
            error!(
                error = %e,
                business_id = %transaction.business_id,
                transaction_id = %transaction.id,
                "Failed to fetch webhooks for transaction event"
            );
            return;
        }
    };

    if endpoints.is_empty() {
        debug!(
            business_id = %transaction.business_id,
            transaction_id = %transaction.id,
            "No active webhooks for business, skipping event enqueue"
        );
        return;
    }

    let endpoint_count = endpoints.len();

    // Build the event payload
    let payload = json!({
        "event_type": EVENT_TRANSACTION_CREATED,
        "transaction_id": transaction.id,
        "business_id": transaction.business_id,
        "type": transaction.transaction_type,
        "amount": transaction.amount.to_string(),
        "source_account_id": transaction.source_account_id,
        "destination_account_id": transaction.destination_account_id,
        "reference_id": transaction.reference_id,
        "created_at": transaction.created_at.to_rfc3339(),
        "timestamp": Utc::now().to_rfc3339(),
    });

    // Enqueue event for each endpoint
    for endpoint in endpoints {
        match repositories::insert_webhook_event(
            pool,
            endpoint.id,
            EVENT_TRANSACTION_CREATED,
            &payload,
        ).await {
            Ok(event) => {
                debug!(
                    event_id = %event.id,
                    endpoint_id = %endpoint.id,
                    transaction_id = %transaction.id,
                    "Webhook event enqueued"
                );
            }
            Err(e) => {
                error!(
                    error = %e,
                    endpoint_id = %endpoint.id,
                    transaction_id = %transaction.id,
                    "Failed to enqueue webhook event"
                );
                // Continue with other endpoints
            }
        }
    }

    info!(
        transaction_id = %transaction.id,
        endpoint_count = endpoint_count,
        "Webhook events enqueued for transaction"
    );
}
