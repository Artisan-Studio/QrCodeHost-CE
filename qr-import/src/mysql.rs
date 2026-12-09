//! MySQL / MariaDB reader. Deliberately tiny: a handful of plain `SELECT`s,
//! run inside a read-only, consistent-snapshot transaction that is always
//! rolled back. Nothing is ever written to the source.

use crate::source::{RawDynamic, RawStatic, RawUser, SourceData, SourceReader};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use sqlx::mysql::MySqlPoolOptions;
use sqlx::{MySqlPool, Row};

pub struct MysqlSource {
    pool: MySqlPool,
    prefix: String,
}

/// Picks the table prefix from the list of table names in the schema.
///
/// A candidate is a table whose name ends in `users` AND whose prefix also
/// has `dynamic_qrcodes` and `static_qrcodes` next to it (so an unrelated
/// `wp_users` does not confuse the detection). Exactly one candidate is
/// required, otherwise the caller must pass `--prefix`.
pub fn detect_prefix(tables: &[String]) -> Result<String> {
    let has = |n: &str| tables.iter().any(|t| t == n);
    let mut found: Vec<&str> = tables
        .iter()
        .filter_map(|t| t.strip_suffix("users"))
        .filter(|p| has(&format!("{p}dynamic_qrcodes")) && has(&format!("{p}static_qrcodes")))
        .collect();
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [one] => Ok((*one).to_owned()),
        [] => bail!(
            "no PHP app tables found (looked for <prefix>users + <prefix>dynamic_qrcodes + <prefix>static_qrcodes); check the database in --mysql-url or pass --prefix"
        ),
        many => bail!(
            "several table prefixes look like the app ({}); pass --prefix",
            many.iter()
                .map(|p| format!("{p:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// A prefix is spliced into table names, so only plain identifier
/// characters are allowed.
pub fn check_prefix(p: &str) -> Result<()> {
    if p.len() > 40 || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("--prefix {p:?} may only contain letters, digits and '_'");
    }
    Ok(())
}

impl MysqlSource {
    /// `prefix = None` auto-detects it from `information_schema`.
    pub async fn connect(url: &str, prefix: Option<&str>) -> Result<Self> {
        // One connection only: the snapshot transaction lives on it.
        let pool = MySqlPoolOptions::new()
            .max_connections(1)
            .connect(url)
            .await
            .context("connecting to MySQL (check --mysql-url)")?;
        let prefix = match prefix {
            Some(p) => {
                check_prefix(p)?;
                p.to_owned()
            }
            None => {
                let rows = sqlx::query(
                    "SELECT CAST(table_name AS CHAR) AS t FROM information_schema.tables \
                     WHERE table_schema = DATABASE()",
                )
                .fetch_all(&pool)
                .await
                .context("listing tables to detect the prefix")?;
                let tables: Vec<String> = rows
                    .iter()
                    .map(|r| r.try_get::<String, _>("t"))
                    .collect::<std::result::Result<_, _>>()?;
                detect_prefix(&tables)?
            }
        };
        Ok(Self { pool, prefix })
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    async fn read(&self) -> Result<SourceData> {
        let p = &self.prefix;
        // The pool has ONE connection, so the session setting below applies to
        // the transaction that follows.
        sqlx::raw_sql("SET SESSION TRANSACTION READ ONLY")
            .execute(&self.pool)
            .await
            .context("could not make the MySQL session read-only")?;
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting a snapshot transaction")?;
        let conn = &mut *tx;
        let users = sqlx::query(&format!(
            "SELECT CAST(id AS SIGNED) AS id, \
                    CAST(username AS CHAR CHARACTER SET utf8mb4) AS username, \
                    CAST(password AS CHAR CHARACTER SET utf8mb4) AS password, \
                    CAST(`type` AS CHAR CHARACTER SET utf8mb4) AS user_type \
             FROM `{p}users` ORDER BY id"
        ))
        .fetch_all(&mut *conn)
        .await
        .with_context(|| format!("reading {p}users"))?;

        let dynamic = sqlx::query(&format!(
            "SELECT CAST(id AS SIGNED) AS id, CAST(id_owner AS SIGNED) AS id_owner, \
                    CAST(filename AS CHAR CHARACTER SET utf8mb4) AS filename, \
                    CAST(identifier AS CHAR CHARACTER SET utf8mb4) AS identifier, \
                    CAST(link AS CHAR CHARACTER SET utf8mb4) AS link, \
                    CAST(format AS CHAR CHARACTER SET utf8mb4) AS format, \
                    CAST(state AS CHAR CHARACTER SET utf8mb4) AS state, \
                    CAST(scan AS SIGNED) AS scan, \
                    CAST(created_at AS CHAR) AS created_at, CAST(updated_at AS CHAR) AS updated_at, \
                    CAST(created_by AS SIGNED) AS created_by \
             FROM `{p}dynamic_qrcodes` ORDER BY id"
        ))
        .fetch_all(&mut *conn)
        .await
        .with_context(|| format!("reading {p}dynamic_qrcodes"))?;

        let statics = sqlx::query(&format!(
            "SELECT CAST(id AS SIGNED) AS id, CAST(id_owner AS SIGNED) AS id_owner, \
                    CAST(filename AS CHAR CHARACTER SET utf8mb4) AS filename, \
                    CAST(`type` AS CHAR CHARACTER SET utf8mb4) AS kind, \
                    CAST(content AS CHAR CHARACTER SET utf8mb4) AS content, \
                    CAST(format AS CHAR CHARACTER SET utf8mb4) AS format, \
                    CAST(created_at AS CHAR) AS created_at, CAST(updated_at AS CHAR) AS updated_at, \
                    CAST(created_by AS SIGNED) AS created_by \
             FROM `{p}static_qrcodes` ORDER BY id"
        ))
        .fetch_all(&mut *conn)
        .await
        .with_context(|| format!("reading {p}static_qrcodes"))?;

        let data = SourceData {
            users: users
                .iter()
                .map(|r| {
                    Ok(RawUser {
                        id: r.try_get("id")?,
                        username: r
                            .try_get::<Option<String>, _>("username")?
                            .unwrap_or_default(),
                        password: r
                            .try_get::<Option<String>, _>("password")?
                            .unwrap_or_default(),
                        user_type: r.try_get("user_type")?,
                    })
                })
                .collect::<Result<_>>()?,
            dynamic: dynamic
                .iter()
                .map(|r| {
                    Ok(RawDynamic {
                        id: r.try_get("id")?,
                        id_owner: r.try_get("id_owner")?,
                        filename: r
                            .try_get::<Option<String>, _>("filename")?
                            .unwrap_or_default(),
                        identifier: r
                            .try_get::<Option<String>, _>("identifier")?
                            .unwrap_or_default(),
                        link: r.try_get::<Option<String>, _>("link")?.unwrap_or_default(),
                        format: r.try_get("format")?,
                        state: r.try_get("state")?,
                        scan: r.try_get("scan")?,
                        created_at: r.try_get("created_at")?,
                        updated_at: r.try_get("updated_at")?,
                        created_by: r.try_get("created_by")?,
                    })
                })
                .collect::<Result<_>>()?,
            statics: statics
                .iter()
                .map(|r| {
                    Ok(RawStatic {
                        id: r.try_get("id")?,
                        id_owner: r.try_get("id_owner")?,
                        filename: r
                            .try_get::<Option<String>, _>("filename")?
                            .unwrap_or_default(),
                        kind: r.try_get::<Option<String>, _>("kind")?.unwrap_or_default(),
                        content: r
                            .try_get::<Option<String>, _>("content")?
                            .unwrap_or_default(),
                        format: r.try_get("format")?,
                        created_at: r.try_get("created_at")?,
                        updated_at: r.try_get("updated_at")?,
                        created_by: r.try_get("created_by")?,
                    })
                })
                .collect::<Result<_>>()?,
        };
        // Nothing to commit: always roll back.
        let _ = tx.rollback().await;
        Ok(data)
    }
}

#[async_trait]
impl SourceReader for MysqlSource {
    async fn read_all(&self) -> Result<SourceData> {
        self.read().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn detects_single_prefix() {
        assert_eq!(
            detect_prefix(&t(&["qr_users", "qr_dynamic_qrcodes", "qr_static_qrcodes"])).unwrap(),
            "qr_"
        );
        assert_eq!(
            detect_prefix(&t(&["users", "dynamic_qrcodes", "static_qrcodes", "other"])).unwrap(),
            ""
        );
    }

    #[test]
    fn ignores_unrelated_users_tables() {
        assert_eq!(
            detect_prefix(&t(&[
                "wp_users",
                "qr_users",
                "qr_dynamic_qrcodes",
                "qr_static_qrcodes"
            ]))
            .unwrap(),
            "qr_"
        );
    }

    #[test]
    fn ambiguous_or_missing_needs_prefix() {
        let two = t(&[
            "a_users",
            "a_dynamic_qrcodes",
            "a_static_qrcodes",
            "b_users",
            "b_dynamic_qrcodes",
            "b_static_qrcodes",
        ]);
        assert!(detect_prefix(&two)
            .unwrap_err()
            .to_string()
            .contains("--prefix"));
        assert!(detect_prefix(&t(&["foo"])).is_err());
        assert!(detect_prefix(&t(&["qr_users"])).is_err());
    }

    #[test]
    fn prefix_is_restricted() {
        assert!(check_prefix("qr_").is_ok());
        assert!(check_prefix("").is_ok());
        assert!(check_prefix("a`b").is_err());
        assert!(check_prefix("a b").is_err());
    }
}
