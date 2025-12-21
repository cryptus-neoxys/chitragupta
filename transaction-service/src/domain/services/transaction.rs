//! Transaction Service
//!
//! Implements the business logic for transaction processing including:
//! - Credit: Add funds to an account
//! - Debit: Remove funds from an account
//! - Transfer: Move funds between two accounts
//!
//! All operations are atomic and use row-level locking to prevent race conditions.

use rust_decimal::Decimal;
use sqlx::PgPool;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::domain::models::Transaction;
use crate::domain::services::webhook;
use crate::error::AppError;
use crate::infra::repositories;

/// Transaction service for executing financial operations
pub struct TransactionService;

impl TransactionService {
    /// Execute a credit transaction (add funds to an account)
    ///
    /// Returns the created transaction and updated account balance.
    pub async fn execute_credit(
        pool: &PgPool,
        business_id: Uuid,
        destination_account_id: Uuid,
        amount: Decimal,
        reference_id: Option<String>,
    ) -> Result<Transaction, AppError> {
        debug!(
            business_id = %business_id,
            destination_account_id = %destination_account_id,
            amount = %amount,
            "Executing credit transaction"
        );

        let mut tx = pool.begin().await.map_err(|e| {
            error!(error = %e, "Failed to begin database transaction");
            AppError::Database(e)
        })?;

        // Credit the account atomically
        let account = repositories::credit_account(
            &mut tx,
            destination_account_id,
            business_id,
            amount,
        )
        .await
        .map_err(|e| {
            error!(
                error = %e,
                destination_account_id = %destination_account_id,
                "Failed to credit account"
            );
            AppError::Database(e)
        })?
        .ok_or_else(|| {
            warn!(
                destination_account_id = %destination_account_id,
                business_id = %business_id,
                "Credit destination account not found or not owned by business"
            );
            AppError::NotFound(format!("Account {}", destination_account_id))
        })?;

        // Create the transaction record
        let transaction = repositories::insert_transaction(
            &mut tx,
            business_id,
            "CREDIT",
            amount,
            None,
            Some(destination_account_id),
            reference_id.as_deref(),
        )
        .await
        .map_err(|e| {
            error!(error = %e, "Failed to insert credit transaction record");
            AppError::Database(e)
        })?;

        tx.commit().await.map_err(|e| {
            error!(error = %e, "Failed to commit credit transaction");
            AppError::Database(e)
        })?;

        info!(
            transaction_id = %transaction.id,
            destination_account_id = %destination_account_id,
            amount = %amount,
            new_balance = %account.balance,
            "Credit transaction completed successfully"
        );

        // Enqueue webhook events (best-effort, non-blocking)
        webhook::enqueue_transaction_event(pool, &transaction).await;

        Ok(transaction)
    }

    /// Execute a debit transaction (remove funds from an account)
    ///
    /// Returns the created transaction and updated account balance.
    /// Fails with InsufficientFunds if the balance would go negative.
    pub async fn execute_debit(
        pool: &PgPool,
        business_id: Uuid,
        source_account_id: Uuid,
        amount: Decimal,
        reference_id: Option<String>,
    ) -> Result<Transaction, AppError> {
        debug!(
            business_id = %business_id,
            source_account_id = %source_account_id,
            amount = %amount,
            "Executing debit transaction"
        );

        let mut tx = pool.begin().await.map_err(|e| {
            error!(error = %e, "Failed to begin database transaction");
            AppError::Database(e)
        })?;

        // First, check if account exists and get current balance
        let account = repositories::get_account_for_update(&mut tx, source_account_id, business_id)
            .await
            .map_err(|e| {
                error!(
                    error = %e,
                    source_account_id = %source_account_id,
                    "Failed to get account for debit"
                );
                AppError::Database(e)
            })?
            .ok_or_else(|| {
                warn!(
                    source_account_id = %source_account_id,
                    business_id = %business_id,
                    "Debit source account not found or not owned by business"
                );
                AppError::NotFound(format!("Account {}", source_account_id))
            })?;

        // Check sufficient funds
        if account.balance < amount {
            warn!(
                source_account_id = %source_account_id,
                current_balance = %account.balance,
                requested_amount = %amount,
                "Insufficient funds for debit"
            );
            return Err(AppError::InsufficientFunds);
        }

        // Debit the account atomically
        let updated_account = repositories::debit_account(
            &mut tx,
            source_account_id,
            business_id,
            amount,
        )
        .await
        .map_err(|e| {
            // Check if this is a constraint violation (balance went negative)
            if let sqlx::Error::Database(ref db_err) = e {
                if db_err.constraint().is_some() {
                    warn!(
                        source_account_id = %source_account_id,
                        "Debit failed due to balance constraint"
                    );
                    return AppError::InsufficientFunds;
                }
            }
            error!(error = %e, "Failed to debit account");
            AppError::Database(e)
        })?
        .ok_or_else(|| {
            error!(source_account_id = %source_account_id, "Account disappeared during debit");
            AppError::Internal("Account not found during debit".to_string())
        })?;

        // Create the transaction record
        let transaction = repositories::insert_transaction(
            &mut tx,
            business_id,
            "DEBIT",
            amount,
            Some(source_account_id),
            None,
            reference_id.as_deref(),
        )
        .await
        .map_err(|e| {
            error!(error = %e, "Failed to insert debit transaction record");
            AppError::Database(e)
        })?;

        tx.commit().await.map_err(|e| {
            error!(error = %e, "Failed to commit debit transaction");
            AppError::Database(e)
        })?;

        info!(
            transaction_id = %transaction.id,
            source_account_id = %source_account_id,
            amount = %amount,
            new_balance = %updated_account.balance,
            "Debit transaction completed successfully"
        );

        // Enqueue webhook events (best-effort, non-blocking)
        webhook::enqueue_transaction_event(pool, &transaction).await;

        Ok(transaction)
    }

    /// Execute a transfer transaction (move funds between two accounts)
    ///
    /// Both accounts must be owned by the same business.
    /// Fails with InsufficientFunds if the source balance would go negative.
    pub async fn execute_transfer(
        pool: &PgPool,
        business_id: Uuid,
        source_account_id: Uuid,
        destination_account_id: Uuid,
        amount: Decimal,
        reference_id: Option<String>,
    ) -> Result<Transaction, AppError> {
        debug!(
            business_id = %business_id,
            source_account_id = %source_account_id,
            destination_account_id = %destination_account_id,
            amount = %amount,
            "Executing transfer transaction"
        );

        let mut tx = pool.begin().await.map_err(|e| {
            error!(error = %e, "Failed to begin database transaction");
            AppError::Database(e)
        })?;

        // Lock accounts in consistent order to prevent deadlocks
        // Sort by UUID to ensure consistent ordering
        let (first_id, second_id) = if source_account_id < destination_account_id {
            (source_account_id, destination_account_id)
        } else {
            (destination_account_id, source_account_id)
        };

        // Lock first account
        let first_account = repositories::get_account_for_update(&mut tx, first_id, business_id)
            .await
            .map_err(|e| {
                error!(error = %e, account_id = %first_id, "Failed to lock first account");
                AppError::Database(e)
            })?
            .ok_or_else(|| {
                warn!(account_id = %first_id, "First account not found");
                AppError::NotFound(format!("Account {}", first_id))
            })?;

        // Lock second account
        let second_account = repositories::get_account_for_update(&mut tx, second_id, business_id)
            .await
            .map_err(|e| {
                error!(error = %e, account_id = %second_id, "Failed to lock second account");
                AppError::Database(e)
            })?
            .ok_or_else(|| {
                warn!(account_id = %second_id, "Second account not found");
                AppError::NotFound(format!("Account {}", second_id))
            })?;

        // Identify source and destination after locking
        let source_account = if first_account.id == source_account_id {
            &first_account
        } else {
            &second_account
        };

        // Check sufficient funds
        if source_account.balance < amount {
            warn!(
                source_account_id = %source_account_id,
                current_balance = %source_account.balance,
                requested_amount = %amount,
                "Insufficient funds for transfer"
            );
            return Err(AppError::InsufficientFunds);
        }

        // Debit source
        repositories::debit_account(&mut tx, source_account_id, business_id, amount)
            .await
            .map_err(|e| {
                if let sqlx::Error::Database(ref db_err) = e {
                    if db_err.constraint().is_some() {
                        return AppError::InsufficientFunds;
                    }
                }
                error!(error = %e, "Failed to debit source account in transfer");
                AppError::Database(e)
            })?;

        // Credit destination
        repositories::credit_account(&mut tx, destination_account_id, business_id, amount)
            .await
            .map_err(|e| {
                error!(error = %e, "Failed to credit destination account in transfer");
                AppError::Database(e)
            })?;

        // Create the transaction record
        let transaction = repositories::insert_transaction(
            &mut tx,
            business_id,
            "TRANSFER",
            amount,
            Some(source_account_id),
            Some(destination_account_id),
            reference_id.as_deref(),
        )
        .await
        .map_err(|e| {
            error!(error = %e, "Failed to insert transfer transaction record");
            AppError::Database(e)
        })?;

        tx.commit().await.map_err(|e| {
            error!(error = %e, "Failed to commit transfer transaction");
            AppError::Database(e)
        })?;

        info!(
            transaction_id = %transaction.id,
            source_account_id = %source_account_id,
            destination_account_id = %destination_account_id,
            amount = %amount,
            "Transfer transaction completed successfully"
        );

        // Enqueue webhook events (best-effort, non-blocking)
        webhook::enqueue_transaction_event(pool, &transaction).await;

        Ok(transaction)
    }

    /// Get a transaction by ID with ownership check
    pub async fn get_transaction(
        pool: &PgPool,
        transaction_id: Uuid,
        business_id: Uuid,
    ) -> Result<Option<Transaction>, AppError> {
        repositories::get_transaction_by_id(pool, transaction_id, business_id)
            .await
            .map_err(|e| {
                error!(error = %e, transaction_id = %transaction_id, "Failed to get transaction");
                AppError::Database(e)
            })
    }

    /// List transactions for an account with pagination
    pub async fn list_transactions_for_account(
        pool: &PgPool,
        account_id: Uuid,
        business_id: Uuid,
        limit: u32,
        cursor: Option<Uuid>,
    ) -> Result<(Vec<Transaction>, Option<Uuid>), AppError> {
        // First verify the account exists and belongs to the business
        let account = repositories::get_account_by_id(pool, account_id, business_id).await.map_err(|e| {
            error!(error = %e, account_id = %account_id, "Failed to verify account ownership");
            AppError::Database(e)
        })?;

        if account.is_none() {
            return Err(AppError::NotFound(format!("Account {}", account_id)));
        }

        repositories::list_transactions_for_account(pool, account_id, limit, cursor)
            .await
            .map_err(|e| {
                error!(error = %e, account_id = %account_id, "Failed to list transactions");
                AppError::Database(e)
            })
    }
}
