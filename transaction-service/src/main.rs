//! Transaction Service - Main Entry Point
//!
//! Initializes logging, loads configuration, connects to database,
//! sets up the HTTP server with middleware, and handles graceful shutdown.

mod api;
mod config;
mod domain;
mod error;
mod infra;
mod logging;
mod worker;

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderValue, Method, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::Serialize;
use sqlx::PgPool;
use std::{net::SocketAddr, sync::{atomic::AtomicBool, Arc}, time::Duration};
use tokio::signal;
use tower_http::{
    cors::CorsLayer,
    limit::RequestBodyLimitLayer,
    request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer},
    trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer},
};
use tracing::{error, info, warn, Level};

use crate::config::Config;
use crate::infra::db;
use crate::api::ratelimit::RateLimitConfig;

/// Application state shared across handlers
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub redis: Option<redis::aio::ConnectionManager>,
    pub rate_limit_config: RateLimitConfig,
}

/// Health check response
#[derive(Debug, Serialize)]
struct HealthResponse {
    status: String,
    version: String,
    database: String,
}

/// Health check endpoint with database health
async fn health_check(State(state): State<AppState>) -> impl IntoResponse {
    let db_healthy = db::check_health(&state.pool).await;

    let (status_code, health_status, db_status) = if db_healthy {
        (StatusCode::OK, "healthy", "connected")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "unhealthy", "disconnected")
    };

    (
        status_code,
        Json(HealthResponse {
            status: health_status.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            database: db_status.to_string(),
        }),
    )
}

/// Security headers middleware
async fn security_headers_middleware(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();

    // X-Content-Type-Options: Prevents MIME type sniffing
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );

    // X-Frame-Options: Prevents clickjacking
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));

    // X-XSS-Protection: Legacy XSS protection (for older browsers)
    headers.insert(
        "X-XSS-Protection",
        HeaderValue::from_static("1; mode=block"),
    );

    // Referrer-Policy: Controls referrer information
    headers.insert(
        "Referrer-Policy",
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );

    // Content-Security-Policy: Basic CSP
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'self'"),
    );

    response
}

/// Request timeout middleware
async fn timeout_middleware(request: Request<Body>, next: Next) -> Result<Response, Response> {
    match tokio::time::timeout(Duration::from_secs(30), next.run(request)).await {
        Ok(response) => Ok(response),
        Err(_) => Err((
            StatusCode::REQUEST_TIMEOUT,
            Json(serde_json::json!({
                "error": {
                    "code": "REQUEST_TIMEOUT",
                    "message": "Request timed out",
                    "retryable": true
                }
            })),
        )
            .into_response()),
    }
}

/// Build the CORS layer with configured origins
///
/// NOTE: We allow any headers to avoid blocking legitimate API requests.
/// The Authorization header is essential for API key auth.
/// In production, CORS_ALLOWED_ORIGINS should be set to specific domains.
fn build_cors_layer(config: &Config) -> CorsLayer {
    use tower_http::cors::Any;

    let origins: Vec<HeaderValue> = config
        .cors_allowed_origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();

    // Common headers to expose in responses (for rate limiting, request tracking)
    // TODO: Phase 2 - Add X-RateLimit-* headers when rate limiting is implemented
    let expose_headers: Vec<header::HeaderName> = vec![
        header::HeaderName::from_static("x-request-id"),
        // X-RateLimit-Limit, X-RateLimit-Remaining, X-RateLimit-Reset added in Phase 2
    ];

    if origins.is_empty() {
        // Development: allow localhost:3000 with permissive headers
        CorsLayer::new()
            .allow_origin("http://localhost:3000".parse::<HeaderValue>().unwrap())
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::PATCH,
                Method::OPTIONS,
            ])
            .allow_headers(Any) // Allow any headers - Authorization, Content-Type, Idempotency-Key, etc.
            .expose_headers(expose_headers.clone())
            .max_age(Duration::from_secs(3600))
    } else {
        CorsLayer::new()
            .allow_origin(origins)
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::PATCH,
                Method::OPTIONS,
            ])
            .allow_headers(Any) // Allow any headers
            .expose_headers(expose_headers)
            .max_age(Duration::from_secs(3600))
    }
}

/// Return current authenticated business info
/// This endpoint is used to verify API key authentication
async fn get_current_business(auth: crate::domain::models::AuthenticatedBusiness) -> impl IntoResponse {
    Json(serde_json::json!({
        "business_id": auth.business_id,
        "api_key_id": auth.api_key_id
    }))
}

/// Build the API v1 routes (authenticated)
fn api_v1_routes() -> Router<AppState> {
    use axum::routing::{post, delete};
    use crate::api::handlers::{
        create_account, get_account, list_accounts,
        create_transaction, get_transaction, list_account_transactions,
        create_webhook, list_webhooks, delete_webhook,
    };
    
    Router::new()
        // Test endpoint to verify auth works
        .route("/me", get(get_current_business))
        // Account routes (Task 4)
        .route("/accounts", get(list_accounts).post(create_account))
        .route("/accounts/{id}", get(get_account))
        // Transaction routes (Task 5)
        .route("/transactions", post(create_transaction))
        .route("/transactions/{id}", get(get_transaction))
        .route("/accounts/{account_id}/transactions", get(list_account_transactions))
        // Webhook routes (Task 6)
        .route("/webhooks", get(list_webhooks).post(create_webhook))
        .route("/webhooks/{id}", delete(delete_webhook))
        // Apply rate limiting middleware (runs after auth)
        .route_layer(middleware::from_fn(crate::api::ratelimit::rate_limit_middleware))
        // Apply auth middleware (runs first)
        .route_layer(middleware::from_fn(crate::api::middleware::auth_middleware))
}

/// Build the application router with all middleware
fn build_router(state: AppState) -> Router {
    use crate::api::openapi::ApiDoc;
    use utoipa::OpenApi;
    use utoipa_swagger_ui::SwaggerUi;

    // Build CORS layer
    let cors = build_cors_layer(&state.config);

    // Build the router with layers applied in correct order
    // Layers are applied bottom-up, so the last layer is executed first
    Router::new()
        // Health check endpoint (no auth required)
        .route("/health", get(health_check))
        // OpenAPI documentation endpoints (no auth required)
        .merge(SwaggerUi::new("/swagger-ui").url("/api-docs/openapi.json", ApiDoc::openapi()))
        // API v1 routes (require authentication via AuthenticatedBusiness extractor)
        .nest("/v1", api_v1_routes())
        // Add shared state
        .with_state(state)
        // Apply middleware layers (order: bottom layer runs first on request)
        // 1. Request body size limit
        .layer(RequestBodyLimitLayer::new(1024 * 1024)) // 1MB
        // 2. Request timeout
        .layer(middleware::from_fn(timeout_middleware))
        // 3. Security headers
        .layer(middleware::from_fn(security_headers_middleware))
        // 4. CORS
        .layer(cors)
        // 5. Request ID generation and propagation
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .layer(PropagateRequestIdLayer::x_request_id())
        // 6. HTTP request/response tracing
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
}

/// Graceful shutdown signal handler
async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            info!("Received Ctrl+C, initiating graceful shutdown...");
        }
        _ = terminate => {
            info!("Received SIGTERM, initiating graceful shutdown...");
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Load configuration first (before logging, so we can configure log level)
    let config = Config::from_env().map_err(|e| {
        eprintln!("Failed to load configuration: {}", e);
        e
    })?;

    // Initialize logging
    logging::init_logging(&config.log_level);

    info!(
        api_port = config.api_port,
        log_level = %config.log_level,
        "Starting Transaction Service"
    );

    // Connect to database with retry logic
    let pool = db::create_pool(&config).await.map_err(|e| {
        error!(error = %e, "Failed to create database pool");
        e
    })?;

    // Run database migrations
    db::run_migrations(&pool).await.map_err(|e| {
        error!(error = %e, "Failed to run database migrations");
        e
    })?;
    // Connect to Redis (optional for development)
    let redis = match crate::infra::redis::create_redis_pool(&config.redis_url).await {
        Ok(conn) => {
            info!("Redis connection established");
            Some(conn)
        }
        Err(e) => {
            warn!(error = %e, "Redis connection failed - rate limiting will be disabled");
            None
        }
    };

    // Create rate limit config from app config
    let rate_limit_config = RateLimitConfig {
        limit: config.rate_limit_per_minute,
        window_seconds: 60,
    };

    // Create application state
    let state = AppState {
        pool: pool.clone(),
        config: Arc::new(config.clone()),
        redis,
        rate_limit_config,
    };

    // Build the router with middleware
    let app = build_router(state);

    // Create the server address
    let addr = SocketAddr::from(([0, 0, 0, 0], config.api_port));
    info!(%addr, "Server listening");

    // Create the TCP listener
    let listener = tokio::net::TcpListener::bind(addr).await?;

    // Create shutdown signal for worker
    let worker_shutdown = Arc::new(AtomicBool::new(false));
    let worker_shutdown_clone = worker_shutdown.clone();

    // Spawn webhook worker
    let worker_pool = pool.clone();
    let worker_handle = tokio::spawn(async move {
        worker::start_webhook_worker(worker_pool, worker_shutdown_clone).await;
    });
    info!("Webhook worker spawned");

    // Start the server with graceful shutdown
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    // Signal worker to stop
    worker_shutdown.store(true, std::sync::atomic::Ordering::Relaxed);
    info!("Waiting for webhook worker to stop...");
    let _ = worker_handle.await;

    // Close database pool gracefully
    info!("Closing database connections...");
    pool.close().await;

    info!("Server shutdown complete");
    Ok(())
}
