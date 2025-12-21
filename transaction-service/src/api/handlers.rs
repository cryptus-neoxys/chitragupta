//! API Handlers
//!
//! HTTP request handlers for all API endpoints.
//! Each handler should be annotated with #[utoipa::path] for OpenAPI docs.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    api::dtos::{AccountResponse, CreateAccountRequest, PaginatedResponse, PaginationParams},
    domain::models::AuthenticatedBusiness,
    infra::repositories,
    AppState,
};

// =============================================================================
// Account Handlers
// =============================================================================

/// Create a new account
#[utoipa::path(
    post,
    path = "/v1/accounts",
    tag = "accounts",
    request_body = CreateAccountRequest,
    responses(
        (status = 201, description = "Account created successfully", body = AccountResponse),
        (status = 400, description = "Invalid request body or validation error", body = crate::api::openapi::ApiError),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn create_account(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Json(req): Json<CreateAccountRequest>,
) -> impl IntoResponse {
    // Validate request
    if let Err(errors) = req.validate() {
        let error_messages: Vec<String> = errors
            .field_errors()
            .iter()
            .flat_map(|(field, errs)| {
                errs.iter().map(move |e| {
                    format!("{}: {}", field, e.message.as_deref().unwrap_or("invalid"))
                })
            })
            .collect();
        
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": {
                    "code": "VALIDATION_ERROR",
                    "message": error_messages.join(", "),
                    "retryable": false
                }
            })),
        )
            .into_response();
    }

    // Create account
    match repositories::create_account(&state.pool, auth.business_id, &req.name).await {
        Ok(account) => {
            let response = AccountResponse::from(account);
            (StatusCode::CREATED, Json(response)).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "Failed to create account");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": {
                        "code": "INTERNAL_ERROR",
                        "message": "Failed to create account",
                        "retryable": true
                    }
                })),
            )
                .into_response()
        }
    }
}

/// Get an account by ID
#[utoipa::path(
    get,
    path = "/v1/accounts/{id}",
    tag = "accounts",
    params(
        ("id" = Uuid, Path, description = "Account ID")
    ),
    responses(
        (status = 200, description = "Account found", body = AccountResponse),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
        (status = 404, description = "Account not found", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn get_account(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> impl IntoResponse {
    match repositories::get_account_by_id(&state.pool, id, auth.business_id).await {
        Ok(Some(account)) => {
            let response = AccountResponse::from(account);
            (StatusCode::OK, Json(response)).into_response()
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": {
                    "code": "NOT_FOUND",
                    "message": "Account not found",
                    "retryable": false
                }
            })),
        )
            .into_response(),
        Err(e) => {
            tracing::error!(error = %e, account_id = %id, "Failed to get account");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": {
                        "code": "INTERNAL_ERROR",
                        "message": "Failed to get account",
                        "retryable": true
                    }
                })),
            )
                .into_response()
        }
    }
}

/// List accounts with pagination
#[utoipa::path(
    get,
    path = "/v1/accounts",
    tag = "accounts",
    params(
        ("limit" = Option<u32>, Query, description = "Maximum number of items to return (1-100, default 20)"),
        ("cursor" = Option<String>, Query, description = "Cursor for pagination")
    ),
    responses(
        (status = 200, description = "List of accounts", body = inline(PaginatedResponse<AccountResponse>)),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn list_accounts(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> impl IntoResponse {
    // Parse cursor if provided
    let cursor = params.cursor.as_ref().and_then(|c| Uuid::parse_str(c).ok());
    let limit = params.effective_limit();

    match repositories::list_accounts(&state.pool, auth.business_id, limit, cursor).await {
        Ok((accounts, next_cursor)) => {
            let account_responses: Vec<AccountResponse> =
                accounts.into_iter().map(AccountResponse::from).collect();
            let next_cursor_str = next_cursor.map(|id| id.to_string());
            let response = PaginatedResponse::new(account_responses, next_cursor_str);
            (StatusCode::OK, Json(response)).into_response()
        }
        Err(e) => {
            tracing::error!(error = %e, "Failed to list accounts");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({
                    "error": {
                        "code": "INTERNAL_ERROR",
                        "message": "Failed to list accounts",
                        "retryable": true
                    }
                })),
            )
                .into_response()
        }
    }
}

// TODO: Task 5 - Add Transaction handlers
// TODO: Task 6 - Add Webhook handlers
