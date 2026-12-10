#![deny(missing_docs)]
//! Proc macros for the Djangors web framework
//!
//! Provides procedural derive macros `#[derive(Model)]` and `#[derive(Form)]`,
//! as well as attribute macros like `#[task]`.

use proc_macro::TokenStream;
use syn::{parse_macro_input, DeriveInput};

mod endpoint;
mod factory;
mod form;
mod json_schema;
mod management_command;
mod model;
mod settings;
mod task;
mod test_macro;

/// Derive macro for model factories (`#[derive(Factory)]`).
///
/// Generates a `<Model>Factory` builder struct and `Model::factory()` constructor
/// with sensible per-field defaults and `.with_<field>(...)`, `.build()`,
/// `.create(&db)`, and `.create_many(&db, count)` helpers.
#[proc_macro_derive(Factory, attributes(djangors))]
pub fn derive_factory(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    factory::expand_derive_factory(input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Derive macro for `Model` structs in the Djangors ORM.
///
/// Automatically generates table metadata, column mappings, and `QuerySet` helpers
/// for a struct representing a database table.
///
/// # Requirements and Constraints
/// Every `Model` struct must have an explicit primary key designated with `#[djangors(primary_key)]`,
/// or contain a field named `id` of an integer type.
#[proc_macro_derive(Model, attributes(djangors))]
pub fn derive_model(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    model::expand_derive_model(input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Derive macro for `Form` structs in Djangors.
///
/// Generates field-level validation and form cleaning methods for HTTP input mapping.
#[proc_macro_derive(Form, attributes(djangors))]
pub fn derive_form(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    form::expand_derive_form(input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Derive macro for typed, validated application settings structs.
///
/// The Djangors equivalent of `pydantic-settings`/`django-environ`: reads each
/// field from an environment variable, coercing it into the field's declared
/// type, with a compile-time-checked set of supported types (see
/// `djangors_core::settings::FromSettingsValue`) rather than the runtime-only
/// validation those Python tools provide.
///
/// ```ignore
/// #[derive(Settings, Debug)]
/// #[djangors(prefix = "MYAPP")]
/// struct MySettings {
///     api_key: String,                        // required - errors if MYAPP_API_KEY is unset
///     #[djangors(default = "https://api.example.com".to_string())]
///     base_url: String,                        // falls back to the default if unset
///     #[djangors(default = 30)]
///     timeout_secs: u64,
///     feature_flag: Option<bool>,               // None if MYAPP_FEATURE_FLAG is unset
/// }
///
/// let settings = MySettings::load()?;
/// ```
///
/// Field types must implement `djangors_core::settings::FromSettingsValue`
/// (implemented for `String`, `bool`, every built-in integer/float type, and
/// `Vec<String>` as a comma-separated list) or be `Option<T>` where `T` does.
#[proc_macro_derive(Settings, attributes(djangors))]
pub fn derive_settings(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    settings::expand_derive_settings(input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Attribute macro for registering background tasks.
///
/// Uses `inventory` for distributed task handler registration at link time,
/// allowing tasks to be invoked asynchronously across worker processes.
#[proc_macro_attribute]
pub fn task(attr: TokenStream, item: TokenStream) -> TokenStream {
    task::expand_task(attr.into(), item.into())
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Attribute macro for registering custom management commands.
///
/// Mirrors the `#[task]` macro structure: generates a wrapper function plus an
/// `inventory::submit!` block referencing `djangors_core::ManagementCommandRegistration`.
///
/// # Example
/// ```ignore
/// #[management_command]
/// async fn seed_data(args: Vec<String>) {
///     // custom logic here
/// }
///
/// #[management_command(name = "load")]
/// async fn load_fixtures(args: Vec<String>) {
///     // custom logic here
/// }
/// ```
#[proc_macro_attribute]
pub fn management_command(attr: TokenStream, item: TokenStream) -> TokenStream {
    management_command::expand_management_command(attr.into(), item.into())
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Derive macro for JSON Schema generation (`#[derive(JsonSchema)]`), producing
/// `djangors_core::schemars::JsonSchema` implementations compatible with OpenAPI 3.1.
#[proc_macro_derive(JsonSchema, attributes(serde, schemars, djangors))]
pub fn derive_json_schema(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    json_schema::expand_derive_json_schema(input)
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Attribute macro declaring typed HTTP endpoint metadata on a Djangors handler function.
///
/// Leaves the annotated `async fn(Request, PathParams) -> Result<Response, DjangorsError>`
/// untouched while submitting a `djangors_core::EndpointRegistration`
/// via `inventory` so `Router` prefix tracking and `dj openapi --typescript` can emit exact
/// OpenAPI operations and typed TypeScript clients.
///
/// # Example
/// ```ignore
/// #[derive(Serialize, JsonSchema)]
/// pub struct ReceiptOut {
///     reference: String,
///     amount: Decimal,
///     paid_at: DateTime<Utc>,
/// }
///
/// #[endpoint(GET, "/payments/{id}/receipt", response = ReceiptOut)]
/// pub async fn receipt(req: Request, params: PathParams) -> Result<Response, DjangorsError> {
///     ...
/// }
/// ```
#[proc_macro_attribute]
pub fn endpoint(attr: TokenStream, item: TokenStream) -> TokenStream {
    endpoint::expand_endpoint(attr.into(), item.into())
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Attribute macro marking a `fn() -> Router` builder so `dj openapi` executes it when
/// `DJANGORS_INTROSPECT_OPENAPI=1` is set to resolve exact `Router::mount` prefixes.
#[proc_macro_attribute]
pub fn router(attr: TokenStream, item: TokenStream) -> TokenStream {
    endpoint::expand_router(attr.into(), item.into())
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}

/// Attribute macro for zero-boilerplate async database tests (`#[djangors_test::test]`).
///
/// Supports:
/// - `#[djangors_test::test]` on a zero-argument `async fn` (runs under `tokio::test`)
/// - `#[djangors_test::test]` on `async fn my_test(db: TestTransaction)` (provisions an
///   isolated database and wraps the test in an O(1) rollback transaction)
/// - `#[djangors_test::test(schema = setup_fn)]` on `async fn my_test(db: TestTransaction)`
///   (initializes `setup_fn(&Database)` **once** per worker process and gives every test
///   its own O(1)-rollback [`TestTransaction`](djangors_test::TestTransaction))
#[proc_macro_attribute]
pub fn test(attr: TokenStream, item: TokenStream) -> TokenStream {
    test_macro::expand_test(attr.into(), item.into())
        .unwrap_or_else(|err| err.to_compile_error())
        .into()
}
