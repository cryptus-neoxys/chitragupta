//! Error handling module
//!
//! Defines application-wide error types with HTTP response mappings.

use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use tracing::error;
use uuid::Uuid;

/// Application error enum with HTTP response mappings
#[allow(dead_code)]
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    // Authentication errors
    #[error("Missing API key")]
    MissingApiKey,

    #[error("Invalid API key")]
    InvalidApiKey,

    #[error("Inactive API key")]
    InactiveApiKey,

    // Authorization errors
    #[error("Forbidden: {0}")]
    Forbidden(String),

    // Validation errors
    #[error("Validation error: {0}")]
    Validation(String),

    #[error("Invalid request body: {0}")]
    InvalidBody(String),

    // Resource errors
    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    // Business logic errors
    #[error("Insufficient funds")]
    InsufficientFunds,

    #[error("Invalid account: {0}")]
    InvalidAccount(String),

    #[error("Invalid transaction: {0}")]
    InvalidTransaction(String),

    // Rate limiting
    #[error("Rate limit exceeded")]
    RateLimitExceeded,

    // Idempotency errors
    #[error("Request in progress")]
    RequestInProgress,

    #[error("Idempotency key mismatch")]
    IdempotencyMismatch,

    // Database errors
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),

    // Internal errors
    #[error("Internal server error")]
    Internal(String),

    // External service errors
    #[error("External service error: {0}")]
    ExternalService(String),
}

impl AppError {
    /// Check if this error is retryable
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            AppError::Database(_)
                | AppError::ExternalService(_)
                | AppError::Internal(_)
                | AppError::RequestInProgress
        )
    }

    /// Get the error code for API responses
    pub fn error_code(&self) -> &'static str {
        match self {
            AppError::MissingApiKey => "MISSING_API_KEY",
            AppError::InvalidApiKey => "INVALID_API_KEY",
            AppError::InactiveApiKey => "INACTIVE_API_KEY",
            AppError::Forbidden(_) => "FORBIDDEN",
            AppError::Validation(_) => "VALIDATION_ERROR",
            AppError::InvalidBody(_) => "INVALID_BODY",
            AppError::NotFound(_) => "NOT_FOUND",
            AppError::Conflict(_) => "CONFLICT",
            AppError::InsufficientFunds => "INSUFFICIENT_FUNDS",
            AppError::InvalidAccount(_) => "INVALID_ACCOUNT",
            AppError::InvalidTransaction(_) => "INVALID_TRANSACTION",
            AppError::RateLimitExceeded => "RATE_LIMIT_EXCEEDED",
            AppError::RequestInProgress => "REQUEST_IN_PROGRESS",
            AppError::IdempotencyMismatch => "IDEMPOTENCY_MISMATCH",
            AppError::Database(_) => "DATABASE_ERROR",
            AppError::Internal(_) => "INTERNAL_ERROR",
            AppError::ExternalService(_) => "EXTERNAL_SERVICE_ERROR",
        }
    }

    /// Get the HTTP status code for this error
    pub fn status_code(&self) -> StatusCode {
        match self {
            AppError::MissingApiKey | AppError::InvalidApiKey | AppError::InactiveApiKey => {
                StatusCode::UNAUTHORIZED
            }
            AppError::Forbidden(_) => StatusCode::FORBIDDEN,
            AppError::Validation(_) | AppError::InvalidBody(_) => StatusCode::BAD_REQUEST,
            AppError::NotFound(_) => StatusCode::NOT_FOUND,
            AppError::Conflict(_) | AppError::RequestInProgress => StatusCode::CONFLICT,
            AppError::InsufficientFunds
            | AppError::InvalidAccount(_)
            | AppError::InvalidTransaction(_) => StatusCode::UNPROCESSABLE_ENTITY,
            AppError::RateLimitExceeded => StatusCode::TOO_MANY_REQUESTS,
            AppError::IdempotencyMismatch => StatusCode::UNPROCESSABLE_ENTITY,
            AppError::Database(_) | AppError::Internal(_) | AppError::ExternalService(_) => {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }
    }
}

/// Error response body for API
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub retryable: bool,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let request_id = Uuid::new_v4().to_string();
        
        // Log the error with full context
        error!(
            error_code = self.error_code(),
            error_message = %self,
            request_id = %request_id,
            retryable = self.is_retryable(),
            "Request failed"
        );

        let status = self.status_code();
        let error_response = ErrorResponse {
            error: ErrorBody {
                code: self.error_code(),
                message: self.to_string(),
                request_id: Some(request_id),
                retryable: self.is_retryable(),
            },
        };

        (status, Json(error_response)).into_response()
    }
}

/// Helper type for handler results
pub type AppResult<T> = Result<T, AppError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_error_is_retryable() {
        assert!(AppError::Internal("test".to_string()).is_retryable());
        assert!(AppError::ExternalService("test".to_string()).is_retryable());
        assert!(AppError::RequestInProgress.is_retryable());
        
        assert!(!AppError::NotFound("test".to_string()).is_retryable());
        assert!(!AppError::InsufficientFunds.is_retryable());
        assert!(!AppError::InvalidApiKey.is_retryable());
    }

    #[test]
    fn test_error_status_codes() {
        assert_eq!(AppError::MissingApiKey.status_code(), StatusCode::UNAUTHORIZED);
        assert_eq!(AppError::InvalidApiKey.status_code(), StatusCode::UNAUTHORIZED);
        assert_eq!(AppError::Forbidden("test".to_string()).status_code(), StatusCode::FORBIDDEN);
        assert_eq!(AppError::NotFound("test".to_string()).status_code(), StatusCode::NOT_FOUND);
        assert_eq!(AppError::InsufficientFunds.status_code(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(AppError::RateLimitExceeded.status_code(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn test_error_codes() {
        assert_eq!(AppError::MissingApiKey.error_code(), "MISSING_API_KEY");
        assert_eq!(AppError::InsufficientFunds.error_code(), "INSUFFICIENT_FUNDS");
        assert_eq!(AppError::RateLimitExceeded.error_code(), "RATE_LIMIT_EXCEEDED");
    }
}
