//! Non-generic runtime helpers invoked by `#[derive(Model)]` generated methods.
//!
//! Keeping SQL formatting, signal dispatch, and cache invalidation in this
//! module ensures they are compiled once inside `djangors-orm` rather than
//! re-expanded and re-compiled in every user model.

use crate::error::OrmError;
use crate::expr::Value;
use crate::signals::{ModelSignal, ModelSignalPayload};
use djangors_db::{BindValue, Database, DbRow};
use std::future::Future;
use std::pin::Pin;

/// Pinned boxed future returned by non-async `#[derive(Model)]` persistence methods.
///
/// Returning a concrete boxed trait object from a single runtime helper eliminates
/// per-model `async fn` state machines during typechecking and borrow-checking.
pub type ModelFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, OrmError>> + Send + 'a>>;

/// Returns an immediately-ready error [`ModelFuture`] without allocating an async state machine.
pub fn ready_err<'a, T: Send + 'a>(err: OrmError) -> ModelFuture<'a, T> {
    Box::pin(std::future::ready(Err(err)))
}

/// Executes a `#[derive(Model)]` `INSERT` and invalidates the table query cache.
pub async fn insert_model(
    table_name: &'static str,
    save_cols: &[&str],
    bind_values: &[BindValue],
    db: &Database,
    pre_save: &'static ModelSignal<ModelSignalPayload>,
    pre_values: ModelSignalPayload,
) -> Result<DbRow, OrmError> {
    pre_save.send(pre_values).await;
    let dialect = db.dialect();
    let sql = if save_cols.is_empty() {
        format!("INSERT INTO {table_name} DEFAULT VALUES RETURNING *")
    } else {
        let placeholders: Vec<String> = (1..=save_cols.len())
            .map(|i| dialect.placeholder(i))
            .collect();
        let save_cols_quoted: Vec<String> = save_cols.iter().map(|c| format!("\"{c}\"")).collect();
        format!(
            "INSERT INTO {table_name} ({}) VALUES ({}) RETURNING *",
            save_cols_quoted.join(", "),
            placeholders.join(", ")
        )
    };
    let row = db.conn().fetch_one(&sql, bind_values).await?;
    crate::query_cache::invalidate_table(table_name);
    Ok(row)
}

/// Executes a `#[derive(Model)]` `UPDATE` by primary key, firing `pre_save`/`post_save` signals.
#[allow(clippy::too_many_arguments)]
pub async fn update_model(
    table_name: &'static str,
    model_name: &'static str,
    update_cols: &[&str],
    pk_col: &str,
    bind_values: &[BindValue],
    db: &Database,
    pre_save: &'static ModelSignal<ModelSignalPayload>,
    post_save: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> Result<(), OrmError> {
    pre_save.send(values.clone()).await;
    let dialect = db.dialect();
    let set_clauses: Vec<String> = update_cols
        .iter()
        .enumerate()
        .map(|(i, col)| format!("\"{col}\" = {}", dialect.placeholder(i + 1)))
        .collect();
    let pk_placeholder = dialect.placeholder(update_cols.len() + 1);
    let sql = format!(
        "UPDATE {table_name} SET {} WHERE \"{pk_col}\" = {pk_placeholder}",
        set_clauses.join(", ")
    );
    let rows_affected = db.conn().execute(&sql, bind_values).await?;
    if rows_affected == 0 {
        Err(OrmError::NotFound { model: model_name })
    } else {
        crate::query_cache::invalidate_table(table_name);
        post_save.send(values).await;
        Ok(())
    }
}

/// Executes a hard `DELETE` by primary key, firing `pre_delete`/`post_delete` signals.
#[allow(clippy::too_many_arguments)]
pub async fn delete_model_hard(
    table_name: &'static str,
    model_name: &'static str,
    pk_col: &str,
    pk_value: BindValue,
    db: &Database,
    pre_delete: &'static ModelSignal<ModelSignalPayload>,
    post_delete: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> Result<(), OrmError> {
    pre_delete.send(values.clone()).await;
    let dialect = db.dialect();
    let sql = format!(
        "DELETE FROM {table_name} WHERE \"{pk_col}\" = {}",
        dialect.placeholder(1)
    );
    let rows_affected = db.conn().execute(&sql, &[pk_value]).await?;
    if rows_affected == 0 {
        Err(OrmError::NotFound { model: model_name })
    } else {
        crate::query_cache::invalidate_table(table_name);
        post_delete.send(values).await;
        Ok(())
    }
}

/// Executes a soft-delete `UPDATE` by primary key, firing `pre_delete`/`post_delete` signals.
#[allow(clippy::too_many_arguments)]
pub async fn delete_model_soft(
    table_name: &'static str,
    model_name: &'static str,
    deleted_col: &str,
    pk_col: &str,
    pk_value: BindValue,
    db: &Database,
    pre_delete: &'static ModelSignal<ModelSignalPayload>,
    post_delete: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> Result<(), OrmError> {
    pre_delete.send(values.clone()).await;
    let dialect = db.dialect();
    let sql = format!(
        "UPDATE {table_name} SET \"{deleted_col}\" = {} WHERE \"{pk_col}\" = {} AND \"{deleted_col}\" IS NULL",
        dialect.placeholder(1),
        dialect.placeholder(2)
    );
    let now = Value::DateTime(chrono::Utc::now());
    let bind_values = vec![BindValue::from(now), pk_value];
    let rows_affected = db.conn().execute(&sql, &bind_values).await?;
    if rows_affected == 0 {
        Err(OrmError::NotFound { model: model_name })
    } else {
        crate::query_cache::invalidate_table(table_name);
        post_delete.send(values).await;
        Ok(())
    }
}

/// Restores a soft-deleted row by primary key and returns the reloaded [`DbRow`].
#[allow(clippy::too_many_arguments)]
pub async fn restore_model(
    table_name: &'static str,
    model_name: &'static str,
    deleted_col: &str,
    pk_col: &str,
    pk_value: BindValue,
    db: &Database,
    pre_save: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> Result<DbRow, OrmError> {
    pre_save.send(values).await;
    let dialect = db.dialect();
    let sql = format!(
        "UPDATE {table_name} SET \"{deleted_col}\" = NULL WHERE \"{pk_col}\" = {} AND \"{deleted_col}\" IS NOT NULL",
        dialect.placeholder(1)
    );
    let rows_affected = db
        .conn()
        .execute(&sql, std::slice::from_ref(&pk_value))
        .await?;
    if rows_affected == 0 {
        Err(OrmError::NotFound { model: model_name })
    } else {
        crate::query_cache::invalidate_table(table_name);
        let select_sql = format!(
            "SELECT * FROM {table_name} WHERE \"{pk_col}\" = {}",
            dialect.placeholder(1)
        );
        Ok(db.conn().fetch_one(&select_sql, &[pk_value]).await?)
    }
}

/// Boxed `save` runtime helper invoked by `#[derive(Model)]` generated methods.
#[allow(clippy::too_many_arguments)]
pub fn save_model_boxed<'a, T: Send + 'static>(
    table_name: &'static str,
    save_cols: &'static [&'static str],
    bind_values: Vec<BindValue>,
    db: &'a Database,
    pre_save: &'static ModelSignal<ModelSignalPayload>,
    post_save: &'static ModelSignal<ModelSignalPayload>,
    pre_values: ModelSignalPayload,
    from_row: fn(&DbRow) -> Result<T, OrmError>,
    field_values: fn(&T) -> ModelSignalPayload,
) -> ModelFuture<'a, T> {
    Box::pin(async move {
        let row = insert_model(
            table_name,
            save_cols,
            &bind_values,
            db,
            pre_save,
            pre_values,
        )
        .await?;
        let saved = from_row(&row)?;
        post_save.send(field_values(&saved)).await;
        Ok(saved)
    })
}

/// Boxed `update` runtime helper invoked by `#[derive(Model)]` generated methods.
#[allow(clippy::too_many_arguments)]
pub fn update_model_boxed<'a>(
    table_name: &'static str,
    model_name: &'static str,
    update_cols: &'static [&'static str],
    pk_col: &'static str,
    bind_values: Vec<BindValue>,
    db: &'a Database,
    pre_save: &'static ModelSignal<ModelSignalPayload>,
    post_save: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> ModelFuture<'a, ()> {
    Box::pin(async move {
        update_model(
            table_name,
            model_name,
            update_cols,
            pk_col,
            &bind_values,
            db,
            pre_save,
            post_save,
            values,
        )
        .await
    })
}

/// Boxed hard `delete` runtime helper invoked by `#[derive(Model)]` generated methods.
#[allow(clippy::too_many_arguments)]
pub fn delete_model_hard_boxed<'a>(
    table_name: &'static str,
    model_name: &'static str,
    pk_col: &'static str,
    pk_value: BindValue,
    db: &'a Database,
    pre_delete: &'static ModelSignal<ModelSignalPayload>,
    post_delete: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> ModelFuture<'a, ()> {
    Box::pin(async move {
        delete_model_hard(
            table_name,
            model_name,
            pk_col,
            pk_value,
            db,
            pre_delete,
            post_delete,
            values,
        )
        .await
    })
}

/// Boxed soft `delete` runtime helper invoked by `#[derive(Model)]` generated methods.
#[allow(clippy::too_many_arguments)]
pub fn delete_model_soft_boxed<'a>(
    table_name: &'static str,
    model_name: &'static str,
    deleted_col: &'static str,
    pk_col: &'static str,
    pk_value: BindValue,
    db: &'a Database,
    pre_delete: &'static ModelSignal<ModelSignalPayload>,
    post_delete: &'static ModelSignal<ModelSignalPayload>,
    values: ModelSignalPayload,
) -> ModelFuture<'a, ()> {
    Box::pin(async move {
        delete_model_soft(
            table_name,
            model_name,
            deleted_col,
            pk_col,
            pk_value,
            db,
            pre_delete,
            post_delete,
            values,
        )
        .await
    })
}

/// Boxed `restore` runtime helper invoked by `#[derive(Model)]` generated methods.
#[allow(clippy::too_many_arguments)]
pub fn restore_model_boxed<'a, T: 'a>(
    table_name: &'static str,
    model_name: &'static str,
    deleted_col: &'static str,
    pk_col: &'static str,
    pk_value: BindValue,
    db: &'a Database,
    pre_save: &'static ModelSignal<ModelSignalPayload>,
    post_save: &'static ModelSignal<ModelSignalPayload>,
    pre_values: ModelSignalPayload,
    from_row: fn(&DbRow) -> Result<T, OrmError>,
    field_values: fn(&T) -> ModelSignalPayload,
) -> ModelFuture<'a, ()> {
    Box::pin(async move {
        let row = restore_model(
            table_name,
            model_name,
            deleted_col,
            pk_col,
            pk_value,
            db,
            pre_save,
            pre_values,
        )
        .await?;
        let post_payload = {
            let restored = from_row(&row)?;
            field_values(&restored)
        };
        post_save.send(post_payload).await;
        Ok(())
    })
}
