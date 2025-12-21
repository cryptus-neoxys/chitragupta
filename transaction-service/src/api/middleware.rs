//! API Key Authentication Middleware
//!
//! Validates API keys from the Authorization header and provides
//! the authenticated business context to handlers.

use axum::{
    body::Body,
    extract::{FromRequestParts, State},
    http::{header, request::Parts, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{debug, warn};
use uuid::Uuid;

use crate::domain::models::AuthenticatedBusiness;

/// Error response for authentication failures
#[derive(Debug, serde::Serialize)]
struct AuthError {
    error: AuthErrorBody,
}

#[derive(Debug, serde::Serialize)]
struct AuthErrorBody {
    code: &'static str,
    message: &'static str,
    retryable: bool,
}

impl AuthError {
    fn missing_api_key() -> Self {
        Self {
            error: AuthErrorBody {
                code: "MISSING_API_KEY",
                message: "Authorization header is required",
                retryable: false,
            },
        }
    }

    fn invalid_format() -> Self {
        Self {
            error: AuthErrorBody {
                code: "INVALID_API_KEY",
                message: "Authorization header must use Bearer scheme",
                retryable: false,
            },
        }
    }

    fn invalid_api_key() -> Self {
        Self {
            error: AuthErrorBody {
                code: "INVALID_API_KEY",
                message: "Invalid API key",
                retryable: false,
            },
        }
    }

    // NOTE: inactive_api_key() not needed - we filter by is_active in SQL query
    // to use partial index efficiently. Invalid/inactive keys both return invalid_api_key().
}

/// Authenticated business extractor
///
/// Use this in handler parameters to require authentication:
/// ```rust,ignore
/// async fn my_handler(auth: AuthenticatedBusiness) -> impl IntoResponse {
///     // auth.business_id is available
/// }
/// ```
impl FromRequestParts<crate::AppState> for AuthenticatedBusiness {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &crate::AppState,
    ) -> Result<Self, Self::Rejection> {
        // Extract Authorization header
        let auth_header = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok());

        let auth_header = match auth_header {
            Some(h) => h,
            None => {
                debug!("Request missing Authorization header");
                return Err((StatusCode::UNAUTHORIZED, Json(AuthError::missing_api_key())).into_response());
            }
        };

        // Parse "Bearer <key>" format
        let api_key = match extract_bearer_token(auth_header) {
            Some(key) => key,
            None => {
                debug!("Invalid Authorization header format");
                return Err((StatusCode::UNAUTHORIZED, Json(AuthError::invalid_format())).into_response());
            }
        };

        // Validate the API key against the database
        match validate_api_key(&state.pool, api_key).await {
            Ok(auth) => Ok(auth),
            Err(rejection) => Err(rejection),
        }
    }
}

/// Extract the token from "Bearer <token>" format
fn extract_bearer_token(header: &str) -> Option<&str> {
    let parts: Vec<&str> = header.splitn(2, ' ').collect();
    if parts.len() != 2 {
        return None;
    }
    if !parts[0].eq_ignore_ascii_case("Bearer") {
        return None;
    }
    let token = parts[1].trim();
    if token.is_empty() {
        return None;
    }
    Some(token)
}

/// Hash an API key using SHA-256
///
/// The key is hashed before lookup to avoid storing plaintext keys.
fn hash_api_key(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    let result = hasher.finalize();
    hex::encode(result)
}

/// Validate an API key against the database
async fn validate_api_key(pool: &PgPool, api_key: &str) -> Result<AuthenticatedBusiness, Response> {
    let key_hash = hash_api_key(api_key);

    // Query for active API keys only - uses partial index idx_api_keys_key_hash
    // which only indexes rows WHERE is_active = TRUE
    let result = sqlx::query_as::<_, ApiKeyRow>(
        r#"
        SELECT ak.id, ak.business_id
        FROM api_keys ak
        WHERE ak.key_hash = $1 AND ak.is_active = TRUE
        "#,
    )
    .bind(&key_hash)
    .fetch_optional(pool)
    .await;

    match result {
        Ok(Some(row)) => {
            debug!(
                api_key_id = %row.id,
                business_id = %row.business_id,
                "API key validated successfully"
            );

            Ok(AuthenticatedBusiness {
                business_id: row.business_id,
                api_key_id: row.id,
            })
        }
        Ok(None) => {
            // Key not found or inactive - don't reveal which
            warn!(key_hash_prefix = %&key_hash[..8], "API key not found or inactive");
            Err((StatusCode::UNAUTHORIZED, Json(AuthError::invalid_api_key())).into_response())
        }
        Err(e) => {
            // Database error - log and return generic error
            // TODO: Consider returning 503 for transient DB errors
            tracing::error!(error = %e, "Database error during API key validation");
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": {
                        "code": "INTERNAL_ERROR",
                        "message": "An internal error occurred",
                        "retryable": true
                    }
                })),
            )
                .into_response())
        }
    }
}

/// Authentication middleware layer
///
/// This middleware validates the API key and stores the AuthenticatedBusiness
/// in request extensions so downstream middleware (like rate limiting) can access it.
pub async fn auth_middleware(
    State(state): State<crate::AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    // Extract Authorization header
    let auth_header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());

    let auth_header = match auth_header {
        Some(h) => h,
        None => {
            debug!("Request missing Authorization header");
            return (StatusCode::UNAUTHORIZED, Json(AuthError::missing_api_key())).into_response();
        }
    };

    // Parse "Bearer <key>" format
    let api_key = match extract_bearer_token(auth_header) {
        Some(key) => key,
        None => {
            debug!("Invalid Authorization header format");
            return (StatusCode::UNAUTHORIZED, Json(AuthError::invalid_format())).into_response();
        }
    };

    // Validate the API key against the database
    let auth = match validate_api_key(&state.pool, api_key).await {  
        Ok(auth) => auth,
        Err(rejection) => return rejection,
    };

    // Store authenticated business in request extensions for downstream middleware
    request.extensions_mut().insert(auth.clone());

    next.run(request).await
}

/// Row type for API key query
#[derive(Debug, sqlx::FromRow)]
struct ApiKeyRow {
    id: Uuid,
    business_id: Uuid,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_bearer_token() {

        // Valid cases
        assert_eq!(extract_bearer_token("Bearer abc123"), Some("abc123"));
        assert_eq!(extract_bearer_token("bearer ABC123"), Some("ABC123"));
        assert_eq!(extract_bearer_token("BEARER token"), Some("token"));
        assert_eq!(
            extract_bearer_token("Bearer test_api_key_123"),
            Some("test_api_key_123")
        );

        // Invalid cases
        assert_eq!(extract_bearer_token(""), None);
        assert_eq!(extract_bearer_token("Bearer"), None);
        assert_eq!(extract_bearer_token("Bearer "), None);
        assert_eq!(extract_bearer_token("Basic abc123"), None);
        assert_eq!(extract_bearer_token("abc123"), None);
    }

    #[test]
    fn test_hash_api_key() {
        // Known hash for "test_api_key_123"
        let hash = hash_api_key("test_api_key_123");
        assert_eq!(
            hash,
            "3738a9db044b02c2849ff7eb06aa66659462b920e2368335229f25b144343fcf"
        );

        // Different keys produce different hashes
        let hash1 = hash_api_key("key1");
        let hash2 = hash_api_key("key2");
        assert_ne!(hash1, hash2);
    }
}
