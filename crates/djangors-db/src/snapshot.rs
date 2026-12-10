//! Content-addressed PostgreSQL snapshot templates, worker DB cloning, and fast table resets.
//!
//! Provides deterministic SHA-256 schema fingerprinting, lazy shared `postgres` admin
//! connection pooling, `STRATEGY = FILE_COPY` template cloning with SQLSTATE `55006` retry,
//! `DROP DATABASE ... WITH (FORCE)` cleanup, named dev snapshots, and dirty-table-only
//! `TRUNCATE` resets.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::DbError;

#[cfg(any(feature = "postgres", feature = "sqlite"))]
use crate::database::Database;

/// Default prefix for content-addressed test schema snapshot templates.
pub const SNAPSHOT_PREFIX: &str = "djangors_snap_";

/// Default prefix for developer-created named snapshots (`dj db snapshot save`).
pub const USER_SNAPSHOT_PREFIX: &str = "djangors_devsnap_";

/// Default prefix for persistent per-worker cloned databases.
pub const WORKER_DB_PREFIX: &str = "djangors_w_";

/// Metadata describing a PostgreSQL snapshot or template database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotInfo {
    /// Database name in `pg_database`.
    pub name: String,
    /// Whether `datistemplate` is set on the database.
    pub is_template: bool,
    /// Database size in bytes from `pg_database_size`, when available.
    pub size_bytes: Option<i64>,
}

/// Validates that `ident` is a safe, non-empty PostgreSQL identifier (`<= 63` ASCII
/// alphanumeric or `_` characters).
pub fn validate_pg_ident(ident: &str) -> Result<(), DbError> {
    if ident.is_empty()
        || ident.len() > 63
        || !ident.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(DbError::ConnectionFailed(format!(
            "invalid database identifier {ident:?}"
        )));
    }
    Ok(())
}

/// Replaces the database name component in a `postgres://` URL while preserving any query string.
pub fn replace_db_name(url: &str, new_db: &str) -> String {
    let scheme_end = url.find("://").map(|i| i + 3).unwrap_or(0);
    let after_scheme = &url[scheme_end..];
    if let Some(relative_slash) = after_scheme.rfind('/') {
        let slash_pos = scheme_end + relative_slash;
        let after_slash = &url[slash_pos + 1..];
        match after_slash.find('?') {
            Some(q) => format!("{}/{}{}", &url[..slash_pos], new_db, &after_slash[q..]),
            None => format!("{}/{}", &url[..slash_pos], new_db),
        }
    } else {
        format!("{}/{}", url.trim_end_matches('/'), new_db)
    }
}

/// Extracts the database name component from a `postgres://` URL, if present and non-empty.
pub fn extract_db_name(url: &str) -> Option<String> {
    let scheme_end = url.find("://").map(|i| i + 3).unwrap_or(0);
    let after_scheme = &url[scheme_end..];
    let relative_slash = after_scheme.rfind('/')?;
    let after_slash = &after_scheme[relative_slash + 1..];
    let name = match after_slash.find('?') {
        Some(q) => &after_slash[..q],
        None => after_slash,
    };
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// Computes a deterministic 12-character lowercase hex SHA-256 fingerprint over `chunks`.
pub fn fingerprint_bytes(chunks: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for chunk in chunks {
        hasher.update(chunk);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Computes a deterministic 12-character lowercase hex SHA-256 fingerprint of `input`.
pub fn fingerprint_str(input: &str) -> String {
    fingerprint_bytes(&[input.as_bytes()])
}

fn collect_files_recursive(
    root: &Path,
    current: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), DbError> {
    let entries = std::fs::read_dir(current).map_err(|e| {
        DbError::ConnectionFailed(format!(
            "failed to read directory {}: {e}",
            current.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| DbError::ConnectionFailed(e.to_string()))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files_recursive(root, &path, out)?;
        } else if path.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, path));
        }
    }
    Ok(())
}

/// Computes a deterministic 12-character hex SHA-256 fingerprint over a migrations/schema directory.
///
/// If the directory contains any `.sql` files, only `.sql` files are hashed (ignoring READMEs
/// or unrelated files); otherwise all files in the directory are hashed. Paths are sorted
/// lexicographically so directory traversal order never affects the digest.
pub fn fingerprint_dir(dir: &Path) -> Result<String, DbError> {
    let mut files = Vec::new();
    collect_files_recursive(dir, dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let has_sql = files.iter().any(|(rel, _)| rel.ends_with(".sql"));
    let mut hasher = Sha256::new();
    for (rel, path) in files {
        if has_sql && !rel.ends_with(".sql") {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| {
            DbError::ConnectionFailed(format!("failed to read {}: {e}", path.display()))
        })?;
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update(&bytes);
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn sanitize_ident_fragment(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Builds a validated PostgreSQL snapshot database name (`<= 63` chars) from `prefix` and `label`.
pub fn snapshot_db_name(prefix: &str, label: &str) -> Result<String, DbError> {
    let sanitized = sanitize_ident_fragment(label);
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        return Err(DbError::ConnectionFailed(format!(
            "snapshot label {label:?} contains no alphanumeric characters"
        )));
    }
    let mut name = format!("{prefix}{trimmed}");
    if name.len() > 63 {
        let suffix = fingerprint_str(trimmed);
        let max_base = 63usize.saturating_sub(suffix.len() + 1);
        name.truncate(max_base);
        name.push('_');
        name.push_str(&suffix);
    }
    validate_pg_ident(&name)?;
    Ok(name)
}

/// Builds a validated per-worker cloned database name (`djangors_w_<worker>_<fingerprint>`).
pub fn worker_snapshot_db_name(worker_id: &str, fingerprint: &str) -> Result<String, DbError> {
    let w = sanitize_ident_fragment(worker_id);
    let w = w.trim_matches('_');
    let fp = sanitize_ident_fragment(fingerprint);
    let label = if w.is_empty() {
        format!("0_{fp}")
    } else {
        format!("{w}_{fp}")
    };
    snapshot_db_name(WORKER_DB_PREFIX, &label)
}

#[cfg(feature = "postgres")]
mod pg {
    use super::*;
    use crate::config::DatabaseConfig;
    use std::collections::HashMap;
    use std::sync::LazyLock;
    use std::time::Duration;
    use tokio::sync::Mutex;

    static ADMIN_POOLS: LazyLock<Mutex<HashMap<String, Database>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    fn sqlstate(err: &sqlx::Error) -> Option<String> {
        err.as_database_error()
            .and_then(|d| d.code().map(|c| c.into_owned()))
    }

    /// Returns a shared lazy `postgres` admin [`Database`] pool for `base_url`,
    /// avoiding repeated pool creation/teardown across snapshot operations.
    pub async fn admin_database(base_url: &str) -> Result<Database, DbError> {
        let admin_url = replace_db_name(base_url, "postgres");
        let mut cache = ADMIN_POOLS.lock().await;
        if let Some(existing) = cache.get(&admin_url) {
            return Ok(existing.clone());
        }
        let cfg = DatabaseConfig::new(admin_url.clone())
            .max_connections(4)
            .min_connections(1);
        let db = Database::connect(&cfg).await?;
        cache.insert(admin_url, db.clone());
        Ok(db)
    }

    /// Held PostgreSQL session-level advisory lock backed by a dedicated pooled connection.
    pub struct PgAdvisoryLock {
        conn: sqlx::pool::PoolConnection<sqlx::Postgres>,
        lock_id: i64,
    }

    impl PgAdvisoryLock {
        /// Explicitly unlocks the advisory lock and returns the connection to the pool.
        pub async fn release(mut self) -> Result<(), DbError> {
            sqlx::query("SELECT pg_advisory_unlock($1)")
                .bind(self.lock_id)
                .execute(&mut *self.conn)
                .await?;
            Ok(())
        }
    }

    /// Acquires a session-level PostgreSQL advisory lock for `key`.
    pub async fn acquire_advisory_lock(
        admin: &Database,
        key: &str,
    ) -> Result<PgAdvisoryLock, DbError> {
        let digest = Sha256::digest(key.as_bytes());
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&digest[..8]);
        let lock_id = i64::from_be_bytes(bytes);

        let mut conn = admin
            .pool()
            .acquire()
            .await
            .map_err(|e| DbError::ConnectionFailed(e.to_string()))?;
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(lock_id)
            .execute(&mut *conn)
            .await?;
        Ok(PgAdvisoryLock { conn, lock_id })
    }

    /// Drops `db_name` using `DROP DATABASE IF EXISTS ... WITH (FORCE)` on PostgreSQL 13+,
    /// falling back to `pg_terminate_backend` + `DROP DATABASE IF EXISTS` on older servers.
    pub async fn drop_database_fast(base_url: &str, db_name: &str) -> Result<(), DbError> {
        validate_pg_ident(db_name)?;
        let admin = admin_database(base_url).await?;
        let force_sql = format!("DROP DATABASE IF EXISTS \"{db_name}\" WITH (FORCE)");
        match sqlx::query(sqlx::AssertSqlSafe(force_sql))
            .execute(admin.pool())
            .await
        {
            Ok(_) => Ok(()),
            Err(err) if sqlstate(&err).as_deref() == Some("42601") => {
                sqlx::query(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()",
            )
            .bind(db_name)
            .execute(admin.pool())
            .await?;
                let drop_sql = format!("DROP DATABASE IF EXISTS \"{db_name}\"");
                sqlx::query(sqlx::AssertSqlSafe(drop_sql))
                    .execute(admin.pool())
                    .await?;
                Ok(())
            }
            Err(err) => Err(DbError::QueryFailed(err)),
        }
    }

    /// Clones `template_name` into `target_db_name` using `STRATEGY = FILE_COPY` on
    /// PostgreSQL 15+ (falling back to `TEMPLATE "..."` on older servers) with automatic
    /// exponential backoff on SQLSTATE `55006` (concurrent template access), and sets
    /// `synchronous_commit = off` on the cloned database.
    pub async fn clone_database_from_template(
        base_url: &str,
        template_name: &str,
        target_db_name: &str,
    ) -> Result<(), DbError> {
        validate_pg_ident(template_name)?;
        validate_pg_ident(target_db_name)?;
        let admin = admin_database(base_url).await?;

        let mut use_file_copy = true;
        let mut backoff_ms = 25u64;
        for attempt in 0..8 {
            let create_sql = if use_file_copy {
                format!(
                    "CREATE DATABASE \"{target_db_name}\" WITH (TEMPLATE \"{template_name}\", STRATEGY = FILE_COPY)"
                )
            } else {
                format!("CREATE DATABASE \"{target_db_name}\" TEMPLATE \"{template_name}\"")
            };
            match sqlx::query(sqlx::AssertSqlSafe(create_sql))
                .execute(admin.pool())
                .await
            {
                Ok(_) => {
                    let sync_sql =
                        format!("ALTER DATABASE \"{target_db_name}\" SET synchronous_commit = off");
                    let _ = sqlx::query(sqlx::AssertSqlSafe(sync_sql))
                        .execute(admin.pool())
                        .await;
                    return Ok(());
                }
                Err(err) => {
                    let code = sqlstate(&err);
                    if use_file_copy && matches!(code.as_deref(), Some("42601") | Some("22023")) {
                        use_file_copy = false;
                        continue;
                    }
                    if code.as_deref() == Some("55006") && attempt < 7 {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                        backoff_ms = (backoff_ms * 2).min(400);
                        continue;
                    }
                    return Err(DbError::ConnectionFailed(err.to_string()));
                }
            }
        }
        unreachable!("loop returns on success or final error")
    }

    async fn finalize_template(admin: &Database, template_name: &str) -> Result<(), DbError> {
        let sync_sql = format!("ALTER DATABASE \"{template_name}\" SET synchronous_commit = off");
        let _ = sqlx::query(sqlx::AssertSqlSafe(sync_sql))
            .execute(admin.pool())
            .await;

        sqlx::query(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()",
        )
        .bind(template_name)
        .execute(admin.pool())
        .await?;

        let lock_sql = format!(
            "ALTER DATABASE \"{template_name}\" WITH ALLOW_CONNECTIONS false IS_TEMPLATE true"
        );
        let _ = sqlx::query(sqlx::AssertSqlSafe(lock_sql))
            .execute(admin.pool())
            .await;
        Ok(())
    }

    /// Ensures a snapshot template database `template_name` exists, building it once under
    /// a PostgreSQL advisory lock (optionally chained from `parent_template`).
    ///
    /// Returns `Ok(true)` if the template was freshly created or `Ok(false)` on a cache hit.
    pub async fn ensure_snapshot_template<F>(
        base_url: &str,
        template_name: &str,
        parent_template: Option<&str>,
        setup: F,
    ) -> Result<bool, DbError>
    where
        F: AsyncFnOnce(&Database) -> Result<(), String>,
    {
        validate_pg_ident(template_name)?;
        if let Some(parent) = parent_template {
            validate_pg_ident(parent)?;
        }

        let admin = admin_database(base_url).await?;
        let lock = acquire_advisory_lock(&admin, &format!("djangors_snap_{template_name}")).await?;

        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
                .bind(template_name)
                .fetch_one(admin.pool())
                .await?;

        if exists {
            lock.release().await?;
            return Ok(false);
        }

        let create_res = match parent_template {
            Some(parent) => clone_database_from_template(base_url, parent, template_name).await,
            None => {
                let create_sql = format!("CREATE DATABASE \"{template_name}\"");
                sqlx::query(sqlx::AssertSqlSafe(create_sql))
                    .execute(admin.pool())
                    .await
                    .map(|_| ())
                    .map_err(|e| DbError::ConnectionFailed(e.to_string()))
            }
        };
        if let Err(err) = create_res {
            let _ = lock.release().await;
            return Err(err);
        }

        let tpl_url = replace_db_name(base_url, template_name);
        let tpl_db = match Database::connect(&DatabaseConfig::new(tpl_url)).await {
            Ok(db) => db,
            Err(err) => {
                let _ = drop_database_fast(base_url, template_name).await;
                let _ = lock.release().await;
                return Err(err);
            }
        };

        let setup_res = setup(&tpl_db).await;
        drop(tpl_db);

        if let Err(msg) = setup_res {
            let _ = drop_database_fast(base_url, template_name).await;
            let _ = lock.release().await;
            return Err(DbError::QueryFailed(sqlx::Error::Protocol(msg)));
        }

        finalize_template(&admin, template_name).await?;
        lock.release().await?;
        Ok(true)
    }

    /// Saves `source_db` as a reusable template snapshot named `djangors_devsnap_<snapshot_name>`.
    pub async fn save_named_snapshot(
        base_url: &str,
        source_db: &str,
        snapshot_name: &str,
        overwrite: bool,
    ) -> Result<String, DbError> {
        validate_pg_ident(source_db)?;
        let snap_db = snapshot_db_name(USER_SNAPSHOT_PREFIX, snapshot_name)?;
        let admin = admin_database(base_url).await?;

        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
                .bind(&snap_db)
                .fetch_one(admin.pool())
                .await?;

        if exists {
            if overwrite {
                drop_snapshot(base_url, &snap_db).await?;
            } else {
                return Err(DbError::ConnectionFailed(format!(
                    "snapshot {snap_db:?} already exists (pass --force to overwrite)"
                )));
            }
        }

        sqlx::query(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1 AND pid <> pg_backend_pid()",
        )
        .bind(source_db)
        .execute(admin.pool())
        .await?;

        clone_database_from_template(base_url, source_db, &snap_db).await?;
        finalize_template(&admin, &snap_db).await?;
        Ok(snap_db)
    }

    /// Restores `target_db` by dropping it and cloning from `djangors_devsnap_<snapshot_name>`.
    pub async fn restore_named_snapshot(
        base_url: &str,
        target_db: &str,
        snapshot_name: &str,
    ) -> Result<(), DbError> {
        validate_pg_ident(target_db)?;
        let snap_db = snapshot_db_name(USER_SNAPSHOT_PREFIX, snapshot_name)?;
        let admin = admin_database(base_url).await?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
                .bind(&snap_db)
                .fetch_one(admin.pool())
                .await?;
        if !exists {
            return Err(DbError::ConnectionFailed(format!(
                "snapshot {snap_db:?} does not exist"
            )));
        }
        drop_database_fast(base_url, target_db).await?;
        clone_database_from_template(base_url, &snap_db, target_db).await
    }

    /// Lists snapshot databases whose names begin with `prefix`.
    pub async fn list_snapshots(
        base_url: &str,
        prefix: &str,
    ) -> Result<Vec<SnapshotInfo>, DbError> {
        let admin = admin_database(base_url).await?;
        let pattern = format!("{prefix}%");
        let rows: Vec<(String, bool, Option<i64>)> = sqlx::query_as(
            "SELECT datname, datistemplate, pg_database_size(datname)::bigint \
             FROM pg_database \
             WHERE datname LIKE $1 \
             ORDER BY datname ASC",
        )
        .bind(pattern)
        .fetch_all(admin.pool())
        .await?;

        Ok(rows
            .into_iter()
            .map(|(name, is_template, size_bytes)| SnapshotInfo {
                name,
                is_template,
                size_bytes,
            })
            .collect())
    }

    /// Clears `IS_TEMPLATE` (best-effort) and drops snapshot database `db_name`.
    pub async fn drop_snapshot(base_url: &str, db_name: &str) -> Result<(), DbError> {
        validate_pg_ident(db_name)?;
        let admin = admin_database(base_url).await?;
        let untemplate_sql = format!("ALTER DATABASE \"{db_name}\" WITH IS_TEMPLATE false");
        let _ = sqlx::query(sqlx::AssertSqlSafe(untemplate_sql))
            .execute(admin.pool())
            .await;
        drop_database_fast(base_url, db_name).await
    }

    /// Drops all snapshot databases matching `prefix` except those listed in `keep`.
    pub async fn prune_snapshots(
        base_url: &str,
        prefix: &str,
        keep: &[&str],
    ) -> Result<Vec<String>, DbError> {
        let existing = list_snapshots(base_url, prefix).await?;
        let mut dropped = Vec::new();
        for snap in existing {
            if keep.iter().any(|k| *k == snap.name) {
                continue;
            }
            drop_snapshot(base_url, &snap.name).await?;
            dropped.push(snap.name);
        }
        Ok(dropped)
    }

    /// Truncates only PostgreSQL `public` user tables that recorded writes (`pg_stat_user_tables`),
    /// resetting sequences and cascading foreign keys without touching clean tables or schema.
    pub async fn reset_dirty_tables_pg(db: &Database) -> Result<Vec<String>, DbError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT relname FROM pg_stat_user_tables \
             WHERE schemaname = 'public' \
               AND (n_tup_ins + n_tup_upd + n_tup_del) > 0 \
               AND relname NOT IN ('djangors_migrations', '_sqlx_migrations') \
             ORDER BY relname ASC",
        )
        .fetch_all(db.pool())
        .await?;

        let tables: Vec<String> = rows.into_iter().map(|(t,)| t).collect();
        if tables.is_empty() {
            return Ok(tables);
        }

        let quoted: Vec<String> = tables.iter().map(|t| format!("\"{t}\"")).collect();
        let sql = format!(
            "TRUNCATE TABLE {} RESTART IDENTITY CASCADE",
            quoted.join(", ")
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(db.pool())
            .await?;
        Ok(tables)
    }
}

#[cfg(feature = "postgres")]
pub use pg::{
    acquire_advisory_lock, admin_database, clone_database_from_template, drop_database_fast,
    drop_snapshot, ensure_snapshot_template, list_snapshots, prune_snapshots,
    reset_dirty_tables_pg, restore_named_snapshot, save_named_snapshot, PgAdvisoryLock,
};

/// Truncates or clears all user tables in `db` while preserving the schema and migration tables.
#[cfg(any(feature = "postgres", feature = "sqlite"))]
pub async fn truncate_all_user_tables(db: &Database) -> Result<Vec<String>, DbError> {
    match db.dialect() {
        #[cfg(feature = "postgres")]
        crate::dialect::Dialect::Postgres => {
            let rows: Vec<(String,)> = sqlx::query_as(
                "SELECT tablename FROM pg_tables \
                 WHERE schemaname = 'public' \
                   AND tablename NOT IN ('djangors_migrations', '_sqlx_migrations') \
                 ORDER BY tablename ASC",
            )
            .fetch_all(db.pool())
            .await?;
            let tables: Vec<String> = rows.into_iter().map(|(t,)| t).collect();
            if !tables.is_empty() {
                let quoted: Vec<String> = tables.iter().map(|t| format!("\"{t}\"")).collect();
                let sql = format!(
                    "TRUNCATE TABLE {} RESTART IDENTITY CASCADE",
                    quoted.join(", ")
                );
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .execute(db.pool())
                    .await?;
            }
            Ok(tables)
        }
        #[cfg(feature = "sqlite")]
        crate::dialect::Dialect::Sqlite => {
            let rows = db
                .conn()
                .fetch_all(
                    "SELECT name FROM sqlite_master \
                     WHERE type = 'table' \
                       AND name NOT LIKE 'sqlite_%' \
                       AND name NOT IN ('djangors_migrations', '_sqlx_migrations') \
                     ORDER BY name ASC",
                    &[],
                )
                .await?;
            let mut tables = Vec::with_capacity(rows.len());
            for row in rows {
                if let Some(name) = row.try_string_by_name("name")? {
                    tables.push(name);
                }
            }
            if tables.is_empty() {
                return Ok(tables);
            }
            let _ = db.conn().execute("PRAGMA foreign_keys = OFF", &[]).await;
            for table in &tables {
                let delete_sql = format!("DELETE FROM \"{table}\"");
                db.conn().execute(&delete_sql, &[]).await?;
            }
            let _ = db
                .conn()
                .execute(
                    "DELETE FROM sqlite_sequence WHERE name NOT IN ('djangors_migrations', '_sqlx_migrations')",
                    &[],
                )
                .await;
            let _ = db.conn().execute("PRAGMA foreign_keys = ON", &[]).await;
            Ok(tables)
        }
        _ => Err(DbError::QueryFailed(sqlx::Error::Protocol(
            "truncate_all_user_tables is not supported for this dialect".to_string(),
        ))),
    }
}

#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
