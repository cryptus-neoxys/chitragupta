# Transaction Service

A simple, robust transaction service built with Rust, Axum, and PostgreSQL.

## Features

- **Account Management**: Create and manage accounts with USD balances
- **Transactions**: Credit, debit, and transfer operations with atomic balance updates
- **Webhook Delivery**: Event notifications with retry logic (coming soon)
- **API Key Authentication**: Secure API access per business
- **Structured Logging**: JSON-formatted logs with request tracing
- **OpenAPI Documentation**: Auto-generated Swagger UI at `/swagger-ui`
- **Rate Limiting**: Configurable per-API-key limits (Phase 2)
- **Idempotency**: Safe request retries (Phase 2)
- **OpenTelemetry**: Full observability (Phase 3)

## Prerequisites

- [Rust](https://rustup.rs/) (1.75+)
- [Docker](https://www.docker.com/) and Docker Compose
- [sqlx-cli](https://github.com/launchbadge/sqlx/tree/main/sqlx-cli) (for migrations)

## Quick Start

### 1. Clone and Setup

```bash
cd transaction-service

# Copy environment file
cp .env.example .env
```

### 2. Install sqlx-cli (if not already installed)

```bash
cargo install sqlx-cli --features postgres
```

### 3. Start Infrastructure

```bash
# From the repository root
docker compose up -d postgres redis
```

### 4. Run Database Migrations

```bash
cd transaction-service
sqlx migrate run
```

### 5. Start the Service

```bash
# Development mode
cargo run

# Or with custom log level
LOG_LEVEL=debug cargo run
```

The service will be available at `http://localhost:8080`.

## API Endpoints

### Health Check

```bash
curl http://localhost:8080/health
```

Response:
```json
{
  "status": "healthy",
  "version": "0.1.0",
  "database": "connected"
}
```

### OpenAPI Documentation

- **Swagger UI**: http://localhost:8080/swagger-ui
- **OpenAPI JSON**: http://localhost:8080/api-docs/openapi.json

### Authentication

All API endpoints (except `/health`) require an API key in the `Authorization` header:

```bash
curl -H "Authorization: Bearer <api_key>" http://localhost:8080/v1/accounts
```

### Account Endpoints

| Method | Endpoint            | Description               |
| ------ | ------------------- | ------------------------- |
| POST   | `/v1/accounts`      | Create a new account      |
| GET    | `/v1/accounts`      | List accounts (paginated) |
| GET    | `/v1/accounts/{id}` | Get account by ID         |

### Transaction Endpoints

| Method | Endpoint                         | Description                                |
| ------ | -------------------------------- | ------------------------------------------ |
| POST   | `/v1/transactions`               | Create transaction (CREDIT/DEBIT/TRANSFER) |
| GET    | `/v1/transactions/{id}`          | Get transaction by ID                      |
| GET    | `/v1/accounts/{id}/transactions` | List transactions for account              |

#### Transaction Types

**Credit** - Add funds to an account:
```bash
curl -X POST -H "Authorization: Bearer <api_key>" \
  -H "Content-Type: application/json" \
  -d '{"type": "CREDIT", "amount": 100.50, "destination_account_id": "<uuid>"}' \
  http://localhost:8080/v1/transactions
```

**Debit** - Remove funds from an account:
```bash
curl -X POST -H "Authorization: Bearer <api_key>" \
  -H "Content-Type: application/json" \
  -d '{"type": "DEBIT", "amount": 50.00, "source_account_id": "<uuid>"}' \
  http://localhost:8080/v1/transactions
```

**Transfer** - Move funds between accounts:
```bash
curl -X POST -H "Authorization: Bearer <api_key>" \
  -H "Content-Type: application/json" \
  -d '{"type": "TRANSFER", "amount": 25.00, "source_account_id": "<uuid>", "destination_account_id": "<uuid>"}' \
  http://localhost:8080/v1/transactions
```

## Configuration

All configuration is done via environment variables. See [.env.example](.env.example) for the full list.

| Variable                | Description                             | Default   |
| ----------------------- | --------------------------------------- | --------- |
| `DATABASE_URL`          | PostgreSQL connection string            | Required  |
| `REDIS_URL`             | Redis connection string                 | Required  |
| `API_PORT`              | HTTP server port                        | `8080`    |
| `LOG_LEVEL`             | Log level (TRACE/DEBUG/INFO/WARN/ERROR) | `INFO`    |
| `RATE_LIMIT_PER_MINUTE` | Rate limit per API key                  | `100`     |
| `REQUEST_TIMEOUT_SECS`  | Request timeout                         | `30`      |
| `MAX_BODY_SIZE`         | Max request body size (bytes)           | `1048576` |

## Error Handling

All errors are returned in a consistent JSON format:

```json
{
  "error": {
    "code": "INSUFFICIENT_FUNDS",
    "message": "Insufficient funds",
    "request_id": "uuid",
    "retryable": false
  }
}
```

Common error codes:
- `VALIDATION_ERROR` (400) - Invalid request body
- `UNAUTHORIZED` (401) - Missing or invalid API key
- `NOT_FOUND` (404) - Resource not found
- `INSUFFICIENT_FUNDS` (422) - Not enough balance for operation
- `INTERNAL_ERROR` (500) - Unexpected server error

## Development

### Running Tests

```bash
cargo test
```

### Building for Production

```bash
cargo build --release
```

### Running with Docker

```bash
# Build and start all services
docker compose up -d

# View logs
docker compose logs -f app

# Stop all services
docker compose down
```

## Project Structure

```
transaction-service/
├── Cargo.toml           # Dependencies
├── Dockerfile           # Multi-stage Docker build
├── .env.example         # Environment template
├── migrations/          # SQLx database migrations
└── src/
    ├── main.rs          # Entry point, HTTP server, middleware
    ├── config.rs        # Environment configuration
    ├── logging.rs       # Tracing/logging setup
    ├── error.rs         # Error types and HTTP responses
    ├── api/             # HTTP handlers, DTOs, middleware
    │   ├── dtos.rs      # Request/response types with validation
    │   ├── handlers.rs  # Route handlers
    │   ├── middleware.rs# Auth middleware
    │   └── openapi.rs   # OpenAPI/Swagger configuration
    ├── domain/          # Business logic, models
    │   ├── models.rs    # Domain entities
    │   └── services/    # Business logic
    ├── infra/           # Database, Redis, external services
    │   └── repositories.rs # Database operations
    └── worker/          # Background jobs (webhook delivery)
```

## Implementation Status

### Phase 1 - Core Features
- [x] Project setup, logging, Docker Compose
- [x] Database schema & migrations
- [x] API key authentication middleware
- [x] Account endpoints (CRUD)
- [x] Transaction endpoints (Credit/Debit/Transfer)
- [x] Webhook system (registration + background delivery)
- [x] OpenAPI documentation & health check

### Phase 2 - Reliability & Security
- [x] Idempotency middleware (`Idempotency-Key` header)
- [x] Rate limiting (Redis-based, per API key)

### Phase 3 - Observability
- [x] OpenTelemetry integration (OTLP export)
- [x] Prometheus metrics (`/metrics` endpoint)
- [x] HTTP metrics middleware
- [x] Webhook delivery metrics
- [x] Rate limit metrics
- [x] Docker Compose with Jaeger/Prometheus/Grafana

## Observability

### Metrics Endpoint

```bash
curl http://localhost:8080/metrics
```

Exposed metrics:
- `http_requests_total{method, path, status}` - HTTP request count
- `http_request_duration_seconds{method, path, status}` - Request duration histogram
- `webhook_deliveries_total{status, endpoint_id}` - Webhook delivery count
- `webhook_delivery_duration_seconds{status, endpoint_id}` - Webhook delivery duration
- `rate_limit_exceeded_total{api_key_id}` - Rate limit violations

### Full Observability Stack

Start the complete stack with Docker Compose:

```bash
docker compose up -d
```

Access:
- **Transaction Service**: http://localhost:8080
- **Jaeger UI** (traces): http://localhost:16686
- **Prometheus** (metrics): http://localhost:9090
- **Grafana** (dashboards): http://localhost:3000 (admin:admin)

### Environment Variables

| Variable                      | Default               | Description                  |
| ----------------------------- | --------------------- | ---------------------------- |
| `OTEL_ENABLED`                | `false`               | Enable OpenTelemetry tracing |
| `OTEL_SERVICE_NAME`           | `transaction-service` | Service name in traces       |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | -                     | OTLP gRPC endpoint           |
