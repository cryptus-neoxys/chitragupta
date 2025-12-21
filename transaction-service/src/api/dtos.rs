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

// =============================================================================
// Transaction DTOs
// =============================================================================

/// Transaction type for API requests
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TransactionType {
    /// Add funds to an account
    Credit,
    /// Remove funds from an account
    Debit,
    /// Move funds between two accounts
    Transfer,
}

impl From<TransactionType> for crate::domain::models::TransactionType {
    fn from(t: TransactionType) -> Self {
        match t {
            TransactionType::Credit => crate::domain::models::TransactionType::Credit,
            TransactionType::Debit => crate::domain::models::TransactionType::Debit,
            TransactionType::Transfer => crate::domain::models::TransactionType::Transfer,
        }
    }
}

/// Maximum amount allowed (prevents potential overflow issues)
const MAX_AMOUNT: &str = "999999999999.999999";
/// Minimum amount (must be positive)
const MIN_AMOUNT: &str = "0.000001";

/// Request to create a new transaction
#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateTransactionRequest {
    /// Type of transaction
    #[serde(rename = "type")]
    pub transaction_type: TransactionType,
    
    /// Transaction amount (positive, max 18 digits with 6 decimal places)
    #[schema(value_type = f64, example = 100.50, minimum = 0.000001)]
    pub amount: Decimal,
    
    /// Source account ID (required for DEBIT and TRANSFER)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_account_id: Option<Uuid>,
    
    /// Destination account ID (required for CREDIT and TRANSFER)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination_account_id: Option<Uuid>,
    
    /// Optional reference ID for idempotency
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_id: Option<String>,
}

impl CreateTransactionRequest {
    /// Validate the transaction request beyond basic field validation
    pub fn validate_business_rules(&self) -> Result<(), String> {
        // Validate amount is positive
        if self.amount <= Decimal::ZERO {
            return Err("Amount must be positive".to_string());
        }
        
        // Validate amount is within acceptable range
        let max_amount: Decimal = MAX_AMOUNT.parse().unwrap();
        let min_amount: Decimal = MIN_AMOUNT.parse().unwrap();
        
        if self.amount < min_amount {
            return Err(format!("Amount must be at least {}", MIN_AMOUNT));
        }
        
        if self.amount > max_amount {
            return Err(format!("Amount exceeds maximum of {}", MAX_AMOUNT));
        }
        
        // Validate amount precision (max 6 decimal places)
        let scale = self.amount.scale();
        if scale > 6 {
            return Err("Amount cannot have more than 6 decimal places".to_string());
        }
        
        // Validate account IDs based on transaction type
        match self.transaction_type {
            TransactionType::Credit => {
                if self.destination_account_id.is_none() {
                    return Err("destination_account_id is required for CREDIT transactions".to_string());
                }
            }
            TransactionType::Debit => {
                if self.source_account_id.is_none() {
                    return Err("source_account_id is required for DEBIT transactions".to_string());
                }
            }
            TransactionType::Transfer => {
                if self.source_account_id.is_none() {
                    return Err("source_account_id is required for TRANSFER transactions".to_string());
                }
                if self.destination_account_id.is_none() {
                    return Err("destination_account_id is required for TRANSFER transactions".to_string());
                }
                if self.source_account_id == self.destination_account_id {
                    return Err("source_account_id and destination_account_id must be different".to_string());
                }
            }
        }
        
        Ok(())
    }
}

/// Transaction response
#[derive(Debug, Serialize, ToSchema)]
pub struct TransactionResponse {
    /// Unique transaction identifier
    pub id: Uuid,
    /// Transaction type
    #[serde(rename = "type")]
    pub transaction_type: String,
    /// Transaction amount
    #[schema(value_type = f64, example = 100.50)]
    pub amount: Decimal,
    /// Source account ID (for DEBIT and TRANSFER)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_account_id: Option<Uuid>,
    /// Destination account ID (for CREDIT and TRANSFER)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination_account_id: Option<Uuid>,
    /// Reference ID if provided
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_id: Option<String>,
    /// When the transaction was created
    pub created_at: DateTime<Utc>,
}

impl From<crate::domain::models::Transaction> for TransactionResponse {
    fn from(tx: crate::domain::models::Transaction) -> Self {
        Self {
            id: tx.id,
            transaction_type: tx.transaction_type,
            amount: tx.amount,
            source_account_id: tx.source_account_id,
            destination_account_id: tx.destination_account_id,
            reference_id: tx.reference_id,
            created_at: tx.created_at,
        }
    }
}

// =============================================================================
// Webhook DTOs
// =============================================================================

/// Request to create a new webhook endpoint
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateWebhookRequest {
    /// The URL to receive webhook events
    #[schema(example = "https://example.com/webhooks")]
    pub url: String,
}

impl CreateWebhookRequest {
    /// Validate the webhook URL for security (SSRF protection)
    /// 
    /// Blocks:
    /// - localhost / 127.0.0.1
    /// - Private IP ranges (10.x.x.x, 192.168.x.x, 172.16-31.x.x)
    /// - Link-local (169.254.x.x)
    /// - Loopback IPv6 (::1)
    /// 
    /// In production, also requires HTTPS unless ALLOW_HTTP_WEBHOOKS=true
    pub fn validate_url(&self, allow_http: bool) -> Result<(), String> {
        use std::net::IpAddr;
        use url::Url;

        // Parse the URL
        let parsed = Url::parse(&self.url)
            .map_err(|e| format!("Invalid URL: {}", e))?;

        // Check scheme
        let scheme = parsed.scheme();
        if scheme != "https" && scheme != "http" {
            return Err("URL must use http or https scheme".to_string());
        }
        if scheme == "http" && !allow_http {
            return Err("HTTPS is required for webhook URLs in production".to_string());
        }

        // Get host
        let host = parsed.host_str()
            .ok_or_else(|| "URL must have a host".to_string())?;

        // Block localhost variants
        let host_lower = host.to_lowercase();
        if host_lower == "localhost" || host_lower == "127.0.0.1" || host_lower == "::1" {
            return Err("Webhook URLs cannot point to localhost".to_string());
        }

        // Try to parse as IP address
        if let Ok(ip) = host.parse::<IpAddr>() {
            if Self::is_private_ip(&ip) {
                return Err("Webhook URLs cannot point to private IP addresses".to_string());
            }
        }

        // Check for DNS rebinding attempts via special hostnames
        if host_lower.ends_with(".local") || host_lower.ends_with(".internal") {
            return Err("Webhook URLs cannot use internal hostnames".to_string());
        }

        Ok(())
    }

    fn is_private_ip(ip: &std::net::IpAddr) -> bool {
        match ip {
            std::net::IpAddr::V4(ipv4) => {
                // Loopback
                if ipv4.is_loopback() { return true; }
                
                let octets = ipv4.octets();
                
                // 10.0.0.0/8
                if octets[0] == 10 { return true; }
                
                // 172.16.0.0/12
                if octets[0] == 172 && (16..=31).contains(&octets[1]) { return true; }
                
                // 192.168.0.0/16
                if octets[0] == 192 && octets[1] == 168 { return true; }
                
                // 169.254.0.0/16 (link-local)
                if octets[0] == 169 && octets[1] == 254 { return true; }
                
                // 127.0.0.0/8
                if octets[0] == 127 { return true; }
                
                // 0.0.0.0/8
                if octets[0] == 0 { return true; }
                
                false
            }
            std::net::IpAddr::V6(ipv6) => {
                // Loopback (::1)
                if ipv6.is_loopback() { return true; }
                
                // Unspecified (::)
                if ipv6.is_unspecified() { return true; }
                
                // Link-local (fe80::/10)
                let segments = ipv6.segments();
                if (segments[0] & 0xffc0) == 0xfe80 { return true; }
                
                // Unique local (fc00::/7)
                if (segments[0] & 0xfe00) == 0xfc00 { return true; }
                
                false
            }
        }
    }
}

/// Response for a webhook endpoint
#[derive(Debug, Serialize, ToSchema)]
pub struct WebhookEndpointResponse {
    /// Unique webhook endpoint ID
    pub id: Uuid,
    /// The URL receiving webhook events
    pub url: String,
    /// The signing secret (only shown on creation)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// Whether the endpoint is active
    pub is_active: bool,
    /// When the endpoint was created
    pub created_at: DateTime<Utc>,
}

impl From<crate::domain::models::WebhookEndpoint> for WebhookEndpointResponse {
    fn from(endpoint: crate::domain::models::WebhookEndpoint) -> Self {
        Self {
            id: endpoint.id,
            url: endpoint.url,
            secret: None, // Secret is only shown on creation
            is_active: endpoint.is_active,
            created_at: endpoint.created_at,
        }
    }
}

/// Webhook event payload sent to endpoints
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookEventPayload {
    /// Type of event (e.g., "transaction.created")
    pub event_type: String,
    /// ID of the related transaction
    pub transaction_id: Uuid,
    /// ID of the source account (if applicable)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_account_id: Option<Uuid>,
    /// ID of the destination account (if applicable)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination_account_id: Option<Uuid>,
    /// Transaction amount
    #[schema(value_type = f64, example = 100.50)]
    pub amount: Decimal,
    /// Transaction type
    pub transaction_type: String,
    /// When the event occurred
    pub timestamp: DateTime<Utc>,
}
