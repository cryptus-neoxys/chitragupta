#!/bin/bash
set -e

# =============================================================================
# Transaction Service Entrypoint
# Runs database migrations before starting the application
# =============================================================================

echo "Starting Transaction Service..."

# Wait for database to be ready
echo "Waiting for database to be ready..."
MAX_RETRIES=30
RETRY_COUNT=0

while [ $RETRY_COUNT -lt $MAX_RETRIES ]; do
    if curl -sf "${DATABASE_URL/postgres:\/\//http:\/\/}" > /dev/null 2>&1 || \
       pg_isready -d "$DATABASE_URL" > /dev/null 2>&1; then
        echo "Database is ready!"
        break
    fi
    
    RETRY_COUNT=$((RETRY_COUNT + 1))
    echo "Waiting for database... attempt $RETRY_COUNT/$MAX_RETRIES"
    sleep 2
done

if [ $RETRY_COUNT -eq $MAX_RETRIES ]; then
    echo "Warning: Could not verify database readiness, proceeding anyway..."
fi

# Run database migrations
# Note: sqlx-cli should be installed in the image or migrations run via sqlx::migrate!
echo "Database migrations will be run by the application on startup."

# Start the application
echo "Starting application..."
exec /app/transaction-service
