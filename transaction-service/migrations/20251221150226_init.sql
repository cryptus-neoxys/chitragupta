-- =============================================================================
-- Transaction Service Initial Migration
-- Creates all core tables for the transaction service
-- =============================================================================

-- Enable UUID extension
CREATE EXTENSION IF NOT EXISTS "uuid-ossp";

-- =============================================================================
-- 1. Businesses Table
-- =============================================================================
CREATE TABLE businesses (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    name VARCHAR(255) NOT NULL,
    email VARCHAR(255) NOT NULL UNIQUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

-- =============================================================================
-- 2. API Keys Table
-- =============================================================================
CREATE TABLE api_keys (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    key_hash VARCHAR(64) NOT NULL UNIQUE,
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_api_keys_business_id ON api_keys(business_id);
CREATE INDEX idx_api_keys_key_hash ON api_keys(key_hash) WHERE is_active = TRUE;

-- =============================================================================
-- 3. Accounts Table
-- =============================================================================
CREATE TABLE accounts (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    name VARCHAR(255) NOT NULL,
    balance DECIMAL(18, 6) NOT NULL DEFAULT 0,
    currency VARCHAR(3) NOT NULL DEFAULT 'USD',
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    -- Balance must be non-negative
    CONSTRAINT chk_accounts_balance_non_negative CHECK (balance >= 0)
);

CREATE INDEX idx_accounts_business_id ON accounts(business_id);

-- =============================================================================
-- 4. Transactions Table
-- =============================================================================
CREATE TABLE transactions (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    type VARCHAR(20) NOT NULL,
    amount DECIMAL(18, 6) NOT NULL,
    source_account_id UUID REFERENCES accounts(id) ON DELETE SET NULL,
    destination_account_id UUID REFERENCES accounts(id) ON DELETE SET NULL,
    reference_id VARCHAR(255),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    -- Transaction type validation
    CONSTRAINT chk_transactions_type CHECK (type IN ('CREDIT', 'DEBIT', 'TRANSFER')),
    -- Amount must be positive
    CONSTRAINT chk_transactions_amount_positive CHECK (amount > 0),
    -- CREDIT requires destination, DEBIT requires source, TRANSFER requires both
    CONSTRAINT chk_transactions_accounts CHECK (
        (type = 'CREDIT' AND destination_account_id IS NOT NULL) OR
        (type = 'DEBIT' AND source_account_id IS NOT NULL) OR
        (type = 'TRANSFER' AND source_account_id IS NOT NULL AND destination_account_id IS NOT NULL)
    )
);

CREATE INDEX idx_transactions_business_id ON transactions(business_id);
CREATE INDEX idx_transactions_source_account ON transactions(source_account_id) WHERE source_account_id IS NOT NULL;
CREATE INDEX idx_transactions_destination_account ON transactions(destination_account_id) WHERE destination_account_id IS NOT NULL;
CREATE INDEX idx_transactions_created_at ON transactions(created_at DESC);

-- =============================================================================
-- 5. Webhook Endpoints Table
-- =============================================================================
CREATE TABLE webhook_endpoints (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    url VARCHAR(2048) NOT NULL,
    secret VARCHAR(64) NOT NULL,
    is_active BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_webhook_endpoints_business_id ON webhook_endpoints(business_id);

-- =============================================================================
-- 6. Webhook Events Table
-- =============================================================================
CREATE TABLE webhook_events (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    endpoint_id UUID NOT NULL REFERENCES webhook_endpoints(id) ON DELETE CASCADE,
    event_type VARCHAR(50) NOT NULL,
    payload JSONB NOT NULL,
    status VARCHAR(20) NOT NULL DEFAULT 'PENDING',
    attempt_count INT NOT NULL DEFAULT 0,
    next_retry_at TIMESTAMPTZ,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    -- Status validation
    CONSTRAINT chk_webhook_events_status CHECK (status IN ('PENDING', 'DELIVERED', 'FAILED'))
);

CREATE INDEX idx_webhook_events_endpoint_id ON webhook_events(endpoint_id);
CREATE INDEX idx_webhook_events_status_next_retry ON webhook_events(status, next_retry_at) 
    WHERE status = 'PENDING';

-- =============================================================================
-- Seed Data for Development
-- =============================================================================
-- Create a test business
INSERT INTO businesses (id, name, email) VALUES 
    ('00000000-0000-0000-0000-000000000001', 'Test Business', 'test@example.com');

-- Create a test API key (hash of 'test_api_key_123')
-- SHA-256 hash: use `echo -n "test_api_key_123" | shasum -a 256` to generate
INSERT INTO api_keys (id, business_id, key_hash, is_active) VALUES 
    ('00000000-0000-0000-0000-000000000002', 
     '00000000-0000-0000-0000-000000000001', 
     '3738a9db044b02c2849ff7eb06aa66659462b920e2368335229f25b144343fcf',  -- SHA-256 of "test_api_key_123"
     TRUE);

-- =============================================================================
-- NOTE: updated_at columns are managed by application code, not database triggers.
-- This keeps the logic explicit and avoids hidden DB-side behavior that can cause
-- issues with ORMs, testing, and debugging.
-- =============================================================================
