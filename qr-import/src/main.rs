//! `qr-import`: one-time PHP (MySQL) -> Rust (SQLite) data importer.

use anyhow::{bail, Context};
use clap::Parser;
use qr_import::mysql::MysqlSource;
use qr_import::{open_target, run, RunOptions, TransformOptions};
use std::path::PathBuf;

/// Imports users, dynamic and static QR codes from the legacy PHP app's
/// MySQL database into a new qr-ce SQLite database. DRY RUN by default.
#[derive(Parser, Debug)]
#[command(name = "qr-import", version)]
struct Cli {
    /// Source MySQL/MariaDB URL, e.g. mysql://user:pass@host:3306/qrcode
    /// (use a read-only account; it is only ever read from).
    #[arg(long, env = "QR_IMPORT_MYSQL_URL", hide_env_values = true)]
    mysql_url: String,
    /// Table prefix of the PHP app (DATABASE_PREFIX). Auto-detected when
    /// exactly one prefix looks like the app; pass "" for no prefix.
    #[arg(long)]
    prefix: Option<String>,
    /// Target SQLite database (the file is created and migrated if needed).
    #[arg(long, default_value = "sqlite://./data/qrcode.db")]
    sqlite_url: String,
    /// IANA zone of the PHP server the DATETIMEs were written in.
    #[arg(long, default_value = "UTC")]
    source_tz: chrono_tz::Tz,
    /// Actually write. Without it everything is computed, reported and
    /// rolled back.
    #[arg(long)]
    commit: bool,
    /// Fail (and write nothing) if any row would be skipped.
    #[arg(long)]
    strict: bool,
    /// Skip static codes whose payload cannot be recovered (vcard, event)
    /// instead of importing them as plain text.
    #[arg(long)]
    skip_degraded: bool,
    /// Write source-id -> new-id mappings (and original static types) here.
    #[arg(long, value_name = "FILE")]
    map_out: Option<PathBuf>,
    /// Also write the full report as JSON.
    #[arg(long, value_name = "FILE")]
    report_json: Option<PathBuf>,
}

#[tokio::main]
async fn main() {
    if let Err(e) = real_main().await {
        // `{:#}` = the whole cause chain on one line, no backtrace noise.
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn real_main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    let source = MysqlSource::connect(&cli.mysql_url, cli.prefix.as_deref()).await?;
    // Held until the end so a dry-run scratch directory outlives the run.
    let plan = qr_import::plan_target(&cli.sqlite_url, cli.commit)?;
    let target = open_target(&plan.url).await?;
    let have = target.target_contents().await?;
    if !have.is_empty() {
        bail!(
            "refusing to import: the target database already has {} user(s) and {} QR code(s). \
             Import into a fresh database file (remove it or choose another --sqlite-url).",
            have.users,
            have.qrcodes
        );
    }

    eprintln!("source table prefix: {:?}", source.prefix());

    let opts = RunOptions {
        transform: TransformOptions {
            source_tz: cli.source_tz,
            strict: cli.strict,
            skip_degraded: cli.skip_degraded,
            ..TransformOptions::default()
        },
        commit: cli.commit,
    };
    let result = run(&source, &target, &opts).await?;
    println!("{}", result.report.to_text());

    if let Some(p) = &cli.report_json {
        std::fs::write(p, serde_json::to_string_pretty(&result.report)?)
            .with_context(|| format!("writing {}", p.display()))?;
    }
    if let Some(p) = &cli.map_out {
        std::fs::write(p, serde_json::to_string_pretty(&result.map)?)
            .with_context(|| format!("writing {}", p.display()))?;
    }
    if result.aborted_by_strict {
        bail!("--strict: nothing was imported");
    }
    if cli.commit {
        println!("Done: the data is now in {}.", cli.sqlite_url);
    } else {
        println!("Dry run only. Re-run with --commit to write the data.");
    }
    Ok(())
}
