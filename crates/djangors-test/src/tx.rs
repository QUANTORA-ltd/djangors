//! O(1) transactional test isolation and schema-once shared test databases.

use std::any::TypeId;
use std::collections::HashMap;
use std::fmt::Display;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};

use djangors_db::config::DatabaseConfig;
use djangors_db::snapshot::{
    admin_database, clone_database_from_template, ensure_snapshot_template, fingerprint_str,
    replace_db_name, snapshot_db_name, worker_snapshot_db_name, SNAPSHOT_PREFIX,
};
use djangors_db::{Database, DbError};
use tokio::sync::{Mutex, OnceCell};

use crate::snapshot::PgSnapshot;
use crate::worker::worker_id;
use crate::TestBackend;

/// Lightweight handle for rolling back a [`TestTransaction`] after a test body completes
/// (even if the test body panicked inside a spawned task).
#[derive(Clone)]
pub struct RollbackHandle {
    db: Database,
}

impl RollbackHandle {
    /// Rolls back the underlying outer test transaction in O(1) time.
    pub async fn rollback(self) -> Result<(), DbError> {
        self.db.rollback_test_transaction().await
    }
}

/// An isolated database handle backed by an active outer transaction.
///
/// Implements `Deref<Target = Database>` so any ORM queryset, `Model::save()`,
/// `Router::with_state(...)`, or migration helper works without modification.
/// Nested `Database::transaction` / `Database::transaction_conn` calls automatically
/// become `SAVEPOINT`s, and [`TestTransaction::rollback`] (or [`Drop`]) discards
/// every write in O(1) time while keeping the schema intact.
pub struct TestTransaction {
    db: Database,
}

impl TestTransaction {
    /// Opens a new outer test transaction on `base`.
    pub async fn begin(base: &Database) -> Result<Self, DbError> {
        let db = base.begin_test_transaction().await?;
        Ok(Self { db })
    }

    /// Returns a reference to the underlying [`Database`] handle.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Returns a [`RollbackHandle`] that can roll back the transaction independently.
    pub fn rollback_handle(&self) -> RollbackHandle {
        RollbackHandle {
            db: self.db.clone(),
        }
    }

    /// Explicitly rolls back the outer test transaction.
    pub async fn rollback(self) -> Result<(), DbError> {
        self.db.rollback_test_transaction().await
    }
}

impl std::ops::Deref for TestTransaction {
    type Target = Database;

    fn deref(&self) -> &Self::Target {
        &self.db
    }
}

impl Drop for TestTransaction {
    fn drop(&mut self) {
        if !self.db.is_test_transaction() {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let db = self.db.clone();
            handle.spawn(async move {
                let _ = db.rollback_test_transaction().await;
            });
        }
    }
}

/// Conversion trait for schema-setup functions passed to [`SharedTestDb::ensure_schema`]
/// and `#[djangors_test::test(schema = ...)]`.
pub trait IntoSchemaResult {
    /// Converts the schema-setup return value into `Result<(), String>`.
    fn into_schema_result(self) -> Result<(), String>;
}

impl IntoSchemaResult for () {
    fn into_schema_result(self) -> Result<(), String> {
        Ok(())
    }
}

impl<E: Display> IntoSchemaResult for Result<(), E> {
    fn into_schema_result(self) -> Result<(), String> {
        self.map_err(|e| e.to_string())
    }
}

/// Returns a unique [`TypeId`] identifying a concrete schema setup function item `F`.
#[doc(hidden)]
pub fn schema_key<F: 'static>(_f: &F) -> TypeId {
    TypeId::of::<F>()
}

/// Returns a deterministic name tag for a concrete schema setup function item `F`,
/// used to derive content-addressed PostgreSQL template and per-worker database names.
#[doc(hidden)]
pub fn schema_tag<F: 'static>(_f: &F) -> &'static str {
    std::any::type_name::<F>()
}

/// A process-local database pool whose schema is initialized **once** per worker,
/// handing out fast O(1)-rollback [`TestTransaction`]s to individual tests.
pub struct SharedTestDb {
    base: Database,
    initialized: OnceCell<()>,
}

impl SharedTestDb {
    /// Connects a shared test database for the specified [`TestBackend`].
    pub async fn new_for_backend(backend: TestBackend) -> Result<Self, DbError> {
        let base = match backend {
            TestBackend::Sqlite => {
                // Single-connection pool keeps the in-memory SQLite database alive and
                // shared across schema setup and every subsequent test transaction.
                let config = DatabaseConfig::new("sqlite::memory:".to_string())
                    .max_connections(1)
                    .min_connections(1);
                Database::connect(&config).await?
            }
            TestBackend::Postgres => {
                let url = std::env::var("DATABASE_URL").map_err(|_| {
                    DbError::ConnectionFailed("DATABASE_URL environment variable is not set".into())
                })?;
                let config = DatabaseConfig::new(url)
                    .max_connections(16)
                    .min_connections(1);
                Database::connect(&config).await?
            }
        };
        Ok(Self {
            base,
            initialized: OnceCell::new(),
        })
    }

    /// Connects a shared test database using [`TestBackend::current`].
    pub async fn new() -> Result<Self, DbError> {
        Self::new_for_backend(TestBackend::current()).await
    }

    /// Creates a [`SharedTestDb`] backed by a content-addressed PostgreSQL snapshot of
    /// `migrations_dir` (and persistent per-worker cloned DB) on Postgres, or an in-memory
    /// database initialized once via `init` on SQLite.
    pub async fn from_migrations_dir<F, R>(migrations_dir: &Path, init: F) -> Result<Self, String>
    where
        F: AsyncFnOnce(&Database) -> R,
        R: IntoSchemaResult,
    {
        match TestBackend::current() {
            TestBackend::Sqlite => {
                let shared = Self::new_for_backend(TestBackend::Sqlite)
                    .await
                    .map_err(|e| e.to_string())?;
                shared
                    .initialized
                    .get_or_try_init(|| async { init(&shared.base).await.into_schema_result() })
                    .await?;
                Ok(shared)
            }
            TestBackend::Postgres => {
                let url = std::env::var("DATABASE_URL")
                    .map_err(|_| "DATABASE_URL environment variable is not set".to_string())?;
                let snap = PgSnapshot::from_migrations_dir(&url, migrations_dir, init)
                    .await
                    .map_err(|e| e.to_string())?;
                let worker_db = snap.worker_db().await.map_err(|e| e.to_string())?;
                let initialized = OnceCell::new();
                let _ = initialized.set(());
                Ok(Self {
                    base: worker_db,
                    initialized,
                })
            }
        }
    }

    /// Runs `init` at most once for this [`SharedTestDb`], caching success for all
    /// subsequent callers in the same test worker process.
    pub async fn ensure_schema<F, Fut, R>(&self, init: F) -> Result<(), String>
    where
        F: FnOnce(&Database) -> Fut,
        Fut: Future<Output = R>,
        R: IntoSchemaResult,
    {
        self.initialized
            .get_or_try_init(|| async { init(&self.base).await.into_schema_result() })
            .await
            .map(|_| ())
    }

    /// Begins a new isolated [`TestTransaction`] against this shared database.
    pub async fn begin_test(&self) -> Result<TestTransaction, DbError> {
        TestTransaction::begin(&self.base).await
    }

    /// Returns a reference to the underlying pool-backed [`Database`].
    pub fn base_database(&self) -> &Database {
        &self.base
    }
}

type SharedBoxFuture<'a, R> = Pin<Box<dyn Future<Output = R> + Send + 'a>>;

static SHARED_TEST_DBS: LazyLock<Mutex<HashMap<TypeId, Arc<SharedTestDb>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Looks up or initializes the process-wide [`SharedTestDb`] for `key`, ensuring `init`
/// runs exactly once per worker process (or once globally per schema template on Postgres).
#[doc(hidden)]
pub async fn shared_test_db_for<F, R>(key: TypeId, init: F) -> Result<Arc<SharedTestDb>, String>
where
    F: for<'a> FnOnce(&'a Database) -> SharedBoxFuture<'a, R> + Send + 'static,
    R: IntoSchemaResult,
{
    shared_test_db_for_schema(key, "default", init).await
}

/// Looks up or initializes the process-wide [`SharedTestDb`] for `(key, schema_tag)`.
///
/// On PostgreSQL, `schema_tag` is hashed into a template database (`djangors_snap_<hash>`)
/// initialized once under a cross-process advisory lock, and each parallel test worker clones
/// or reuses its own `djangors_w_<worker>_<hash>` database with `synchronous_commit = off`
/// before running tests inside O(1)-rollback [`TestTransaction`]s.
#[doc(hidden)]
pub async fn shared_test_db_for_schema<F, R>(
    key: TypeId,
    schema_tag: &str,
    init: F,
) -> Result<Arc<SharedTestDb>, String>
where
    F: for<'b> FnOnce(&'b Database) -> SharedBoxFuture<'b, R> + Send + 'static,
    R: IntoSchemaResult,
{
    if let Some(existing) = SHARED_TEST_DBS.lock().await.get(&key).cloned() {
        existing
            .initialized
            .get_or_try_init(|| async { init(&existing.base).await.into_schema_result() })
            .await?;
        return Ok(existing);
    }

    match TestBackend::current() {
        TestBackend::Sqlite => {
            let shared = {
                let mut map = SHARED_TEST_DBS.lock().await;
                if let Some(existing) = map.get(&key) {
                    Arc::clone(existing)
                } else {
                    let created = Arc::new(
                        SharedTestDb::new_for_backend(TestBackend::Sqlite)
                            .await
                            .map_err(|e| e.to_string())?,
                    );
                    map.insert(key, Arc::clone(&created));
                    created
                }
            };
            shared
                .initialized
                .get_or_try_init(|| async { init(&shared.base).await.into_schema_result() })
                .await?;
            Ok(shared)
        }
        TestBackend::Postgres => {
            let base_url = std::env::var("DATABASE_URL")
                .map_err(|_| "DATABASE_URL environment variable is not set".to_string())?;
            let fp = fingerprint_str(schema_tag);
            let tpl_name = snapshot_db_name(SNAPSHOT_PREFIX, &fp).map_err(|e| e.to_string())?;

            ensure_snapshot_template(&base_url, &tpl_name, None, async |db| {
                init(db).await.into_schema_result()
            })
            .await
            .map_err(|e| e.to_string())?;

            let worker_db_name = worker_snapshot_db_name(&worker_id().to_string(), &fp)
                .map_err(|e| e.to_string())?;
            let admin = admin_database(&base_url).await.map_err(|e| e.to_string())?;
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
                    .bind(&worker_db_name)
                    .fetch_one(admin.pool())
                    .await
                    .map_err(|e| e.to_string())?;

            if !exists {
                clone_database_from_template(&base_url, &tpl_name, &worker_db_name)
                    .await
                    .map_err(|e| e.to_string())?;
            }

            let worker_url = replace_db_name(&base_url, &worker_db_name);
            let worker_db = Database::connect(
                &DatabaseConfig::new(worker_url)
                    .max_connections(16)
                    .min_connections(1),
            )
            .await
            .map_err(|e| e.to_string())?;

            let initialized = OnceCell::new();
            let _ = initialized.set(());
            let created = Arc::new(SharedTestDb {
                base: worker_db,
                initialized,
            });
            let mut map = SHARED_TEST_DBS.lock().await;
            let entry = map.entry(key).or_insert(created);
            Ok(Arc::clone(entry))
        }
    }
}
