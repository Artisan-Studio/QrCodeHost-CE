//! qr-core: domain types, repository/storage/renderer traits. No SQL, no
//! web framework, no I/O. Shared verbatim by CE and the hosted edition.

pub mod entitlements;
pub mod error;
pub mod ids;
pub mod mail;
pub mod model;
pub mod render;
pub mod repo;
pub mod scan;
pub mod storage;

#[cfg(feature = "test-support")]
pub mod test_support;

pub use entitlements::*;
pub use error::{Error, Result};
pub use ids::*;
pub use mail::{Email, Mailer};
pub use model::*;
pub use render::*;
pub use repo::*;
pub use scan::*;
pub use storage::*;
