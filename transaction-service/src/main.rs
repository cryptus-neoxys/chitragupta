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
mod telemetry;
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
    pub metrics_handle: Option<Arc<telemetry::MetricsHandle>>,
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

/// Metrics endpoint handler (Prometheus format)
async fn metrics_handler(State(state): State<AppState>) -> impl IntoResponse {
    match &state.metrics_handle {
        Some(handle) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
            handle.prometheus_handle.render(),
        ),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::CONTENT_TYPE, "text/plain")],
            "Metrics not available".to_string(),
        ),
    }
}

/// Build CORS layer from configuration
fn build_cors_layer(config: &Config) -> CorsLayer {
    let origins: Vec<HeaderValue> = config
        .cors_allowed_origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();

    CorsLayer::new()
        .allow_origin(origins)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
        ])
        .max_age(Duration::from_secs(3600))
}

/// Security headers middleware
async fn security_headers_middleware(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        "X-XSS-Protection",
        HeaderValue::from_static("1; mode=block"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    
    response
}

/// Request timeout middleware
async fn timeout_middleware(request: Request<Body>, next: Next) -> Response {
    match tokio::time::timeout(Duration::from_secs(30), next.run(request)).await {
        Ok(response) => response,
        Err(_) => (
            StatusCode::REQUEST_TIMEOUT,
            Json(serde_json::json!({
                "error": {
                    "code": "REQUEST_TIMEOUT",
                    "message": "Request took too long to process"
                }
            })),
        )
            .into_response(),
    }
}

/// HTTP metrics middleware - records request count and duration
async fn http_metrics_middleware(request: Request<Body>, next: Next) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    
    let start = std::time::Instant::now();
    let response = next.run(request).await;
    let duration_secs = start.elapsed().as_secs_f64();
    
    let status = response.status().as_u16();
    telemetry::record_http_request(&method, &path, status, duration_secs);
    
    response
}

/// Authentication middleware (for state-aware usage)
async fn auth_middleware_fn(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    crate::api::middleware::auth_middleware(State(state), request, next).await
}

/// Rate limiting middleware (for state-aware usage)
async fn rate_limit_middleware_fn(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    crate::api::ratelimit::rate_limit_middleware(State(state), request, next).await
}

/// Test endpoint to verify authentication
async fn get_current_business(
    auth: crate::domain::models::AuthenticatedBusiness,
) -> impl IntoResponse {
    Json(serde_json::json!({
        "business_id": auth.business_id,
        "api_key_id": auth.api_key_id
    }))
}

/// Build the API v1 routes
/// 
/// Routes are organized into groups:
/// - Public routes: /me (just shows current auth)
/// - Account routes: /accounts/*
/// - Transaction routes: /transactions/*
/// - Webhook routes: /webhooks/*
fn api_v1_routes(state: AppState) -> Router {
    use axum::routing::{post, delete};
    use crate::api::handlers::{
        create_account, get_account, list_accounts,
        create_transaction, get_transaction, list_account_transactions,
        create_webhook, list_webhooks, delete_webhook,
    };
    
    // Account routes
    let account_routes = Router::new()
        .route("/", get(list_accounts).post(create_account))
        .route("/{id}", get(get_account))
        .route("/{account_id}/transactions", get(list_account_transactions));

    // Transaction routes  
    let transaction_routes = Router::new()
        .route("/", post(create_transaction))
        .route("/{id}", get(get_transaction));

    // Webhook routes
    let webhook_routes = Router::new()
        .route("/", get(list_webhooks).post(create_webhook))
        .route("/{id}", delete(delete_webhook));

    // Combine all authenticated routes
    Router::new()
        .route("/me", get(get_current_business))
        .nest("/accounts", account_routes)
        .nest("/transactions", transaction_routes)
        .nest("/webhooks", webhook_routes)
        // Apply rate limiting middleware (runs after auth)
        .layer(middleware::from_fn_with_state(state.clone(), rate_limit_middleware_fn))
        // Apply auth middleware (runs first - layers are applied inside-out)
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware_fn))
        // Add state to this router
        .with_state(state)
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
        // Prometheus metrics endpoint (no auth required)
        .route("/metrics", get(metrics_handler))
        // Add shared state for health/metrics endpoints
        .with_state(state.clone())
        // OpenAPI documentation endpoints (no auth required)
        .merge(SwaggerUi::new("/swagger-ui").url("/api-docs/openapi.json", ApiDoc::openapi()))
        // API v1 routes (authentication handled within the router, returns Router<()>)
        // Nested under /v1 prefix
        .nest("/v1", api_v1_routes(state))
        // Apply middleware layers (order: bottom layer runs first on request)
        // 1. HTTP metrics (outermost - records all requests)
        .layer(middleware::from_fn(http_metrics_middleware))
        // 2. Request body size limit
        .layer(RequestBodyLimitLayer::new(1024 * 1024)) // 1MB
        // 3. Request timeout
        .layer(middleware::from_fn(timeout_middleware))
        // 4. Security headers
        .layer(middleware::from_fn(security_headers_middleware))
        // 5. CORS
        .layer(cors)
        // 6. Request ID generation and propagation
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
        .layer(PropagateRequestIdLayer::x_request_id())
        // 7. HTTP request/response tracing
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
            .expect("Failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            info!("Received Ctrl+C, shutting down gracefully...");
        }
        _ = terminate => {
            info!("Received SIGTERM, shutting down gracefully...");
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

    // Initialize logging with optional OpenTelemetry
    let otel_provider = if config.otel_enabled {
        telemetry::init_logging_with_otel(&config)
    } else {
        logging::init_logging(&config.log_level);
        None
    };

    info!(
        api_port = config.api_port,
        log_level = %config.log_level,
        otel_enabled = config.otel_enabled,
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

    // Initialize Prometheus metrics
    let metrics_handle = Some(Arc::new(telemetry::init_metrics()));

    // Create application state
    let state = AppState {
        pool: pool.clone(),
        config: Arc::new(config.clone()),
        redis,
        rate_limit_config,
        metrics_handle,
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
        crate::worker::webhook::start_webhook_worker(worker_pool, worker_shutdown_clone).await;
    });

    // Run server with graceful shutdown
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            // Signal worker to stop
            worker_shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .await?;

    // Wait for worker to finish
    let _ = tokio::time::timeout(Duration::from_secs(5), worker_handle).await;

    // Shutdown OpenTelemetry if enabled
    telemetry::shutdown_otel(otel_provider);

    info!("Server shutdown complete");
    Ok(())
}
