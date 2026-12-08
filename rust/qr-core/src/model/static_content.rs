//! STUB — to be replaced by the full port of the 14 PHP static builders.
//! Contract other crates may rely on:
//!   - `StaticContent` is serde (Serialize/Deserialize) with an internal tag
//!     `"type"`, so it round-trips as JSON for DB storage.
//!   - `content_type()` returns the stable discriminator string.
//!   - `payload()` returns the exact string encoded into the QR.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StaticContent {
    Text { text: String },
}

impl StaticContent {
    pub fn content_type(&self) -> &'static str {
        match self {
            StaticContent::Text { .. } => "text",
        }
    }

    pub fn payload(&self) -> String {
        match self {
            StaticContent::Text { text } => text.clone(),
        }
    }
}
