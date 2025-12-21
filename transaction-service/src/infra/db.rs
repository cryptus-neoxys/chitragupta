//! Database connection pool setup and management
//!
//! Provides PostgreSQL connection pool with retry logic and health checking.

use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;
use tracing::{error, info, warn};

use crate::config::Config;

/// Maximum number of retries for database connection
const MAX_RETRIES: u32 = 5;

/// Delay between connection retries
const RETRY_DELAY: Duration = Duration::from_secs(5);

/// Create a PostgreSQL connection pool with configured settings
///
/// # Arguments
/// * `config` - Application configuration containing database settings
///
/// # Returns
/// * `Ok(PgPool)` - Connected pool ready for use
/// * `Err(sqlx::Error)` - If connection fails after all retries
pub async fn create_pool(config: &Config) -> Result<PgPool, sqlx::Error> {
    let mut last_error = None;

    for attempt in 1..=MAX_RETRIES {
        info!(
            attempt = attempt,
            max_retries = MAX_RETRIES,
            "Attempting database connection"
        );

        match try_connect(config).await {
            Ok(pool) => {
                info!("Database connection established successfully");
                return Ok(pool);
            }
            Err(e) => {
                warn!(
                    attempt = attempt,
                    error = %e,
                    "Database connection failed, will retry"
                );
                last_error = Some(e);

                if attempt < MAX_RETRIES {
                    tokio::time::sleep(RETRY_DELAY).await;
                }
            }
        }
    }

    let error = last_error.unwrap();
    error!(
        error = %error,
        "Failed to connect to database after {} retries",
        MAX_RETRIES
    );
    Err(error)
}

/// Attempt to create and verify a database connection
async fn try_connect(config: &Config) -> Result<PgPool, sqlx::Error> {
    let pool = PgPoolOptions::new()
        .min_connections(config.db_min_connections)
        .max_connections(config.db_max_connections)
        .acquire_timeout(config.db_connect_timeout)
        .idle_timeout(Some(config.db_idle_timeout))
        // Set statement timeout for all connections
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                // Set statement timeout to prevent long-running queries
                sqlx::query("SET statement_timeout = '10s'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&config.database_url)
        .await?;

    // Verify connection with a simple query
    sqlx::query("SELECT 1")
        .fetch_one(&pool)
        .await?;

    Ok(pool)
}

/// Run pending database migrations
///
/// # Arguments
/// * `pool` - Database connection pool
///
/// # Returns
/// * `Ok(())` - Migrations ran successfully
/// * `Err(sqlx::migrate::MigrateError)` - If migration fails
pub async fn run_migrations(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    info!("Running database migrations...");
    
    sqlx::migrate!("./migrations")
        .run(pool)
        .await?;

    info!("Database migrations completed successfully");
    Ok(())
}

/// Check database health
///
/// # Arguments
/// * `pool` - Database connection pool
///
/// # Returns
/// * `true` if the database is healthy
/// * `false` if the health check fails
pub async fn check_health(pool: &PgPool) -> bool {
    match sqlx::query("SELECT 1")
        .fetch_one(pool)
        .await
    {
        Ok(_) => true,
        Err(e) => {
            error!(error = %e, "Database health check failed");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    // Integration tests would go here, requiring a running database
}
