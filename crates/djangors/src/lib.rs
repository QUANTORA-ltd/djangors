#![deny(missing_docs)]
//! The Django of Rust: batteries-included web framework — ORM, migrations, admin, forms, auth, background tasks.

/// Background task execution and scheduling.
#[cfg(feature = "tasks")]
pub use djangors_tasks as tasks;

/// Django-style administration site and model administration.
#[cfg(feature = "admin")]
pub use djangors_admin as admin;
/// Authentication backends and user authentication events.
#[cfg(feature = "auth")]
pub use djangors_auth as auth;
/// In-memory, database, and Redis cache backends.
#[cfg(feature = "cache")]
pub use djangors_cache as cache;
/// DB and cache-backed feature flags and gradual rollouts.
#[cfg(feature = "flags")]
pub use djangors_contrib_flags as flags;
/// GeoDjango-equivalent geospatial types and PostGIS SQL helpers.
#[cfg(feature = "gis")]
pub use djangors_contrib_gis as gis;
/// Optional `async-graphql` adapter (`graphql` feature).
#[cfg(feature = "graphql")]
pub use djangors_contrib_graphql as graphql;
/// Optional `tonic` gRPC adapter and hybrid HTTP/gRPC server (`grpc` feature).
#[cfg(feature = "grpc")]
pub use djangors_contrib_grpc as grpc;
/// Model history: records every create, update, and delete of chosen models.
#[cfg(feature = "history")]
pub use djangors_contrib_history as history;
/// Multi-channel notification dispatcher and in-app inbox.
#[cfg(feature = "notifications")]
pub use djangors_contrib_notifications as notifications;
/// OAuth 2.0 and OpenID Connect social login and provider endpoints.
#[cfg(any(feature = "oauth-client", feature = "oauth-provider"))]
pub use djangors_contrib_oauth as oauth;
/// Organizations, teams, roles, and memberships.
#[cfg(feature = "orgs")]
pub use djangors_contrib_orgs as orgs;
/// Payment provider integration (Paystack, Bachs) with idempotent transaction recording.
#[cfg(feature = "payments")]
pub use djangors_contrib_payments as payments;
/// Pure-Rust SAML 2.0 Service Provider single sign-on endpoints.
#[cfg(feature = "saml")]
pub use djangors_contrib_saml as saml;
/// Multi-domain Sites framework (`django.contrib.sites` equivalent).
#[cfg(feature = "sites")]
pub use djangors_contrib_sites as sites;
/// Multi-tenancy: tenant model, membership-verified request scoping.
#[cfg(feature = "tenancy")]
pub use djangors_contrib_tenancy as tenancy;
/// Outbound signed webhooks engine with retries and replay.
#[cfg(feature = "webhooks")]
pub use djangors_contrib_webhooks as webhooks;
/// Core HTTP types: Router, Request, Response, middleware, and settings.
pub use djangors_core as core;
/// Re-export of `schemars` for OpenAPI schema generation.
pub use djangors_core::schemars;
/// Database configuration and connection abstractions.
pub use djangors_db as db;
/// Form fields, validation, and form errors.
#[cfg(feature = "forms")]
pub use djangors_forms as forms;
/// Internationalization catalogs, locales, and middleware.
#[cfg(feature = "i18n")]
pub use djangors_i18n as i18n;
/// Mail messages and delivery backends.
#[cfg(feature = "mail")]
pub use djangors_mail as mail;
/// Database migration operations and planning.
#[cfg(feature = "migrations")]
pub use djangors_migrations as migrations;
/// ORM models, querysets, expressions, and metadata.
pub use djangors_orm as orm;
/// Typed PDF generation for report cards, invoices, and receipts.
#[cfg(feature = "pdf")]
pub use djangors_pdf as pdf;
/// REST serialization, authentication, and permissions.
#[cfg(feature = "rest")]
pub use djangors_rest as rest;
/// Typed endpoint attribute macros and `#[derive(JsonSchema)]` derive macro.
#[cfg(feature = "rest")]
pub use djangors_rest::{endpoint, router, JsonSchema};
/// Session storage and signed cookie sessions.
#[cfg(feature = "sessions")]
pub use djangors_sessions as sessions;
/// Static-file collection, storage, and serving.
#[cfg(feature = "staticfiles")]
pub use djangors_staticfiles as staticfiles;
/// Template rendering engine and filters.
#[cfg(feature = "template")]
pub use djangors_template as template;

/// Forces dynamic linking of the Djangors dependency graph in development builds.
#[cfg(feature = "dynamic_linking")]
#[allow(unused_imports)]
use djangors_dylib as _;

#[cfg(test)]
mod tests;
