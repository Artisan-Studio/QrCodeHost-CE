# qr-import

One-time importer: legacy PHP app (MySQL/MariaDB) -> Rust CE (SQLite).

```sh
# 1. dry run (default): reads MySQL read-only, writes nothing, prints the report
qr-import --mysql-url mysql://ro:pw@host/qrcode --sqlite-url sqlite://./data/qrcode.db \
          --source-tz Europe/Berlin
# 2. commit
qr-import ... --commit --map-out map.json --report-json report.json
```

Options: `--prefix`, `--source-tz`, `--commit`, `--strict`, `--skip-degraded`,
`--map-out`, `--report-json`. The target database must have no users or QR
codes. Full guide, semantics and limitations:
[`docs/migration/php-importer.md`](../../docs/migration/php-importer.md).

Layout: `source.rs` (`SourceReader` + in-memory fake), `mysql.rs` (the only
MySQL code in the workspace), `transform.rs` (pure decisions, most tests),
`static_payload.rs` (static payload recovery), `report.rs`; the SQL that writes
the target is `qr-db-sqlite/src/import.rs`.

Tests: `cargo test -p qr-import --features qr-core/test-support`. The MySQL
reader test runs only when `QR_IMPORT_TEST_MYSQL_URL` points at a database
loaded with `tests/fixtures/php_schema.sql` and `php_fixture.sql` (load them
with `--default-character-set=utf8mb4`). Regenerate the fixture with
`php tests/fixtures/gen_fixture.php`.
