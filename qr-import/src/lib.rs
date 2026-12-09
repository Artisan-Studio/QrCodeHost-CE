//! # qr-import
//!
//! One-time importer from the legacy PHP app (MySQL) into the Rust app's
//! SQLite database.
//!
//! * [`source`]: `SourceReader` trait + raw row structs, in-memory fake.
//! * [`mysql`]: the MySQL implementation (the only place MySQL is used).
//! * [`transform`]: pure decisions: raw rows -> `ImportBatch` + [`Report`].
//! * [`static_payload`]: rebuilding static QR payloads (PHP never stored them).
//! * `qr_db_sqlite::import`: the SQL that writes the rows (one transaction).
//!
//! [`run`] ties them together; `main.rs` is a thin CLI over it.

pub mod html;
pub mod mysql;
pub mod report;
pub mod source;
pub mod static_payload;
pub mod transform;

use anyhow::{bail, Context, Result};
use qr_db_sqlite::import::{ImportBatch, ImportOutcome, SourceTable};
use qr_db_sqlite::SqliteBackend;
use serde::Serialize;

pub use report::{Report, Severity};
pub use source::{MemorySource, SourceData, SourceReader};
pub use transform::{transform, TransformOptions};

/// Opens the target SQLite database (creating the file and its directory)
/// and applies the same migrations `qr-ce` applies (core schema + every CE
/// module). Idempotent.
pub async fn open_target(url: &str) -> Result<SqliteBackend> {
    if let Some(parent) = qr_ce::sqlite_path(url)
        .as_deref()
        .and_then(std::path::Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    let backend = SqliteBackend::connect(url)
        .await
        .context("opening the target SQLite database")?;
    qr_ce::migrate(&backend, &qr_ce::modules()).await?;
    Ok(backend)
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub transform: TransformOptions,
    pub commit: bool,
}

#[derive(Debug, Serialize)]
pub struct MapUser {
    pub source_id: i64,
    pub new_id: i64,
    pub username: String,
}

#[derive(Debug, Serialize)]
pub struct MapQrcode {
    /// `dynamic` or `static` (separate id spaces in the PHP app).
    pub source_table: &'static str,
    pub source_id: i64,
    pub new_id: i64,
    /// Dynamic only: the preserved identifier.
    pub identifier: Option<String>,
    /// Static only: the original PHP type (`wifi`, `vcard`, ...).
    pub original_type: Option<String>,
    /// Static only: `exact` | `reconstructed` | `degraded`.
    pub payload_fidelity: Option<static_payload::Fidelity>,
}

/// Old id -> new id. For a dry run the new ids are provisional.
#[derive(Debug, Default, Serialize)]
pub struct IdMap {
    pub dry_run: bool,
    pub users: Vec<MapUser>,
    pub qrcodes: Vec<MapQrcode>,
}

#[derive(Debug)]
pub struct RunResult {
    pub report: Report,
    pub batch: ImportBatch,
    /// `None` when `--strict` stopped the run before writing.
    pub outcome: Option<ImportOutcome>,
    pub map: IdMap,
    pub aborted_by_strict: bool,
}

/// Read -> transform -> write (one transaction, rolled back unless
/// `opts.commit`). The target must be migrated and empty.
pub async fn run(
    source: &dyn SourceReader,
    target: &SqliteBackend,
    opts: &RunOptions,
) -> Result<RunResult> {
    let have = target.target_contents().await?;
    if !have.is_empty() {
        bail!(
            "refusing to import: the target database already has {} user(s) and {} QR code(s)",
            have.users,
            have.qrcodes
        );
    }
    let data = source
        .read_all()
        .await
        .context("reading the source database")?;
    let (batch, mut report) = transform(&data, &opts.transform);
    report.dry_run = !opts.commit;

    if report.strict_violation() {
        return Ok(RunResult {
            report,
            batch,
            outcome: None,
            map: IdMap {
                dry_run: !opts.commit,
                ..IdMap::default()
            },
            aborted_by_strict: true,
        });
    }

    let outcome = target
        .import_batch(&batch, opts.commit)
        .await
        .context("writing the target database (rolled back)")?;
    report.committed = outcome.committed;
    let map = build_map(&batch, &report, &outcome);
    Ok(RunResult {
        report,
        batch,
        outcome: Some(outcome),
        map,
        aborted_by_strict: false,
    })
}

fn build_map(batch: &ImportBatch, report: &Report, outcome: &ImportOutcome) -> IdMap {
    let names: std::collections::HashMap<i64, &str> = batch
        .users
        .iter()
        .map(|u| (u.source_id, u.username.as_str()))
        .collect();
    let statics: std::collections::HashMap<i64, &report::StaticInfo> = report
        .static_codes
        .iter()
        .map(|s| (s.source_id, s))
        .collect();
    let idents: std::collections::HashMap<i64, String> = batch
        .qrcodes
        .iter()
        .filter_map(|q| match &q.kind {
            qr_core::QrKind::Dynamic(d) => Some((q.source_id, d.identifier.0.clone())),
            qr_core::QrKind::Static(_) => None,
        })
        .collect();
    IdMap {
        dry_run: !outcome.committed,
        users: outcome
            .user_ids
            .iter()
            .map(|(s, n)| MapUser {
                source_id: *s,
                new_id: n.0,
                username: names.get(s).copied().unwrap_or_default().to_owned(),
            })
            .collect(),
        qrcodes: outcome
            .qrcode_ids
            .iter()
            .map(|(t, s, n)| {
                let st = (*t == SourceTable::Static)
                    .then(|| statics.get(s))
                    .flatten();
                MapQrcode {
                    source_table: t.as_str(),
                    source_id: *s,
                    new_id: n.0,
                    identifier: (*t == SourceTable::Dynamic)
                        .then(|| idents.get(s).cloned())
                        .flatten(),
                    original_type: st.map(|i| i.original_type.clone()),
                    payload_fidelity: st.map(|i| i.fidelity),
                }
            })
            .collect(),
    }
}

/// Where a run opens its target. A dry run against a database file that does
/// not exist yet works in a throwaway directory instead, so it leaves nothing
/// behind (opening the real path would create and migrate an empty database).
/// A dry run against an existing file, or any `--commit`, uses the real path.
/// The scratch directory is removed when this value is dropped.
#[derive(Debug)]
pub struct TargetPlan {
    pub url: String,
    scratch: Option<std::path::PathBuf>,
}

impl TargetPlan {
    pub fn is_scratch(&self) -> bool {
        self.scratch.is_some()
    }
}

impl Drop for TargetPlan {
    fn drop(&mut self) {
        if let Some(dir) = &self.scratch {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

pub fn plan_target(url: &str, commit: bool) -> std::io::Result<TargetPlan> {
    let real = TargetPlan {
        url: url.to_owned(),
        scratch: None,
    };
    if commit {
        return Ok(real);
    }
    match qr_ce::sqlite_path(url) {
        Some(path) if !path.exists() => {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir()
                .join(format!("qr-import-dryrun-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir)?;
            Ok(TargetPlan {
                url: format!("sqlite://{}", dir.join("dryrun.db").display()),
                scratch: Some(dir),
            })
        }
        _ => Ok(real),
    }
}

#[cfg(test)]
mod target_plan_tests {
    use super::*;

    #[test]
    fn dry_run_to_a_new_path_uses_scratch_and_leaves_nothing() {
        let d = tempfile::tempdir().unwrap();
        let wanted = d.path().join("new.db");
        let url = format!("sqlite://{}", wanted.display());

        let scratch_dir;
        {
            let plan = plan_target(&url, false).unwrap();
            assert!(plan.is_scratch());
            assert_ne!(plan.url, url);
            scratch_dir = qr_ce::sqlite_path(&plan.url)
                .unwrap()
                .parent()
                .unwrap()
                .to_owned();
            assert!(scratch_dir.exists());
        }
        assert!(!scratch_dir.exists(), "scratch dir removed on drop");
        assert!(!wanted.exists(), "the real path was never created");
    }

    #[test]
    fn commit_and_existing_files_use_the_real_path() {
        let d = tempfile::tempdir().unwrap();
        let wanted = d.path().join("x.db");
        let url = format!("sqlite://{}", wanted.display());
        let p = plan_target(&url, true).unwrap();
        assert!(!p.is_scratch());
        assert_eq!(p.url, url);

        std::fs::write(&wanted, b"").unwrap();
        let p = plan_target(&url, false).unwrap();
        assert!(!p.is_scratch(), "an existing target is inspected in place");
    }
}
