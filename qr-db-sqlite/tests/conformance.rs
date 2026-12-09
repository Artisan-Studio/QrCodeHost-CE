use qr_db_sqlite::SqliteBackend;

#[tokio::test]
async fn conformance_in_memory() {
    let b = SqliteBackend::connect_in_memory().await.unwrap();
    let other = b.create_tenant("other").await.unwrap();
    qr_core::test_support::run_all(&b, Some(other.id)).await;
}

#[tokio::test]
async fn conformance_file_backed_wal() {
    let dir = std::env::temp_dir().join(format!("qr-db-sqlite-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.db");
    let b = SqliteBackend::connect(&format!("sqlite://{}", path.display()))
        .await
        .unwrap();
    b.migrate().await.unwrap();
    b.migrate().await.unwrap(); // idempotent
    let other = b.create_tenant("other").await.unwrap();
    qr_core::test_support::run_all(&b, Some(other.id)).await;
    drop(b);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrations_are_exposed() {
    let m = qr_db_sqlite::migrations();
    assert!(!m.is_empty());
    assert!(m.windows(2).all(|w| w[0].0 < w[1].0));
}
