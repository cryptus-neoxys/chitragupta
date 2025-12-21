# Transaction Service

A simple, robust transaction service built with Rust, Axum, and PostgreSQL.

## Features

- **Account Management**: Create and manage accounts with USD balances
- **Transactions**: Credit, debit, and transfer operations
- **Webhook Delivery**: Event notifications with retry logic
- **API Key Authentication**: Secure API access per business
- **Structured Logging**: JSON-formatted logs with request tracing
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
  "version": "0.1.0"
}
```

### Authentication

All API endpoints (except `/health`) require an API key:

```bash
curl -H "Authorization: Bearer <api_key>" http://localhost:8080/v1/accounts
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
    ├── domain/          # Business logic, models
    ├── infra/           # Database, Redis, external services
    └── worker/          # Background jobs (webhook delivery)
```
