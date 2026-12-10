//! The `Module` trait and the data a module contributes (nav, migrations).
//! See docs/architecture/module-system.md and writing-a-module.md.

use crate::state::AppState;
use axum::Router;
use qr_core::Role;

/// One navigation link (sidebar item or top-bar link).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavEntry {
    pub label: String,
    /// Absolute path, e.g. `/qrcodes/dynamic`. Active when the current
    /// path equals it or is below it (`/` matches only itself).
    pub href: String,
    /// Font Awesome classes. `"fa-qrcode"` is rendered as `fas fa-qrcode`;
    /// a value containing a space (`"far fa-circle"`) is used verbatim.
    pub icon: Option<String>,
    /// Sort key (ascending); ties broken by module name, then label.
    pub order: i32,
    /// Hidden unless the actor's role is at least this (Super > Admin > Member).
    pub required_role: Option<Role>,
    /// Group `(label, icon)`: a collapsible tree in the sidebar, a dropdown in
    /// the top bar. Entries sharing a group label are rendered together, at
    /// the position of the first.
    pub group: Option<(String, String)>,
    /// Small pill next to the label (e.g. `"Pro"`), in both layouts.
    pub badge: Option<String>,
    /// In the top-bar layout, list this entry in the user menu (right-hand
    /// dropdown) instead of the bar. The sidebar layout ignores it.
    pub user_menu: bool,
}

impl NavEntry {
    pub fn new(label: impl Into<String>, href: impl Into<String>) -> Self {
        NavEntry {
            label: label.into(),
            href: href.into(),
            icon: None,
            order: 100,
            required_role: None,
            group: None,
            badge: None,
            user_menu: false,
        }
    }
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }
    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }
    pub fn group(mut self, label: impl Into<String>, icon: impl Into<String>) -> Self {
        self.group = Some((label.into(), icon.into()));
        self
    }
    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }
    pub fn in_user_menu(mut self) -> Self {
        self.user_menu = true;
        self
    }
    pub fn required_role(mut self, role: Role) -> Self {
        self.required_role = Some(role);
        self
    }
}

/// Does `actor` satisfy `required`? Super > Admin > Member.
pub fn role_satisfies(actor: Role, required: Role) -> bool {
    actor.at_least(required)
}

/// One embedded SQL migration. `version` sorts lexicographically within a
/// module; use zero-padded names like `"0001_init"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migration {
    pub version: &'static str,
    pub sql: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
}

#[derive(Debug, Clone, Copy)]
pub struct Migrations {
    pub sqlite: &'static [Migration],
    pub postgres: &'static [Migration],
}

impl Migrations {
    pub const fn none() -> Self {
        Migrations {
            sqlite: &[],
            postgres: &[],
        }
    }
    pub fn for_backend(&self, backend: Backend) -> &'static [Migration] {
        match backend {
            Backend::Sqlite => self.sqlite,
            Backend::Postgres => self.postgres,
        }
    }
}

/// A compile-time feature slice composed into the binary.
pub trait Module: Send + Sync {
    /// Stable short name; used for logging, nav ordering, migration ownership.
    fn name(&self) -> &'static str;

    /// Authenticated routes. The composer wraps these with
    /// session-load -> TenantContext -> CSRF; an unauthenticated request
    /// never reaches a handler. Handlers extract `AuthContext` /
    /// `PageContext` and can rely on them being present.
    fn routes(&self) -> Router<AppState>;

    /// Public routes (login, resolver, ...). NO auth/CSRF stack. A public
    /// handler must not trust cookies; use `session::authenticate` itself
    /// if it needs to know whether someone is logged in.
    fn public_routes(&self) -> Router<AppState> {
        Router::new()
    }

    fn nav(&self) -> Vec<NavEntry> {
        Vec::new()
    }

    fn migrations(&self) -> Migrations {
        Migrations::none()
    }

    /// Names of modules that must be composed **before** this one (their
    /// tables, nav groups or services are assumed). Checked by
    /// [`crate::compose::validate`]; also fixes migration order.
    fn depends_on(&self) -> &'static [&'static str] {
        &[]
    }

    /// Boot-time sanity check against the wired state, e.g. "the service I
    /// need is registered in `state.ext`". An `Err` aborts startup with the
    /// message.
    fn startup_check(&self, _state: &AppState) -> Result<(), String> {
        Ok(())
    }
}

/// One migration with the module that owns it, in application order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedMigration {
    pub module: &'static str,
    pub version: &'static str,
    pub sql: &'static str,
}

impl PlannedMigration {
    /// Stable identifier to record in a bookkeeping table: `module:version`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.module, self.version)
    }
    /// SHA-256 hex of the SQL text, for drift detection.
    pub fn checksum(&self) -> String {
        crate::token::sha256_hex(self.sql.as_bytes())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("module `{module}` declares migration version `{version}` twice")]
    DuplicateVersion {
        module: &'static str,
        version: &'static str,
    },
}

/// Computes the deterministic migration order. Applying them (bookkeeping
/// table, transactions) is the binary's job via the backend crate, which
/// keeps qr-web free of sqlx.
pub struct MigrationRunner;

impl MigrationRunner {
    /// Composition-list order of modules, then ascending version within
    /// each module. Errors on duplicate versions inside one module.
    pub fn plan(
        modules: &[Box<dyn Module>],
        backend: Backend,
    ) -> Result<Vec<PlannedMigration>, MigrationError> {
        let mut out = Vec::new();
        for m in modules {
            let mut set: Vec<Migration> = m.migrations().for_backend(backend).to_vec();
            set.sort_by_key(|x| x.version);
            for w in set.windows(2) {
                if w[0].version == w[1].version {
                    return Err(MigrationError::DuplicateVersion {
                        module: m.name(),
                        version: w[0].version,
                    });
                }
            }
            out.extend(set.into_iter().map(|x| PlannedMigration {
                module: m.name(),
                version: x.version,
                sql: x.sql,
            }));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct M(&'static str, Migrations);
    impl Module for M {
        fn name(&self) -> &'static str {
            self.0
        }
        fn routes(&self) -> Router<AppState> {
            Router::new()
        }
        fn migrations(&self) -> Migrations {
            self.1
        }
    }

    const A: &[Migration] = &[
        Migration {
            version: "0002_b",
            sql: "B",
        },
        Migration {
            version: "0001_a",
            sql: "A",
        },
    ];
    const PG: &[Migration] = &[Migration {
        version: "0001_pg",
        sql: "P",
    }];
    const DUP: &[Migration] = &[
        Migration {
            version: "0001",
            sql: "x",
        },
        Migration {
            version: "0001",
            sql: "y",
        },
    ];

    #[test]
    fn plan_orders_by_module_then_version_per_backend() {
        let mods: Vec<Box<dyn Module>> = vec![
            Box::new(M(
                "first",
                Migrations {
                    sqlite: A,
                    postgres: PG,
                },
            )),
            Box::new(M(
                "second",
                Migrations {
                    sqlite: PG,
                    postgres: &[],
                },
            )),
            Box::new(M("none", Migrations::none())),
        ];
        let ids: Vec<String> = MigrationRunner::plan(&mods, Backend::Sqlite)
            .unwrap()
            .iter()
            .map(|m| m.id())
            .collect();
        assert_eq!(ids, ["first:0001_a", "first:0002_b", "second:0001_pg"]);
        let pg = MigrationRunner::plan(&mods, Backend::Postgres).unwrap();
        assert_eq!(pg.len(), 1);
        assert_eq!(pg[0].checksum().len(), 64);
    }

    #[test]
    fn duplicate_versions_rejected() {
        let mods: Vec<Box<dyn Module>> = vec![Box::new(M(
            "d",
            Migrations {
                sqlite: DUP,
                postgres: &[],
            },
        ))];
        assert!(matches!(
            MigrationRunner::plan(&mods, Backend::Sqlite),
            Err(MigrationError::DuplicateVersion { .. })
        ));
    }

    #[test]
    fn role_hierarchy() {
        assert!(role_satisfies(Role::Super, Role::Admin));
        assert!(role_satisfies(Role::Admin, Role::Admin));
        assert!(!role_satisfies(Role::Member, Role::Admin));
    }
}
