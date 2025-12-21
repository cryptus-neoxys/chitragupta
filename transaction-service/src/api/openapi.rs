//! OpenAPI Documentation Configuration
//!
//! This module configures the OpenAPI specification and Swagger UI for the API.
//! All API endpoints should be documented using utoipa macros.

use utoipa::OpenApi;

/// Common API error response schema
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ApiError {
    /// Error details
    pub error: ApiErrorBody,
}

/// Error body structure
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ApiErrorBody {
    /// Machine-readable error code (e.g., "INVALID_API_KEY", "NOT_FOUND")
    pub code: String,
    /// Human-readable error message
    pub message: String,
    /// Whether this error is retryable by the client
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
    /// Request ID for debugging
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// Health check response schema
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct HealthResponse {
    /// Service status: "healthy" or "unhealthy"
    pub status: String,
    /// Service version
    pub version: String,
    /// Database connection status: "connected" or "disconnected"
    pub database: String,
}

/// Authenticated business info response
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct MeResponse {
    /// The authenticated business ID
    pub business_id: uuid::Uuid,
    /// The API key ID used for authentication
    pub api_key_id: uuid::Uuid,
}

/// OpenAPI documentation specification
///
/// This struct collects all API paths and schemas for the OpenAPI spec.
/// Add new endpoints and schemas here as they are implemented.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Transaction Service API",
        version = "0.1.0",
        description = "A simple transaction service for managing accounts and transactions",
        contact(name = "API Support", email = "support@example.com"),
        license(name = "MIT", url = "https://opensource.org/licenses/MIT")
    ),
    servers(
        (url = "http://localhost:8080", description = "Local development server")
    ),
    tags(
        (name = "health", description = "Health check endpoints"),
        (name = "auth", description = "Authentication endpoints"),
        (name = "accounts", description = "Account management endpoints"),
        (name = "transactions", description = "Transaction endpoints"),
        (name = "webhooks", description = "Webhook management endpoints")
    ),
    components(
        schemas(
            ApiError, ApiErrorBody, HealthResponse, MeResponse,
            crate::api::dtos::AccountResponse,
            crate::api::dtos::CreateAccountRequest,
            crate::api::dtos::PaginationParams,
            crate::api::dtos::TransactionType,
            crate::api::dtos::CreateTransactionRequest,
            crate::api::dtos::TransactionResponse,
            crate::api::dtos::CreateWebhookRequest,
            crate::api::dtos::WebhookEndpointResponse,
        ),
    ),
    paths(
        crate::api::handlers::create_account,
        crate::api::handlers::get_account,
        crate::api::handlers::list_accounts,
        crate::api::handlers::create_transaction,
        crate::api::handlers::get_transaction,
        crate::api::handlers::list_account_transactions,
        crate::api::handlers::create_webhook,
        crate::api::handlers::list_webhooks,
        crate::api::handlers::delete_webhook,
    ),
    // Security scheme for API key authentication
    security(
        ("api_key" = [])
    ),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;

/// Security scheme modifier for OpenAPI
struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "api_key",
                utoipa::openapi::security::SecurityScheme::Http(
                    utoipa::openapi::security::Http::builder()
                        .scheme(utoipa::openapi::security::HttpAuthScheme::Bearer)
                        .bearer_format("API Key")
                        .description(Some("API key authentication. Use `Bearer <your_api_key>` in the Authorization header."))
                        .build()
                ),
            );
        }
    }
}
