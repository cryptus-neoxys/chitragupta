-- Add last_attempt_at column to webhook_events table
-- This tracks when the last delivery attempt was made

ALTER TABLE webhook_events
ADD COLUMN last_attempt_at TIMESTAMPTZ;

-- Add index for querying by last attempt time
CREATE INDEX idx_webhook_events_last_attempt ON webhook_events(last_attempt_at)
WHERE last_attempt_at IS NOT NULL;
