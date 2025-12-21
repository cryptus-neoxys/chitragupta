//! Repository layer for database operations
//!
//! Contains functions for CRUD operations on domain entities.
//! 
//! ## Design Decisions
//! 
//! ### Balance Updates
//! Balance calculations are done at the database level using atomic operations
//! within transactions. This prevents race conditions where two concurrent
//! requests could read the same balance, calculate independently, and overwrite
//! each other (lost update problem).
//!
//! For credit/debit operations, use `credit_account` and `debit_account` which
//! use `SELECT ... FOR UPDATE` to lock the row and perform atomic updates.

use chrono::Utc;
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::domain::models::{Account, Transaction};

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

// =============================================================================
// Atomic Balance Operations for Transactions
// =============================================================================

/// Credit an account atomically within a database transaction
/// 
/// The balance is updated directly in SQL to prevent race conditions.
/// 
/// Returns the updated account or None if not found.
pub async fn credit_account(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    business_id: Uuid,
    amount: Decimal,
) -> Result<Option<Account>, sqlx::Error> {
    let now = Utc::now();
    
    sqlx::query_as::<_, Account>(
        r#"
        UPDATE accounts
        SET balance = balance + $1, updated_at = $2
        WHERE id = $3 AND business_id = $4
        RETURNING id, business_id, name, balance, currency, created_at, updated_at
        "#,
    )
    .bind(amount)
    .bind(now)
    .bind(account_id)
    .bind(business_id)
    .fetch_optional(tx.as_mut())
    .await
}

/// Debit an account atomically within a database transaction
/// 
/// The balance is updated directly in SQL to prevent race conditions.
/// 
/// Returns:
/// - Ok(Some(account)) if successful
/// - Ok(None) if account not found
/// - Err if database error or constraint violation (insufficient funds)
/// 
/// Note: The CHECK constraint (balance >= 0) on the accounts table will cause
/// this to fail if the debit would result in a negative balance.
pub async fn debit_account(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    business_id: Uuid,
    amount: Decimal,
) -> Result<Option<Account>, sqlx::Error> {
    let now = Utc::now();
    
    sqlx::query_as::<_, Account>(
        r#"
        UPDATE accounts
        SET balance = balance - $1, updated_at = $2
        WHERE id = $3 AND business_id = $4
        RETURNING id, business_id, name, balance, currency, created_at, updated_at
        "#,
    )
    .bind(amount)
    .bind(now)
    .bind(account_id)
    .bind(business_id)
    .fetch_optional(tx.as_mut())
    .await
}

/// Get an account with row lock for update (within a database transaction)
/// 
/// Use this when you need to read the current balance before making decisions,
/// then update. The FOR UPDATE lock prevents other transactions from modifying
/// the row until this transaction commits.
pub async fn get_account_for_update(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    account_id: Uuid,
    business_id: Uuid,
) -> Result<Option<Account>, sqlx::Error> {
    sqlx::query_as::<_, Account>(
        r#"
        SELECT id, business_id, name, balance, currency, created_at, updated_at
        FROM accounts
        WHERE id = $1 AND business_id = $2
        FOR UPDATE
        "#,
    )
    .bind(account_id)
    .bind(business_id)
    .fetch_optional(tx.as_mut())
    .await
}

// =============================================================================
// Transaction Repository
// =============================================================================

/// Insert a new transaction record
pub async fn insert_transaction(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    business_id: Uuid,
    transaction_type: &str,
    amount: Decimal,
    source_account_id: Option<Uuid>,
    destination_account_id: Option<Uuid>,
    reference_id: Option<&str>,
) -> Result<Transaction, sqlx::Error> {
    let now = Utc::now();
    
    sqlx::query_as::<_, Transaction>(
        r#"
        INSERT INTO transactions (business_id, type, amount, source_account_id, destination_account_id, reference_id, created_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7)
        RETURNING id, business_id, type, amount, source_account_id, destination_account_id, reference_id, created_at
        "#,
    )
    .bind(business_id)
    .bind(transaction_type)
    .bind(amount)
    .bind(source_account_id)
    .bind(destination_account_id)
    .bind(reference_id)
    .bind(now)
    .fetch_one(tx.as_mut())
    .await
}

/// Get a transaction by ID with ownership check
pub async fn get_transaction_by_id(
    pool: &PgPool,
    transaction_id: Uuid,
    business_id: Uuid,
) -> Result<Option<Transaction>, sqlx::Error> {
    sqlx::query_as::<_, Transaction>(
        r#"
        SELECT id, business_id, type, amount, source_account_id, destination_account_id, reference_id, created_at
        FROM transactions
        WHERE id = $1 AND business_id = $2
        "#,
    )
    .bind(transaction_id)
    .bind(business_id)
    .fetch_optional(pool)
    .await
}

/// List transactions for a specific account with cursor-based pagination
/// Returns transactions where the account is either source or destination
pub async fn list_transactions_for_account(
    pool: &PgPool,
    account_id: Uuid,
    limit: u32,
    cursor: Option<Uuid>,
) -> Result<(Vec<Transaction>, Option<Uuid>), sqlx::Error> {
    let fetch_limit = (limit + 1) as i64;
    
    let transactions = if let Some(cursor_id) = cursor {
        sqlx::query_as::<_, Transaction>(
            r#"
            SELECT t.id, t.business_id, t.type, t.amount, t.source_account_id, t.destination_account_id, t.reference_id, t.created_at
            FROM transactions t
            WHERE (t.source_account_id = $1 OR t.destination_account_id = $1)
              AND (t.created_at, t.id) < (
                  SELECT created_at, id FROM transactions WHERE id = $2
              )
            ORDER BY t.created_at DESC, t.id DESC
            LIMIT $3
            "#,
        )
        .bind(account_id)
        .bind(cursor_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, Transaction>(
            r#"
            SELECT id, business_id, type, amount, source_account_id, destination_account_id, reference_id, created_at
            FROM transactions
            WHERE source_account_id = $1 OR destination_account_id = $1
            ORDER BY created_at DESC, id DESC
            LIMIT $2
            "#,
        )
        .bind(account_id)
        .bind(fetch_limit)
        .fetch_all(pool)
        .await?
    };
    
    let has_more = transactions.len() > limit as usize;
    let mut transactions = transactions;
    if has_more {
        transactions.pop();
    }
    
    let next_cursor = if has_more {
        transactions.last().map(|t| t.id)
    } else {
        None
    };
    
    Ok((transactions, next_cursor))
}

// TODO: Task 6 - Add Webhook repository functions
