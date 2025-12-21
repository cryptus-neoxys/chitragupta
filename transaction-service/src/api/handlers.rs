//! API Handlers
//!
//! HTTP request handlers for all API endpoints.
//! Each handler should be annotated with #[utoipa::path] for OpenAPI docs.

use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use tracing::{debug, info, warn};
use uuid::Uuid;
use validator::Validate;

use crate::{
    api::dtos::{
        AccountResponse, CreateAccountRequest, CreateTransactionRequest,
        CreateWebhookRequest, WebhookEndpointResponse,
        PaginatedResponse, PaginationParams, TransactionResponse, TransactionType,
    },
    api::idempotency::{self, IdempotencyCheck},
    domain::models::AuthenticatedBusiness,
    domain::services::transaction::TransactionService,
    error::{AppError, AppResult},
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
) -> AppResult<impl IntoResponse> {
    // Validate request
    req.validate().map_err(|errors| {
        let error_messages: Vec<String> = errors
            .field_errors()
            .iter()
            .flat_map(|(field, errs)| {
                errs.iter().map(move |e| {
                    format!("{}: {}", field, e.message.as_deref().unwrap_or("invalid"))
                })
            })
            .collect();
        warn!(
            business_id = %auth.business_id,
            errors = ?error_messages,
            "Account creation validation failed"
        );
        AppError::Validation(error_messages.join(", "))
    })?;

    debug!(
        business_id = %auth.business_id,
        account_name = %req.name,
        "Creating new account"
    );

    let account = repositories::create_account(&state.pool, auth.business_id, &req.name)
        .await
        .map_err(|e| {
            tracing::error!(
                error = %e,
                business_id = %auth.business_id,
                "Failed to create account in database"
            );
            AppError::Database(e)
        })?;

    info!(
        business_id = %auth.business_id,
        account_id = %account.id,
        account_name = %account.name,
        "Account created successfully"
    );

    Ok((StatusCode::CREATED, Json(AccountResponse::from(account))))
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
) -> AppResult<impl IntoResponse> {
    debug!(
        business_id = %auth.business_id,
        account_id = %id,
        "Fetching account"
    );

    let account = repositories::get_account_by_id(&state.pool, id, auth.business_id)
        .await
        .map_err(|e| {
            tracing::error!(
                error = %e,
                business_id = %auth.business_id,
                account_id = %id,
                "Database error while fetching account"
            );
            AppError::Database(e)
        })?
        .ok_or_else(|| {
            debug!(
                business_id = %auth.business_id,
                account_id = %id,
                "Account not found"
            );
            AppError::NotFound(format!("Account {}", id))
        })?;

    Ok((StatusCode::OK, Json(AccountResponse::from(account))))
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
) -> AppResult<impl IntoResponse> {
    let cursor = params.cursor.as_ref().and_then(|c| Uuid::parse_str(c).ok());
    let limit = params.effective_limit();

    debug!(
        business_id = %auth.business_id,
        limit = limit,
        cursor = ?cursor,
        "Listing accounts"
    );

    let (accounts, next_cursor) =
        repositories::list_accounts(&state.pool, auth.business_id, limit, cursor)
            .await
            .map_err(|e| {
                tracing::error!(
                    error = %e,
                    business_id = %auth.business_id,
                    "Database error while listing accounts"
                );
                AppError::Database(e)
            })?;

    let account_responses: Vec<AccountResponse> =
        accounts.into_iter().map(AccountResponse::from).collect();
    let next_cursor_str = next_cursor.map(|id| id.to_string());

    debug!(
        business_id = %auth.business_id,
        count = account_responses.len(),
        has_more = next_cursor_str.is_some(),
        "Accounts listed successfully"
    );

    Ok((
        StatusCode::OK,
        Json(PaginatedResponse::new(account_responses, next_cursor_str)),
    ))
}

// =============================================================================
// Transaction Handlers
// =============================================================================

/// Create a new transaction (credit, debit, or transfer)
#[utoipa::path(
    post,
    path = "/v1/transactions",
    tag = "transactions",
    request_body = crate::api::dtos::CreateTransactionRequest,
    responses(
        (status = 201, description = "Transaction created successfully", body = crate::api::dtos::TransactionResponse),
        (status = 400, description = "Invalid request body or validation error", body = crate::api::openapi::ApiError),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
        (status = 404, description = "Account not found", body = crate::api::openapi::ApiError),
        (status = 422, description = "Insufficient funds", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn create_transaction(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Response> {
    // Check for idempotency key
    let idempotency_key = idempotency::extract_idempotency_key(&headers);
    let idempotency_ctx = if let Some(key) = idempotency_key {
        let request_hash = idempotency::hash_body(&body);
        
        match idempotency::check_idempotency(&state.pool, auth.business_id, &key, &request_hash).await {
            Ok(IdempotencyCheck::Proceed(ctx)) => Some(ctx),
            Ok(IdempotencyCheck::CachedResponse(response)) => {
                debug!(idempotency_key = %key, "Returning cached idempotent response");
                return Ok(response);
            }
            Ok(IdempotencyCheck::InProgress) => {
                return Err(idempotency::conflict_response());
            }
            Ok(IdempotencyCheck::HashMismatch) => {
                return Err(idempotency::hash_mismatch_response());
            }
            Err(e) => {
                warn!(error = %e, "Database error during idempotency check");
                // Proceed without idempotency on DB error
                None
            }
        }
    } else {
        None
    };

    // Parse request body
    let req: CreateTransactionRequest = serde_json::from_slice(&body).map_err(|e| {
        (StatusCode::BAD_REQUEST, Json(serde_json::json!({
            "error": {
                "code": "INVALID_REQUEST",
                "message": format!("Invalid JSON: {}", e),
                "retryable": false
            }
        }))).into_response()
    })?;

    // Validate business rules
    if let Err(msg) = req.validate_business_rules() {
        warn!(
            business_id = %auth.business_id,
            error = %msg,
            "Transaction validation failed"
        );
        return Err((StatusCode::BAD_REQUEST, Json(serde_json::json!({
            "error": {
                "code": "VALIDATION_ERROR",
                "message": msg,
                "retryable": false
            }
        }))).into_response());
    }

    info!(
        business_id = %auth.business_id,
        transaction_type = ?req.transaction_type,
        amount = %req.amount,
        source_account_id = ?req.source_account_id,
        destination_account_id = ?req.destination_account_id,
        "Creating transaction"
    );

    // Dispatch to service based on transaction type
    let transaction_result = match req.transaction_type {
        TransactionType::Credit => {
            TransactionService::execute_credit(
                &state.pool,
                auth.business_id,
                req.destination_account_id.unwrap(), // Validated above
                req.amount,
                req.reference_id,
            )
            .await
        }
        TransactionType::Debit => {
            TransactionService::execute_debit(
                &state.pool,
                auth.business_id,
                req.source_account_id.unwrap(), // Validated above
                req.amount,
                req.reference_id,
            )
            .await
        }
        TransactionType::Transfer => {
            TransactionService::execute_transfer(
                &state.pool,
                auth.business_id,
                req.source_account_id.unwrap(),      // Validated above
                req.destination_account_id.unwrap(), // Validated above
                req.amount,
                req.reference_id,
            )
            .await
        }
    };

    let transaction = transaction_result.map_err(|e| e.into_response())?;
    let response_body = serde_json::to_value(&TransactionResponse::from(transaction)).unwrap();

    // Complete idempotency if we have a context
    if let Some(ctx) = idempotency_ctx {
        if let Err(e) = idempotency::complete_idempotency(
            &state.pool,
            &ctx,
            StatusCode::CREATED.as_u16(),
            response_body.clone(),
        ).await {
            warn!(error = %e, "Failed to complete idempotency key");
        }
    }

    Ok((StatusCode::CREATED, Json(response_body)).into_response())
}

/// Get a transaction by ID
#[utoipa::path(
    get,
    path = "/v1/transactions/{id}",
    tag = "transactions",
    params(
        ("id" = Uuid, Path, description = "Transaction ID")
    ),
    responses(
        (status = 200, description = "Transaction found", body = crate::api::dtos::TransactionResponse),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
        (status = 404, description = "Transaction not found", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn get_transaction(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    debug!(
        business_id = %auth.business_id,
        transaction_id = %id,
        "Fetching transaction"
    );

    let transaction = TransactionService::get_transaction(&state.pool, id, auth.business_id)
        .await?
        .ok_or_else(|| {
            debug!(
                business_id = %auth.business_id,
                transaction_id = %id,
                "Transaction not found"
            );
            AppError::NotFound(format!("Transaction {}", id))
        })?;

    Ok((StatusCode::OK, Json(TransactionResponse::from(transaction))))
}

/// List transactions for a specific account
#[utoipa::path(
    get,
    path = "/v1/accounts/{account_id}/transactions",
    tag = "transactions",
    params(
        ("account_id" = Uuid, Path, description = "Account ID"),
        ("limit" = Option<u32>, Query, description = "Maximum number of items to return (1-100, default 20)"),
        ("cursor" = Option<String>, Query, description = "Cursor for pagination")
    ),
    responses(
        (status = 200, description = "List of transactions", body = inline(PaginatedResponse<crate::api::dtos::TransactionResponse>)),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
        (status = 404, description = "Account not found", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn list_account_transactions(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Path(account_id): Path<Uuid>,
    Query(params): Query<PaginationParams>,
) -> AppResult<impl IntoResponse> {
    let cursor = params.cursor.as_ref().and_then(|c| Uuid::parse_str(c).ok());
    let limit = params.effective_limit();

    debug!(
        business_id = %auth.business_id,
        account_id = %account_id,
        limit = limit,
        cursor = ?cursor,
        "Listing transactions for account"
    );

    let (transactions, next_cursor) = TransactionService::list_transactions_for_account(
        &state.pool,
        account_id,
        auth.business_id,
        limit,
        cursor,
    )
    .await?;

    let transaction_responses: Vec<TransactionResponse> =
        transactions.into_iter().map(TransactionResponse::from).collect();
    let next_cursor_str = next_cursor.map(|id| id.to_string());

    debug!(
        business_id = %auth.business_id,
        account_id = %account_id,
        count = transaction_responses.len(),
        has_more = next_cursor_str.is_some(),
        "Transactions listed successfully"
    );

    Ok((
        StatusCode::OK,
        Json(PaginatedResponse::new(transaction_responses, next_cursor_str)),
    ))
}

// =============================================================================
// Webhook Handlers
// =============================================================================

/// Create a new webhook endpoint
#[utoipa::path(
    post,
    path = "/v1/webhooks",
    tag = "webhooks",
    request_body = crate::api::dtos::CreateWebhookRequest,
    responses(
        (status = 201, description = "Webhook endpoint created", body = crate::api::dtos::WebhookEndpointResponse),
        (status = 400, description = "Invalid URL", body = crate::api::openapi::ApiError),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn create_webhook(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Json(req): Json<CreateWebhookRequest>,
) -> AppResult<impl IntoResponse> {
    // Validate URL (allow HTTP in dev mode via config)
    let allow_http = state.config.allow_http_webhooks;
    req.validate_url(allow_http).map_err(|msg| {
        warn!(
            business_id = %auth.business_id,
            url = %req.url,
            error = %msg,
            "Webhook URL validation failed"
        );
        AppError::Validation(msg)
    })?;

    // Generate a random secret for signing
    let secret = generate_webhook_secret();

    info!(
        business_id = %auth.business_id,
        url = %req.url,
        "Creating webhook endpoint"
    );

    let endpoint = repositories::create_webhook(
        &state.pool,
        auth.business_id,
        &req.url,
        &secret,
    )
    .await
    .map_err(|e| {
        tracing::error!(
            error = %e,
            business_id = %auth.business_id,
            "Failed to create webhook endpoint"
        );
        AppError::Database(e)
    })?;

    // Return response with the secret visible (only on creation)
    let mut response = WebhookEndpointResponse::from(endpoint);
    response.secret = Some(secret);

    info!(
        business_id = %auth.business_id,
        webhook_id = %response.id,
        "Webhook endpoint created successfully"
    );

    Ok((StatusCode::CREATED, Json(response)))
}

/// List all webhook endpoints for the business
#[utoipa::path(
    get,
    path = "/v1/webhooks",
    tag = "webhooks",
    params(
        ("limit" = Option<u32>, Query, description = "Maximum number of items to return (1-100, default 20)"),
        ("cursor" = Option<String>, Query, description = "Cursor for pagination")
    ),
    responses(
        (status = 200, description = "List of webhook endpoints", body = inline(PaginatedResponse<crate::api::dtos::WebhookEndpointResponse>)),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn list_webhooks(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Query(params): Query<PaginationParams>,
) -> AppResult<impl IntoResponse> {
    let cursor = params.cursor.as_ref().and_then(|c| Uuid::parse_str(c).ok());
    let limit = params.effective_limit();

    debug!(
        business_id = %auth.business_id,
        limit = limit,
        cursor = ?cursor,
        "Listing webhook endpoints"
    );

    let (endpoints, next_cursor) = repositories::list_webhooks(&state.pool, auth.business_id, limit, cursor)
        .await
        .map_err(|e| {
            tracing::error!(
                error = %e,
                business_id = %auth.business_id,
                "Failed to list webhook endpoints"
            );
            AppError::Database(e)
        })?;

    let responses: Vec<WebhookEndpointResponse> = endpoints
        .into_iter()
        .map(WebhookEndpointResponse::from)
        .collect();
    let next_cursor_str = next_cursor.map(|id| id.to_string());

    debug!(
        business_id = %auth.business_id,
        count = responses.len(),
        has_more = next_cursor_str.is_some(),
        "Webhook endpoints listed successfully"
    );

    Ok((StatusCode::OK, Json(PaginatedResponse::new(responses, next_cursor_str)))
    )
}

/// Delete a webhook endpoint
#[utoipa::path(
    delete,
    path = "/v1/webhooks/{id}",
    tag = "webhooks",
    params(
        ("id" = Uuid, Path, description = "Webhook endpoint ID")
    ),
    responses(
        (status = 204, description = "Webhook endpoint deleted"),
        (status = 401, description = "Missing or invalid API key", body = crate::api::openapi::ApiError),
        (status = 404, description = "Webhook endpoint not found", body = crate::api::openapi::ApiError),
    ),
    security(("api_key" = []))
)]
pub async fn delete_webhook(
    auth: AuthenticatedBusiness,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> AppResult<impl IntoResponse> {
    debug!(
        business_id = %auth.business_id,
        webhook_id = %id,
        "Deleting webhook endpoint"
    );

    let deleted = repositories::delete_webhook(&state.pool, id, auth.business_id)
        .await
        .map_err(|e| {
            tracing::error!(
                error = %e,
                business_id = %auth.business_id,
                webhook_id = %id,
                "Failed to delete webhook endpoint"
            );
            AppError::Database(e)
        })?;

    if !deleted {
        debug!(
            business_id = %auth.business_id,
            webhook_id = %id,
            "Webhook endpoint not found"
        );
        return Err(AppError::NotFound(format!("Webhook endpoint {}", id)));
    }

    info!(
        business_id = %auth.business_id,
        webhook_id = %id,
        "Webhook endpoint deleted successfully"
    );

    Ok(StatusCode::NO_CONTENT)
}

/// Generate a cryptographically secure random secret for webhook signing
/// Total length: whsec_ (6) + 48 hex chars = 54 chars (fits in 64 char column)
fn generate_webhook_secret() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let bytes: [u8; 24] = rng.random();
    format!("whsec_{}", hex::encode(bytes))
}
