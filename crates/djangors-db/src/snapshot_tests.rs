use super::*;
use crate::config::DatabaseConfig;

#[test]
fn test_fingerprint_str_is_deterministic() {
    let a = fingerprint_str("app::schema::v1");
    let b = fingerprint_str("app::schema::v1");
    let c = fingerprint_str("app::schema::v2");
    assert_eq!(a.len(), 12);
    assert_eq!(a, b);
    assert_ne!(a, c);
}

#[test]
fn test_fingerprint_dir_sorts_and_invalidates_on_edit() {
    let base = std::env::temp_dir().join(format!("djangors_fp_dir_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("sub")).unwrap();
    std::fs::write(base.join("0001_init.sql"), "CREATE TABLE a (id INT);").unwrap();
    std::fs::write(base.join("sub/0002_idx.sql"), "CREATE INDEX idx ON a (id);").unwrap();
    // Ignored because `.sql` files exist
    std::fs::write(base.join("README.md"), "notes").unwrap();

    let h1 = fingerprint_dir(&base).unwrap();
    std::fs::write(base.join("README.md"), "updated notes").unwrap();
    let h2 = fingerprint_dir(&base).unwrap();
    assert_eq!(h1, h2);

    std::fs::write(base.join("0001_init.sql"), "CREATE TABLE a (id BIGINT);").unwrap();
    let h3 = fingerprint_dir(&base).unwrap();
    assert_ne!(h1, h3);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn test_replace_and_extract_db_name() {
    let url = "postgres://postgres:secret@localhost:5432/myapp?sslmode=disable";
    assert_eq!(extract_db_name(url).as_deref(), Some("myapp"));
    assert_eq!(
        replace_db_name(url, "postgres"),
        "postgres://postgres:secret@localhost:5432/postgres?sslmode=disable"
    );
    assert_eq!(
        replace_db_name("postgres://localhost/app", "snap_1"),
        "postgres://localhost/snap_1"
    );
}

#[test]
fn test_snapshot_and_worker_db_names_stay_under_63_chars() {
    let long_label =
        "very_long_feature_branch_name_with-dashes.and.dots_exceeding_postgres_limit_by_far";
    let snap = snapshot_db_name(USER_SNAPSHOT_PREFIX, long_label).unwrap();
    assert!(snap.len() <= 63);
    assert!(validate_pg_ident(&snap).is_ok());

    let worker = worker_snapshot_db_name("worker-12-very-long-nextest-id", "abcdef012345").unwrap();
    assert!(worker.len() <= 63);
    assert!(worker.starts_with(WORKER_DB_PREFIX));
    assert!(validate_pg_ident(&worker).is_ok());
}

#[cfg(feature = "sqlite")]
#[tokio::test]
async fn test_truncate_all_user_tables_on_sqlite() {
    let cfg = DatabaseConfig::new("sqlite::memory:")
        .max_connections(1)
        .min_connections(1);
    let db = Database::connect(&cfg).await.unwrap();
    db.conn()
        .execute(
            "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
            &[],
        )
        .await
        .unwrap();
    db.conn()
        .execute(
            "CREATE TABLE djangors_migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
            &[],
        )
        .await
        .unwrap();
    db.conn()
        .execute("INSERT INTO items (name) VALUES ('one')", &[])
        .await
        .unwrap();
    db.conn()
        .execute(
            "INSERT INTO djangors_migrations (name) VALUES ('0001')",
            &[],
        )
        .await
        .unwrap();

    let cleared = truncate_all_user_tables(&db).await.unwrap();
    assert_eq!(cleared, vec!["items".to_string()]);

    let item_count = db
        .conn()
        .fetch_one("SELECT COUNT(*) AS c FROM items", &[])
        .await
        .unwrap();
    let count: i64 = item_count.try_i64_by_name("c").unwrap().unwrap();
    assert_eq!(count, 0);

    let mig_row = db
        .conn()
        .fetch_one("SELECT COUNT(*) AS c FROM djangors_migrations", &[])
        .await
        .unwrap();
    let mig_count: i64 = mig_row.try_i64_by_name("c").unwrap().unwrap();
    assert_eq!(mig_count, 1);
}
