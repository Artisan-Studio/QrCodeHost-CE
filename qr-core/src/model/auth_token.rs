//! Single-use, expiring tokens for flows that start from an email link:
//! confirming an address and resetting a password.
//!
//! Only a hash of the secret is stored (`qr_web::token::hash_token`); the
//! secret itself exists in the emailed link and nowhere else.

use crate::ids::UserId;
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenPurpose {
    VerifyEmail,
    ResetPassword,
}

impl TokenPurpose {
    /// Stable storage value.
    pub fn as_str(self) -> &'static str {
        match self {
            TokenPurpose::VerifyEmail => "verify_email",
            TokenPurpose::ResetPassword => "reset_password",
        }
    }

    pub fn parse(s: &str) -> Option<TokenPurpose> {
        match s {
            "verify_email" => Some(TokenPurpose::VerifyEmail),
            "reset_password" => Some(TokenPurpose::ResetPassword),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAuthToken {
    pub user_id: UserId,
    pub purpose: TokenPurpose,
    /// Hex SHA-256 of the secret.
    pub token_hash: String,
    pub expires_at: DateTime<Utc>,
}
