//! Background worker for webhook delivery
//!
//! Polls for pending webhook events and delivers them with retry logic.

pub mod webhook;
