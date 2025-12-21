//! Rate Limiting Middleware
//!
//! Implements a sliding window rate limiter using Redis.
//! Each API key gets a configurable number of requests per minute.

use axum::{
    body::Body,
    extract::State,
    http::{HeaderName, HeaderValue, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use redis::aio::ConnectionManager;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::{domain::models::AuthenticatedBusiness, telemetry, AppState};

/// Rate limiting headers
pub static X_RATELIMIT_LIMIT: HeaderName = HeaderName::from_static("x-ratelimit-limit");
pub static X_RATELIMIT_REMAINING: HeaderName = HeaderName::from_static("x-ratelimit-remaining");
pub static X_RATELIMIT_RESET: HeaderName = HeaderName::from_static("x-ratelimit-reset");

/// Rate limit configuration
#[derive(Debug, Clone)]
pub struct RateLimitConfig {
    /// Maximum requests per window
    pub limit: u32,
    /// Window size in seconds
    pub window_seconds: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            limit: 100,
            window_seconds: 60,
        }
    }
}

/// Rate limit check result
#[derive(Debug)]
pub struct RateLimitResult {
    /// Whether the request is allowed
    pub allowed: bool,
    /// Current request count in the window
    pub current: u32,
    /// Maximum allowed requests
    pub limit: u32,
    /// Remaining requests in the window
    pub remaining: u32,
    /// Unix timestamp when the window resets
    pub reset_at: u64,
}

/// Check and update rate limit for an API key
///
/// Uses Redis INCR with EXPIRE to implement a fixed window counter.
/// The INCR operation atomically increments the counter AND returns the new value,
/// which allows us to both "reserve a slot" and "check if allowed" in one operation.
///
/// Returns rate limit information including whether the request is allowed.
pub async fn check_rate_limit(
    redis: &mut ConnectionManager,
    api_key_id: Uuid,
    config: &RateLimitConfig,
) -> Result<RateLimitResult, redis::RedisError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    // Current window start (aligned to window_seconds)
    let window_start = now - (now % config.window_seconds as u64);
    let reset_at = window_start + config.window_seconds as u64;

    // Key includes window start to enable sliding behavior
    let key = format!("ratelimit:{}:{}", api_key_id, window_start);

    // Atomic increment with auto-expiry
    // INCR returns the NEW value after incrementing
    let (current,): (u32,) = redis::pipe()
        .atomic()
        .incr(&key, 1u32)
        .expire(&key, (config.window_seconds + 1) as i64) // +1 for safety margin
        .ignore()
        .query_async(redis)
        .await?;

    let allowed = current <= config.limit;
    let remaining = if current > config.limit {
        0
    } else {
        config.limit - current
    };

    debug!(
        api_key_id = %api_key_id,
        window_start = %window_start,
        current = %current,
        limit = %config.limit,
        allowed = %allowed,
        "Rate limit check"
    );

    Ok(RateLimitResult {
        allowed,
        current,
        limit: config.limit,
        remaining,
        reset_at,
    })
}

/// Add rate limit headers to a response
pub fn add_rate_limit_headers(response: &mut Response, result: &RateLimitResult) {
    let headers = response.headers_mut();

    if let Ok(limit) = HeaderValue::from_str(&result.limit.to_string()) {
        headers.insert(&X_RATELIMIT_LIMIT, limit);
    }
    if let Ok(remaining) = HeaderValue::from_str(&result.remaining.to_string()) {
        headers.insert(&X_RATELIMIT_REMAINING, remaining);
    }
    if let Ok(reset) = HeaderValue::from_str(&result.reset_at.to_string()) {
        headers.insert(&X_RATELIMIT_RESET, reset);
    }
}

/// Rate limit exceeded error response
pub fn rate_limit_exceeded_response(result: &RateLimitResult) -> Response {
    let retry_after = result.reset_at.saturating_sub(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs(),
    );

    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(serde_json::json!({
            "error": {
                "code": "RATE_LIMIT_EXCEEDED",
                "message": format!(
                    "Rate limit of {} requests per minute exceeded. Try again in {} seconds.",
                    result.limit, retry_after
                ),
                "retryable": true,
                "retry_after": retry_after,
            }
        })),
    )
        .into_response();

    add_rate_limit_headers(&mut response, result);

    // Add Retry-After header (in seconds)
    if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
        response.headers_mut().insert("retry-after", val);
    }

    response
}

/// Rate limiting middleware
///
/// This middleware should be applied AFTER authentication middleware,
/// as it requires the AuthenticatedBusiness extension.
pub async fn rate_limit_middleware(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    // Extract authenticated business from extensions (set by auth middleware)
    let auth = match request.extensions().get::<AuthenticatedBusiness>() {
        Some(auth) => auth.clone(),
        None => {
            // Auth middleware hasn't run or failed - let it through
            // (auth middleware will handle the rejection)
            return next.run(request).await;
        }
    };

    // Check if Redis is available
    let mut redis = match state.redis {
        Some(ref redis) => redis.clone(),
        None => {
            // Redis not available - skip rate limiting
            warn!("Rate limiting skipped - Redis not available");
            return next.run(request).await;
        }
    };

    // Check rate limit
    match check_rate_limit(&mut redis, auth.api_key_id, &state.rate_limit_config).await {
        Ok(result) if result.allowed => {
            // Request allowed - proceed to handler
            let mut response = next.run(request).await;
            add_rate_limit_headers(&mut response, &result);
            response
        }
        Ok(result) => {
            // Rate limit exceeded
            warn!(
                api_key_id = %auth.api_key_id,
                current = %result.current,
                limit = %result.limit,
                "Rate limit exceeded"
            );
            // Record metric
            telemetry::record_rate_limit_exceeded(&auth.api_key_id.to_string());
            rate_limit_exceeded_response(&result)
        }
        Err(e) => {
            // Redis error - fail open (allow the request)
            warn!(error = %e, "Rate limit check failed - allowing request");
            next.run(request).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rate_limit_config_default() {
        let config = RateLimitConfig::default();
        assert_eq!(config.limit, 100);
        assert_eq!(config.window_seconds, 60);
    }

    #[test]
    fn test_rate_limit_result_remaining() {
        let result = RateLimitResult {
            allowed: true,
            current: 50,
            limit: 100,
            remaining: 50,
            reset_at: 0,
        };
        assert!(result.allowed);
        assert_eq!(result.remaining, 50);
    }
}
