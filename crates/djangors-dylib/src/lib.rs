#![deny(missing_docs)]
//! Dynamic-linking container crate for Djangors development builds.
//!
//! When enabled through `djangors`'s `dynamic_linking` feature, Cargo builds
//! the framework crates and their shared third-party dependencies once as a
//! single shared library (`libdjangors_dylib.so` / `.dylib`) so incremental
//! edits in user application crates avoid re-linking the entire dependency tree.

#[allow(unused_imports)]
use djangors_core as _;
#[allow(unused_imports)]
use djangors_db as _;
#[allow(unused_imports)]
use djangors_orm as _;

#[cfg(feature = "admin")]
#[allow(unused_imports)]
use djangors_admin as _;
#[cfg(feature = "auth")]
#[allow(unused_imports)]
use djangors_auth as _;
#[cfg(feature = "cache")]
#[allow(unused_imports)]
use djangors_cache as _;
#[cfg(feature = "flags")]
#[allow(unused_imports)]
use djangors_contrib_flags as _;
#[cfg(feature = "gis")]
#[allow(unused_imports)]
use djangors_contrib_gis as _;
#[cfg(feature = "graphql")]
#[allow(unused_imports)]
use djangors_contrib_graphql as _;
#[cfg(feature = "grpc")]
#[allow(unused_imports)]
use djangors_contrib_grpc as _;
#[cfg(feature = "history")]
#[allow(unused_imports)]
use djangors_contrib_history as _;
#[cfg(feature = "notifications")]
#[allow(unused_imports)]
use djangors_contrib_notifications as _;
#[cfg(any(feature = "oauth-client", feature = "oauth-provider"))]
#[allow(unused_imports)]
use djangors_contrib_oauth as _;
#[cfg(feature = "orgs")]
#[allow(unused_imports)]
use djangors_contrib_orgs as _;
#[cfg(feature = "payments")]
#[allow(unused_imports)]
use djangors_contrib_payments as _;
#[cfg(feature = "saml")]
#[allow(unused_imports)]
use djangors_contrib_saml as _;
#[cfg(feature = "sites")]
#[allow(unused_imports)]
use djangors_contrib_sites as _;
#[cfg(feature = "tenancy")]
#[allow(unused_imports)]
use djangors_contrib_tenancy as _;
#[cfg(feature = "webhooks")]
#[allow(unused_imports)]
use djangors_contrib_webhooks as _;
#[cfg(feature = "forms")]
#[allow(unused_imports)]
use djangors_forms as _;
#[cfg(feature = "i18n")]
#[allow(unused_imports)]
use djangors_i18n as _;
#[cfg(feature = "mail")]
#[allow(unused_imports)]
use djangors_mail as _;
#[cfg(feature = "migrations")]
#[allow(unused_imports)]
use djangors_migrations as _;
#[cfg(feature = "pdf")]
#[allow(unused_imports)]
use djangors_pdf as _;
#[cfg(feature = "rest")]
#[allow(unused_imports)]
use djangors_rest as _;
#[cfg(feature = "sessions")]
#[allow(unused_imports)]
use djangors_sessions as _;
#[cfg(feature = "staticfiles")]
#[allow(unused_imports)]
use djangors_staticfiles as _;
#[cfg(feature = "tasks")]
#[allow(unused_imports)]
use djangors_tasks as _;
#[cfg(feature = "template")]
#[allow(unused_imports)]
use djangors_template as _;

/// Returns `true` when the `djangors-dylib` shared library is linked.
pub fn is_dynamic_linked() -> bool {
    true
}
