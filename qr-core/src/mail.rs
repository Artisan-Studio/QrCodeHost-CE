//! Outgoing email: a core seam. Signup verification, password reset and
//! (hosted) lapse notices go through it. CE ships no sender: features that
//! need one stay off until one is configured. The hosted edition supplies a
//! provider-backed implementation from the private repo.

use crate::Result;
use async_trait::async_trait;

/// One message. `text` is always sent; `html`, when present, is the
/// alternative part. Callers build both from escaped templates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Email {
    pub to: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

#[async_trait]
pub trait Mailer: Send + Sync {
    /// Hand the message to the transport. `Err` means it was not accepted;
    /// delivery itself is not guaranteed.
    async fn send(&self, email: &Email) -> Result<()>;
}
