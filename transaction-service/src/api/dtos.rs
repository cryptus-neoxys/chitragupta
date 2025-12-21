//! API Data Transfer Objects (DTOs)
//!
//! Request and response types for the API endpoints.
//! All DTOs should derive ToSchema for OpenAPI documentation.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

// =============================================================================
// Common Response Types
// =============================================================================

/// Paginated response wrapper
#[derive(Debug, Serialize, ToSchema)]
pub struct PaginatedResponse<T: Serialize> {
    /// The list of items for this page
    pub data: Vec<T>,
    /// Cursor for the next page, None if this is the last page
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Whether there are more items after this page
    pub has_more: bool,
}

impl<T: Serialize> PaginatedResponse<T> {
    pub fn new(data: Vec<T>, next_cursor: Option<String>) -> Self {
        let has_more = next_cursor.is_some();
        Self {
            data,
            next_cursor,
            has_more,
        }
    }
}

// =============================================================================
// Account DTOs
// =============================================================================

/// Request to create a new account
#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateAccountRequest {
    /// Account name (1-255 characters, alphanumeric with spaces and underscores)
    #[validate(length(min = 1, max = 255, message = "Name must be between 1 and 255 characters"))]
    #[validate(regex(
        path = *ACCOUNT_NAME_REGEX,
        message = "Name must contain only letters, numbers, spaces, hyphens, and underscores"
    ))]
    pub name: String,
}

lazy_static::lazy_static! {
    /// Regex for valid account names: alphanumeric, spaces, hyphens, underscores
    static ref ACCOUNT_NAME_REGEX: regex::Regex = 
        regex::Regex::new(r"^[a-zA-Z0-9\s\-_]+$").unwrap();
}

/// Account response
#[derive(Debug, Serialize, ToSchema)]
pub struct AccountResponse {
    /// Unique account identifier
    pub id: Uuid,
    /// Account name
    pub name: String,
    /// Current balance (never negative)
    #[schema(value_type = f64, example = 1000.50)]
    pub balance: Decimal,
    /// Currency code (always USD for now)
    pub currency: String,
    /// When the account was created
    pub created_at: DateTime<Utc>,
}

impl From<crate::domain::models::Account> for AccountResponse {
    fn from(account: crate::domain::models::Account) -> Self {
        Self {
            id: account.id,
            name: account.name,
            balance: account.balance,
            currency: account.currency,
            created_at: account.created_at,
        }
    }
}

// =============================================================================
// Pagination Query Parameters
// =============================================================================

/// Query parameters for list endpoints with cursor pagination
#[derive(Debug, Deserialize, ToSchema)]
pub struct PaginationParams {
    /// Maximum number of items to return (1-100, default 20)
    #[serde(default = "default_limit")]
    pub limit: u32,
    /// Cursor for pagination (opaque string from previous response)
    pub cursor: Option<String>,
}

fn default_limit() -> u32 {
    20
}

impl Default for PaginationParams {
    fn default() -> Self {
        Self {
            limit: default_limit(),
            cursor: None,
        }
    }
}

impl PaginationParams {
    /// Clamp limit to valid range
    pub fn effective_limit(&self) -> u32 {
        self.limit.clamp(1, 100)
    }
}

// TODO: Task 5 - Add Transaction DTOs
// TODO: Task 6 - Add Webhook DTOs
