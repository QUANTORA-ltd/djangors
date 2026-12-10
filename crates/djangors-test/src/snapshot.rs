//! Ergonomic PostgreSQL snapshot templates and persistent per-worker database cloning.

use std::path::Path;

use djangors_db::config::DatabaseConfig;
use djangors_db::snapshot::{
    clone_database_from_template, fingerprint_dir, prune_snapshots, replace_db_name,
    snapshot_db_name, worker_snapshot_db_name, SNAPSHOT_PREFIX,
};
use djangors_db::{Database, DbError, Dialect};

use crate::tx::IntoSchemaResult;
use crate::worker::worker_id;
use crate::{TestDatabase, TestError};

/// A content-addressed or named PostgreSQL template snapshot (`djangors_snap_*`) that
/// can be cloned with `STRATEGY = FILE_COPY` or reused per worker process.
#[derive(Debug, Clone)]
pub struct PgSnapshot {
    base_url: String,
    template_name: String,
    fingerprint: String,
}

impl PgSnapshot {
    /// Ensures a content-addressed PostgreSQL snapshot template for `migrations_dir`,
    /// running `setup(&db)` once under a cross-process advisory lock if the digest changed
    /// and pruning stale `djangors_snap_*` templates automatically.
    ///
    /// On SQLite, returns an in-memory descriptor without creating external databases.
    pub async fn from_migrations_dir<F, R>(
        base_url: &str,
        migrations_dir: &Path,
        setup: F,
    ) -> Result<Self, TestError>
    where
        F: AsyncFnOnce(&Database) -> R,
        R: IntoSchemaResult,
    {
        let fingerprint = fingerprint_dir(migrations_dir)?;
        let template_name = snapshot_db_name(SNAPSHOT_PREFIX, &fingerprint)?;
        if matches!(Dialect::from_url(base_url), Dialect::Sqlite) {
            return Ok(Self {
                base_url: base_url.to_string(),
                template_name,
                fingerprint,
            });
        }

        djangors_db::snapshot::ensure_snapshot_template(
            base_url,
            &template_name,
            None,
            async |db| setup(db).await.into_schema_result(),
        )
        .await?;

        let keep = [template_name.as_str()];
        let _ = prune_snapshots(base_url, SNAPSHOT_PREFIX, &keep).await;

        Ok(Self {
            base_url: base_url.to_string(),
            template_name,
            fingerprint,
        })
    }

    /// Ensures a named PostgreSQL snapshot template (`djangors_snap_<name>_<fingerprint>`).
    pub async fn named<F, R>(
        base_url: &str,
        name: &str,
        fingerprint: &str,
        setup: F,
    ) -> Result<Self, TestError>
    where
        F: AsyncFnOnce(&Database) -> R,
        R: IntoSchemaResult,
    {
        let label = format!("{name}_{fingerprint}");
        let template_name = snapshot_db_name(SNAPSHOT_PREFIX, &label)?;
        if !matches!(Dialect::from_url(base_url), Dialect::Sqlite) {
            djangors_db::snapshot::ensure_snapshot_template(
                base_url,
                &template_name,
                None,
                async |db| setup(db).await.into_schema_result(),
            )
            .await?;
        }
        Ok(Self {
            base_url: base_url.to_string(),
            template_name,
            fingerprint: fingerprint.to_string(),
        })
    }

    /// Builds a chained child snapshot cloned from `self` and further populated by `setup`.
    pub async fn chain<F, R>(
        &self,
        child_label: &str,
        child_fingerprint: &str,
        setup: F,
    ) -> Result<Self, TestError>
    where
        F: AsyncFnOnce(&Database) -> R,
        R: IntoSchemaResult,
    {
        let combined_fp = djangors_db::snapshot::fingerprint_str(&format!(
            "{}_{child_fingerprint}",
            self.fingerprint
        ));
        let label = format!("{child_label}_{combined_fp}");
        let child_template = snapshot_db_name(SNAPSHOT_PREFIX, &label)?;
        if !matches!(Dialect::from_url(&self.base_url), Dialect::Sqlite) {
            djangors_db::snapshot::ensure_snapshot_template(
                &self.base_url,
                &child_template,
                Some(&self.template_name),
                async |db| setup(db).await.into_schema_result(),
            )
            .await?;
        }
        Ok(Self {
            base_url: self.base_url.clone(),
            template_name: child_template,
            fingerprint: combined_fp,
        })
    }

    /// Returns the template database name.
    pub fn template_name(&self) -> &str {
        &self.template_name
    }

    /// Returns the 12-character snapshot fingerprint.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Clones this snapshot into a fresh, isolated throwaway [`TestDatabase`].
    pub async fn clone_db(&self) -> Result<TestDatabase, DbError> {
        TestDatabase::from_template(&self.base_url, &self.template_name).await
    }

    /// Returns a persistent per-worker [`Database`] cloned once from this snapshot.
    ///
    /// Warm test runs whose schema fingerprint has not changed reuse the existing worker
    /// database immediately without running migrations or cloning again.
    pub async fn worker_db(&self) -> Result<Database, DbError> {
        if matches!(Dialect::from_url(&self.base_url), Dialect::Sqlite) {
            let cfg = DatabaseConfig::new("sqlite::memory:".to_string())
                .max_connections(1)
                .min_connections(1);
            return Database::connect(&cfg).await;
        }
        let worker_db = worker_snapshot_db_name(&worker_id().to_string(), &self.fingerprint)?;
        let admin = djangors_db::snapshot::admin_database(&self.base_url).await?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
                .bind(&worker_db)
                .fetch_one(admin.pool())
                .await
                .map_err(DbError::QueryFailed)?;

        if !exists {
            clone_database_from_template(&self.base_url, &self.template_name, &worker_db).await?;
        }

        let worker_url = replace_db_name(&self.base_url, &worker_db);
        let cfg = DatabaseConfig::new(worker_url)
            .max_connections(16)
            .min_connections(1);
        Database::connect(&cfg).await
    }
}
