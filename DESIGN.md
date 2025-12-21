# Transaction Service - Design Specification

> **Chitragupta** (चित्रगुप्त) - Named after the Hindu deity who records all actions of every living being, maintaining the complete account of their deeds. In this service, we faithfully record every financial transaction.

## Table of Contents

1. [Overview](#1-overview)
2. [Assumptions & Constraints](#2-assumptions--constraints)
3. [Architecture](#3-architecture)
4. [Data Model](#4-data-model)
5. [API Design](#5-api-design)
6. [Core Flows](#6-core-flows)
7. [Webhook System](#7-webhook-system)
8. [Reliability Patterns](#8-reliability-patterns)
9. [Security](#9-security)
10. [Observability](#10-observability)
11. [Operational Considerations](#11-operational-considerations)
12. [Trade-offs & Design Decisions](#12-trade-offs--design-decisions)

---

## 1. Overview

### 1.1 Purpose

A **Simple Transaction Service** that acts as a robust ledger for B2B payments. It provides:
- Account management with balance tracking
- Atomic transaction processing (credit, debit, transfer)
- Webhook notifications for transaction events
- API key-based authentication with rate limiting

### 1.2 Design Philosophy

> *"The Database is the Source of Truth."*

The system minimizes application-level state to ensure consistency. All critical operations are performed within database transactions, leveraging PostgreSQL's ACID guarantees.

### 1.3 Technology Stack

| Component               | Technology                 | Rationale                                        |
| ----------------------- | -------------------------- | ------------------------------------------------ |
| **Language**            | Rust                       | Memory safety, performance, fearless concurrency |
| **Web Framework**       | Axum                       | Modern, async-first, tower ecosystem integration |
| **Database**            | PostgreSQL                 | ACID compliance, robust locking, extensions      |
| **Cache/Rate Limiting** | Redis                      | High-performance counters, atomic operations     |
| **Serialization**       | Serde + JSON               | Industry standard, ergonomic                     |
| **Documentation**       | utoipa (OpenAPI)           | Auto-generated, always up-to-date                |
| **Observability**       | OpenTelemetry + Prometheus | Industry standards for traces and metrics        |

---

## 2. Assumptions & Constraints

### 2.1 Functional Assumptions

| Assumption                   | Implication                                                                        |
| ---------------------------- | ---------------------------------------------------------------------------------- |
| **Single Currency (USD)**    | No exchange rate logic; simplified `DECIMAL(18,6)` storage in cents                |
| **Business-Scoped Accounts** | Each account belongs to exactly one business; cross-business transfers are allowed |
| **API-First Design**         | All operations via REST API; no direct DB access for clients                       |
| **Positive Balances Only**   | No overdrafts; enforced via DB CHECK constraint                                    |

### 2.2 Non-Functional Constraints

| Constraint                    | Design Impact                                   |
| ----------------------------- | ----------------------------------------------- |
| **Team Size: 1**              | Modular monolith over microservices             |
| **Correctness > Performance** | Pessimistic locking over optimistic concurrency |
| **Reliability over Latency**  | Synchronous DB writes, async webhook delivery   |

### 2.3 Out of Scope (MVP)

- Multi-currency support and exchange rates
- Account statements and historical reporting
- API key rotation and management UI
- Scheduled/recurring transactions
- Dispute handling and chargebacks
- Ledger

---

## 3. Architecture

### 3.1 Pattern: Modular Monolith with Background Worker

The architecture uses a **single deployable unit** that internally separates concerns:

```
┌─────────────────────────────────────────────────────────────────┐
│                    Transaction Service                           │
│                                                                   │
│  ┌─────────────┐    ┌──────────────┐    ┌─────────────────────┐ │
│  │   HTTP API  │───▶│ Domain/Core  │───▶│    Repositories     │ │
│  │   (Axum)    │    │   Services   │    │      (SQLx)         │ │
│  └─────────────┘    └──────────────┘    └─────────────────────┘ │
│         │                                         │              │
│         │                                         ▼              │
│         │           ┌──────────────┐    ┌─────────────────────┐ │
│         └──────────▶│  Middleware  │    │    PostgreSQL       │ │
│                     │ Auth/Rate/   │    │ (Accounts, Txns,    │ │
│                     │ Idempotency  │    │  Webhooks, Keys)    │ │
│                     └──────────────┘    └─────────────────────┘ │
│                                                   │              │
│  ┌─────────────────────────────────────────────────────────────┐│
│  │                 Background Worker (tokio::spawn)            ││
│  │  ┌─────────────┐    ┌────────────┐    ┌─────────────────┐   ││
│  │  │ Poll Queue  │───▶│ HTTP POST  │───▶│  Update Status  │   ││
│  │  │  (5s tick)  │    │ + HMAC Sig │    │  (Retry/Fail)   │   ││
│  │  └─────────────┘    └────────────┘    └─────────────────┘   ││
│  └─────────────────────────────────────────────────────────────┘│
│                                                                   │
│  ┌───────────┐                                                   │
│  │   Redis   │◀── Rate limit counters                           │
│  └───────────┘                                                   │
└─────────────────────────────────────────────────────────────────┘
```

### 3.2 Component Responsibilities

| Component             | Responsibility                                    |
| --------------------- | ------------------------------------------------- |
| **HTTP API Layer**    | Request parsing, routing, response serialization  |
| **Middleware**        | Authentication, rate limiting, idempotency checks |
| **Domain Services**   | Business logic, validation, orchestration         |
| **Repositories**      | SQL queries, database transactions                |
| **Background Worker** | Webhook delivery with retry logic                 |

### 3.3 Data Flow: Transaction Creation

```
┌────────────────────────────────────────────────────────────────────┐
│                         Request Flow                               │
└────────────────────────────────────────────────────────────────────┘

Client ──▶ Auth MW ──▶ Rate Limit MW ──▶ Idempotency Check
                                              │
                         ┌────────────────────┘
                         ▼
         ┌──────────────────────────────────────┐
         │ Parse + Validate Request             │
         └───────────────┬──────────────────────┘
                         ▼
         ┌──────────────────────────────────────┐
         │         PostgreSQL Transaction       │
         │  ┌────────────────────────────────┐  │
         │  │ 1. SELECT ... FOR UPDATE       │  │
         │  │    (Lock accounts ordered)     │  │
         │  │                                │  │
         │  │ 2. Validate balance >= amount  │  │
         │  │                                │  │
         │  │ 3. UPDATE balances             │  │
         │  │                                │  │
         │  │ 4. INSERT transaction record   │  │
         │  │                                │  │
         │  │ 5. INSERT webhook_events       │  │
         │  │    (Transactional Outbox)      │  │
         │  └────────────────────────────────┘  │
         │              COMMIT                  │
         └──────────────────────────────────────┘
                         │
                         ▼
              Complete Idempotency Key
                         │
                         ▼
                 Return 201 Created
```

---

## 4. Data Model

### 4.1 Entity Relationship Diagram

```mermaid
erDiagram
    BUSINESSES ||--o{ API_KEYS : "has"
    BUSINESSES ||--o{ ACCOUNTS : "owns"
    BUSINESSES ||--o{ WEBHOOK_ENDPOINTS : "registers"
    BUSINESSES ||--o{ IDEMPOTENCY_KEYS : "scopes"
    
    ACCOUNTS ||--o{ TRANSACTIONS : "source_of"
    ACCOUNTS ||--o{ TRANSACTIONS : "destination_of"
    
    IDEMPOTENCY_KEYS ||--|| TRANSACTIONS : "ensures_unique"
    
    WEBHOOK_ENDPOINTS ||--o{ WEBHOOK_EVENTS : "receives"
    
    BUSINESSES {
        UUID id PK
        string name
        string email
    }
    
    API_KEYS {
        UUID id PK
        UUID business_id FK
        string key_hash
    }
    
    ACCOUNTS {
        UUID id PK
        UUID business_id FK
        bigint balance ">= 0"
        string currency
    }
    
    TRANSACTIONS {
        UUID id PK
        UUID source_account_id FK "nullable"
        UUID destination_account_id FK "nullable"
        bigint amount "> 0"
        UUID idempotency_key_id FK
    }
    
    IDEMPOTENCY_KEYS {
        UUID id PK
        UUID business_id FK
        string key "Composite Unique"
        string request_params_hash
        string recovery_point
    }
    
    WEBHOOK_ENDPOINTS {
        UUID id PK
        UUID business_id FK
        string url
        string secret
    }
    
    WEBHOOK_EVENTS {
        UUID id PK
        UUID endpoint_id FK
        jsonb payload
        string status "PENDING, COMPLETED"
        timestamp next_retry_at
    }

```

### 4.2 Schema Details

#### `accounts` Table

```sql
CREATE TABLE accounts (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id),
    name VARCHAR(255) NOT NULL,
    balance DECIMAL(18, 6) NOT NULL DEFAULT 0,
    currency VARCHAR(3) NOT NULL DEFAULT 'USD',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    CONSTRAINT chk_accounts_balance_non_negative CHECK (balance >= 0)
);
```

**Key Design Decisions:**

| Field              | Type            | Rationale                                                                                     |
| ------------------ | --------------- | --------------------------------------------------------------------------------------------- |
| `balance`          | `DECIMAL(18,6)` | Supports up to $999,999,999,999.999999 with 6 decimal precision; avoids floating-point errors |
| `currency`         | `VARCHAR(3)`    | ISO 4217 codes; single currency MVP uses 'USD'                                                |
| `CHECK` constraint | `balance >= 0`  | Database-enforced invariant prevents overdrafts                                               |

#### `transactions` Table

```sql
CREATE TABLE transactions (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id),
    type VARCHAR(20) NOT NULL,
    amount DECIMAL(18, 6) NOT NULL,
    source_account_id UUID REFERENCES accounts(id),
    destination_account_id UUID REFERENCES accounts(id),
    reference_id VARCHAR(255),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    CONSTRAINT chk_transactions_type CHECK (type IN ('CREDIT', 'DEBIT', 'TRANSFER')),
    CONSTRAINT chk_transactions_amount_positive CHECK (amount > 0),
    CONSTRAINT chk_transactions_accounts CHECK (
        (type = 'CREDIT' AND destination_account_id IS NOT NULL) OR
        (type = 'DEBIT' AND source_account_id IS NOT NULL) OR
        (type = 'TRANSFER' AND source_account_id IS NOT NULL 
                          AND destination_account_id IS NOT NULL)
    )
);
```

**Immutability:** Transactions are append-only. No UPDATE/DELETE is allowed on this table.

### 4.3 Indexing Strategy

```sql
-- Account lookup by business (list operations)
CREATE INDEX idx_accounts_business_id ON accounts(business_id);

-- API key lookup with partial index (only active keys)
CREATE INDEX idx_api_keys_key_hash ON api_keys(key_hash) 
    WHERE is_active = TRUE;

-- Transaction history queries
CREATE INDEX idx_transactions_source_account 
    ON transactions(source_account_id) 
    WHERE source_account_id IS NOT NULL;
CREATE INDEX idx_transactions_destination_account 
    ON transactions(destination_account_id) 
    WHERE destination_account_id IS NOT NULL;

-- Webhook worker polling (find ready events)
CREATE INDEX idx_webhook_events_status_next_retry 
    ON webhook_events(status, next_retry_at) 
    WHERE status = 'PENDING';
```

---

## 5. API Design

### 5.1 Authentication

All API requests (except `/health`) require authentication via API key:

```http
Authorization: Bearer <api_key>
```

The API key is hashed using SHA-256 and compared against stored hashes:

```rust
fn hash_api_key(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    hex::encode(hasher.finalize())
}
```

### 5.2 Request/Response Format

**Standard Success Response:**
```json
{
  "id": "uuid",
  "field1": "value",
  "field2": 123,
  "created_at": "2024-12-23T00:00:00Z"
}
```

**Standard Error Response:**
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

### 5.3 Endpoint Reference

#### Accounts

| Method | Endpoint            | Description               | Idempotent |
| ------ | ------------------- | ------------------------- | ---------- |
| `POST` | `/v1/accounts`      | Create account            | No         |
| `GET`  | `/v1/accounts`      | List accounts (paginated) | Yes        |
| `GET`  | `/v1/accounts/{id}` | Get account by ID         | Yes        |

#### Transactions

| Method | Endpoint                         | Description               | Idempotent |
| ------ | -------------------------------- | ------------------------- | ---------- |
| `POST` | `/v1/transactions`               | Create transaction        | Yes*       |
| `GET`  | `/v1/transactions/{id}`          | Get transaction           | Yes        |
| `GET`  | `/v1/accounts/{id}/transactions` | List account transactions | Yes        |

*Requires `Idempotency-Key` header for idempotency.

#### Webhooks

| Method   | Endpoint            | Description               |
| -------- | ------------------- | ------------------------- |
| `POST`   | `/v1/webhooks`      | Register webhook endpoint |
| `GET`    | `/v1/webhooks`      | List webhook endpoints    |
| `DELETE` | `/v1/webhooks/{id}` | Delete webhook endpoint   |

### 5.4 Pagination

All list endpoints use **cursor-based pagination**:

```http
GET /v1/accounts?limit=20&cursor=<opaque_cursor>
```

**Response:**
```json
{
  "data": [...],
  "next_cursor": "eyJpZCI6Ijxuext_id>"}",
  "has_more": true
}
```

**Design Rationale:** Cursor-based pagination is more reliable than offset-based for:
- New inserts don't cause duplicates
- Consistent performance regardless of page number
- Works well with UUID primary keys

### 5.5 Transaction Request Examples

**Credit (deposit external funds):**
```json
POST /v1/transactions
{
  "type": "CREDIT",
  "amount": 1000.50,
  "destination_account_id": "uuid"
}
```

**Debit (withdraw to external):**
```json
POST /v1/transactions
{
  "type": "DEBIT",
  "amount": 500.00,
  "source_account_id": "uuid"
}
```

**Transfer (between accounts):**
```json
POST /v1/transactions
{
  "type": "TRANSFER",
  "amount": 250.00,
  "source_account_id": "uuid",
  "destination_account_id": "uuid"
}
```

---

## 6. Core Flows

### 6.1 Transfer Flow (Critical Path)

The transfer flow is the most complex and must be **atomic**:

```
1. Extract & Validate Request
   └─▶ Parse JSON body
   └─▶ Validate amount > 0, <= MAX_AMOUNT
   └─▶ Validate scale <= 6 decimal places

2. Authorization Check
   └─▶ source_account.business_id == authenticated_business_id
   └─▶ destination_account exists (may belong to different business)

3. BEGIN DATABASE TRANSACTION

4. Acquire Locks (DEADLOCK PREVENTION)
   └─▶ Sort account IDs: [min(src, dst), max(src, dst)]
   └─▶ SELECT * FROM accounts WHERE id IN (...) FOR UPDATE
   
5. Validate Business Rules
   └─▶ source_account.balance >= amount
   └─▶ Both accounts are active
   
6. Execute Updates
   └─▶ UPDATE source: balance = balance - amount
   └─▶ UPDATE destination: balance = balance + amount
   └─▶ INSERT INTO transactions (...)
   
7. Enqueue Webhook Events (Transactional Outbox)
   └─▶ INSERT INTO webhook_events (for source business)
   └─▶ INSERT INTO webhook_events (for destination business)

8. COMMIT TRANSACTION

9. Return Success Response
```

#### Deadlock Prevention Strategy

When locking multiple rows, **always lock in a consistent order**:

```rust
// Sort account IDs to prevent deadlock cycles
let sorted_ids = if source_id < dest_id {
    vec![source_id, dest_id]
} else {
    vec![dest_id, source_id]
};

sqlx::query("SELECT * FROM accounts WHERE id = ANY($1) FOR UPDATE")
    .bind(&sorted_ids)
    .fetch_all(&mut *tx)
    .await?;
```

### 6.2 Authorization Matrix

| Transaction Type | Source Account                        | Destination Account                   |
| ---------------- | ------------------------------------- | ------------------------------------- |
| CREDIT           | N/A                                   | Must belong to authenticated business |
| DEBIT            | Must belong to authenticated business | N/A                                   |
| TRANSFER         | Must belong to authenticated business | Must exist (any business)             |

---

## 7. Webhook System

### 7.1 Architecture: Transactional Outbox Pattern

The webhook system uses the **Transactional Outbox** pattern to ensure reliable delivery:

```
┌─────────────────────────────────────────────────────────────────┐
│                  Database Transaction                           │
│                                                                 │
│   1. UPDATE accounts (balances)                                 │
│   2. INSERT transaction                                         │
│   3. INSERT webhook_events (status='PENDING')  ◀── Outbox       │
│                                                                 │
│   COMMIT                                                        │
└────────────────────────────────────────────────────┬────────────┘
                                                     │
                    ┌────────────────────────────────┘
                    │ (Async, separate process)
                    ▼
┌─────────────────────────────────────────────────────────────────┐
│                  Webhook Worker                                 │
│                                                                 │
│   1. SELECT FROM webhook_events                                 │
│      WHERE status='PENDING' AND next_retry_at <= NOW()          │
│      FOR UPDATE SKIP LOCKED                                     │
│                                                                 │
│   2. Send HTTP POST with HMAC signature                         │
│                                                                 │
│   3. On Success: UPDATE status = 'DELIVERED'                    │
│      On Failure: Schedule retry with exponential backoff        │
│                                                                 │
└─────────────────────────────────────────────────────────────────┘
```

### 7.2 Webhook Payload

```json
{
  "id": "event-uuid",
  "type": "transaction.created",
  "created_at": "2024-12-23T00:00:00Z",
  "data": {
    "transaction_id": "tx-uuid",
    "type": "TRANSFER",
    "amount": "100.50",
    "source_account_id": "...",
    "destination_account_id": "..."
  }
}
```

### 7.3 Signature Verification

Webhooks are signed using **HMAC-SHA256**:

```
X-Webhook-Signature: t=<timestamp>,v1=<signature>
```

**Generation:**
```rust
fn generate_signature(payload: &str, secret: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes());
    mac.update(payload.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}
```

**Verification (client-side):**
```python
import hmac
import hashlib

def verify_webhook(payload: bytes, signature: str, secret: str) -> bool:
    expected = hmac.new(
        secret.encode(), 
        payload, 
        hashlib.sha256
    ).hexdigest()
    
    # Parse signature header: t=1234567890,v1=abc123...
    sig_parts = dict(p.split('=') for p in signature.split(','))
    return hmac.compare_digest(expected, sig_parts.get('v1', ''))
```

### 7.4 Retry Strategy

| Attempt | Delay Formula        | Approximate Delay |
| ------- | -------------------- | ----------------- |
| 1       | `30s × 2^0 ± jitter` | ~30 seconds       |
| 2       | `30s × 2^1 ± jitter` | ~60 seconds       |
| 3       | `30s × 2^2 ± jitter` | ~120 seconds      |

After 3 failed attempts, the event is marked as `FAILED` (dead-lettered).

**Jitter:** ±50% randomization to prevent thundering herd on recovery.

### 7.5 SSRF Protection

Webhook URLs are validated to prevent Server-Side Request Forgery:

```rust
// Blocked URLs:
// - localhost, 127.0.0.1, ::1
// - Private IP ranges: 10.x.x.x, 172.16-31.x.x, 192.168.x.x
// - Link-local: 169.254.x.x
// - Internal hostnames: *.local, *.internal

// In production: HTTPS required (unless ALLOW_HTTP_WEBHOOKS=true)
```

---

## 8. Reliability Patterns

### 8.1 Idempotency

**Purpose:** Prevent duplicate transactions when clients retry due to network failures.

**Protocol:**

```mermaid
sequenceDiagram
    participant C as Client
    participant S as Server
    participant DB as Postgres

    Note over C: 1. Network Timeout Scenario

    C->>S: POST /transfers (Key=UUID-1)<br/>{amount: 100}
    S->>DB: INSERT Key=UUID-1 (Status=STARTED)
    S->>DB: BEGIN TX -> Update Balances -> COMMIT
    S->>DB: UPDATE Key=UUID-1 (Status=COMPLETED, Body={...})
    
    S--X C: Network Fails! (Response lost)
    
    Note over C: Client thinks request failed.<br/>Retries safely.

    C->>S: POST /transfers (Key=UUID-1)<br/>{amount: 100}
    S->>DB: SELECT * FROM keys WHERE key=UUID-1
    DB-->>S: Found! Status=COMPLETED
    S-->>C: 200 OK (Returns saved response)
    
    Note over C: Money moved only ONCE.

```

**Error Cases:**

| Condition                 | Response               | HTTP Status     |
| ------------------------- | ---------------------- | --------------- |
| Key exists, COMPLETED     | Return cached response | Original status |
| Key exists, STARTED       | Conflict error         | 409             |
| Key exists, hash mismatch | Unprocessable          | 422             |
| New key                   | Process request        | 201             |

### 8.2 Rate Limiting

**Algorithm:** Fixed Window Counter (Redis-based)

```
┌─────────────────────────────────────────────────────────┐
│                    Rate Limit Flow                       │
└─────────────────────────────────────────────────────────┘

1. Calculate window: now - (now % window_size)
2. Key: ratelimit:{api_key_id}:{window_start}
3. Atomic increment:
   
   MULTI
     INCR <key>
     EXPIRE <key> <window_size + 1>
   EXEC

4. If count > limit: Return 429 Too Many Requests
   Else: Allow request
```

**Response Headers:**

```http
X-RateLimit-Limit: 100
X-RateLimit-Remaining: 42
X-RateLimit-Reset: 1703305200
Retry-After: 30  (only on 429)
```

**Configuration:** Default 100 requests/minute, configurable via `RATE_LIMIT_PER_MINUTE`.

### 8.3 Atomic Balance Updates

Balances are **never** calculated in application code. All updates use database-level arithmetic:

```sql
-- Credit: Safe atomic increment
UPDATE accounts 
SET balance = balance + $1, updated_at = NOW()
WHERE id = $2 AND business_id = $3
RETURNING *;

-- Debit: Safe atomic decrement with CHECK constraint
UPDATE accounts 
SET balance = balance - $1, updated_at = NOW()
WHERE id = $2 AND business_id = $3
RETURNING *;
```

The `CHECK (balance >= 0)` constraint ensures the debit fails if insufficient funds, rather than creating a negative balance.

---

## 9. Security

### 9.1 API Key Security

| Aspect           | Implementation                           |
| ---------------- | ---------------------------------------- |
| **Storage**      | SHA-256 hashed (no plaintext storage)    |
| **Transmission** | TLS required in production               |
| **Lookup**       | Partial index on active keys only        |
| **Timing**       | Constant-time comparison for hash checks |

### 9.2 Authorization Model

The system uses **entity ownership** for authorization:

```rust
// Enforced at SQL level for efficiency and safety
SELECT * FROM accounts 
WHERE id = $account_id AND business_id = $authenticated_business_id
FOR UPDATE;

// Returns 0 rows if not found OR unauthorized
// → Return 404 (don't leak existence information)
```

### 9.3 Input Validation

All inputs are validated at multiple layers:

1. **DTO Layer** (Serde + Validator):
   ```rust
   #[validate(length(min = 1, max = 255))]
   #[validate(regex(path = *ACCOUNT_NAME_REGEX))]
   pub name: String,
   ```

2. **Business Rules** (Handler):
   ```rust
   request.validate_business_rules()?;
   // amount > 0, scale <= 6, required fields present
   ```

3. **Database Layer** (CHECK constraints):
   ```sql
   CONSTRAINT chk_transactions_amount_positive CHECK (amount > 0)
   ```

### 9.4 Security Headers

```rust
// Applied to all responses
response.headers_mut().insert("X-Content-Type-Options", "nosniff");
response.headers_mut().insert("X-Frame-Options", "DENY");
response.headers_mut().insert("X-XSS-Protection", "1; mode=block");
response.headers_mut().insert(
    "Content-Security-Policy", 
    "default-src 'self'; frame-ancestors 'none'"
);
```

---

## 10. Observability

### 10.1 Three Pillars

```
┌──────────────────────────────────────────────────────────────────┐
│                     Observability Stack                          │
├──────────────┬──────────────────┬────────────────────────────────┤
│    Logs      │     Traces       │           Metrics              │
├──────────────┼──────────────────┼────────────────────────────────┤
│ JSON format  │ OpenTelemetry    │ Prometheus                     │
│ tracing crate│ OTLP export      │ /metrics endpoint              │
│ Structured   │ Jaeger UI        │ Grafana dashboards             │
│ Request IDs  │ Span propagation │ Alerting support               │
└──────────────┴──────────────────┴────────────────────────────────┘
```

### 10.2 Metrics Exposed

| Metric                              | Type      | Labels               | Description           |
| ----------------------------------- | --------- | -------------------- | --------------------- |
| `http_requests_total`               | Counter   | method, path, status | Total HTTP requests   |
| `http_request_duration_seconds`     | Histogram | method, path, status | Request latency       |
| `webhook_deliveries_total`          | Counter   | status, endpoint_id  | Webhook attempts      |
| `webhook_delivery_duration_seconds` | Histogram | status, endpoint_id  | Webhook latency       |
| `rate_limit_exceeded_total`         | Counter   | api_key_id           | Rate limit violations |
| `active_connections`                | Gauge     | -                    | Active DB connections |

### 10.3 Log Format

```json
{
  "timestamp": "2024-12-23T00:00:00.000Z",
  "level": "INFO",
  "target": "transaction_service::api::handlers",
  "message": "Transaction created",
  "fields": {
    "transaction_id": "uuid",
    "type": "TRANSFER",
    "amount": "100.50"
  },
  "span": {
    "business_id": "uuid",
    "request_id": "uuid"
  }
}
```

---

## 11. Operational Considerations

### 11.1 Deployment

**Single Command Startup:**
```bash
docker compose up -d
```

**Services Started:**
- PostgreSQL (port 5432, internal only)
- Redis (port 6379, internal only)
- Transaction Service (port 8080)
- OpenTelemetry Collector (ports 4317, 4318)
- Jaeger (port 16686)
- Prometheus (port 9090)
- Grafana (port 3000)

### 11.2 Health Checks

**Endpoint:** `GET /health`

```json
{
  "status": "healthy",
  "version": "0.1.0",
  "database": "connected"
}
```

**Docker Health Check:**
```yaml
healthcheck:
  test: ["CMD", "curl", "-f", "http://localhost:8080/health"]
  interval: 10s
  timeout: 5s
  retries: 3
```

### 11.3 Graceful Shutdown

```rust
// Signal handling
async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    let terminate = tokio::signal::unix::signal(SignalKind::terminate());
    
    tokio::select! {
        _ = ctrl_c => info!("Received SIGINT"),
        _ = terminate => info!("Received SIGTERM"),
    }
}

// Shutdown sequence:
// 1. Stop accepting new requests
// 2. Wait for in-flight requests (configurable timeout)
// 3. Signal webhook worker to stop
// 4. Flush telemetry
// 5. Close database connections
```

### 11.4 Configuration Reference

| Variable                      | Default  | Description                         |
| ----------------------------- | -------- | ----------------------------------- |
| `DATABASE_URL`                | Required | PostgreSQL connection string        |
| `REDIS_URL`                   | Required | Redis connection string             |
| `API_PORT`                    | 8080     | HTTP server port                    |
| `LOG_LEVEL`                   | INFO     | Logging verbosity                   |
| `RATE_LIMIT_PER_MINUTE`       | 100      | Rate limit per API key              |
| `REQUEST_TIMEOUT_SECS`        | 30       | Request timeout                     |
| `MAX_BODY_SIZE`               | 1MB      | Max request body                    |
| `ALLOW_HTTP_WEBHOOKS`         | false    | Allow HTTP (non-HTTPS) webhook URLs |
| `OTEL_ENABLED`                | false    | Enable OpenTelemetry                |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | -        | OTLP collector endpoint             |

---

## 12. Trade-offs & Design Decisions

### 12.1 Monolith vs. Microservices

| Aspect            | Monolith (Chosen) | Microservices                    |
| ----------------- | ----------------- | -------------------------------- |
| **Deployment**    | Single container  | Multiple services, orchestration |
| **Transactions**  | Simple ACID       | Distributed transactions (Saga)  |
| **Latency**       | In-process calls  | Network hops                     |
| **Complexity**    | Lower             | Higher                           |
| **Time to Build** | ~10-14 hours      | 30+ hours                        |

**Decision:** Monolith is the right choice given:
- Team size of 1
- 10-14 hour timeline
- ACID requirements for financial operations

### 12.2 Pessimistic vs. Optimistic Locking

| Aspect          | Pessimistic (Chosen)     | Optimistic              |
| --------------- | ------------------------ | ----------------------- |
| **When to Use** | High contention expected | Low contention expected |
| **Mechanism**   | `SELECT FOR UPDATE`      | Version column + retry  |
| **Pros**        | Guaranteed consistency   | Better read performance |
| **Cons**        | Can cause wait times     | Retries under load      |

**Decision:** Pessimistic locking (`SELECT FOR UPDATE`) is used because:
- Financial transactions cannot afford "retry later" semantics
- Deadlock prevention via ordered locking is well-understood
- Simpler to reason about correctness

### 12.3 Balance: Stored vs. Calculated

| Approach              | Stored Balance (Chosen) | Calculated (SUM)  |
| --------------------- | ----------------------- | ----------------- |
| **Read Performance**  | O(1)                    | O(n) transactions |
| **Write Performance** | UPDATE required         | No balance update |
| **Consistency**       | Must maintain invariant | Always consistent |
| **Auditability**      | Need transaction log    | Native            |

**Decision:** Stored balance with transaction log because:
- Balance reads are more frequent than writes
- O(1) reads scale better for real-time balance queries
- Transaction log preserved for auditing

### 12.4 Background Worker: Polling vs. Event-Driven

| Approach        | Polling (Chosen)                 | PostgreSQL LISTEN/NOTIFY       |
| --------------- | -------------------------------- | ------------------------------ |
| **Complexity**  | Simple                           | Requires connection management |
| **Latency**     | Up to poll interval              | Near real-time                 |
| **Scalability** | Multiple workers via SKIP LOCKED | Single consumer                |

**Decision:** Polling with `FOR UPDATE SKIP LOCKED` because:
- Simpler to implement and debug
- Naturally supports multiple workers
- 5-second poll interval is acceptable for webhooks
- LISTEN/NOTIFY can be added later if needed

### 12.5 Idempotency Key Storage

| Approach             | PostgreSQL (Chosen)    | Redis                 |
| -------------------- | ---------------------- | --------------------- |
| **Durability**       | Full ACID              | Optional persistence  |
| **Transactionality** | Can be part of main TX | Separate from main TX |
| **Cleanup**          | Needs scheduled job    | TTL-based auto-expire |

**Decision:** PostgreSQL for idempotency keys because:
- Must survive crashes to prevent duplicate transactions
- Can be atomically updated within the main transaction
- One less system to manage

### 12.6 What Would Change at Scale

If this service needed to handle 100x current load:

| Challenge             | Current Approach  | Scaled Approach                                |
| --------------------- | ----------------- | ---------------------------------------------- |
| Hot wallet contention | Row locking       | Balance sharding / batch processing            |
| Webhook volume        | Single worker     | Dedicated webhook microservice + Kafka         |
| Database load         | Single PostgreSQL | Read replicas + connection pooling (PgBouncer) |
| Rate limiting         | Single Redis      | Redis Cluster                                  |
| Idempotency cleanup   | Not implemented   | Scheduled job or TTL                           |

---

## Appendix A: Error Codes

| Code                        | HTTP Status | Description                    |
| --------------------------- | ----------- | ------------------------------ |
| `MISSING_API_KEY`           | 401         | No Authorization header        |
| `INVALID_API_KEY`           | 401         | Key not found or inactive      |
| `FORBIDDEN`                 | 403         | Not authorized for resource    |
| `VALIDATION_ERROR`          | 400         | Invalid request format         |
| `NOT_FOUND`                 | 404         | Resource not found             |
| `INSUFFICIENT_FUNDS`        | 422         | Balance too low for debit      |
| `RATE_LIMIT_EXCEEDED`       | 429         | Too many requests              |
| `IDEMPOTENCY_CONFLICT`      | 409         | Request already in progress    |
| `IDEMPOTENCY_HASH_MISMATCH` | 422         | Key reused with different body |
| `INTERNAL_ERROR`            | 500         | Unexpected server error        |

---

## Appendix B: Failure Mode Mitigations

| Failure Mode                            | Mitigation                               |
| --------------------------------------- | ---------------------------------------- |
| **Race condition (double-spend)**       | `SELECT FOR UPDATE` with ordered locking |
| **Floating point errors**               | `DECIMAL(18,6)` storage, no float types  |
| **Ghost transaction (partial failure)** | Idempotency with stored responses        |
| **Deadlock (transfer loops)**           | Sort account IDs before locking          |
| **Webhook self-DDoS**                   | Per-endpoint rate limiting (future)      |
| **Zombie webhooks**                     | Max 3 retries, then dead-letter          |
| **Unbounded queries**                   | Mandatory pagination, max 100 items      |
| **Idempotency key spoofing**            | SHA-256 hash of request body stored      |

---

## Appendix C: API Quick Reference

```bash
# Health check
curl http://localhost:8080/health

# Create account
curl -X POST http://localhost:8080/v1/accounts \
  -H "Authorization: Bearer test_api_key_123" \
  -H "Content-Type: application/json" \
  -d '{"name": "Main Wallet"}'

# Get account
curl http://localhost:8080/v1/accounts/{id} \
  -H "Authorization: Bearer test_api_key_123"

# Create transfer
curl -X POST http://localhost:8080/v1/transactions \
  -H "Authorization: Bearer test_api_key_123" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: $(uuidgen)" \
  -d '{
    "type": "TRANSFER",
    "amount": 100.50,
    "source_account_id": "...",
    "destination_account_id": "..."
  }'

# Register webhook
curl -X POST http://localhost:8080/v1/webhooks \
  -H "Authorization: Bearer test_api_key_123" \
  -H "Content-Type: application/json" \
  -d '{"url": "https://example.com/webhooks"}'
```
