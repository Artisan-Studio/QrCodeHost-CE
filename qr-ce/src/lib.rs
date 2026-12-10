//! # qr-ce
//!
//! The Community Edition binary's library half: everything `main` does,
//! split into testable pieces.
//!
//! ## Startup order
//!
//! 1. [`Env::from_env`]: `DATABASE_URL`, `BIND_ADDR`, `DATA_DIR`
//!    (+ `qr_web::Config::from_env` for the rest).
//! 2. create the data directory (and the sqlite file's parent directory),
//!    connect [`SqliteBackend`].
//! 3. [`migrate`]: ONE ordered list applied through
//!    `qr_db_sqlite::run_migrations`:
//!    * the backend's own core schema (`qr_db_sqlite::migrations()`, e.g.
//!      `0001_init`: tenants, users, sessions, remember tokens, ...) FIRST,
//!      recorded under its plain version;
//!    * then every module's SQLite migrations in composition-list order, as
//!      planned by `MigrationRunner::plan`, recorded as `module:version`.
//!
//!    `SqliteBackend::migrate()` is deliberately NOT called as well: it only
//!    runs the core list, which is already part of ours, and the
//!    `_qr_migrations` bookkeeping makes either order idempotent, so the core
//!    schema can never be applied twice.
//! 4. [`bootstrap`]: ensure the default tenant, seed the first Super user.
//! 5. [`build_app`]: wire `AppState` and compose the modules.

pub mod assets;
pub mod legacy;

use anyhow::Context;
use axum::Router;
use legacy::LegacyPhpModule;
use qr_core::{AllowAll, Role, TenantContext, UserId};
use qr_db_sqlite::SqliteBackend;
use qr_mod_auth::AuthModule;
use qr_mod_dashboard::DashboardModule;
use qr_mod_qrcodes::QrcodesModule;
use qr_mod_users::UsersModule;
use qr_render::QrCodeRenderer;
use qr_storage_fs::FsArtifactStorage;
use qr_web::{AppState, Backend, Config, MigrationRunner, Module};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Settings owned by the binary (everything else lives in `qr_web::Config`).
#[derive(Debug, Clone)]
pub struct Env {
    pub database_url: String,
    pub bind_addr: SocketAddr,
    pub data_dir: PathBuf,
}

impl Env {
    pub fn from_env() -> anyhow::Result<Env> {
        Env::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> anyhow::Result<Env> {
        let get = |k: &str| get(k).filter(|v| !v.trim().is_empty());
        let bind = get("BIND_ADDR").unwrap_or_else(|| "0.0.0.0:8080".into());
        Ok(Env {
            database_url: get("DATABASE_URL").unwrap_or_else(|| "sqlite://./data/qrcode.db".into()),
            bind_addr: bind.trim().parse().with_context(|| {
                format!("BIND_ADDR {bind:?} is not a socket address like 0.0.0.0:8080")
            })?,
            data_dir: get("DATA_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| "./data".into()),
        })
    }

    /// Where rendered artifacts are cached.
    pub fn cache_dir(&self) -> PathBuf {
        self.data_dir.join("cache")
    }
}

/// The modules CE composes, in order (this order drives migrations and nav
/// tie-breaks).
#[allow(clippy::default_constructed_unit_structs)] // modules may gain fields; always construct via Default
pub fn modules() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(AuthModule::default()),
        Box::new(DashboardModule::default()),
        Box::new(QrcodesModule::default()),
        Box::new(UsersModule::default()),
        // Keeps old `*.php` page links working after a migration (GET only).
        Box::new(LegacyPhpModule::default()),
    ]
}

/// Filesystem path of a sqlite URL (`sqlite://x`, `sqlite:x`, bare path);
/// `None` for in-memory databases.
pub fn sqlite_path(url: &str) -> Option<PathBuf> {
    let p = url
        .strip_prefix("sqlite://")
        .or_else(|| url.strip_prefix("sqlite:"))
        .unwrap_or(url);
    let p = p.split('?').next().unwrap_or(p);
    if p.is_empty() || p.contains(":memory:") {
        None
    } else {
        Some(PathBuf::from(p))
    }
}

/// Create `data_dir` and the database file's parent directory, and check
/// that this process can actually write there. The check exists because the
/// common container failure (a bind-mounted host directory owned by another
/// user) otherwise surfaces as SQLite's `unable to open database file`.
pub fn prepare_dirs(env: &Env) -> anyhow::Result<()> {
    std::fs::create_dir_all(&env.data_dir)
        .with_context(|| format!("creating DATA_DIR {}", env.data_dir.display()))?;
    ensure_writable(&env.data_dir)?;
    if let Some(db) = sqlite_path(&env.database_url) {
        if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating database directory {}", parent.display()))?;
            ensure_writable(parent)?;
        }
        // A database file copied in by another user (e.g. produced by
        // `qr-import` as root) can sit in a writable directory yet be read-only.
        if db.exists() {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&db)
                .map_err(|e| not_writable(&db, &e))?;
        }
    }
    Ok(())
}

fn not_writable(path: &Path, err: &std::io::Error) -> anyhow::Error {
    anyhow::anyhow!(
        "{} is not writable by this process ({err}). If this is a bind-mounted \
         host directory or a database file copied in from elsewhere, give the \
         user that runs qr-ce write access to it. The official image runs as \
         uid/gid 10001, so on the host: chown -R 10001:10001 <that path>",
        path.display()
    )
}

/// Prove `dir` is writable by creating and removing a probe file.
fn ensure_writable(dir: &Path) -> anyhow::Result<()> {
    let probe = dir.join(format!(".qr-write-test-{}", std::process::id()));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| not_writable(dir, &e))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// Apply the core schema, then every module's SQLite migrations (see the
/// crate docs for the ordering). Idempotent.
pub async fn migrate(backend: &SqliteBackend, modules: &[Box<dyn Module>]) -> anyhow::Result<()> {
    let plan = MigrationRunner::plan(modules, Backend::Sqlite)?;
    let mut all: Vec<(String, &'static str)> = qr_db_sqlite::migrations()
        .iter()
        .map(|(v, sql)| ((*v).to_owned(), *sql))
        .collect();
    all.extend(plan.iter().map(|m| (m.id(), m.sql)));
    let refs: Vec<(&str, &str)> = all.iter().map(|(v, s)| (v.as_str(), *s)).collect();
    qr_db_sqlite::run_migrations(backend.pool(), &refs)
        .await
        .context("applying migrations")?;
    tracing::info!(
        core = qr_db_sqlite::migrations().len(),
        modules = plan.len(),
        "migrations up to date"
    );
    Ok(())
}

/// Build the router for `backend`. `cache_dir` is where rendered artifacts
/// are cached (created lazily). The database must already be migrated.
pub async fn build_app(
    config: Config,
    backend: SqliteBackend,
    cache_dir: impl Into<PathBuf>,
) -> Router {
    let state = app_state(config, backend, cache_dir);
    qr_web::build(modules(), state).await
}

/// The wired `AppState` (SQLite repositories, QR renderer, fs cache).
pub fn app_state(
    config: Config,
    backend: SqliteBackend,
    cache_dir: impl Into<PathBuf>,
) -> AppState {
    let b = Arc::new(backend);
    AppState {
        tenants: b.clone(),
        users: b.clone(),
        sessions: b.clone(),
        remember: b.clone(),
        tokens: b.clone(),
        qrcodes: b.clone(),
        domains: b.clone(),
        resolver: b,
        renderer: Arc::new(QrCodeRenderer::new()),
        artifacts: Arc::new(FsArtifactStorage::new(cache_dir)),
        config: Arc::new(config),
        entitlements: Arc::new(AllowAll),
        mailer: None,
        geo: None,
        ext: Default::default(),
    }
}

/// The SMTP mailer configured by `SMTP_HOST` / `MAIL_FROM` / ..., or `None`
/// when `SMTP_HOST` is unset (features that need mail stay off). Errors on a
/// half-configured or invalid setup so a typo fails startup loudly. The
/// password is never logged.
pub fn mailer_from_lookup(
    get: impl Fn(&str) -> Option<String>,
) -> anyhow::Result<Option<Arc<dyn qr_core::mail::Mailer>>> {
    let Some(cfg) = qr_mail_smtp::SmtpConfig::from_lookup(get).context("SMTP configuration")?
    else {
        return Ok(None);
    };
    let mailer = qr_mail_smtp::SmtpMailer::new(&cfg).context("SMTP configuration")?;
    tracing::info!(
        host = %cfg.host,
        port = cfg.port,
        tls = ?cfg.tls,
        auth = cfg.username.is_some(),
        from = %cfg.from,
        "outgoing mail enabled (SMTP)"
    );
    Ok(Some(Arc::new(mailer)))
}

/// Ensure the default tenant exists and a Super user is available.
///
/// If the tenant already has a Super user nothing is seeded (the
/// `ADMIN_*` variables only matter on first run). Otherwise the user comes
/// from `ADMIN_USERNAME` / `ADMIN_PASSWORD`; when those are missing a clear
/// warning is logged. There is no default password.
pub async fn bootstrap(state: &AppState) -> anyhow::Result<()> {
    let tenant = state
        .tenants
        .ensure_default()
        .await
        .context("ensuring default tenant")?;
    let ctx = TenantContext {
        tenant_id: tenant.id,
        actor: UserId(0),
        role: Role::Super,
    };
    let has_super = state
        .users
        .list_all(&ctx)
        .await
        .context("listing users")?
        .iter()
        .any(|u| u.role == Role::Super);
    if has_super {
        tracing::debug!("a super user already exists; ADMIN_USERNAME/ADMIN_PASSWORD ignored");
        return Ok(());
    }
    match qr_mod_auth::seed_super_user_from_env(state).await {
        Ok(Some(u)) => {
            tracing::info!(username = %u.username, "created the first super user from ADMIN_USERNAME/ADMIN_PASSWORD")
        }
        Ok(None) => tracing::warn!(
            "NO SUPER USER EXISTS and nobody can log in. Set ADMIN_USERNAME and ADMIN_PASSWORD \
             in the environment and restart; the account is created on startup when the instance \
             has no super user (the variables are ignored once one exists)."
        ),
        Err(e) => return Err(anyhow::Error::new(e).context("seeding the super user")),
    }
    Ok(())
}

/// Periodic purge of expired sessions and emailed-link tokens. Abort the handle to stop it.
pub fn spawn_session_purge(state: &AppState, every: Duration) -> tokio::task::JoinHandle<()> {
    let sessions = state.sessions.clone();
    let tokens = state.tokens.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        // The first tick fires immediately: purge once at startup too.
        loop {
            tick.tick().await;
            match sessions.purge_expired(chrono::Utc::now()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(purged = n, "purged expired sessions"),
                Err(e) => tracing::warn!(error = %e, "session purge failed"),
            }
            match tokens.purge_expired_tokens(chrono::Utc::now()).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(purged = n, "purged expired auth tokens"),
                Err(e) => tracing::warn!(error = %e, "auth token purge failed"),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_defaults_and_overrides() {
        let e = Env::from_lookup(|_| None).unwrap();
        assert_eq!(e.database_url, "sqlite://./data/qrcode.db");
        assert_eq!(e.bind_addr.to_string(), "0.0.0.0:8080");
        assert_eq!(e.cache_dir(), PathBuf::from("./data/cache"));
        let e = Env::from_lookup(|k| match k {
            "BIND_ADDR" => Some("127.0.0.1:9".into()),
            "DATA_DIR" => Some("/d".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(e.bind_addr.port(), 9);
        assert_eq!(e.cache_dir(), PathBuf::from("/d/cache"));
        assert!(Env::from_lookup(|k| (k == "BIND_ADDR").then(|| "nope".into())).is_err());
    }

    #[test]
    fn mailer_is_off_without_smtp_host_and_validated_with_it() {
        assert!(mailer_from_lookup(|_| None).unwrap().is_none());
        let ok = |k: &str| match k {
            "SMTP_HOST" => Some("localhost".to_owned()),
            "MAIL_FROM" => Some("QR <n@example.com>".to_owned()),
            _ => None,
        };
        assert!(mailer_from_lookup(ok).unwrap().is_some());
        let no_from = |k: &str| (k == "SMTP_HOST").then(|| "localhost".to_owned());
        assert!(mailer_from_lookup(no_from).is_err());
    }

    #[test]
    fn writable_check_passes_and_cleans_up_and_explains_failures() {
        let d = tempfile::tempdir().unwrap();
        ensure_writable(d.path()).unwrap();
        assert_eq!(
            std::fs::read_dir(d.path()).unwrap().count(),
            0,
            "probe removed"
        );

        // (Permission bits cannot be used here: tests may run as root.)
        let err = ensure_writable(&d.path().join("missing"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not writable"), "{err}");
        assert!(err.contains("chown -R 10001:10001"), "{err}");
    }

    #[test]
    fn sqlite_paths() {
        assert_eq!(
            sqlite_path("sqlite://./data/a.db"),
            Some("./data/a.db".into())
        );
        assert_eq!(sqlite_path("sqlite:a.db?mode=rwc"), Some("a.db".into()));
        assert_eq!(sqlite_path("/x/a.db"), Some("/x/a.db".into()));
        assert_eq!(sqlite_path("sqlite::memory:"), None);
    }
}
