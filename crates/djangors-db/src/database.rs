#[cfg(feature = "mysql")]
use sqlx::mysql::MySqlPoolOptions;
#[cfg(feature = "postgres")]
use sqlx::postgres::PgPoolOptions;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqlitePoolOptions;
#[cfg(feature = "mysql")]
use sqlx::MySqlPool;
#[cfg(feature = "sqlite")]
use sqlx::SqlitePool;
#[cfg(feature = "postgres")]
use sqlx::{Executor, PgConnection, PgPool};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
#[cfg(any(feature = "postgres", feature = "sqlite", feature = "mysql"))]
use std::time::Duration;
use tokio::sync::Mutex;

use crate::config::DatabaseConfig;
use crate::dialect::Dialect;
use crate::error::DbError;
use crate::executor::Conn;

/// A pinned, boxed future that sends across threads, used for async callbacks
/// that borrow the database connection reference.
#[doc(hidden)]
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Connection pool manager for Djangors backends (PostgreSQL, SQLite, or MySQL).
#[derive(Debug, Clone)]
pub enum Database {
    /// PostgreSQL connection pool wrapper.
    #[cfg(feature = "postgres")]
    Pg {
        /// Underlying SQLx PostgreSQL pool.
        pool: PgPool,
        /// Recorded query counter.
        query_count: Arc<AtomicUsize>,
    },
    /// PostgreSQL single-connection test transaction with savepoint nesting and O(1) rollback.
    #[cfg(feature = "postgres")]
    PgTestTx {
        /// Mutex-guarded PostgreSQL connection with an active outer `BEGIN` transaction.
        conn: Arc<Mutex<sqlx::pool::PoolConnection<sqlx::Postgres>>>,
        /// Monotonic counter for unique nested savepoint names.
        savepoint_seq: Arc<AtomicUsize>,
        /// Guards idempotent rollback of the outer test transaction.
        rolled_back: Arc<AtomicBool>,
        /// Recorded query counter.
        query_count: Arc<AtomicUsize>,
    },
    /// SQLite connection pool wrapper.
    #[cfg(feature = "sqlite")]
    Sqlite {
        /// Underlying SQLx SQLite pool.
        pool: SqlitePool,
        /// Recorded query counter.
        query_count: Arc<AtomicUsize>,
    },
    /// SQLite single-connection test transaction with savepoint nesting and O(1) rollback.
    #[cfg(feature = "sqlite")]
    SqliteTestTx {
        /// Mutex-guarded SQLite connection with an active outer `BEGIN` transaction.
        conn: Arc<Mutex<sqlx::pool::PoolConnection<sqlx::Sqlite>>>,
        /// Monotonic counter for unique nested savepoint names.
        savepoint_seq: Arc<AtomicUsize>,
        /// Guards idempotent rollback of the outer test transaction.
        rolled_back: Arc<AtomicBool>,
        /// Recorded query counter.
        query_count: Arc<AtomicUsize>,
    },
    /// MySQL / MariaDB connection pool wrapper.
    #[cfg(feature = "mysql")]
    MySql {
        /// Underlying SQLx MySQL pool.
        pool: MySqlPool,
        /// Recorded query counter.
        query_count: Arc<AtomicUsize>,
    },
    /// MySQL single-connection test transaction with savepoint nesting and O(1) rollback.
    #[cfg(feature = "mysql")]
    MySqlTestTx {
        /// Mutex-guarded MySQL connection with an active outer `BEGIN` transaction.
        conn: Arc<Mutex<sqlx::pool::PoolConnection<sqlx::MySql>>>,
        /// Monotonic counter for unique nested savepoint names.
        savepoint_seq: Arc<AtomicUsize>,
        /// Guards idempotent rollback of the outer test transaction.
        rolled_back: Arc<AtomicBool>,
        /// Recorded query counter.
        query_count: Arc<AtomicUsize>,
    },
}

/// Supported isolation levels for database transactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationLevel {
    /// Read Committed isolation level (PostgreSQL default).
    ReadCommitted,
    /// Repeatable Read isolation level.
    RepeatableRead,
    /// Serializable isolation level.
    Serializable,
}

/// Helper function to map [`IsolationLevel`] to the corresponding SQL command.
#[doc(hidden)]
pub fn isolation_level_sql(level: IsolationLevel) -> &'static str {
    match level {
        IsolationLevel::ReadCommitted => "SET TRANSACTION ISOLATION LEVEL READ COMMITTED",
        IsolationLevel::RepeatableRead => "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ",
        IsolationLevel::Serializable => "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
    }
}

impl Database {
    /// Connect to the database using the given configuration, building a connection pool.
    pub async fn connect(config: &DatabaseConfig) -> Result<Self, DbError> {
        let url = config.url.trim();
        match Dialect::from_url(url) {
            Dialect::Sqlite => {
                #[cfg(feature = "sqlite")]
                {
                    let mut options = SqlitePoolOptions::new()
                        .max_connections(config.max_connections)
                        .min_connections(config.min_connections)
                        .acquire_timeout(Duration::from_secs(config.connect_timeout_secs));

                    if let Some(idle) = config.idle_timeout_secs {
                        options = options.idle_timeout(Duration::from_secs(idle));
                    }

                    let pool = options.connect(url).await.map_err(|e| {
                        if matches!(e, sqlx::Error::PoolTimedOut) {
                            DbError::PoolExhausted
                        } else {
                            DbError::ConnectionFailed(e.to_string())
                        }
                    })?;

                    Ok(Self::Sqlite {
                        pool,
                        query_count: Arc::new(AtomicUsize::new(0)),
                    })
                }
                #[cfg(not(feature = "sqlite"))]
                {
                    Err(DbError::ConnectionFailed(
                        "SQLite backend is not enabled (enable the `sqlite` feature on `djangors-db`)"
                            .to_string(),
                    ))
                }
            }
            Dialect::MySql => {
                #[cfg(feature = "mysql")]
                {
                    let mut options = MySqlPoolOptions::new()
                        .max_connections(config.max_connections)
                        .min_connections(config.min_connections)
                        .acquire_timeout(Duration::from_secs(config.connect_timeout_secs));

                    if let Some(idle) = config.idle_timeout_secs {
                        options = options.idle_timeout(Duration::from_secs(idle));
                    }

                    let pool = options.connect(url).await.map_err(|e| {
                        if matches!(e, sqlx::Error::PoolTimedOut) {
                            DbError::PoolExhausted
                        } else {
                            DbError::ConnectionFailed(e.to_string())
                        }
                    })?;

                    Ok(Self::MySql {
                        pool,
                        query_count: Arc::new(AtomicUsize::new(0)),
                    })
                }
                #[cfg(not(feature = "mysql"))]
                {
                    Err(DbError::ConnectionFailed(
                        "MySQL backend is not enabled (enable the `mysql` feature on `djangors-db`)"
                            .to_string(),
                    ))
                }
            }
            Dialect::Postgres => {
                #[cfg(feature = "postgres")]
                {
                    let mut options = PgPoolOptions::new()
                        .max_connections(config.max_connections)
                        .min_connections(config.min_connections)
                        .acquire_timeout(Duration::from_secs(config.connect_timeout_secs));

                    if let Some(idle) = config.idle_timeout_secs {
                        options = options.idle_timeout(Duration::from_secs(idle));
                    }

                    let pool = options.connect(url).await.map_err(|e| {
                        if matches!(e, sqlx::Error::PoolTimedOut) {
                            DbError::PoolExhausted
                        } else {
                            DbError::ConnectionFailed(e.to_string())
                        }
                    })?;

                    Ok(Self::Pg {
                        pool,
                        query_count: Arc::new(AtomicUsize::new(0)),
                    })
                }
                #[cfg(not(feature = "postgres"))]
                {
                    Err(DbError::ConnectionFailed(
                        "PostgreSQL backend is not enabled (enable the `postgres` feature on `djangors-db`)"
                            .to_string(),
                    ))
                }
            }
        }
    }

    /// Access the underlying PostgreSQL connection pool directly.
    ///
    /// # Panics
    /// Panics if this `Database` handle is not connected to PostgreSQL.
    #[cfg(feature = "postgres")]
    pub fn pool(&self) -> &PgPool {
        match self {
            Self::Pg { pool, .. } => pool,
            Self::PgTestTx { .. } => {
                panic!("Attempted to access Postgres PgPool on a PgTestTx Database handle")
            }
            #[cfg(feature = "sqlite")]
            Self::Sqlite { .. } | Self::SqliteTestTx { .. } => {
                panic!("Attempted to access Postgres PgPool on a SQLite Database handle")
            }
            #[cfg(feature = "mysql")]
            Self::MySql { .. } | Self::MySqlTestTx { .. } => {
                panic!("Attempted to access Postgres PgPool on a MySQL Database handle")
            }
        }
    }

    /// Access the underlying SQLite connection pool directly if connected to SQLite.
    #[cfg(feature = "sqlite")]
    pub fn sqlite_pool(&self) -> Option<&SqlitePool> {
        match self {
            Self::Sqlite { pool, .. } => Some(pool),
            Self::SqliteTestTx { .. } => None,
            #[cfg(feature = "postgres")]
            Self::Pg { .. } | Self::PgTestTx { .. } => None,
            #[cfg(feature = "mysql")]
            Self::MySql { .. } | Self::MySqlTestTx { .. } => None,
        }
    }

    /// Access the underlying MySQL connection pool directly if connected to MySQL.
    #[cfg(feature = "mysql")]
    pub fn mysql_pool(&self) -> Option<&MySqlPool> {
        match self {
            Self::MySql { pool, .. } => Some(pool),
            Self::MySqlTestTx { .. } => None,
            #[cfg(feature = "postgres")]
            Self::Pg { .. } | Self::PgTestTx { .. } => None,
            #[cfg(feature = "sqlite")]
            Self::Sqlite { .. } | Self::SqliteTestTx { .. } => None,
        }
    }

    /// Returns a [`Conn`] execution handle for this database pool.
    pub fn conn(&self) -> Conn<'_> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Pg { pool, .. } => Conn::PgPool(pool),
            #[cfg(feature = "postgres")]
            Self::PgTestTx { conn, .. } => Conn::PgSharedTx(conn),
            #[cfg(feature = "sqlite")]
            Self::Sqlite { pool, .. } => Conn::SqlitePool(pool),
            #[cfg(feature = "sqlite")]
            Self::SqliteTestTx { conn, .. } => Conn::SqliteSharedTx(conn),
            #[cfg(feature = "mysql")]
            Self::MySql { pool, .. } => Conn::MySqlPool(pool),
            #[cfg(feature = "mysql")]
            Self::MySqlTestTx { conn, .. } => Conn::MySqlSharedTx(conn),
        }
    }

    /// Returns the database dialect.
    pub fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "postgres")]
            Self::Pg { .. } | Self::PgTestTx { .. } => Dialect::Postgres,
            #[cfg(feature = "sqlite")]
            Self::Sqlite { .. } | Self::SqliteTestTx { .. } => Dialect::Sqlite,
            #[cfg(feature = "mysql")]
            Self::MySql { .. } | Self::MySqlTestTx { .. } => Dialect::MySql,
        }
    }

    /// Returns `true` if this handle wraps an active outer test transaction.
    pub fn is_test_transaction(&self) -> bool {
        match self {
            #[cfg(feature = "postgres")]
            Self::PgTestTx { .. } => true,
            #[cfg(feature = "sqlite")]
            Self::SqliteTestTx { .. } => true,
            #[cfg(feature = "mysql")]
            Self::MySqlTestTx { .. } => true,
            _ => false,
        }
    }

    /// Begins an outer test transaction on a single pinned connection and returns a new
    /// [`Database`] handle bound to it.
    ///
    /// Queries executed against the returned handle run inside that outer transaction, and
    /// nested `transaction` / `transaction_conn` calls automatically use `SAVEPOINT`s so app-level
    /// commits never escape the test transaction. Call [`Database::rollback_test_transaction`]
    /// to discard all writes in O(1) time.
    pub async fn begin_test_transaction(&self) -> Result<Database, DbError> {
        match self {
            #[cfg(feature = "postgres")]
            Self::Pg { pool, .. } => {
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                sqlx::query("BEGIN")
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                Ok(Self::PgTestTx {
                    conn: Arc::new(Mutex::new(conn)),
                    savepoint_seq: Arc::new(AtomicUsize::new(0)),
                    rolled_back: Arc::new(AtomicBool::new(false)),
                    query_count: Arc::new(AtomicUsize::new(0)),
                })
            }
            #[cfg(feature = "sqlite")]
            Self::Sqlite { pool, .. } => {
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                sqlx::query("BEGIN")
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                Ok(Self::SqliteTestTx {
                    conn: Arc::new(Mutex::new(conn)),
                    savepoint_seq: Arc::new(AtomicUsize::new(0)),
                    rolled_back: Arc::new(AtomicBool::new(false)),
                    query_count: Arc::new(AtomicUsize::new(0)),
                })
            }
            #[cfg(feature = "mysql")]
            Self::MySql { pool, .. } => {
                let mut conn = pool
                    .acquire()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                sqlx::query("BEGIN")
                    .execute(&mut *conn)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                Ok(Self::MySqlTestTx {
                    conn: Arc::new(Mutex::new(conn)),
                    savepoint_seq: Arc::new(AtomicUsize::new(0)),
                    rolled_back: Arc::new(AtomicBool::new(false)),
                    query_count: Arc::new(AtomicUsize::new(0)),
                })
            }
            #[cfg(feature = "postgres")]
            Self::PgTestTx { .. } => Err(DbError::TransactionFailed(
                "Database is already in a test transaction".to_string(),
            )),
            #[cfg(feature = "sqlite")]
            Self::SqliteTestTx { .. } => Err(DbError::TransactionFailed(
                "Database is already in a test transaction".to_string(),
            )),
            #[cfg(feature = "mysql")]
            Self::MySqlTestTx { .. } => Err(DbError::TransactionFailed(
                "Database is already in a test transaction".to_string(),
            )),
        }
    }

    /// Rolls back the outer test transaction started by [`Database::begin_test_transaction`].
    ///
    /// Safe to call more than once; subsequent calls are no-ops. Calling this on a normal
    /// pool-backed [`Database`] is also a no-op.
    pub async fn rollback_test_transaction(&self) -> Result<(), DbError> {
        match self {
            #[cfg(feature = "postgres")]
            Self::PgTestTx {
                conn, rolled_back, ..
            } => {
                if rolled_back.swap(true, Ordering::AcqRel) {
                    return Ok(());
                }
                let mut guard = conn.lock().await;
                sqlx::query("ROLLBACK")
                    .execute(&mut **guard)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                Ok(())
            }
            #[cfg(feature = "sqlite")]
            Self::SqliteTestTx {
                conn, rolled_back, ..
            } => {
                if rolled_back.swap(true, Ordering::AcqRel) {
                    return Ok(());
                }
                let mut guard = conn.lock().await;
                sqlx::query("ROLLBACK")
                    .execute(&mut **guard)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                Ok(())
            }
            #[cfg(feature = "mysql")]
            Self::MySqlTestTx {
                conn, rolled_back, ..
            } => {
                if rolled_back.swap(true, Ordering::AcqRel) {
                    return Ok(());
                }
                let mut guard = conn.lock().await;
                sqlx::query("ROLLBACK")
                    .execute(&mut **guard)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn query_count_counter(&self) -> &AtomicUsize {
        match self {
            #[cfg(feature = "postgres")]
            Self::Pg { query_count, .. } | Self::PgTestTx { query_count, .. } => query_count,
            #[cfg(feature = "sqlite")]
            Self::Sqlite { query_count, .. } | Self::SqliteTestTx { query_count, .. } => {
                query_count
            }
            #[cfg(feature = "mysql")]
            Self::MySql { query_count, .. } | Self::MySqlTestTx { query_count, .. } => query_count,
        }
    }

    /// Records one SQL query for test observability.
    #[doc(hidden)]
    pub fn record_query(&self) {
        self.query_count_counter().fetch_add(1, Ordering::Relaxed);
    }

    /// Returns the number of SQL queries recorded by this database handle.
    #[doc(hidden)]
    pub fn query_count(&self) -> usize {
        self.query_count_counter().load(Ordering::Relaxed)
    }

    /// Resets the recorded SQL query count to zero.
    #[doc(hidden)]
    pub fn reset_query_count(&self) {
        self.query_count_counter().store(0, Ordering::Relaxed);
    }

    /// Run `f` inside a PostgreSQL database transaction.
    #[cfg(feature = "postgres")]
    pub async fn transaction<F, T, E>(&self, f: F) -> Result<T, DbError>
    where
        F: for<'c> FnOnce(&'c mut PgConnection) -> BoxFuture<'c, Result<T, E>> + Send,
        T: Send,
        E: Into<DbError> + Send,
    {
        match self {
            Self::Pg { pool, .. } => {
                let mut tx = pool
                    .begin()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let res = f(&mut tx).await;
                match res {
                    Ok(val) => {
                        tx.commit()
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;
                        Err(err.into())
                    }
                }
            }
            Self::PgTestTx {
                conn,
                savepoint_seq,
                ..
            } => {
                let mut guard = conn.lock().await;
                let sp = format!(
                    "djangors_sp_{}",
                    savepoint_seq.fetch_add(1, Ordering::Relaxed)
                );
                let quoted = Dialect::Postgres.quote_ident(&sp);
                sqlx::query(sqlx::AssertSqlSafe(format!("SAVEPOINT {quoted}")))
                    .execute(&mut **guard)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let res = f(&mut guard).await;
                match res {
                    Ok(val) => {
                        sqlx::query(sqlx::AssertSqlSafe(format!("RELEASE SAVEPOINT {quoted}")))
                            .execute(&mut **guard)
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                            "ROLLBACK TO SAVEPOINT {quoted}"
                        )))
                        .execute(&mut **guard)
                        .await;
                        let _ =
                            sqlx::query(sqlx::AssertSqlSafe(format!("RELEASE SAVEPOINT {quoted}")))
                                .execute(&mut **guard)
                                .await;
                        Err(err.into())
                    }
                }
            }
            #[cfg(feature = "sqlite")]
            Self::Sqlite { .. } | Self::SqliteTestTx { .. } => Err(DbError::TransactionFailed(
                "PostgreSQL PgConnection transaction called on a SQLite Database".to_string(),
            )),
            #[cfg(feature = "mysql")]
            Self::MySql { .. } | Self::MySqlTestTx { .. } => Err(DbError::TransactionFailed(
                "PostgreSQL PgConnection transaction called on a MySQL Database".to_string(),
            )),
        }
    }

    /// Run `f` inside a PostgreSQL database transaction with an explicit transaction isolation level.
    #[cfg(feature = "postgres")]
    pub async fn transaction_with_isolation<F, T, E>(
        &self,
        level: IsolationLevel,
        f: F,
    ) -> Result<T, DbError>
    where
        F: for<'c> FnOnce(&'c mut PgConnection) -> BoxFuture<'c, Result<T, E>> + Send,
        T: Send,
        E: Into<DbError> + Send,
    {
        match self {
            Self::Pg { pool, .. } => {
                let mut tx = pool
                    .begin()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let sql = isolation_level_sql(level);
                tx.execute(sql)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;

                let res = f(&mut tx).await;
                match res {
                    Ok(val) => {
                        tx.commit()
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;
                        Err(err.into())
                    }
                }
            }
            // In test-tx mode the outer transaction is already active, so PostgreSQL
            // forbids `SET TRANSACTION ISOLATION LEVEL`; run inside a savepoint instead.
            Self::PgTestTx { .. } => self.transaction(f).await,
            #[cfg(feature = "sqlite")]
            Self::Sqlite { .. } | Self::SqliteTestTx { .. } => Err(DbError::TransactionFailed(
                "PostgreSQL transaction_with_isolation called on a SQLite Database".to_string(),
            )),
            #[cfg(feature = "mysql")]
            Self::MySql { .. } | Self::MySqlTestTx { .. } => Err(DbError::TransactionFailed(
                "PostgreSQL transaction_with_isolation called on a MySQL Database".to_string(),
            )),
        }
    }

    /// Run `f` inside a transaction on any enabled backend.
    pub async fn transaction_conn<F, T, E>(&self, f: F) -> Result<T, DbError>
    where
        F: for<'c> FnOnce(&'c mut Conn<'c>) -> BoxFuture<'c, Result<T, E>> + Send,
        T: Send,
        E: Into<DbError> + Send,
    {
        macro_rules! run_test_savepoint {
            ($conn:expr, $seq:expr, $variant:ident, $dialect:expr) => {{
                let mut guard = $conn.lock().await;
                let sp = format!("djangors_sp_{}", $seq.fetch_add(1, Ordering::Relaxed));
                let quoted = $dialect.quote_ident(&sp);
                sqlx::query(sqlx::AssertSqlSafe(format!("SAVEPOINT {quoted}")))
                    .execute(&mut **guard)
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let res = {
                    let mut tx_conn = Conn::$variant(&mut **guard);
                    f(&mut tx_conn).await
                };
                match res {
                    Ok(val) => {
                        sqlx::query(sqlx::AssertSqlSafe(format!("RELEASE SAVEPOINT {quoted}")))
                            .execute(&mut **guard)
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                            "ROLLBACK TO SAVEPOINT {quoted}"
                        )))
                        .execute(&mut **guard)
                        .await;
                        let _ =
                            sqlx::query(sqlx::AssertSqlSafe(format!("RELEASE SAVEPOINT {quoted}")))
                                .execute(&mut **guard)
                                .await;
                        Err(err.into())
                    }
                }
            }};
        }

        match self {
            #[cfg(feature = "postgres")]
            Self::Pg { pool, .. } => {
                let mut tx = pool
                    .begin()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let mut conn = Conn::PgTx(&mut tx);
                let res = f(&mut conn).await;
                match res {
                    Ok(val) => {
                        tx.commit()
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;
                        Err(err.into())
                    }
                }
            }
            #[cfg(feature = "postgres")]
            Self::PgTestTx {
                conn,
                savepoint_seq,
                ..
            } => run_test_savepoint!(conn, savepoint_seq, PgTx, Dialect::Postgres),
            #[cfg(feature = "sqlite")]
            Self::Sqlite { pool, .. } => {
                let mut tx = pool
                    .begin()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let mut conn = Conn::SqliteTx(&mut tx);
                let res = f(&mut conn).await;
                match res {
                    Ok(val) => {
                        tx.commit()
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;
                        Err(err.into())
                    }
                }
            }
            #[cfg(feature = "sqlite")]
            Self::SqliteTestTx {
                conn,
                savepoint_seq,
                ..
            } => run_test_savepoint!(conn, savepoint_seq, SqliteTx, Dialect::Sqlite),
            #[cfg(feature = "mysql")]
            Self::MySql { pool, .. } => {
                let mut tx = pool
                    .begin()
                    .await
                    .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                let mut conn = Conn::MySqlTx(&mut tx);
                let res = f(&mut conn).await;
                match res {
                    Ok(val) => {
                        tx.commit()
                            .await
                            .map_err(|e| DbError::TransactionFailed(e.to_string()))?;
                        Ok(val)
                    }
                    Err(err) => {
                        let _ = tx.rollback().await;
                        Err(err.into())
                    }
                }
            }
            #[cfg(feature = "mysql")]
            Self::MySqlTestTx {
                conn,
                savepoint_seq,
                ..
            } => run_test_savepoint!(conn, savepoint_seq, MySqlTx, Dialect::MySql),
        }
    }
}

#[cfg(test)]
#[path = "database_tests.rs"]
mod tests;
