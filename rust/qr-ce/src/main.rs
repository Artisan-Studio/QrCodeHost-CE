//! Community Edition server. See `qr_ce` (lib) and README.md.

use anyhow::Context;
use qr_ce::{app_state, bootstrap, migrate, modules, prepare_dirs, spawn_session_purge, Env};
use qr_db_sqlite::SqliteBackend;
use qr_web::Config;
use std::net::SocketAddr;
use std::time::Duration;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info")),
        )
        .init();

    let env = Env::from_env()?;
    let config = Config::from_env();
    prepare_dirs(&env)?;
    if !config.asset_dir.join("dist").is_dir() {
        tracing::warn!(
            asset_dir = %config.asset_dir.display(),
            "ASSET_DIR has no dist/ directory: pages will render unstyled. Point ASSET_DIR at qr-ce/assets."
        );
    } else if !config.asset_dir.join("dist/js/htmx.min.js").is_file()
        && config.htmx_src == "/dist/js/htmx.min.js"
    {
        tracing::warn!(
            "assets/dist/js/htmx.min.js is missing: HTMX-enhanced interactions will not work"
        );
    }

    let backend = SqliteBackend::connect(&env.database_url)
        .await
        .context("connecting to the database")?;
    let mods = modules();
    migrate(&backend, &mods).await?;
    drop(mods);

    let state = app_state(config, backend, env.cache_dir());
    bootstrap(&state).await?;
    let purge = spawn_session_purge(&state, Duration::from_secs(3600));

    let app = qr_web::build(modules(), state).await;
    let listener = tokio::net::TcpListener::bind(env.bind_addr)
        .await
        .with_context(|| format!("binding {}", env.bind_addr))?;
    tracing::info!(addr = %listener.local_addr()?, data_dir = %env.data_dir.display(), "qr-ce listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("server error")?;
    purge.abort();
    tracing::info!("shut down cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutdown signal received");
}
