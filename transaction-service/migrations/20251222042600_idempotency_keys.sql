-- =============================================================================
-- Idempotency Keys Table
-- =============================================================================
-- Stores idempotency keys for transaction requests to ensure exactly-once
-- processing semantics. Keys are stored with their request hash to detect
-- request parameter changes on retry.

CREATE TABLE idempotency_keys (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    business_id UUID NOT NULL REFERENCES businesses(id) ON DELETE CASCADE,
    key VARCHAR(255) NOT NULL,
    request_hash VARCHAR(64) NOT NULL,  -- SHA-256 hash of request body
    status VARCHAR(20) NOT NULL DEFAULT 'STARTED',
    response_status INT,                -- HTTP status code of response
    response_body JSONB,                -- Cached response for replay
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    expires_at TIMESTAMPTZ NOT NULL,    -- When this key can be cleaned up
    
    -- Status must be one of: STARTED, COMPLETED
    CONSTRAINT chk_idempotency_status CHECK (status IN ('STARTED', 'COMPLETED'))
);

-- Unique constraint on business_id + key to prevent duplicate keys per business
CREATE UNIQUE INDEX idx_idempotency_keys_business_key ON idempotency_keys(business_id, key);

-- Index for cleanup of expired keys
CREATE INDEX idx_idempotency_keys_expires_at ON idempotency_keys(expires_at)
    WHERE status = 'COMPLETED';
