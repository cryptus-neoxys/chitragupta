//! Redis connection management
//!
//! Provides a connection manager for Redis, used for rate limiting.

use redis::aio::ConnectionManager;
use tracing::info;

/// Create a Redis connection manager
///
/// Uses the `REDIS_URL` environment variable for the connection string.
/// The ConnectionManager handles automatic reconnection on failures.
pub async fn create_redis_pool(redis_url: &str) -> Result<ConnectionManager, redis::RedisError> {
    info!("Connecting to Redis...");
    
    let client = redis::Client::open(redis_url)?;
    let manager = ConnectionManager::new(client).await?;
    
    info!("Redis connection established");
    Ok(manager)
}

#[cfg(test)]
mod tests {
    // Redis tests require a running Redis instance
    // These would be integration tests rather than unit tests
}
