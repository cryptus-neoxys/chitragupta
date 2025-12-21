//! Idempotency Middleware
//!
//! Ensures exactly-once processing of requests by storing request hashes
//! and caching responses. This is critical for financial transactions where
//! network failures could cause duplicate requests.
//!
//! Protocol:
//! 1. Client sends `Idempotency-Key` header with unique UUID
//! 2. Server hashes request body and stores key with status STARTED
//! 3. After successful processing, status updated to COMPLETED with cached response
//! 4. On retry: if COMPLETED, return cached response; if STARTED, return 409

use axum::{
    body::Bytes,
    http::{header::HeaderName, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::info;
use uuid::Uuid;


/// Header name for idempotency key
pub static IDEMPOTENCY_KEY_HEADER: HeaderName = HeaderName::from_static("idempotency-key");

/// Idempotency key expiration time (24 hours)
const KEY_EXPIRATION_HOURS: i64 = 24;

/// Result of checking an idempotency key
#[derive(Debug)]
pub enum IdempotencyCheck {
    /// Key is new, proceed with request
    Proceed(IdempotencyContext),
    /// Key exists with COMPLETED status, return cached response
    CachedResponse(Response),
    /// Key exists with STARTED status, another request is processing
    InProgress,
    /// Key exists but request hash doesn't match
    HashMismatch,
}

/// Context for completing idempotency after handler execution
#[derive(Debug, Clone)]
pub struct IdempotencyContext {
    pub business_id: Uuid,
    pub key: String,
    #[allow(dead_code)]
    pub request_hash: String,
}

/// Stored idempotency key record
#[derive(Debug, sqlx::FromRow)]
struct IdempotencyRecord {
    #[allow(dead_code)]
    id: Uuid,
    request_hash: String,
    status: String,
    response_status: Option<i32>,
    response_body: Option<serde_json::Value>,
}

/// Extract and validate idempotency key from request headers
pub fn extract_idempotency_key(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get(&IDEMPOTENCY_KEY_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

/// Hash the request body using SHA-256
pub fn hash_body(body: &Bytes) -> String {
    let mut hasher = Sha256::new();
    hasher.update(body);
    hex::encode(hasher.finalize())
}

/// Check an idempotency key and acquire lock if new
pub async fn check_idempotency(
    pool: &PgPool,
    business_id: Uuid,
    key: &str,
    request_hash: &str,
) -> Result<IdempotencyCheck, sqlx::Error> {
    let now = Utc::now();
    let expires_at = now + Duration::hours(KEY_EXPIRATION_HOURS);

    // First, try to find existing key
    let existing = sqlx::query_as::<_, IdempotencyRecord>(
        r#"
        SELECT id, request_hash, status, response_status, response_body
        FROM idempotency_keys
        WHERE business_id = $1 AND key = $2
        "#,
    )
    .bind(business_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;

    match existing {
        Some(record) => {
            // Key exists - check status and hash
            if record.request_hash != request_hash {
                return Ok(IdempotencyCheck::HashMismatch);
            }

            match record.status.as_str() {
                "COMPLETED" => {
                    let status_code = StatusCode::from_u16(record.response_status.unwrap_or(200) as u16)
                        .unwrap_or(StatusCode::OK);
                    let body = record.response_body.unwrap_or(serde_json::json!({}));

                    Ok(IdempotencyCheck::CachedResponse(
                        (status_code, Json(body)).into_response(),
                    ))
                }
                "STARTED" => Ok(IdempotencyCheck::InProgress),
                _ => Ok(IdempotencyCheck::InProgress), // Unknown status = treat as in progress
            }
        }
        None => {
            // Key doesn't exist - try to insert
            let insert_result = sqlx::query(
                r#"
                INSERT INTO idempotency_keys (business_id, key, request_hash, status, expires_at)
                VALUES ($1, $2, $3, 'STARTED', $4)
                "#,
            )
            .bind(business_id)
            .bind(key)
            .bind(request_hash)
            .bind(expires_at)
            .execute(pool)
            .await;

            match insert_result {
                Ok(_) => Ok(IdempotencyCheck::Proceed(IdempotencyContext {
                    business_id,
                    key: key.to_string(),
                    request_hash: request_hash.to_string(),
                })),
                Err(sqlx::Error::Database(ref e)) if e.is_unique_violation() => {
                    // Race condition - another request inserted first
                    // Re-check the status
                    let record = sqlx::query_as::<_, IdempotencyRecord>(
                        r#"
                        SELECT id, request_hash, status, response_status, response_body
                        FROM idempotency_keys
                        WHERE business_id = $1 AND key = $2
                        "#,
                    )
                    .bind(business_id)
                    .bind(key)
                    .fetch_one(pool)
                    .await?;

                    if record.request_hash != request_hash {
                        Ok(IdempotencyCheck::HashMismatch)
                    } else {
                        Ok(IdempotencyCheck::InProgress)
                    }
                }
                Err(e) => Err(e),
            }
        }
    }
}

/// Mark an idempotency key as completed with the response
pub async fn complete_idempotency(
    pool: &PgPool,
    ctx: &IdempotencyContext,
    response_status: u16,
    response_body: serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"
        UPDATE idempotency_keys
        SET status = 'COMPLETED', response_status = $1, response_body = $2
        WHERE business_id = $3 AND key = $4 AND status = 'STARTED'
        "#,
    )
    .bind(response_status as i32)
    .bind(&response_body)
    .bind(ctx.business_id)
    .bind(&ctx.key)
    .execute(pool)
    .await?;

    info!(
        business_id = %ctx.business_id,
        idempotency_key = %ctx.key,
        "Idempotency key marked as completed"
    );

    Ok(())
}

/// Error response for idempotency conflicts
pub fn conflict_response() -> Response {
    (
        StatusCode::CONFLICT,
        Json(serde_json::json!({
            "error": {
                "code": "IDEMPOTENCY_CONFLICT",
                "message": "A request with this idempotency key is already being processed",
                "retryable": true
            }
        })),
    )
        .into_response()
}

/// Error response for hash mismatch
pub fn hash_mismatch_response() -> Response {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(serde_json::json!({
            "error": {
                "code": "IDEMPOTENCY_HASH_MISMATCH",
                "message": "Idempotency key has already been used with a different request body",
                "retryable": false
            }
        })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_body() {
        let body = Bytes::from(r#"{"amount": 100, "destination": "acc_123"}"#);
        let hash = hash_body(&body);

        // SHA-256 produces 64 hex characters
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));

        // Same body = same hash
        let hash2 = hash_body(&body);
        assert_eq!(hash, hash2);

        // Different body = different hash
        let body2 = Bytes::from(r#"{"amount": 200, "destination": "acc_123"}"#);
        let hash3 = hash_body(&body2);
        assert_ne!(hash, hash3);
    }

    #[test]
    fn test_extract_idempotency_key() {
        use axum::http::HeaderMap;

        let mut headers = HeaderMap::new();

        // No header
        assert_eq!(extract_idempotency_key(&headers), None);

        // Empty header
        headers.insert(&IDEMPOTENCY_KEY_HEADER, "".parse().unwrap());
        assert_eq!(extract_idempotency_key(&headers), None);

        // Valid header
        headers.insert(&IDEMPOTENCY_KEY_HEADER, "test-key-123".parse().unwrap());
        assert_eq!(
            extract_idempotency_key(&headers),
            Some("test-key-123".to_string())
        );
    }
}
