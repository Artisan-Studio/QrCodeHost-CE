//! Newtype identifiers. Internal primary keys are i64 (DB autoincrement,
//! identical in SQLite and Postgres); the public dynamic identifier is a
//! separate CSPRNG string (see `qrcode::Identifier`).

use serde::{Deserialize, Serialize};

macro_rules! id_newtype {
    ($name:ident) => {
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
        )]
        pub struct $name(pub i64);

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl From<i64> for $name {
            fn from(v: i64) -> Self {
                Self(v)
            }
        }
    };
}

id_newtype!(TenantId);
id_newtype!(UserId);
id_newtype!(QrcodeId);
id_newtype!(DomainId);
id_newtype!(ScanEventId);
