# Chitragupta

A simple, robust transaction service built with Rust, Axum, and PostgreSQL.

## Features

- **Account Management**: Create and manage accounts with USD balances
- **Transactions**: Credit, debit, and transfer operations with atomic balance updates
- **Webhook Delivery**: Event notifications with retry logic (coming soon)
- **API Key Authentication**: Secure API access per business
- **Structured Logging**: JSON-formatted logs with request tracing
- **OpenAPI Documentation**: Auto-generated Swagger UI at `/swagger-ui`
- **Rate Limiting**: Configurable per-API-key limits
- **Idempotency**: Safe request retries
- **OpenTelemetry**: Full observability

## Prerequisites

- [Rust](https://rustup.rs/)
- [Docker](https://www.docker.com/) and Docker Compose
- [sqlx-cli](https://github.com/launchbadge/sqlx/tree/main/sqlx-cli) (for migrations)

## Quick Start

### 0. Arch

```mermaid
graph TD
    Client[Client App] -- HTTPS + API Key --> API[Transaction Service API]
    
    subgraph "Monolithic Application Scope"

        subgraph "Postgres"
            Data[Accounts, Ledger, Logs]
            Queue[Job Queue i.e. Task Table]
            Idempotency[Idempotency Keys]
            AuthMiddleware[Auth]
        end
        
        API -->|1. Validate, Auth & Rate Limit| AuthMiddleware
        API -->|2. Check Idempotency| Idempotency
        API -->|3. ACID Transaction| Postgres
        API -->|4. Enqueue Job| Queue
        
        Worker[Background Worker Process] -->|Poll/Sub| Queue
        Worker -->|5. POST w/ Retry| Ext[External Webhook URL]
    end
    
    classDef component fill:#29f,stroke:#333,stroke-width:2px;
    class API,Worker component;
```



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
