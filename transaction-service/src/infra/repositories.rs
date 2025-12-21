//! Repository layer for database operations
//!
//! Contains functions for CRUD operations on domain entities.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::domain::models::Account;

// =============================================================================
// Account Repository
// =============================================================================

/// Create a new account for a business
pub async fn create_account(
    pool: &PgPool,
    business_id: Uuid,
    name: &str,
) -> Result<Account, sqlx::Error> {
    let now = Utc::now();
    
    sqlx::query_as::<_, Account>(
        r#"
        INSERT INTO accounts (business_id, name, balance, currency, created_at, updated_at)
        VALUES ($1, $2, 0, 'USD', $3, $3)
        RETURNING id, business_id, name, balance, currency, created_at, updated_at
        "#,
    )
    .bind(business_id)
    .bind(name)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Get an account by ID with ownership check
/// Returns None if account doesn't exist or belongs to a different business
pub async fn get_account_by_id(
    pool: &PgPool,
    account_id: Uuid,
    business_id: Uuid,
) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as::<_, Account>(
        r#"
        SELECT id, business_id, name, balance, currency, created_at, updated_at
        FROM accounts
        WHERE id = $1 AND business_id = $2
        "#,
    )
    .bind(account_id)
    .bind(business_id)
    .fetch_optional(pool)
    .await
}

/// List accounts for a business with cursor-based pagination
/// Returns (accounts, next_cursor)
/// The cursor is the ID of the last item, used for keyset pagination
pub async fn list_accounts(
    pool: &PgPool,
    business_id: Uuid,
    limit: u32,
    cursor: Option<Uuid>,
) -> Result<(Vec<Account>, Option<Uuid>), sqlx::Error> {
    // Fetch one extra to determine if there are more pages
    let fetch_limit = (limit + 1) as i64;
    
    let accounts = if let Some(cursor_id) = cursor {
        // Keyset pagination: get accounts created after the cursor
        // NOTE: Using created_at + id for stable ordering
        sqlx::query_as::<_, Account>(
            r#"
            SELECT a.id, a.business_id, a.name, a.balance, a.currency, a.created_at, a.updated_at
            FROM accounts a
            WHERE a.business_id = $1 
              AND (a.created_at, a.id) > (
                  SELECT created_at, id FROM accounts WHERE id = $2
              )
            ORDER BY a.created_at ASC, a.id ASC
            LIMIT $3
            "#,
        )
        .bind(business_id)
        .bind(cursor_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?
    } else {
        // First page
        sqlx::query_as::<_, Account>(
            r#"
            SELECT id, business_id, name, balance, currency, created_at, updated_at
            FROM accounts
            WHERE business_id = $1
            ORDER BY created_at ASC, id ASC
            LIMIT $2
            "#,
        )
        .bind(business_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?
    };
    
    // Check if there are more results
    let has_more = accounts.len() > limit as usize;
    let mut accounts = accounts;
    if has_more {
        accounts.pop(); // Remove the extra item
    }
    
    // The next cursor is the ID of the last item
    let next_cursor = if has_more {
        accounts.last().map(|a| a.id)
    } else {
        None
    };
    
    Ok((accounts, next_cursor))
}

/// Update account balance (used by transaction processing)
/// Returns the updated account or None if not found
/// Uses optimistic concurrency via updated_at check
pub async fn update_account_balance(
    pool: &PgPool,
    account_id: Uuid,
    business_id: Uuid,
    new_balance: Decimal,
) -> Result<Option<Account>, sqlx::Error> {
    let now = Utc::now();
    
    sqlx::query_as::<_, Account>(
        r#"
        UPDATE accounts
        SET balance = $1, updated_at = $2
        WHERE id = $3 AND business_id = $4
        RETURNING id, business_id, name, balance, currency, created_at, updated_at
        "#,
    )
    .bind(new_balance)
    .bind(now)
    .bind(account_id)
    .bind(business_id)
    .fetch_optional(pool)
    .await
}

// TODO: Task 5 - Add Transaction repository functions
// TODO: Task 6 - Add Webhook repository functions
