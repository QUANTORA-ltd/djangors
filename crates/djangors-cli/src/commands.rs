//! Stub implementations for all dj subcommands.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub(crate) fn validate_project_name(name: &str) -> Result<(), String> {
    let path = std::path::Path::new(name);
    let crate_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid project name '{name}'"))?;

    if crate_name.is_empty() {
        return Err("project name cannot be empty".to_string());
    }
    if !crate_name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "invalid project name '{crate_name}': project names may only contain ASCII letters, numbers, underscores, and hyphens"
        ));
    }
    if crate_name.chars().next().unwrap().is_ascii_digit() {
        return Err(format!(
            "invalid project name '{crate_name}': project name cannot start with a digit"
        ));
    }
    Ok(())
}

pub(crate) fn djangors_crates_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("djangors-cli has a parent directory")
        .to_path_buf()
}

/// How the generated project should depend on `djangors-core`.
///
/// `dj new` is compiled both ways: as `cargo run -p djangors-cli` from inside a clone of the
/// real monorepo (the workflow this project's own contributors and tests use), and as a
/// standalone `dj` binary from `cargo install djangors-cli` against the published crates.io
/// package (the workflow every real end user is expected to use, matching `pip install django`).
/// `CARGO_MANIFEST_DIR` is baked in at compile time either way, but it only points at a real
/// sibling `crates/` checkout in the first case - from a crates.io install it resolves to the
/// registry cache, where the actual on-disk directory is named `djangors-core-X.Y.Z` (with the
/// version suffix), not `djangors-core`, so a path dependency there is always broken. Check at
/// runtime whether that sibling directory genuinely exists (not just trusting the compile-time
/// path blindly) and fall back to a real version dependency pinned to this exact `djangors-cli`
/// build's own version - since every crate in the workspace shares one version number, that pin
/// is always the right one.
pub(crate) enum CoreDependency {
    /// A contributor running from inside the cloned monorepo: pick up local changes immediately.
    Path(std::path::PathBuf),
    /// A real end user's `cargo install djangors-cli`: pin to the matching published version.
    Version(&'static str),
}

pub(crate) fn resolve_core_dependency() -> CoreDependency {
    resolve_core_dependency_at(djangors_crates_dir())
}

/// The testable half of [`resolve_core_dependency`]: takes the candidate crates directory as a
/// parameter instead of hardcoding the compile-time path, so both branches (a real sibling
/// checkout present vs. absent) can be exercised directly against a real temp directory.
fn resolve_core_dependency_at(crates_dir: std::path::PathBuf) -> CoreDependency {
    if crates_dir
        .join("djangors-core")
        .join("Cargo.toml")
        .is_file()
    {
        CoreDependency::Path(crates_dir)
    } else {
        CoreDependency::Version(env!("CARGO_PKG_VERSION"))
    }
}

pub(crate) fn require_project_root() -> Result<(), String> {
    if !Path::new("Cargo.toml").is_file() || !Path::new("djangors.toml").is_file() {
        return Err("not a Djangors project (expected Cargo.toml and djangors.toml)".into());
    }
    Ok(())
}

/// Create a new Djangors project using the minimal starter.
#[allow(dead_code)]
pub fn new(name: &str) -> Result<(), String> {
    new_with_starter(name, crate::cli::StarterKit::Minimal)
}

/// Create a new Djangors project with the specified starter kit.
#[allow(dead_code)]
pub fn new_with_starter(name: &str, starter: crate::cli::StarterKit) -> Result<(), String> {
    new_with_options(name, starter, None)
}

/// Create a new Djangors project with the specified starter kit and optional CI workflow.
pub fn new_with_options(
    name: &str,
    starter: crate::cli::StarterKit,
    ci: Option<crate::cli::CiProvider>,
) -> Result<(), String> {
    let target_dir = std::path::Path::new(name);
    let crate_name = target_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid project name '{name}'"))?;

    validate_project_name(name)?;

    // The seed script is built as a second binary named `seed`, which would collide with a
    // project of the same name.
    if crate_name == "seed" {
        return Err("project name 'seed' is reserved: it clashes with the seed binary".into());
    }

    if target_dir.exists() {
        return Err(format!("destination '{name}' already exists"));
    }

    let core_dep = resolve_core_dependency();
    let (djangors_core_dep, djangors_db_dep) = match &core_dep {
        CoreDependency::Path(crates_dir) => (
            format!(
                "{{ path = \"{}/djangors-core\" }}",
                crates_dir.to_string_lossy()
            ),
            format!(
                "{{ path = \"{}/djangors-db\" }}",
                crates_dir.to_string_lossy()
            ),
        ),
        CoreDependency::Version(version) => (format!("\"{version}\""), format!("\"{version}\"")),
    };

    let cargo_toml = format!(
        r#"[package]
name = "{crate_name}"
version = "0.1.0"
edition = "2021"
publish = false
default-run = "{crate_name}"

[[bin]]
name = "{crate_name}"
path = "src/main.rs"

[dependencies]
djangors-core = {djangors_core_dep}
djangors-db = {djangors_db_dep}
tokio = {{ version = "1", features = ["rt-multi-thread", "macros", "signal"] }}
tower = {{ version = "0.5", features = ["util"] }}

[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = 0

[profile.release]
opt-level = "z"
lto = "thin"
strip = true
codegen-units = 1
panic = "abort"
"#
    );

    // App code lives in the library crate (src/lib.rs) so the server binary and the
    // seed binary (src/bin/seed.rs) can both use it.
    let lib_ident = crate_name.replace('-', "_");
    let lib_rs = r#"//! The application: models, views and anything else both binaries need.
//! `src/main.rs` (the server) and `src/bin/seed.rs` (`dj seed`) import from here.

pub mod views;
"#;

    let main_rs =
        r#"use djangors_core::{Djangors, DjangorsError, DjangorsSettings, HealthChecks, Router};

use __LIB__::views;

#[tokio::main]
async fn main() -> Result<(), DjangorsError> {
    djangors_core::introspect_models_if_requested();
    djangors_core::run_management_command_if_requested().await;
    djangors_core::logging::init_dev_logging();

    let (settings, warnings) = DjangorsSettings::load()?;
    for w in warnings {
        eprintln!("settings warning: {w}");
    }

    let router = Router::new()
        .get("/", views::welcome)
        .health(HealthChecks::new());
    let router_service = djangors_core::router::RouterService::new(router, settings.debug);

    let service = tower::ServiceBuilder::new()
        .layer(djangors_core::middleware::security_headers_layer())
        .service(router_service);

    Djangors::new(settings, Router::new()).run_service(service).await
}
"#
        .replace("__LIB__", &lib_ident);

    let seed_rs = r#"//! Seed data for development databases. Run it with `dj seed`.
//!
//! This is an ordinary binary. It connects to the database named by `DATABASE_URL` and
//! creates the rows a development environment needs. `dj seed` refuses to run when
//! `DJANGORS_DEBUG=false` unless you pass `--force`.
//!
//! Your models are in the library crate: import them with `use __LIB__::...`.

use djangors_db::config::DatabaseConfig;
use djangors_db::Database;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| "DATABASE_URL environment variable is not set")?;
    // Rename to `db` once you create rows with it.
    let _db = Database::connect(&DatabaseConfig::new(url)).await?;

    println!("Nothing to seed yet");
    Ok(())
}
"#
    .replace("__LIB__", &lib_ident);

    let views_rs = r#"use djangors_core::{DjangorsError, PathParams, Request, Response, StatusCode};

pub async fn welcome(_req: Request, _params: PathParams) -> Result<Response, DjangorsError> {
    Ok(Response::html(
        StatusCode::OK,
        "<!DOCTYPE html><html><head><title>Djangors</title></head><body>\
<h1>It worked!</h1><p>Congratulations on your first Djangors project.</p>\
</body></html>"
            .to_string(),
    ))
}
"#;

    let gitignore = "/target\n*.env\n";

    let djangors_toml = "debug = true\n";

    let dockerfile = format!(
        r#"FROM rust:1-slim-bookworm AS builder
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release

FROM debian:bookworm-slim
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends curl ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/{crate_name} /app/server
EXPOSE 8000
ENV DJANGORS_PORT=8000
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
  CMD curl -f http://localhost:8000/healthz || exit 1
CMD ["/app/server"]
"#
    );

    let systemd_service = format!(
        r#"[Unit]
Description=Djangors Web Application ({crate_name})
After=network.target postgresql.service

[Service]
Type=simple
User=www-data
Group=www-data
WorkingDirectory=/var/www/{crate_name}
ExecStart=/var/www/{crate_name}/{crate_name}
Restart=on-failure
RestartSec=5s
EnvironmentFile=/etc/{crate_name}/djangors.env

[Install]
WantedBy=multi-user.target
"#
    );

    let readme = format!(
        r#"# {crate_name}

A Djangors project.

## Run it

    cargo run

Then visit http://127.0.0.1:8000/.

## Deploying

- **Dockerfile**: Includes a multi-stage build (`rust:1-slim` builder + `debian:bookworm-slim` runtime) with a `HEALTHCHECK` probing `/healthz`.
- **systemd**: See `deploy/djangors.service` for a sample unit file template.
- **Pre-flight Check**: Run `dj check --deploy` to verify production settings before deploying.

## Next steps

- Add models: see `examples/school` in the djangors repo for a real worked example
  (`#[derive(Model)]`, `AdminSite`, migrations-free `CREATE TABLE` in tests).
- Add the admin: `djangors-admin`'s `AdminSite` needs a `djangors_db::Database` in router state —
  see `examples/polls/src/main.rs` for the full wiring (DB connection, sessions, CSRF).
"#
    );

    std::fs::create_dir_all(target_dir.join("src"))
        .map_err(|e| format!("failed to create directory '{name}/src': {e}"))?;

    std::fs::create_dir_all(target_dir.join("deploy"))
        .map_err(|e| format!("failed to create directory '{name}/deploy': {e}"))?;

    std::fs::create_dir_all(target_dir.join("templates/auth"))
        .map_err(|e| format!("failed to create directory '{name}/templates/auth': {e}"))?;

    let check_inbox_html = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Check your inbox</title>
</head>
<body>
  <main>
    <h1>Check your inbox</h1>
    <p>We sent a verification link to your email address. Please open the link to verify your account.</p>
  </main>
</body>
</html>
"#;
    std::fs::write(
        target_dir.join("templates/auth/check_inbox.html"),
        check_inbox_html,
    )
    .map_err(|e| format!("failed to write '{name}/templates/auth/check_inbox.html': {e}"))?;

    let (cargo_toml, djangors_toml, main_rs, index_html) =
        match crate::starters::generate_starter_files(starter, crate_name, &core_dep) {
            Some(files) => (
                files.cargo_toml,
                files.djangors_toml,
                files.main_rs,
                files.index_html,
            ),
            None => (cargo_toml, djangors_toml.to_string(), main_rs, None),
        };

    std::fs::write(target_dir.join("Cargo.toml"), cargo_toml)
        .map_err(|e| format!("failed to write '{name}/Cargo.toml': {e}"))?;

    std::fs::write(target_dir.join("src/main.rs"), main_rs)
        .map_err(|e| format!("failed to write '{name}/src/main.rs': {e}"))?;

    if let Some(index_html) = index_html {
        std::fs::write(target_dir.join("templates/index.html"), index_html)
            .map_err(|e| format!("failed to write '{name}/templates/index.html': {e}"))?;
    }

    std::fs::write(target_dir.join("src/lib.rs"), lib_rs)
        .map_err(|e| format!("failed to write '{name}/src/lib.rs': {e}"))?;

    std::fs::write(target_dir.join("src/views.rs"), views_rs)
        .map_err(|e| format!("failed to write '{name}/src/views.rs': {e}"))?;

    std::fs::create_dir_all(target_dir.join("src/bin"))
        .map_err(|e| format!("failed to create directory '{name}/src/bin': {e}"))?;

    std::fs::write(target_dir.join(SEED_SCRIPT), seed_rs)
        .map_err(|e| format!("failed to write '{name}/{SEED_SCRIPT}': {e}"))?;

    std::fs::write(target_dir.join(".gitignore"), gitignore)
        .map_err(|e| format!("failed to write '{name}/.gitignore': {e}"))?;

    std::fs::write(target_dir.join("djangors.toml"), djangors_toml)
        .map_err(|e| format!("failed to write '{name}/djangors.toml': {e}"))?;

    std::fs::write(target_dir.join("Dockerfile"), dockerfile)
        .map_err(|e| format!("failed to write '{name}/Dockerfile': {e}"))?;

    std::fs::write(target_dir.join("deploy/djangors.service"), systemd_service)
        .map_err(|e| format!("failed to write '{name}/deploy/djangors.service': {e}"))?;

    std::fs::write(target_dir.join("README.md"), readme)
        .map_err(|e| format!("failed to write '{name}/README.md': {e}"))?;

    // Fast parallel test configuration for `cargo-nextest` / `dj test`.
    std::fs::create_dir_all(target_dir.join(".config"))
        .map_err(|e| format!("failed to create directory '{name}/.config': {e}"))?;
    let nextest_toml = r#"[profile.default]
slow-timeout = { period = "15s", terminate-after = 4 }

[profile.ci]
fail-fast = false
slow-timeout = { period = "30s", terminate-after = 6 }

[profile.ci.junit]
path = "junit.xml"
"#;
    std::fs::write(target_dir.join(".config/nextest.toml"), nextest_toml)
        .map_err(|e| format!("failed to write '{name}/.config/nextest.toml': {e}"))?;

    if let Some(provider) = ci {
        match provider {
            crate::cli::CiProvider::Circleci => {
                std::fs::create_dir_all(target_dir.join(".circleci"))
                    .map_err(|e| format!("failed to create '{name}/.circleci': {e}"))?;
                let circleci_yml = r#"version: 2.1

jobs:
  lint:
    docker:
      - image: cimg/rust:1.96
    resource_class: medium
    steps:
      - checkout
      - run:
          name: Install rustfmt & clippy
          command: rustup component add rustfmt clippy
      - restore_cache:
          keys:
            - cargo-lint-v1-{{ checksum "Cargo.lock" }}
            - cargo-lint-v1-
      - run:
          name: Check formatting
          command: cargo fmt --all -- --check
      - run:
          name: Clippy (no-deps, deny warnings)
          command: cargo clippy --no-deps --all-targets -- -D warnings
      - save_cache:
          key: cargo-lint-v1-{{ checksum "Cargo.lock" }}
          paths:
            - ~/.cargo/registry
            - target

  test:
    docker:
      - image: cimg/rust:1.96
    resource_class: medium
    steps:
      - checkout
      - restore_cache:
          keys:
            - cargo-v1-{{ checksum "Cargo.lock" }}
            - cargo-v1-
      - run:
          name: Install cargo-nextest & dj
          command: |
            cargo nextest --version >/dev/null 2>&1 || cargo install cargo-nextest --locked
      - run:
          name: Check migration linearity
          command: |
            if [ -d migrations ]; then
              dj makemigrations --check-linear
            fi
      - run:
          name: Run tests (container-aware workers)
          command: TEST_BACKEND=sqlite cargo nextest run --profile ci --test-threads 2
      - store_test_results:
          path: target/nextest/ci
      - save_cache:
          key: cargo-v1-{{ checksum "Cargo.lock" }}
          paths:
            - ~/.cargo/registry
            - target

workflows:
  ci:
    jobs:
      - lint
      - test
"#;
                std::fs::write(target_dir.join(".circleci/config.yml"), circleci_yml)
                    .map_err(|e| format!("failed to write '{name}/.circleci/config.yml': {e}"))?;
            }
            crate::cli::CiProvider::Github => {
                std::fs::create_dir_all(target_dir.join(".github/workflows"))
                    .map_err(|e| format!("failed to create '{name}/.github/workflows': {e}"))?;
                let github_yml = r#"name: CI

on:
  push:
    branches: [main]
  pull_request:

jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy
      - uses: Swatinem/rust-cache@v2
      - name: Check formatting
        run: cargo fmt --all -- --check
      - name: Clippy (no-deps, deny warnings)
        run: cargo clippy --no-deps --all-targets -- -D warnings

  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - uses: taiki-e/install-action@nextest
      - name: Run tests
        env:
          TEST_BACKEND: sqlite
        run: cargo nextest run --profile ci
"#;
                std::fs::write(target_dir.join(".github/workflows/ci.yml"), github_yml).map_err(
                    |e| format!("failed to write '{name}/.github/workflows/ci.yml': {e}"),
                )?;
            }
        }
    }

    let git_res = std::process::Command::new("git")
        .arg("init")
        .current_dir(target_dir)
        .output();

    if git_res.is_err() || !git_res.as_ref().unwrap().status.success() {
        eprintln!(
            "warning: 'git init' failed (is git installed?), skipping — the project files were still created successfully"
        );
    }

    println!("[dj new] created '{name}'");
    println!("[dj new] next: cd {name} && cargo run");

    Ok(())
}

/// Create a new app within a project.
///
/// # Design Choice: Module over Crate
/// In `djangors`, the CLI command `dj new` generates a single standalone project crate rather
/// than a multi-crate workspace. Performing file surgeries automatically on a project's
/// `Cargo.toml` to dynamically convert a single-crate project into a workspace and configure
/// dependencies on the fly is highly fragile and prone to breaking user configurations.
/// Instead, `dj new-app` implements a deliberate design choice: it generates the app as a
/// sub-module inside the current project's `src/` directory (creating `src/<app_name>/mod.rs`,
/// `models.rs`, `views.rs`, `admin.rs`). This maps directly to standard Django apps, which are
/// python subpackages, and allows immediate compilation without needing workspace coordination.
/// Users are then prompted to perform the simple manual wiring steps (adding `mod <name>;` to
/// their `src/main.rs` and mounting the routes).
#[allow(dead_code)]
pub fn new_app(name: &str) -> Result<(), String> {
    new_app_with_options(name, false)
}

/// Create a new app within a project, either as a `src/<name>/` module or as an isolated
/// workspace crate under `apps/<name>/` (`--crate`).
pub fn new_app_with_options(name: &str, as_crate: bool) -> Result<(), String> {
    if as_crate {
        return new_app_crate(name);
    }
    require_project_root()?;
    validate_project_name(name)?;
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("invalid app name '{name}': Rust module names may only contain ASCII letters, numbers, and underscores"));
    }
    if name.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        return Err(format!(
            "invalid app name '{name}': app names cannot start with a digit"
        ));
    }
    let dir = Path::new("src").join(name);
    if dir.exists() {
        return Err(format!("destination 'src/{name}' already exists"));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create '{}': {e}", dir.display()))?;
    let files = [
        (
            "mod.rs",
            "pub mod admin;\npub mod models;\npub mod views;\n".to_string(),
        ),
        (
            "models.rs",
            r#"//! Models for this app.
//!
//! Uncomment and adapt this example after adding the required model dependencies.
// use djangors_macros::Model;
//
// #[derive(Model, Debug, Clone)]
// #[djangors(app = "my_app", table_name = "my_app_student")]
// pub struct Student {
//     #[djangors(primary_key, auto)]
//     pub id: i64,
//     #[djangors(max_length = 100)]
//     pub first_name: String,
//     #[djangors(max_length = 100)]
//     pub last_name: String,
//     #[djangors(max_length = 254, unique)]
//     pub email: String,
//     pub is_active: bool,
// }
"#
            .to_string(),
        ),
        (
            "views.rs",
            r#"use djangors_core::{DjangorsError, PathParams, Request, Response, StatusCode};

pub async fn index(_req: Request, _params: PathParams) -> Result<Response, DjangorsError> {
    Ok(Response::text(StatusCode::OK, "Welcome to this Djangors app"))
}
"#
            .to_string(),
        ),
        (
            "admin.rs",
            r#"//! Admin registrations for this app.
//!
//! Example once a model is enabled in models.rs:
// use djangors_admin::AdminSite;
// use crate::my_app::models::Student;
// site.register::<Student>();
"#
            .to_string(),
        ),
    ];
    for (file, content) in files {
        std::fs::write(dir.join(file), content)
            .map_err(|e| format!("failed to write 'src/{name}/{file}': {e}"))?;
    }
    println!("[dj new-app] created 'src/{name}/'");
    println!(
        "[dj new-app] next: add '{}' to {}, and mount its routes",
        module_declaration(name),
        module_root()
    );
    Ok(())
}

fn app_crate_dep_spec(dep: &CoreDependency, pkg: &str) -> String {
    match dep {
        CoreDependency::Path(crates_dir) => {
            format!("{{ path = \"{}/{pkg}\" }}", crates_dir.to_string_lossy())
        }
        CoreDependency::Version(version) => format!("\"{version}\""),
    }
}

pub(crate) fn add_workspace_member_to_manifest(
    manifest_toml: &str,
    member: &str,
) -> Result<String, String> {
    if manifest_toml.contains(&format!("\"{member}\"")) {
        return Ok(manifest_toml.to_string());
    }

    if let Some(ws_idx) = manifest_toml.find("[workspace]") {
        let after_ws = &manifest_toml[ws_idx..];
        if let Some(rel_members) = after_ws.find("members") {
            let abs_members = ws_idx + rel_members;
            if let Some(rel_open) = manifest_toml[abs_members..].find('[') {
                let open_idx = abs_members + rel_open;
                if let Some(rel_close) = manifest_toml[open_idx..].find(']') {
                    let close_idx = open_idx + rel_close;
                    let inside = manifest_toml[open_idx + 1..close_idx].trim();
                    let sep = if inside.is_empty() || inside.ends_with(',') {
                        ""
                    } else {
                        ", "
                    };
                    let mut out = String::with_capacity(manifest_toml.len() + member.len() + 6);
                    out.push_str(&manifest_toml[..close_idx]);
                    out.push_str(sep);
                    out.push('"');
                    out.push_str(member);
                    out.push('"');
                    out.push_str(&manifest_toml[close_idx..]);
                    return Ok(out);
                }
            }
        }
        return Err(
            "root Cargo.toml has [workspace] without an inline `members = [...]` array; add the member manually".to_string(),
        );
    }

    let mut out = manifest_toml.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("\n[workspace]\nmembers = [\".\", \"{member}\"]\n"));
    Ok(out)
}

fn new_app_crate(name: &str) -> Result<(), String> {
    require_project_root()?;
    validate_project_name(name)?;
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "invalid app name '{name}': Rust crate/module names may only contain ASCII letters, numbers, and underscores"
        ));
    }
    if name.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        return Err(format!(
            "invalid app name '{name}': app names cannot start with a digit"
        ));
    }

    let app_rel = format!("apps/{name}");
    let app_dir = Path::new(&app_rel);
    if app_dir.exists() {
        return Err(format!("destination '{app_rel}' already exists"));
    }
    let src_dir = app_dir.join("src");
    std::fs::create_dir_all(&src_dir)
        .map_err(|e| format!("failed to create '{}': {e}", src_dir.display()))?;

    let dep = resolve_core_dependency();
    let core_dep = app_crate_dep_spec(&dep, "djangors-core");
    let db_dep = app_crate_dep_spec(&dep, "djangors-db");
    let orm_dep = app_crate_dep_spec(&dep, "djangors-orm");
    let macros_dep = app_crate_dep_spec(&dep, "djangors-macros");

    let app_cargo = format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2021"
publish = false

[dependencies]
djangors-core = {core_dep}
djangors-db = {db_dep}
djangors-orm = {orm_dep}
djangors-macros = {macros_dep}
"#
    );
    std::fs::write(app_dir.join("Cargo.toml"), app_cargo)
        .map_err(|e| format!("failed to write '{app_rel}/Cargo.toml': {e}"))?;

    let files = [
        (
            "lib.rs",
            "pub mod admin;\npub mod models;\npub mod views;\n".to_string(),
        ),
        (
            "models.rs",
            format!(
                r#"//! Models for the `{name}` workspace app crate.
// use djangors_macros::Model;
//
// #[derive(Model, Debug, Clone)]
// #[djangors(app = "{name}", table_name = "{name}_item")]
// pub struct Item {{
//     #[djangors(primary_key, auto)]
//     pub id: i64,
//     #[djangors(max_length = 100)]
//     pub title: String,
// }}
"#
            ),
        ),
        (
            "views.rs",
            format!(
                r#"use djangors_core::{{DjangorsError, PathParams, Request, Response, StatusCode}};

pub async fn index(_req: Request, _params: PathParams) -> Result<Response, DjangorsError> {{
    Ok(Response::text(StatusCode::OK, "Welcome to {name}"))
}}
"#
            ),
        ),
        (
            "admin.rs",
            "//! Admin registrations for this app crate.\n".to_string(),
        ),
    ];
    for (file, content) in files {
        std::fs::write(src_dir.join(file), content)
            .map_err(|e| format!("failed to write '{app_rel}/src/{file}': {e}"))?;
    }

    let root_manifest = std::fs::read_to_string("Cargo.toml")
        .map_err(|e| format!("failed to read Cargo.toml: {e}"))?;
    let updated_manifest = add_workspace_member_to_manifest(&root_manifest, &app_rel)?;
    std::fs::write("Cargo.toml", updated_manifest)
        .map_err(|e| format!("failed to update Cargo.toml: {e}"))?;

    println!("[dj new-app] created workspace app crate '{app_rel}/'");
    println!(
        "[dj new-app] next: add '{name} = {{ path = \"{app_rel}\" }}' to [dependencies] in Cargo.toml and mount its routes"
    );
    Ok(())
}

/// Classification of a changed file under `dj run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChangeKind {
    /// Only templates or static assets changed — browser can reload without recompiling Rust.
    AssetOnly,
    /// Rust source or Cargo manifest changed — rebuild and restart the dev server binary.
    RustRebuild,
}

pub(crate) fn classify_changed_path(path: &Path) -> Option<ChangeKind> {
    let mut comps = path.components().filter_map(|c| match c {
        std::path::Component::Normal(s) => s.to_str(),
        _ => None,
    });
    let first = comps.next()?;
    if first == "target" || first == ".git" {
        return None;
    }
    if first == "templates" || first == "static" {
        return Some(ChangeKind::AssetOnly);
    }
    if first == "Cargo.toml" || first == "Cargo.lock" || first == "src" || first == "apps" {
        return Some(ChangeKind::RustRebuild);
    }
    None
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FastDevToolchain {
    pub dylib_feature: Option<String>,
    pub linker: Option<&'static str>,
    pub has_nightly: bool,
    pub has_cranelift: bool,
    pub has_sccache: bool,
}

pub(crate) fn manifest_fast_dev_feature(manifest_toml: &str) -> Option<String> {
    let value: toml::Value = toml::from_str(manifest_toml).ok()?;
    if let Some(features) = value.get("features").and_then(toml::Value::as_table) {
        if features.contains_key("fast-dev") {
            return Some("fast-dev".to_string());
        }
        if features.contains_key("dynamic_linking") {
            return Some("dynamic_linking".to_string());
        }
    }
    if let Some(pkg) = value.get("dependencies").and_then(|d| d.get("djangors")) {
        let pkg_name = pkg
            .as_table()
            .and_then(|t| t.get("package"))
            .and_then(toml::Value::as_str)
            .unwrap_or("djangors");
        if pkg_name == "djangors" {
            return Some("djangors/dynamic_linking".to_string());
        }
    }
    None
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file()
    })
}

fn detect_nightly_and_cranelift() -> (bool, bool) {
    let Ok(out) = std::process::Command::new("rustup")
        .args(["component", "list", "--toolchain", "nightly", "--installed"])
        .output()
    else {
        return (false, false);
    };
    if !out.status.success() {
        return (false, false);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let has_cranelift = stdout
        .lines()
        .any(|line| line.trim().starts_with("rustc-codegen-cranelift"));
    (true, has_cranelift)
}

pub(crate) fn detect_fast_dev_toolchain(manifest_toml: &str) -> FastDevToolchain {
    let linker = if command_exists("wild") {
        Some("wild")
    } else if command_exists("mold") {
        Some("mold")
    } else {
        None
    };
    let (has_nightly, has_cranelift) = detect_nightly_and_cranelift();
    FastDevToolchain {
        dylib_feature: manifest_fast_dev_feature(manifest_toml),
        linker,
        has_nightly,
        has_cranelift,
        has_sccache: command_exists("sccache"),
    }
}

pub(crate) fn build_cargo_command(
    package: &str,
    fast: bool,
    toolchain: &FastDevToolchain,
) -> (std::process::Command, PathBuf) {
    let mut cmd = std::process::Command::new("cargo");
    let use_nightly = fast && toolchain.has_cranelift;
    if use_nightly {
        cmd.arg("+nightly");
    }
    cmd.args(["build", "--bin", package]);

    if fast {
        if let Some(ref feat) = toolchain.dylib_feature {
            cmd.args(["--features", feat]);
        }
    }

    let mut rustflags = std::env::var("RUSTFLAGS").unwrap_or_default();
    let mut needs_isolated_target = false;
    if fast {
        if let Some(linker) = toolchain.linker {
            if !rustflags.is_empty() {
                rustflags.push(' ');
            }
            rustflags.push_str(&format!("-C link-arg=-fuse-ld={linker}"));
            needs_isolated_target = true;
        }
        if toolchain.has_cranelift {
            if !rustflags.is_empty() {
                rustflags.push(' ');
            }
            rustflags.push_str("-Zcodegen-backend=cranelift");
            needs_isolated_target = true;
        }
    }

    let target_dir = if let Ok(existing) = std::env::var("CARGO_TARGET_DIR") {
        PathBuf::from(existing)
    } else if needs_isolated_target {
        let dir = PathBuf::from("target/fast-dev");
        cmd.env("CARGO_TARGET_DIR", &dir);
        dir
    } else {
        PathBuf::from("target")
    };

    if needs_isolated_target {
        cmd.env("RUSTFLAGS", rustflags);
    }

    (cmd, target_dir)
}

fn rustc_target_libdir() -> Option<PathBuf> {
    let out = std::process::Command::new("rustc")
        .args(["--print", "target-libdir"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

pub(crate) fn dylib_env_for_target(
    target_dir: &Path,
    rustc_libdir: Option<&Path>,
    existing: Option<&str>,
) -> (&'static str, String) {
    let var = if cfg!(target_os = "macos") {
        "DYLD_LIBRARY_PATH"
    } else {
        "LD_LIBRARY_PATH"
    };
    let mut parts: Vec<String> = vec![target_dir.join("debug/deps").to_string_lossy().into_owned()];
    if let Some(libdir) = rustc_libdir {
        parts.push(libdir.to_string_lossy().into_owned());
    }
    if let Some(prev) = existing {
        if !prev.is_empty() {
            parts.push(prev.to_string());
        }
    }
    let sep = if cfg!(windows) { ";" } else { ":" };
    (var, parts.join(sep))
}

/// Start the dev server with file watching and browser live reload.
#[allow(dead_code)]
pub fn run(port: u16) -> Result<(), String> {
    run_with_options(port, false)
}

/// Start the dev server with optional `--fast` accelerators (dynamic linking, Cranelift, wild/mold).
pub fn run_with_options(port: u16, fast: bool) -> Result<(), String> {
    require_project_root()?;
    let manifest = std::fs::read_to_string("Cargo.toml").map_err(|e| e.to_string())?;
    let value: toml::Value =
        toml::from_str(&manifest).map_err(|e| format!("invalid Cargo.toml: {e}"))?;
    let package = value
        .get("package")
        .and_then(|v| v.get("name"))
        .and_then(toml::Value::as_str)
        .ok_or_else(|| "Cargo.toml has no [package].name".to_string())?
        .to_string();

    let toolchain = if fast {
        let tc = detect_fast_dev_toolchain(&manifest);
        let mut active = Vec::new();
        if let Some(ref f) = tc.dylib_feature {
            active.push(format!("dylib({f})"));
        }
        if let Some(l) = tc.linker {
            active.push(l.to_string());
        }
        if tc.has_cranelift {
            active.push("cranelift".to_string());
        }
        if tc.has_sccache {
            active.push("sccache".to_string());
        }
        if active.is_empty() {
            println!(
                "[dj run --fast] no extra accelerators detected; run `dj doctor` for setup tips"
            );
        } else {
            println!("[dj run --fast] accelerators: {}", active.join(", "));
        }
        tc
    } else {
        FastDevToolchain::default()
    };

    let (lr_port, lr_tx) = start_live_reload_server(port.saturating_add(1));
    let rustc_libdir = rustc_target_libdir();

    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher_opt = notify::recommended_watcher(tx).ok();
    if let Some(ref mut watcher) = watcher_opt {
        use notify::Watcher;
        for dir in ["src", "apps", "templates", "static"] {
            let p = Path::new(dir);
            if p.exists() {
                let _ = watcher.watch(p, notify::RecursiveMode::Recursive);
            }
        }
        let manifest_path = Path::new("Cargo.toml");
        if manifest_path.exists() {
            let _ = watcher.watch(manifest_path, notify::RecursiveMode::NonRecursive);
        }
    }

    let source = Path::new("src");
    let apps = Path::new("apps");
    let templates = Path::new("templates");
    let static_dir = Path::new("static");
    let mut child = None;
    let mut needs_build = true;
    let mut last_rust_mtime = project_mtime(source)
        .max(project_mtime(apps))
        .max(file_mtime(Path::new("Cargo.toml")));
    let mut last_asset_mtime = project_mtime(templates).max(project_mtime(static_dir));

    loop {
        if child.is_none() && needs_build {
            println!("[dj run] building...");
            let (mut build_cmd, target_dir) = build_cargo_command(&package, fast, &toolchain);
            let status = build_cmd
                .status()
                .map_err(|e| format!("failed to run cargo build: {e}"))?;
            needs_build = false;
            if status.success() {
                let binary = target_dir.join("debug").join(&package);
                let mut cmd = std::process::Command::new(binary);
                cmd.env("DJANGORS_PORT", port.to_string());
                if let Some(p) = lr_port {
                    cmd.env("DJANGORS_LIVERELOAD_PORT", p.to_string());
                }
                let env_name = if cfg!(target_os = "macos") {
                    "DYLD_LIBRARY_PATH"
                } else {
                    "LD_LIBRARY_PATH"
                };
                let existing_lib = std::env::var(env_name).ok();
                let (k, v) = dylib_env_for_target(
                    &target_dir,
                    rustc_libdir.as_deref(),
                    existing_lib.as_deref(),
                );
                cmd.env(k, v);
                match cmd.spawn() {
                    Ok(process) => {
                        child = Some(process);
                        println!("[dj run] serving on http://127.0.0.1:{port}");
                        if let Some(tx) = &lr_tx {
                            let _ = tx.send("reload".to_string());
                        }
                    }
                    Err(e) => eprintln!("[dj run] failed to start binary: {e}"),
                }
            } else {
                println!("[dj run] build failed, watching for changes...");
            }
        }

        if watcher_opt.is_some() {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(Ok(first_event)) => {
                    std::thread::sleep(Duration::from_millis(50));
                    let mut kind: Option<ChangeKind> = None;
                    let mut handle_event = |ev: notify::Event| {
                        for path in &ev.paths {
                            let rel = path.strip_prefix(&cwd).unwrap_or(path);
                            match classify_changed_path(rel) {
                                Some(ChangeKind::RustRebuild) => {
                                    kind = Some(ChangeKind::RustRebuild);
                                }
                                Some(ChangeKind::AssetOnly) if kind.is_none() => {
                                    kind = Some(ChangeKind::AssetOnly);
                                }
                                Some(ChangeKind::AssetOnly) | None => {}
                            }
                        }
                    };
                    handle_event(first_event);
                    while let Ok(Ok(ev)) = rx.try_recv() {
                        handle_event(ev);
                    }
                    match kind {
                        Some(ChangeKind::RustRebuild) => {
                            println!("[dj run] change detected, rebuilding...");
                            if let Some(mut process) = child.take() {
                                let _ = process.kill();
                                let _ = process.wait();
                            }
                            needs_build = true;
                        }
                        Some(ChangeKind::AssetOnly) => {
                            println!("[dj run] template/asset changed, reloading browser...");
                            if let Some(tx) = &lr_tx {
                                let _ = tx.send("reload".to_string());
                            }
                        }
                        None => {}
                    }
                }
                Ok(Err(_)) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    watcher_opt = None;
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(500));
            let current_rust = project_mtime(source)
                .max(project_mtime(apps))
                .max(file_mtime(Path::new("Cargo.toml")));
            let current_asset = project_mtime(templates).max(project_mtime(static_dir));
            if current_rust > last_rust_mtime {
                last_rust_mtime = current_rust;
                last_asset_mtime = current_asset;
                println!("[dj run] change detected, rebuilding...");
                if let Some(mut process) = child.take() {
                    let _ = process.kill();
                    let _ = process.wait();
                }
                needs_build = true;
            } else if current_asset > last_asset_mtime {
                last_asset_mtime = current_asset;
                println!("[dj run] template/asset changed, reloading browser...");
                if let Some(tx) = &lr_tx {
                    let _ = tx.send("reload".to_string());
                }
            }
        }
    }
}

pub(crate) fn format_doctor_report(
    toolchain: &FastDevToolchain,
    project_manifest: Option<&str>,
) -> String {
    let mut lines = Vec::new();
    lines.push("Djangors Build Speed Doctor".to_string());
    lines.push("===========================".to_string());

    let linker_status = match toolchain.linker {
        Some(l) => format!("OK ({l} detected on PATH)"),
        None => {
            "INFO (using rustc default rust-lld; install `wild` or `mold` for faster dev linking)"
                .to_string()
        }
    };
    lines.push(format!("Linker:    {linker_status}"));

    let cranelift_status = if toolchain.has_cranelift {
        "OK (nightly rustc-codegen-cranelift installed)"
    } else {
        "MISSING (install with: rustup toolchain install nightly && rustup component add rustc-codegen-cranelift-preview --toolchain nightly)"
    };
    lines.push(format!("Cranelift: {cranelift_status}"));

    let sccache_status = if toolchain.has_sccache {
        "OK (sccache detected on PATH)"
    } else {
        "MISSING (install with: cargo install sccache --locked)"
    };
    lines.push(format!("sccache:   {sccache_status}"));

    if let Some(manifest) = project_manifest {
        lines.push(String::new());
        lines.push("Project Cargo.toml:".to_string());
        if manifest.contains("features = [\"full\"]") || manifest.contains("features = ['full']") {
            lines.push("  WARN: tokio uses features = [\"full\"]; prefer [\"rt-multi-thread\", \"macros\", \"signal\"]".to_string());
        } else {
            lines.push("  OK:   tokio features are trimmed".to_string());
        }
        if manifest.contains("[profile.dev]") && manifest.contains("line-tables-only") {
            lines.push("  OK:   [profile.dev] uses line-tables-only".to_string());
        } else {
            lines.push("  WARN: [profile.dev] missing debug = \"line-tables-only\"".to_string());
        }
        match &toolchain.dylib_feature {
            Some(feat) => lines.push(format!(
                "  OK:   dynamic linking ready via `{feat}` (`dj run --fast`)"
            )),
            None => lines.push(
                "  TIP:  add `fast-dev = [\"djangors/dynamic_linking\"]` for fast dev relinks"
                    .to_string(),
            ),
        }
    }

    lines.push(String::new());
    lines.push("PostgreSQL & Typechecking Tips:".to_string());
    lines.push("  TIP:  mark API-only models with `#[djangors(lean)]` to skip Form + per-field JSON codegen".to_string());
    lines.push(
        "  TIP:  run `dj check-types --watch` or `dj check-types --clippy --changed` for sub-second checks"
            .to_string(),
    );
    lines.push(
        "  TIP:  always pass `--no-deps` to `cargo clippy --all-targets` (`cargo cl` / `cargo cl-all`)"
            .to_string(),
    );
    lines.push(
        "  TIP:  set `rust-analyzer.cargo.targetDir = \"target/ra\"` so IDE checks never lock `target/`"
            .to_string(),
    );
    lines.push(
        "  TIP:  consolidate multiple `tests/*.rs` files into one `tests/integration/main.rs` crate"
            .to_string(),
    );
    lines.push(
        "  TIP:  in multi-crate app workspaces, use `cargo-hakari` (`workspace-hack`) to unify features"
            .to_string(),
    );
    lines.push(
        "  TIP:  use `dj db snapshot save|restore` for instant local PostgreSQL checkpoints"
            .to_string(),
    );
    lines.push(
        "  TIP:  in CI, mount PostgreSQL PGDATA on `tmpfs` (/dev/shm) for faster test clones"
            .to_string(),
    );

    lines.join("\n")
}

/// Inspect local toolchain and project configuration for build-speed optimizations.
pub fn doctor() -> Result<(), String> {
    let manifest = std::fs::read_to_string("Cargo.toml").ok();
    let tc = detect_fast_dev_toolchain(manifest.as_deref().unwrap_or(""));
    println!("{}", format_doctor_report(&tc, manifest.as_deref()));
    Ok(())
}

/// Starts a background WebSocket live-reload server for `dj run` on `preferred_port`
/// (falling back to an OS-assigned ephemeral port if `preferred_port` is taken).
pub fn start_live_reload_server(
    preferred_port: u16,
) -> (Option<u16>, Option<tokio::sync::broadcast::Sender<String>>) {
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", preferred_port))
        .or_else(|_| std::net::TcpListener::bind(("127.0.0.1", 0)));
    let std_listener = match std_listener {
        Ok(l) => l,
        Err(_) => return (None, None),
    };
    let _ = std_listener.set_nonblocking(true);
    let actual_port = match std_listener.local_addr() {
        Ok(addr) => addr.port(),
        Err(_) => return (None, None),
    };

    let (tx, _) = tokio::sync::broadcast::channel::<String>(16);
    let tx_for_router = tx.clone();

    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(_) => return,
        };
        rt.block_on(async move {
            let listener = match tokio::net::TcpListener::from_std(std_listener) {
                Ok(l) => l,
                Err(_) => return,
            };
            // The page is served from the app's port and connects here from that origin.
            // The socket only ever sends "reload", so any origin is safe to accept.
            let router = djangors_core::Router::new().ws_with_origin_policy(
                "/__djangors/live-reload",
                djangors_core::OriginPolicy::Any,
                move |mut ws: djangors_core::WebSocket, _req, _params| {
                    let mut rx = tx_for_router.subscribe();
                    async move {
                        while let Ok(msg) = rx.recv().await {
                            if ws.send_text(&msg).await.is_err() {
                                break;
                            }
                        }
                    }
                },
            );
            let settings = djangors_core::DjangorsSettings::default();
            let _ = djangors_core::Djangors::new(settings, router)
                .serve(listener)
                .await;
        });
    });

    (Some(actual_port), Some(tx))
}

fn file_mtime(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn project_mtime(path: &Path) -> SystemTime {
    let mut newest = file_mtime(path);
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            let mtime = if p.is_dir() {
                project_mtime(&p)
            } else if p
                .extension()
                .is_some_and(|e| e == "rs" || e == "html" || e == "css" || e == "js")
            {
                file_mtime(&p)
            } else {
                SystemTime::UNIX_EPOCH
            };
            if mtime > newest {
                newest = mtime;
            }
        }
    }
    newest
}

/// Check externally observable project settings and structure.
///
/// # Limitations on Introspection
/// Unlike Django's `manage.py check`, which is generated per-project and runs within
/// the project's own execution context with direct imports to the project's codebase,
/// the global `dj` CLI tool is a standalone, compiled binary. It runs externally and
/// has no generic mechanism to dynamic-link or introspect the user's compiled models,
/// admin registries, or database schemas.
/// Therefore, `dj check` is restricted to validation that can be performed externally:
/// parsing and validating the settings (`djangors.toml`), checking file structure (e.g.
/// `Cargo.toml` and `src/main.rs`), and checking deployment readiness. Model/admin checks
/// must run inside the target binary itself.
pub fn check(deploy: bool) -> Result<Vec<String>, String> {
    require_project_root()?;
    let mut issues = Vec::new();
    let (settings_opt, warnings) = match djangors_core::DjangorsSettings::load() {
        Ok((settings, warnings)) => (Some(settings), warnings),
        Err(e) => {
            issues.push(e.to_string());
            (None, Vec::new())
        }
    };
    issues.extend(
        warnings
            .into_iter()
            .map(|w| format!("settings warning: {w}")),
    );

    if let Some(ref settings) = settings_opt {
        if let Err(e) = settings.validate() {
            issues.push(e.to_string());
        }

        for msg in djangors_core::run_system_checks(&settings.silenced_system_checks) {
            if msg.level >= djangors_core::CheckLevel::Warning {
                let mut line = format!("[{}] {}", msg.id, msg.message);
                if let Some(hint) = msg.hint {
                    line.push_str(&format!(" (hint: {hint})"));
                }
                issues.push(line);
            }
        }

        if deploy {
            if settings.debug {
                issues.push("DEBUG is true; must be false in production".into());
            }
            if settings.secret_key.len() < 32 && (!settings.secret_key.is_empty() || settings.debug)
            {
                issues.push("SECRET_KEY should be at least 32 characters".into());
            }
            let default_hosts = vec!["127.0.0.1".to_string(), "localhost".to_string()];
            if !settings.debug && settings.allowed_hosts == default_hosts {
                issues.push(
                    "ALLOWED_HOSTS looks like the default; set it explicitly for production".into(),
                );
            }
            if !settings.debug
                && settings
                    .cors_allowed_origins
                    .iter()
                    .any(|o| o.trim() == "*")
            {
                issues.push(
                    "CORS_ALLOWED_ORIGINS contains '*'; specify explicit origins in production"
                        .into(),
                );
            }
        }
    }

    let manifest_path = Path::new("Cargo.toml");
    if !manifest_path.is_file() {
        issues.push("Cargo.toml is missing".into());
    } else {
        let content = std::fs::read_to_string(manifest_path).map_err(|e| e.to_string())?;
        let value: toml::Value =
            toml::from_str(&content).map_err(|e| format!("invalid Cargo.toml: {e}"))?;
        if value
            .get("bin")
            .and_then(toml::Value::as_array)
            .is_none_or(|bins| bins.is_empty())
        {
            issues.push("Cargo.toml has no [[bin]] table".into());
        }
    }
    if !Path::new("src/main.rs").is_file() {
        issues.push("src/main.rs is missing".into());
    } else if deploy {
        if let Ok(main_rs) = std::fs::read_to_string("src/main.rs") {
            if !main_rs.contains("security_headers")
                && !main_rs.contains("SecurityHeaders")
                && !main_rs.contains("CustomSecurityHeaders")
            {
                issues.push(
                    "SecurityHeadersLayer / SecurityHeadersBuilder (COOP, CORP, Permissions-Policy) not detected in src/main.rs".into(),
                );
            }
        }
    }
    if deploy && Path::new("migrations").is_dir() {
        match djangors_migrations::check_linear_migrations(Path::new("migrations")) {
            Ok(report) => issues.extend(report.format_issues()),
            Err(e) => issues.push(format!("failed to check migration linearity: {e}")),
        }
    }
    Ok(issues)
}

/// Status of a migration for `showmigrations`.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct MigrationStatus {
    /// Migration name (e.g., `0001_initial`).
    pub name: String,
    /// Whether recorded in `djangors_migrations` history table.
    pub applied: bool,
    /// Whether missing from disk despite being in history table.
    pub missing_from_disk: bool,
}

/// Formats the migration statuses into Django-style output.
pub fn format_showmigrations(app_name: &str, statuses: &[MigrationStatus]) -> String {
    let mut out = String::new();
    out.push_str(app_name);
    out.push('\n');
    for status in statuses {
        if status.missing_from_disk {
            out.push_str(&format!(" [?] {} (missing from disk)\n", status.name));
        } else if status.applied {
            out.push_str(&format!(" [X] {}\n", status.name));
        } else {
            out.push_str(&format!(" [ ] {}\n", status.name));
        }
    }
    out
}

fn get_app_name() -> Option<String> {
    let manifest_path = Path::new("Cargo.toml");
    if manifest_path.is_file() {
        let content = std::fs::read_to_string(manifest_path).ok()?;
        let value: toml::Value = toml::from_str(&content).ok()?;
        value
            .get("package")?
            .get("name")?
            .as_str()
            .map(String::from)
    } else {
        None
    }
}

/// List all available migrations and their applied status.
pub async fn showmigrations() -> Result<(), String> {
    require_project_root()?;
    let db_url = match std::env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            return Err("DATABASE_URL environment variable is not set".to_string());
        }
    };

    let config = djangors_db::config::DatabaseConfig::new(db_url);
    let db = match djangors_db::Database::connect(&config).await {
        Ok(db) => db,
        Err(e) => {
            return Err(format!("failed to connect to database: {e}"));
        }
    };

    let applied_names = djangors_migrations::get_applied_migrations(&db)
        .await
        .map_err(|e| e.to_string())?;

    let applied_set: std::collections::HashSet<String> = applied_names.into_iter().collect();

    let mut disk_names = Vec::new();
    let migrations_dir = Path::new("migrations");
    if migrations_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(migrations_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("sql") {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        if stem.get(..4).and_then(|s| s.parse::<u32>().ok()).is_some() {
                            disk_names.push(stem.to_string());
                        }
                    }
                }
            }
        }
    }

    disk_names.sort();

    let mut all_names = disk_names.clone();
    for name in &applied_set {
        if !all_names.contains(name) {
            all_names.push(name.clone());
        }
    }
    all_names.sort();

    let disk_set: std::collections::HashSet<String> = disk_names.into_iter().collect();

    let statuses: Vec<MigrationStatus> = all_names
        .into_iter()
        .map(|name| MigrationStatus {
            applied: applied_set.contains(&name),
            missing_from_disk: applied_set.contains(&name) && !disk_set.contains(&name),
            name,
        })
        .collect();

    let app_name = get_app_name().unwrap_or_else(|| "default".to_string());
    print!("{}", format_showmigrations(&app_name, &statuses));

    Ok(())
}

fn section_up(text: &str) -> String {
    let mut up_lines = Vec::new();
    let mut in_up = false;
    for line in text.lines() {
        if line.trim() == "-- up" {
            in_up = true;
            continue;
        }
        if line.trim() == "-- down" {
            break;
        }
        if in_up {
            up_lines.push(line);
        }
    }
    up_lines.join("\n")
}

/// Render the SQL statements for a migration without executing them.
pub fn sqlmigrate(app: &str, migration: &str) -> Result<(), String> {
    require_project_root()?;

    let dialect =
        djangors_db::Dialect::from_url(&std::env::var("DATABASE_URL").unwrap_or_default());

    let migrations_dir = Path::new("migrations");
    if !migrations_dir.is_dir() {
        return Err("migrations directory does not exist".to_string());
    }

    let mut found_file: Option<PathBuf> = None;

    let app_dir = migrations_dir.join(app);
    let dirs_to_search = if app_dir.is_dir() {
        vec![app_dir, migrations_dir.to_path_buf()]
    } else {
        vec![migrations_dir.to_path_buf()]
    };

    for dir in &dirs_to_search {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("sql") {
                    if let Some(file_name) = path.file_name().and_then(|s| s.to_str()) {
                        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        if stem == migration
                            || stem.starts_with(&format!("{migration}_"))
                            || file_name == format!("{migration}.sql")
                        {
                            found_file = Some(path);
                            break;
                        }
                    }
                }
            }
        }
        if found_file.is_some() {
            break;
        }
    }

    if found_file.is_none() {
        return Err(format!(
            "migration '{migration}' for app '{app}' not found in migrations directory"
        ));
    }

    let snapshot_path = Path::new("migrations/.schema_snapshot.json");
    let snapshots: Option<Vec<djangors_orm::ModelSnapshot>> = if snapshot_path.exists() {
        std::fs::read_to_string(snapshot_path)
            .ok()
            .and_then(|content| serde_json::from_str(&content).ok())
    } else {
        None
    };

    let operations = if let Some(snaps) = snapshots {
        djangors_migrations::build_create_plan_from_snapshots(&snaps, dialect).ok()
    } else if let Ok(models) = introspect_models() {
        djangors_migrations::build_create_plan_from_snapshots(&models, dialect).ok()
    } else {
        None
    };

    if let Some(ops) = operations {
        for op in ops {
            match op.to_sql(dialect) {
                Ok(sql) => {
                    let trimmed = sql.trim();
                    if trimmed.ends_with(';') {
                        println!("{trimmed}");
                    } else {
                        println!("{trimmed};");
                    }
                }
                Err(djangors_migrations::MigrationError::UnsupportedOnDialect {
                    operation,
                    dialect,
                }) => {
                    println!("-- Operation '{operation}' is unsupported on dialect {dialect:?}");
                }
                Err(e) => {
                    println!("-- Error rendering SQL: {e}");
                }
            }
        }
    } else if let Some(file_path) = found_file {
        let content = std::fs::read_to_string(&file_path)
            .map_err(|e| format!("failed to read migration file: {e}"))?;
        let up_section = section_up(&content);
        for stmt in up_section
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            println!("{stmt};");
        }
    }

    Ok(())
}

/// Apply database migrations.
///
/// Reads the database connection URL from the `DATABASE_URL` environment
/// variable (the standard sqlx/Rust ecosystem convention) and runs
/// [`djangors_migrations::migrate`].
pub async fn migrate(rollback: Option<u32>, plan: bool, fake: bool) {
    let db_url = match std::env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            eprintln!("[dj migrate] DATABASE_URL environment variable is not set");
            std::process::exit(1);
        }
    };

    let config = djangors_db::config::DatabaseConfig::new(db_url);
    let db = match djangors_db::Database::connect(&config).await {
        Ok(db) => db,
        Err(e) => {
            eprintln!("[dj migrate] failed to connect to database: {e}");
            std::process::exit(1);
        }
    };

    if let Some(count) = rollback {
        match djangors_migrations::rollback_from_dir(&db, Path::new("migrations"), count).await {
            Ok(()) => println!("[dj migrate] rollback completed"),
            Err(e) => {
                eprintln!("[dj migrate] rollback failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    if plan {
        let applied_names = match djangors_migrations::get_applied_migrations(&db).await {
            Ok(names) => names,
            Err(e) => {
                eprintln!("[dj migrate] failed to read migration history: {e}");
                std::process::exit(1);
            }
        };
        let applied_set: std::collections::HashSet<String> = applied_names.into_iter().collect();

        if Path::new("migrations").is_dir() {
            let mut unapplied = Vec::new();
            if let Ok(entries) = std::fs::read_dir("migrations") {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("sql") {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            if stem.get(..4).and_then(|s| s.parse::<u32>().ok()).is_some()
                                && !applied_set.contains(stem)
                            {
                                unapplied.push(stem.to_string());
                            }
                        }
                    }
                }
            }
            unapplied.sort();
            if unapplied.is_empty() {
                println!("[dj migrate] Database is up to date. No migrations to apply.");
            } else {
                println!("[dj migrate] Planned migrations:");
                for name in unapplied {
                    println!("  Apply {name}");
                }
            }
        } else if applied_set.contains("0001_initial") {
            println!("[dj migrate] Database is up to date. No migrations to apply.");
        } else {
            println!("[dj migrate] Planned migrations:");
            println!("  Apply 0001_initial");
        }
        return;
    }

    if fake {
        let applied_names = match djangors_migrations::get_applied_migrations(&db).await {
            Ok(names) => names,
            Err(e) => {
                eprintln!("[dj migrate] failed to read migration history: {e}");
                std::process::exit(1);
            }
        };
        let applied_set: std::collections::HashSet<String> = applied_names.into_iter().collect();

        if Path::new("migrations").is_dir() {
            let mut to_fake = Vec::new();
            if let Ok(entries) = std::fs::read_dir("migrations") {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("sql") {
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            if stem.get(..4).and_then(|s| s.parse::<u32>().ok()).is_some()
                                && !applied_set.contains(stem)
                            {
                                to_fake.push(stem.to_string());
                            }
                        }
                    }
                }
            }
            to_fake.sort();
            if to_fake.is_empty() {
                println!("[dj migrate] Database is up to date. No migrations to fake.");
            } else {
                for name in to_fake {
                    if let Err(e) = djangors_migrations::record_migration(&db, &name).await {
                        eprintln!("[dj migrate] failed to fake migration {name}: {e}");
                        std::process::exit(1);
                    }
                    println!("[dj migrate] Marked as applied (faked): {name}");
                }
            }
        } else if applied_set.contains("0001_initial") {
            println!("[dj migrate] Database is up to date. No migrations to fake.");
        } else {
            if let Err(e) = djangors_migrations::record_migration(&db, "0001_initial").await {
                eprintln!("[dj migrate] failed to fake migration 0001_initial: {e}");
                std::process::exit(1);
            }
            println!("[dj migrate] Marked as applied (faked): 0001_initial");
        }
        return;
    }

    let result = if Path::new("migrations").is_dir() {
        djangors_migrations::migrate_from_dir(&db, Path::new("migrations")).await
    } else {
        let models = match introspect_models() {
            Ok(m) => m,
            Err(e) => {
                eprintln!("[dj migrate] introspection failed: {e}");
                std::process::exit(1);
            }
        };
        migrate_with_plan(&db, &models).await
    };
    match result {
        Ok(()) => println!("[dj migrate] migrations applied successfully"),
        Err(e) => {
            eprintln!("[dj migrate] migration failed: {e}");
            std::process::exit(1);
        }
    }
}

/// Connects to DATABASE_URL and runs the background task worker.
pub async fn runworker(poll_interval_secs: u64) {
    let db_url = match std::env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            eprintln!("[dj runworker] DATABASE_URL environment variable is not set");
            std::process::exit(1);
        }
    };
    let config = djangors_db::config::DatabaseConfig::new(db_url);
    let db = match djangors_db::Database::connect(&config).await {
        Ok(db) => db,
        Err(e) => {
            eprintln!("[dj runworker] failed to connect to database: {e}");
            std::process::exit(1);
        }
    };
    djangors_tasks::Worker::new(db)
        .with_poll_interval(Duration::from_secs(poll_interval_secs))
        .with_recurring_tick_interval(Duration::from_secs(poll_interval_secs))
        .run()
        .await;
}

/// Generate new migrations.
#[allow(dead_code)]
pub fn makemigrations(check: bool) -> Result<(), String> {
    makemigrations_with_options(check, false)
}

/// Generate new migrations or check migration history linearity (`--check-linear`).
pub fn makemigrations_with_options(check: bool, check_linear: bool) -> Result<(), String> {
    require_project_root()?;
    if check_linear {
        let dir = Path::new("migrations");
        if dir.is_dir() {
            let report = djangors_migrations::check_linear_migrations(dir)
                .map_err(|e| format!("failed to inspect migrations: {e}"))?;
            if !report.is_linear() {
                return Err(format!(
                    "non-linear migration history:\n- {}",
                    report.format_issues().join("\n- ")
                ));
            }
            let head_label = report.heads.first().map(String::as_str).unwrap_or("<none>");
            println!(
                "[dj makemigrations] migration history is linear ({} file(s), head: {head_label})",
                report.total_migrations
            );
        } else {
            println!("[dj makemigrations] no migrations/ directory found (linear by default)");
        }
        if !check {
            return Ok(());
        }
    }
    let dialect =
        djangors_db::Dialect::from_url(&std::env::var("DATABASE_URL").unwrap_or_default());
    let current = introspect_models()?;
    let path = Path::new("migrations/.schema_snapshot.json");
    let previous: Vec<djangors_orm::ModelSnapshot> = if path.exists() {
        serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
            .map_err(|e| format!("invalid schema snapshot: {e}"))?
    } else {
        Vec::new()
    };
    let mut sql = Vec::new();
    let mut down = Vec::new();

    // New models must be planned together, not one at a time: a foreign key from a
    // new model to another new model (e.g. djangors-auth's UserGroup -> User) can
    // only be resolved if the target's own snapshot is in the same slice.
    let new_models: Vec<djangors_orm::ModelSnapshot> = current
        .iter()
        .filter(|model| !previous.iter().any(|m| m.table_name == model.table_name))
        .cloned()
        .collect();
    if !new_models.is_empty() {
        for op in djangors_migrations::build_create_plan_from_snapshots(&new_models, dialect)
            .map_err(|e| e.to_string())?
        {
            let sql_str = op.to_sql(dialect).map_err(|e| e.to_string())?;
            sql.push(format!("{};", sql_str));
            let down_str = match op.to_down_sql(dialect) {
                Some(Ok(s)) => format!("{};", s),
                Some(Err(e)) => return Err(e.to_string()),
                None => "".to_string(),
            };
            down.push(down_str);
        }
    }

    for model in &current {
        let old = previous.iter().find(|m| m.table_name == model.table_name);
        if let Some(old) = old {
            for field in &model.fields {
                if !old
                    .fields
                    .iter()
                    .any(|f| f.column_name == field.column_name)
                {
                    let sql_type = djangors_migrations::type_mapping::sql_type_for(
                        &field.kind,
                        field.max_length,
                        field.auto,
                        &field.name,
                        dialect,
                    )
                    .map_err(|e| e.to_string())?;
                    let op = djangors_migrations::Operation::AddColumn {
                        table_name: model.table_name.clone(),
                        column: djangors_migrations::ColumnDef {
                            name: field.column_name.clone(),
                            nullable: field.nullable,
                            sql_type,
                            primary_key: field.primary_key,
                            unique: field.unique,
                            default_sql: None,
                            references: None,
                        },
                    };
                    let sql_str = op.to_sql(dialect).map_err(|e| e.to_string())?;
                    sql.push(sql_str);
                    let down_str = match op.to_down_sql(dialect) {
                        Some(Ok(s)) => s,
                        Some(Err(e)) => return Err(e.to_string()),
                        None => "".to_string(),
                    };
                    down.push(down_str);
                }
            }
        }
    }
    if sql.is_empty() {
        if check {
            return Ok(());
        }
        println!("[dj makemigrations] no changes detected");
        return Ok(());
    }
    if check {
        return Err("model changes detected".into());
    }
    std::fs::create_dir_all("migrations").map_err(|e| e.to_string())?;
    let n = std::fs::read_dir("migrations")
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|s| s.get(..4))
                .and_then(|n| n.parse::<u32>().ok())
        })
        .max()
        .unwrap_or(0)
        + 1;
    let body = format!("-- up\n{}\n-- down\n{}", sql.join("\n"), down.join("\n"));
    std::fs::write(format!("migrations/{n:04}_auto.sql"), body).map_err(|e| e.to_string())?;
    std::fs::write(path, serde_json::to_string_pretty(&current).unwrap())
        .map_err(|e| e.to_string())?;
    println!("[dj makemigrations] generated {n:04}_auto.sql");
    Ok(())
}

fn introspect_models() -> Result<Vec<djangors_orm::ModelSnapshot>, String> {
    let out = std::process::Command::new("cargo")
        .args(["run", "--quiet"])
        .env("DJANGORS_INTROSPECT_MODELS", "1")
        .current_dir(".")
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid model metadata: {e}"))
}

async fn migrate_with_plan(
    db: &djangors_db::Database,
    models: &[djangors_orm::ModelSnapshot],
) -> Result<(), djangors_migrations::MigrationError> {
    let dialect = db.dialect();
    let history_sql = format!(
        "CREATE TABLE IF NOT EXISTS djangors_migrations (\
            id {}, \
            name TEXT UNIQUE NOT NULL, \
            applied_at {} NOT NULL DEFAULT {}\
        )",
        dialect.auto_pk_type(),
        dialect.timestamp_type(),
        dialect.current_timestamp()
    );
    db.conn().execute(&history_sql, &[]).await?;

    let check_sql = format!(
        "SELECT 1 FROM djangors_migrations WHERE name = {}",
        dialect.placeholder(1)
    );
    let params = [djangors_db::BindValue::Text("0001_initial".to_string())];
    if db
        .conn()
        .fetch_optional(&check_sql, &params)
        .await?
        .is_some()
    {
        return Ok(());
    }

    let plan = djangors_migrations::build_create_plan_from_snapshots(models, dialect)?;
    let mut sqls = Vec::new();
    for o in &plan {
        sqls.push(o.to_sql(dialect)?);
    }

    db.transaction_conn(|conn| {
        let sqls = sqls.clone();
        Box::pin(async move {
            for sql in sqls {
                conn.execute(&sql, &[]).await?;
            }
            let dialect = conn.dialect();
            let insert_sql = format!(
                "INSERT INTO djangors_migrations (name) VALUES ({})",
                dialect.placeholder(1)
            );
            conn.execute(
                &insert_sql,
                &[djangors_db::BindValue::Text("0001_initial".to_string())],
            )
            .await?;
            Ok::<(), djangors_db::DbError>(())
        })
    })
    .await
    .map_err(djangors_migrations::MigrationError::Database)
}

/// Create a superuser in the database.
///
/// This function executes the core logic of creating a superuser:
/// 1. Checks if the username is already taken.
/// 2. Hashes the password using djangors_auth::hash_password.
/// 3. Saves the User model to the database.
pub async fn create_superuser_impl(
    db: &djangors_db::Database,
    username: &str,
    email: &str,
    password: &str,
) -> Result<(), String> {
    use djangors_orm::Model as _;

    let exists = djangors_auth::User::objects()
        .filter(djangors_orm::q!(username = username))
        .map_err(|e| e.to_string())?
        .exists(db)
        .await
        .map_err(|e| e.to_string())?;

    if exists {
        return Err(format!(
            "superuser with username '{}' already exists",
            username
        ));
    }

    let hash = djangors_auth::hash_password(password).map_err(|e| e.to_string())?;

    let user = djangors_auth::User {
        id: 0,
        username: username.to_string(),
        email: email.to_string(),
        password: hash,
        is_active: true,
        is_staff: true,
        is_superuser: true,
        date_joined: chrono::Utc::now(),
        last_login: None,
    };

    user.save(db).await.map_err(|e| e.to_string())?;

    Ok(())
}

/// Create an admin user.
///
/// Note: non-interactive only, mirrors Django's `DJANGO_SUPERUSER_PASSWORD` convention;
/// interactive prompting deferred.
pub async fn createsuperuser(username: String, email: String, skip_validation: bool) {
    let password = match std::env::var("DJANGORS_SUPERUSER_PASSWORD") {
        Ok(val) if !val.is_empty() => val,
        _ => {
            eprintln!("[dj createsuperuser] DJANGORS_SUPERUSER_PASSWORD environment variable is not set or empty");
            std::process::exit(1);
        }
    };

    if !skip_validation {
        let attrs = djangors_auth::UserAttributes::new(&username, &email);
        if let Err(errors) = djangors_auth::validate_password(
            &password,
            Some(&attrs),
            &djangors_auth::default_validators(),
        ) {
            for msg in errors {
                eprintln!("[dj createsuperuser] password validation error: {msg}");
            }
            std::process::exit(1);
        }
    }

    let db_url = match std::env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            eprintln!("[dj createsuperuser] DATABASE_URL environment variable is not set");
            std::process::exit(1);
        }
    };

    let config = djangors_db::config::DatabaseConfig::new(db_url);
    let db = match djangors_db::Database::connect(&config).await {
        Ok(db) => db,
        Err(e) => {
            eprintln!("[dj createsuperuser] failed to connect to database: {e}");
            std::process::exit(1);
        }
    };

    match create_superuser_impl(&db, &username, &email, &password).await {
        Ok(()) => {
            println!("Superuser created successfully: {}", username);
        }
        Err(e) => {
            eprintln!("[dj createsuperuser] failed to create superuser: {e}");
            std::process::exit(1);
        }
    }
}

pub async fn createpermissions() {
    let db_url = match std::env::var("DATABASE_URL") {
        Ok(url) => url,
        Err(_) => {
            eprintln!("[dj createpermissions] DATABASE_URL environment variable is not set");
            std::process::exit(1);
        }
    };
    let config = djangors_db::config::DatabaseConfig::new(db_url);
    let db = match djangors_db::Database::connect(&config).await {
        Ok(db) => db,
        Err(e) => {
            eprintln!("[dj createpermissions] failed to connect to database: {e}");
            std::process::exit(1);
        }
    };
    match djangors_auth::sync_permissions(&db).await {
        Ok(count) => match djangors_contrib_contenttypes::sync_content_types(&db).await {
            Ok(content_types) => println!(
                "[dj createpermissions] synced {} permission(s) and {} content type(s)",
                count, content_types
            ),
            Err(e) => {
                eprintln!("[dj createpermissions] failed: {e}");
                std::process::exit(1);
            }
        },
        Err(e) => {
            eprintln!("[dj createpermissions] failed: {e}");
            std::process::exit(1);
        }
    }
}

/// Open an interactive database shell using psql.
pub fn dbshell() -> Result<(), String> {
    require_project_root()?;
    let db_url = std::env::var("DATABASE_URL")
        .map_err(|_| "DATABASE_URL environment variable is not set".to_string())?;

    let status = std::process::Command::new("psql")
        .arg(&db_url)
        .status()
        .map_err(|e| format!("failed to execute 'psql' (is psql installed and on PATH?): {e}"))?;

    if !status.success() {
        return Err(format!("psql exited with status {status}"));
    }
    Ok(())
}

/// Connect to DATABASE_URL and launch interactive Rust REPL via evcxr.
pub async fn shell() -> Result<(), String> {
    require_project_root()?;
    let db_url = std::env::var("DATABASE_URL")
        .map_err(|_| "DATABASE_URL environment variable is not set".to_string())?;

    let config = djangors_db::config::DatabaseConfig::new(db_url);
    let _db = djangors_db::Database::connect(&config)
        .await
        .map_err(|e| format!("failed to connect to database: {e}"))?;

    println!("[dj shell] Connected to database successfully.");

    let pkg_name = std::fs::read_to_string("Cargo.toml")
        .ok()
        .and_then(|content| toml::from_str::<toml::Value>(&content).ok())
        .and_then(|val| val.get("package")?.get("name")?.as_str().map(String::from))
        .unwrap_or_else(|| "<project_name>".to_string());

    println!("[dj shell] Launching interactive Rust REPL (evcxr)...");
    println!("[dj shell] Note: Project models are not auto-imported across binary boundaries.");
    println!("[dj shell] To load your project in the REPL, run:");
    println!("[dj shell]   :dep {pkg_name} = {{ path = \".\" }}");
    println!("[dj shell]   use {pkg_name}::models::*;");

    let status = std::process::Command::new("evcxr")
        .current_dir(".")
        .status()
        .map_err(|e| format!("failed to execute 'evcxr' (is evcxr installed via 'cargo install evcxr_repl' and on PATH?): {e}"))?;

    if !status.success() {
        return Err(format!("evcxr exited with status {status}"));
    }
    Ok(())
}

/// Options for running the test suite via `dj test`.
#[derive(Debug, Default, Clone)]
pub struct TestRunOptions {
    /// Explicit parallel test worker count (defaults to container-aware CPU count).
    pub workers: Option<usize>,
    /// Force `TEST_BACKEND=sqlite`.
    pub sqlite: bool,
    /// Force `TEST_BACKEND=postgres`.
    pub postgres: bool,
    /// Enable fast dev toolchain (`target/fast-dev`, fast linker, Cranelift, `fast-dev` feature).
    pub fast: bool,
    /// Disable `cargo-nextest` auto-detection and force `cargo test`.
    pub no_nextest: bool,
    /// Optional JUnit XML path (selects nextest `ci` profile when using nextest).
    pub junit: Option<PathBuf>,
    /// Extra filter or runner arguments passed through.
    pub args: Vec<String>,
}

/// Parses Linux cgroup v2 `cpu.max` content (`"<quota> <period>"`) into a ceiling
/// worker count (`>= 1`). Returns `None` for `"max ..."` or unparseable input.
pub fn parse_cgroup_v2_cpu_max(content: &str) -> Option<usize> {
    let mut parts = content.split_whitespace();
    let quota_str = parts.next()?;
    if quota_str == "max" {
        return None;
    }
    let period_str = parts.next()?;
    let quota: f64 = quota_str.parse().ok()?;
    let period: f64 = period_str.parse().ok()?;
    if period <= 0.0 || quota <= 0.0 {
        return None;
    }
    Some((quota / period).ceil().max(1.0) as usize)
}

/// Detects the effective CPU budget for parallel test workers, respecting Linux
/// container cgroup v2/v1 CPU quotas so CI containers never OOM by spawning 36+ workers
/// on a 2-vCPU container.
pub fn detect_container_cpus() -> usize {
    let host_cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(2)
        .max(1);

    if let Ok(content) = std::fs::read_to_string("/sys/fs/cgroup/cpu.max") {
        if let Some(capped) = parse_cgroup_v2_cpu_max(&content) {
            return capped.min(host_cpus).max(1);
        }
    }

    if let (Ok(q_raw), Ok(p_raw)) = (
        std::fs::read_to_string("/sys/fs/cgroup/cpu/cpu.cfs_quota_us"),
        std::fs::read_to_string("/sys/fs/cgroup/cpu/cpu.cfs_period_us"),
    ) {
        if let (Ok(quota), Ok(period)) = (q_raw.trim().parse::<i64>(), p_raw.trim().parse::<i64>())
        {
            if quota > 0 && period > 0 {
                let capped = ((quota as f64) / (period as f64)).ceil().max(1.0) as usize;
                return capped.min(host_cpus).max(1);
            }
        }
    }

    host_cpus
}

pub(crate) fn build_test_command(
    opts: &TestRunOptions,
    has_nextest: bool,
    toolchain: &FastDevToolchain,
) -> std::process::Command {
    let workers = opts.workers.unwrap_or_else(detect_container_cpus).max(1);
    let mut cmd = std::process::Command::new("cargo");
    let use_nightly = opts.fast && toolchain.has_cranelift;
    if use_nightly {
        cmd.arg("+nightly");
    }

    let use_nextest = has_nextest && !opts.no_nextest;
    if use_nextest {
        if std::env::var_os("NEXTEST_RUN_ID").is_some() || opts.junit.is_some() {
            cmd.env_remove("NEXTEST_PROFILE");
        }
        cmd.args(["nextest", "run", "--test-threads", &workers.to_string()]);
        if opts.junit.is_some() {
            cmd.args(["--profile", "ci"]);
        }
        if opts.fast {
            if let Some(ref feat) = toolchain.dylib_feature {
                cmd.args(["--features", feat]);
            }
        }
        cmd.args(&opts.args);
    } else {
        cmd.arg("test");
        if opts.fast {
            if let Some(ref feat) = toolchain.dylib_feature {
                cmd.args(["--features", feat]);
            }
        }
        let mut passthrough = Vec::new();
        let mut user_after_sep = Vec::new();
        let mut seen_sep = false;
        for a in &opts.args {
            if a == "--" && !seen_sep {
                seen_sep = true;
            } else if seen_sep {
                user_after_sep.push(a.as_str());
            } else {
                passthrough.push(a.as_str());
            }
        }
        cmd.args(passthrough);
        cmd.arg("--");
        cmd.args(["--test-threads", &workers.to_string()]);
        cmd.args(user_after_sep);
    }

    if opts.sqlite {
        cmd.env("TEST_BACKEND", "sqlite");
    } else if opts.postgres {
        cmd.env("TEST_BACKEND", "postgres");
    }

    if opts.fast {
        let mut rustflags = std::env::var("RUSTFLAGS").unwrap_or_default();
        let mut needs_isolated = false;
        if let Some(linker) = toolchain.linker {
            if !rustflags.is_empty() {
                rustflags.push(' ');
            }
            rustflags.push_str(&format!("-C link-arg=-fuse-ld={linker}"));
            needs_isolated = true;
        }
        if toolchain.has_cranelift {
            if !rustflags.is_empty() {
                rustflags.push(' ');
            }
            rustflags.push_str("-Zcodegen-backend=cranelift");
            needs_isolated = true;
        }
        if needs_isolated {
            if std::env::var_os("CARGO_TARGET_DIR").is_none() {
                cmd.env("CARGO_TARGET_DIR", "target/fast-dev");
            }
            cmd.env("RUSTFLAGS", rustflags);
        }
    }

    cmd
}

/// Run the test suite with default options.
#[allow(dead_code)]
pub fn test() -> Result<(), String> {
    test_with_options(&TestRunOptions::default())
}

/// Run the test suite with explicit worker, backend, fast-toolchain, and JUnit options.
pub fn test_with_options(opts: &TestRunOptions) -> Result<(), String> {
    require_project_root()?;
    let manifest_toml = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    let toolchain = if opts.fast {
        detect_fast_dev_toolchain(&manifest_toml)
    } else {
        FastDevToolchain::default()
    };
    let has_nextest = !opts.no_nextest
        && std::process::Command::new("cargo")
            .args(["nextest", "--version"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());

    let mut cmd = build_test_command(opts, has_nextest, &toolchain);
    let status = cmd
        .status()
        .map_err(|e| format!("failed to run test command: {e}"))?;

    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

/// The file app modules are declared in: `src/lib.rs` for projects that have one (all
/// projects made by `dj new` since 0.11, so the seed binary can use them), else `src/main.rs`.
fn module_root() -> &'static str {
    if Path::new("src/lib.rs").is_file() {
        "src/lib.rs"
    } else {
        "src/main.rs"
    }
}

/// `pub mod name;` in a library crate (so binaries can reach it), `mod name;` in main.rs.
fn module_declaration(name: &str) -> String {
    if module_root() == "src/lib.rs" {
        format!("pub mod {name};")
    } else {
        format!("mod {name};")
    }
}

/// Project-relative path of the seed script that `dj seed` runs.
const SEED_SCRIPT: &str = "src/bin/seed.rs";

/// Returns true when `DJANGORS_DEBUG` turns debug mode off (`false` or `0`, in any case).
fn seed_blocked_by_debug_env(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "false" | "0"))
}

/// Run the project's seed script (`src/bin/seed.rs`) with `cargo run --bin seed`.
///
/// The seed binary inherits the current environment, so `DATABASE_URL` applies. Seeding is
/// refused when `DJANGORS_DEBUG` is `false` unless `force` is set, so development data does
/// not land in a production database by accident.
pub fn seed(force: bool) -> Result<(), String> {
    require_project_root()?;
    if !Path::new(SEED_SCRIPT).is_file() {
        return Err(format!(
            "no seed script at '{SEED_SCRIPT}': create it, then run 'dj seed' again \
             (see 'Seeding a development database' in the testing guide)"
        ));
    }
    let debug_env = std::env::var("DJANGORS_DEBUG").ok();
    if !force && seed_blocked_by_debug_env(debug_env.as_deref()) {
        return Err(
            "refusing to seed: DJANGORS_DEBUG is false, so this looks like a production \
             environment. Pass --force to seed anyway"
                .to_string(),
        );
    }
    let status = std::process::Command::new("cargo")
        .args(["run", "--bin", "seed"])
        .status()
        .map_err(|e| format!("failed to run cargo run --bin seed: {e}"))?;

    if !status.success() {
        std::process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

/// Collect static files from source directories into one output directory.
pub fn collectstatic(source: Vec<PathBuf>, output: PathBuf) {
    let sources = if source.is_empty() {
        vec![PathBuf::from("static")]
    } else {
        source
    };

    let sf = djangors_staticfiles::StaticFiles::new(sources);
    match sf.collect(&output) {
        Ok(manifest) => {
            println!(
                "[dj collectstatic] collected {} file(s) into {}",
                manifest.mapping.len(),
                output.display()
            );
        }
        Err(e) => {
            eprintln!("[dj collectstatic] failed: {e}");
            std::process::exit(1);
        }
    }
}

fn introspect_openapi() -> Result<djangors_core::OpenApiIntrospection, String> {
    let out = std::process::Command::new("cargo")
        .args(["run", "--quiet"])
        .env("DJANGORS_INTROSPECT_OPENAPI", "1")
        .current_dir(".")
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        if let Ok(payload) =
            serde_json::from_slice::<djangors_core::OpenApiIntrospection>(&out.stdout)
        {
            return Ok(payload);
        }
    }
    let models = introspect_models()?;
    Ok(djangors_core::OpenApiIntrospection {
        models,
        endpoints: Vec::new(),
    })
}

/// Generate an OpenAPI 3.1 JSON specification or a TypeScript fetch client (`--typescript`)
/// by introspecting the project's registered models and typed `#[endpoint]` handlers.
pub fn openapi(
    typescript: bool,
    output: Option<PathBuf>,
    title: &str,
    api_version: &str,
    api_prefix: &str,
    model_filter: &[String],
    routes: Option<&Path>,
) -> Result<(), String> {
    require_project_root()?;
    let introspection = introspect_openapi()?;
    let rendered = match routes {
        Some(routes_path) => {
            let raw = std::fs::read_to_string(routes_path)
                .map_err(|e| format!("failed to read '{}': {e}", routes_path.display()))?;
            let routes: std::collections::BTreeMap<String, OpenApiRoute> =
                serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid routes file '{}': {e}", routes_path.display()))?;
            render_openapi_with_routes_and_endpoints(
                &introspection.models,
                &introspection.endpoints,
                typescript,
                title,
                api_version,
                &routes,
                model_filter,
            )?
        }
        None => render_openapi_from_snapshots_and_endpoints(
            &introspection.models,
            &introspection.endpoints,
            typescript,
            title,
            api_version,
            api_prefix,
            model_filter,
        )?,
    };
    if let Some(path) = output {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        std::fs::write(&path, &rendered)
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
        println!("[dj openapi] wrote {}", path.display());
    } else {
        println!("{rendered}");
    }
    Ok(())
}

/// One model's real mount point, as given in a `dj openapi --routes` file.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct OpenApiRoute {
    /// Collection path, e.g. `/api/v1/billing/fee-items` (detail is `<path>/{pk}`).
    pub path: String,
    /// CRUD operations served there: `list`, `create`, `retrieve`, `update`,
    /// `partial_update`, `destroy`.
    pub ops: Vec<String>,
}

/// Renders OpenAPI JSON or TypeScript using explicit per-model routes instead of
/// the `<prefix>/<plural>` guess. Models absent from `routes` are emitted as schemas
/// (TypeScript interfaces) with no paths or client methods.
#[cfg(test)]
pub fn render_openapi_with_routes(
    models: &[djangors_orm::ModelSnapshot],
    typescript: bool,
    title: &str,
    api_version: &str,
    routes: &std::collections::BTreeMap<String, OpenApiRoute>,
    model_filter: &[String],
) -> Result<String, String> {
    render_openapi_with_routes_and_endpoints(
        models,
        &[],
        typescript,
        title,
        api_version,
        routes,
        model_filter,
    )
}

/// Like [`render_openapi_with_routes`], also registering typed `#[endpoint]` snapshots.
pub fn render_openapi_with_routes_and_endpoints(
    models: &[djangors_orm::ModelSnapshot],
    endpoints: &[djangors_core::EndpointSnapshot],
    typescript: bool,
    title: &str,
    api_version: &str,
    routes: &std::collections::BTreeMap<String, OpenApiRoute>,
    model_filter: &[String],
) -> Result<String, String> {
    let available = models
        .iter()
        .map(|m| m.struct_name.clone())
        .collect::<Vec<_>>();
    let unknown = model_filter
        .iter()
        .chain(routes.keys())
        .filter(|name| !available.contains(name))
        .cloned()
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        return Err(format!(
            "unknown model(s): {}; available models: {}",
            unknown.join(", "),
            available.join(", ")
        ));
    }
    let mut builder = djangors_rest::OpenApiBuilder::new(title, api_version);
    for model in models {
        if !model_filter.is_empty() && !model_filter.contains(&model.struct_name) {
            continue;
        }
        match routes.get(&model.struct_name) {
            Some(route) => {
                let ops = route
                    .ops
                    .iter()
                    .map(|op| {
                        djangors_rest::CrudOp::parse(op).ok_or_else(|| {
                            format!("{}: unknown operation '{op}'", model.struct_name)
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                builder.register_snapshot_with_ops(model, &route.path, &ops);
            }
            None => {
                builder.register_snapshot_with_ops(model, "", &[]);
            }
        }
    }
    builder.register_endpoints(endpoints);
    if typescript {
        Ok(builder.to_typescript())
    } else {
        Ok(serde_json::to_string_pretty(&builder.build()).expect("OpenAPI spec is serializable"))
    }
}

/// Pure helper used by [`openapi`] and unit tests to render OpenAPI JSON or TypeScript
/// from a slice of [`djangors_orm::ModelSnapshot`]s.
#[cfg(test)]
pub fn render_openapi_from_snapshots(
    models: &[djangors_orm::ModelSnapshot],
    typescript: bool,
    title: &str,
    api_version: &str,
    api_prefix: &str,
    model_filter: &[String],
) -> Result<String, String> {
    render_openapi_from_snapshots_and_endpoints(
        models,
        &[],
        typescript,
        title,
        api_version,
        api_prefix,
        model_filter,
    )
}

/// Like [`render_openapi_from_snapshots`], also registering typed `#[endpoint]` snapshots.
pub fn render_openapi_from_snapshots_and_endpoints(
    models: &[djangors_orm::ModelSnapshot],
    endpoints: &[djangors_core::EndpointSnapshot],
    typescript: bool,
    title: &str,
    api_version: &str,
    api_prefix: &str,
    model_filter: &[String],
) -> Result<String, String> {
    let available = models
        .iter()
        .map(|m| m.struct_name.clone())
        .collect::<Vec<_>>();
    let unknown = model_filter
        .iter()
        .filter(|name| !available.contains(name))
        .cloned()
        .collect::<Vec<_>>();
    if !unknown.is_empty() {
        return Err(format!(
            "unknown model(s): {}; available models: {}",
            unknown.join(", "),
            available.join(", ")
        ));
    }
    let prefix = format!("/{}", api_prefix.trim_matches('/'));
    let prefix = if prefix == "/" { String::new() } else { prefix };
    let assumption = format!(
        "Paths assume each model is mounted at {}/<plural>/.",
        prefix
    );
    let mut builder = djangors_rest::OpenApiBuilder::new(title, api_version);
    for model in models {
        if !model_filter.is_empty() && !model_filter.contains(&model.struct_name) {
            continue;
        }
        let base_path = format!(
            "{}/{}",
            prefix,
            pluralize_snake(&to_snake_case(&model.struct_name))
        );
        builder.register_snapshot(model, &base_path);
    }
    builder.register_endpoints(endpoints);
    if typescript {
        Ok(format!("// {assumption}\n{}", builder.to_typescript()))
    } else {
        let mut spec = builder.build();
        spec["info"]["description"] = serde_json::Value::String(assumption);
        Ok(serde_json::to_string_pretty(&spec).expect("OpenAPI spec is serializable"))
    }
}

fn to_snake_case(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 4);
    for (i, ch) in input.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn to_pascal_case(input: &str) -> String {
    input
        .split(['_', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn pluralize_snake(singular: &str) -> String {
    if singular.ends_with('s') || singular.ends_with("sh") || singular.ends_with("ch") {
        format!("{singular}es")
    } else if let Some(stem) = singular.strip_suffix('y') {
        if stem.ends_with('a')
            || stem.ends_with('e')
            || stem.ends_with('i')
            || stem.ends_with('o')
            || stem.ends_with('u')
        {
            format!("{singular}s")
        } else {
            format!("{stem}ies")
        }
    } else {
        format!("{singular}s")
    }
}

/// Parsed field definition for `dj generate resource`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceField {
    /// Field identifier on the Rust struct.
    pub name: String,
    /// Rust type string (e.g. `String`, `i64`, `bool`).
    pub rust_type: String,
    /// Optional `#[djangors(...)]` field attribute.
    pub djangors_attr: Option<String>,
    /// PostgreSQL column type for migration generation.
    pub sql_type: String,
    /// SQLite column type for migration generation.
    pub sqlite_sql_type: String,
    /// Default sample literal for generated tests.
    pub sample_literal: String,
}

/// Parse a `name:type` resource field specification.
pub fn parse_resource_field(spec: &str) -> Result<ResourceField, String> {
    let (raw_name, raw_ty) = spec.split_once(':').ok_or_else(|| {
        format!("invalid field spec '{spec}': expected 'name:type' (e.g. 'title:string')")
    })?;
    let name = raw_name.trim();
    if name.is_empty()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || name.chars().next().unwrap().is_ascii_digit()
    {
        return Err(format!("invalid field name '{name}' in '{spec}'"));
    }
    let ty = raw_ty.trim().to_ascii_lowercase();
    let (rust_type, djangors_attr, sql_type, sqlite_sql_type, sample_literal) = match ty.as_str() {
        "string" | "varchar" | "char" => (
            "String".to_string(),
            Some("#[djangors(max_length = 255)]".to_string()),
            "VARCHAR(255) NOT NULL".to_string(),
            "TEXT NOT NULL".to_string(),
            format!("\"Sample {name}\".to_string()"),
        ),
        "text" => (
            "String".to_string(),
            None,
            "TEXT NOT NULL".to_string(),
            "TEXT NOT NULL".to_string(),
            format!("\"Sample {name} body\".to_string()"),
        ),
        "int" | "i32" | "integer" => (
            "i32".to_string(),
            None,
            "INTEGER NOT NULL".to_string(),
            "INTEGER NOT NULL".to_string(),
            "1".to_string(),
        ),
        "bigint" | "i64" => (
            "i64".to_string(),
            None,
            "BIGINT NOT NULL".to_string(),
            "INTEGER NOT NULL".to_string(),
            "1".to_string(),
        ),
        "float" | "f64" => (
            "f64".to_string(),
            None,
            "DOUBLE PRECISION NOT NULL".to_string(),
            "REAL NOT NULL".to_string(),
            "1.0".to_string(),
        ),
        "bool" | "boolean" => (
            "bool".to_string(),
            None,
            "BOOLEAN NOT NULL DEFAULT FALSE".to_string(),
            "INTEGER NOT NULL DEFAULT 0".to_string(),
            "true".to_string(),
        ),
        "datetime" | "timestamp" => (
            "chrono::DateTime<chrono::Utc>".to_string(),
            None,
            "TIMESTAMPTZ NOT NULL".to_string(),
            "TEXT NOT NULL".to_string(),
            "chrono::Utc::now()".to_string(),
        ),
        "uuid" => (
            "uuid::Uuid".to_string(),
            None,
            "UUID NOT NULL".to_string(),
            "TEXT NOT NULL".to_string(),
            "uuid::Uuid::nil()".to_string(),
        ),
        "decimal" => (
            "rust_decimal::Decimal".to_string(),
            None,
            "NUMERIC(19, 4) NOT NULL".to_string(),
            "NUMERIC NOT NULL".to_string(),
            "rust_decimal::Decimal::ZERO".to_string(),
        ),
        other => {
            return Err(format!(
                "unsupported field type '{other}' in '{spec}' (supported: string, text, int/i32, bigint/i64, float/f64, bool, datetime, uuid, decimal)"
            ))
        }
    };
    Ok(ResourceField {
        name: name.to_string(),
        rust_type,
        djangors_attr,
        sql_type,
        sqlite_sql_type,
        sample_literal,
    })
}

/// Scaffold a full CRUD resource: model, SQL migration, serializer + ViewSet,
/// admin registration, and test module (`dj generate resource <Name> <field:type>...`).
pub fn generate_resource(
    name: &str,
    field_specs: &[String],
    app_override: Option<&str>,
) -> Result<(), String> {
    require_project_root()?;
    let dialect =
        djangors_db::Dialect::from_url(&std::env::var("DATABASE_URL").unwrap_or_default());
    generate_resource_in_dir(Path::new("."), name, field_specs, app_override, dialect)
}

/// Testable implementation of [`generate_resource`] operating on an explicit project root.
pub fn generate_resource_in_dir(
    root: &Path,
    name: &str,
    field_specs: &[String],
    app_override: Option<&str>,
    dialect: djangors_db::Dialect,
) -> Result<(), String> {
    if name.trim().is_empty()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || name.chars().next().unwrap().is_ascii_digit()
    {
        return Err(format!("invalid resource name '{name}'"));
    }

    let struct_name = to_pascal_case(name);
    let model_snake = to_snake_case(&struct_name);
    let app_name = match app_override {
        Some(a) => a.to_string(),
        None => pluralize_snake(&model_snake),
    };
    if app_name.is_empty()
        || !app_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        || app_name.chars().next().unwrap().is_ascii_digit()
    {
        return Err(format!("invalid app module name '{app_name}'"));
    }

    let mut fields = Vec::with_capacity(field_specs.len());
    for spec in field_specs {
        fields.push(parse_resource_field(spec)?);
    }

    let table_name = format!("{app_name}_{model_snake}");
    let route_base = format!("/api/{}", pluralize_snake(&model_snake));

    let app_dir = root.join("src").join(&app_name);
    if app_dir.exists() {
        return Err(format!(
            "destination '{}' already exists",
            app_dir.display()
        ));
    }
    std::fs::create_dir_all(&app_dir).map_err(|e| e.to_string())?;

    // 1. models.rs
    let mut struct_fields = String::from("    #[djangors(primary_key, auto)]\n    pub id: i64,\n");
    for f in &fields {
        if let Some(attr) = &f.djangors_attr {
            struct_fields.push_str(&format!("    {attr}\n"));
        }
        struct_fields.push_str(&format!("    pub {}: {},\n", f.name, f.rust_type));
    }

    let models_rs = format!(
        "use djangors_macros::Model;\n\n\
         #[derive(Model, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]\n\
         #[djangors(app = \"{app_name}\", table_name = \"{table_name}\")]\n\
         pub struct {struct_name} {{\n\
         {struct_fields}}}\n"
    );

    // 2. serializers.rs
    let serializers_rs = format!(
        "use djangors_rest::{{FieldSet, ModelSerializer}};\n\
         use super::models::{struct_name};\n\n\
         pub fn {model_snake}_serializer() -> ModelSerializer<{struct_name}> {{\n\
         \x20   ModelSerializer::<{struct_name}>::new(FieldSet::all().read_only(&[\"id\"]))\n\
         }}\n"
    );

    // 3. views.rs (ViewSet route mounting)
    let filter_fields: Vec<String> = fields.iter().map(|f| format!("\"{}\"", f.name)).collect();
    let filter_slice = filter_fields.join(", ");
    let views_rs = format!(
        "use djangors_core::Router;\n\
         use djangors_rest::{{IsAuthenticated, ViewSetConfig, ViewSetOptions, viewset_routes_with_options}};\n\
         use super::models::{struct_name};\n\
         use super::serializers::{model_snake}_serializer;\n\n\
         pub fn register_routes(router: Router) -> Router {{\n\
         \x20   let config = ViewSetConfig::new()\n\
         \x20       .with_filterable_fields(&[{filter_slice}])\n\
         \x20       .with_orderable_fields(&[\"id\"]);\n\
         \x20   let options = ViewSetOptions::<{struct_name}>::new(config)\n\
         \x20       .with_serializer({model_snake}_serializer());\n\
         \x20   viewset_routes_with_options::<{struct_name}, _>(router, \"{route_base}\", options, IsAuthenticated)\n\
         }}\n"
    );

    // 4. admin.rs
    let list_display: Vec<String> = std::iter::once("\"id\"".to_string())
        .chain(fields.iter().take(4).map(|f| format!("\"{}\"", f.name)))
        .collect();
    let search_fields: Vec<String> = fields
        .iter()
        .filter(|f| f.rust_type == "String")
        .map(|f| format!("\"{}\"", f.name))
        .collect();
    let list_filter: Vec<String> = fields
        .iter()
        .filter(|f| f.rust_type == "bool")
        .map(|f| format!("\"{}\"", f.name))
        .collect();

    let search_line = if search_fields.is_empty() {
        "None".to_string()
    } else {
        format!("Some(&[{}])", search_fields.join(", "))
    };
    let filter_line = if list_filter.is_empty() {
        "None".to_string()
    } else {
        format!("Some(&[{}])", list_filter.join(", "))
    };

    let admin_rs = format!(
        "use djangors_admin::{{AdminSite, ModelAdminConfig}};\n\
         use super::models::{struct_name};\n\n\
         pub fn register_admin(site: &AdminSite) {{\n\
         \x20   site.register_with::<{struct_name}>(ModelAdminConfig {{\n\
         \x20       list_display: Some(&[{}]),\n\
         \x20       search_fields: {search_line},\n\
         \x20       list_filter: {filter_line},\n\
         \x20       ..Default::default()\n\
         \x20   }});\n\
         }}\n",
        list_display.join(", ")
    );

    // 5. tests.rs
    let mut sample_inits = String::from("        id: 1,\n");
    for f in &fields {
        sample_inits.push_str(&format!("        {}: {},\n", f.name, f.sample_literal));
    }
    let tests_rs = format!(
        "use djangors_orm::Model as _;\n\
         use super::models::{struct_name};\n\
         use super::serializers::{model_snake}_serializer;\n\
         use djangors_rest::Serializer as _;\n\n\
         #[test]\n\
         fn {model_snake}_metadata_and_json_roundtrip() {{\n\
         \x20   assert_eq!({struct_name}::meta().table_name, \"{table_name}\");\n\
         \x20   let item = {struct_name} {{\n\
         {sample_inits}\
         \x20   }};\n\
         \x20   let bytes = {model_snake}_serializer().to_json_bytes(&item);\n\
         \x20   let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();\n\
         \x20   assert_eq!(json[\"id\"], 1);\n\
         }}\n"
    );

    // 6. mod.rs
    let mod_rs = "pub mod admin;\npub mod models;\npub mod serializers;\npub mod views;\n\n#[cfg(test)]\nmod tests;\n";

    std::fs::write(app_dir.join("mod.rs"), mod_rs).map_err(|e| e.to_string())?;
    std::fs::write(app_dir.join("models.rs"), models_rs).map_err(|e| e.to_string())?;
    std::fs::write(app_dir.join("serializers.rs"), serializers_rs).map_err(|e| e.to_string())?;
    std::fs::write(app_dir.join("views.rs"), views_rs).map_err(|e| e.to_string())?;
    std::fs::write(app_dir.join("admin.rs"), admin_rs).map_err(|e| e.to_string())?;
    std::fs::write(app_dir.join("tests.rs"), tests_rs).map_err(|e| e.to_string())?;

    // 7. Numbered SQL migration file in migrations/
    let mig_dir = root.join("migrations");
    std::fs::create_dir_all(&mig_dir).map_err(|e| e.to_string())?;
    let next_num = std::fs::read_dir(&mig_dir)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|s| s.get(..4))
                .and_then(|n| n.parse::<u32>().ok())
        })
        .max()
        .unwrap_or(0)
        + 1;

    let sqlite = matches!(dialect, djangors_db::Dialect::Sqlite);
    let mut col_defs = vec![if sqlite {
        "\"id\" INTEGER PRIMARY KEY AUTOINCREMENT".to_string()
    } else {
        "\"id\" BIGSERIAL PRIMARY KEY".to_string()
    }];
    for f in &fields {
        let ty = if sqlite {
            &f.sqlite_sql_type
        } else {
            &f.sql_type
        };
        col_defs.push(format!("\"{}\" {}", f.name, ty));
    }
    let up_sql = format!("CREATE TABLE \"{table_name}\" ({});", col_defs.join(", "));
    let down_sql = format!("DROP TABLE \"{table_name}\";");
    let mig_filename = format!("{next_num:04}_create_{table_name}.sql");
    std::fs::write(
        mig_dir.join(&mig_filename),
        format!("-- up\n{up_sql}\n-- down\n{down_sql}\n"),
    )
    .map_err(|e| e.to_string())?;

    println!(
        "[dj generate resource] created src/{app_name}/ (models, serializers, views, admin, tests) and migrations/{mig_filename}\n\
         \n\
         Next steps:\n\
         \x20 1. Add `{decl}` to {root}.\n\
         \x20 2. Make sure Cargo.toml depends on djangors-macros, djangors-orm, djangors-rest,\n\
         \x20    djangors-admin, serde (with \"derive\"), serde_json, and any of chrono / uuid /\n\
         \x20    rust_decimal your field types use (or on the `djangors` facade crate).\n\
         \x20 3. Mount the routes: `let router = {app_name}::views::register_routes(router);`\n\
         \x20 4. Register the admin: `{app_name}::admin::register_admin(&site);`\n\
         \x20 5. Run `dj migrate`.",
        decl = module_declaration(&app_name),
        root = module_root(),
    );
    Ok(())
}

/// Introspect an existing SQLite or PostgreSQL database and generate `#[derive(Model)]` structs.
pub async fn inspectdb(
    database_url: Option<String>,
    output: Option<PathBuf>,
    app_label: &str,
) -> Result<(), String> {
    let url = match database_url.or_else(|| std::env::var("DATABASE_URL").ok()) {
        Some(u) if !u.trim().is_empty() => u,
        _ => return Err("DATABASE_URL is not set and --database-url was not provided".into()),
    };
    let config = djangors_db::config::DatabaseConfig::new(url);
    let db = djangors_db::Database::connect(&config)
        .await
        .map_err(|e| format!("failed to connect to database: {e}"))?;

    let (code, warnings) = inspect_database_models(&db, app_label).await?;
    for warning in &warnings {
        eprintln!("[dj inspectdb] warning: {warning}");
    }
    if let Some(path) = output {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        std::fs::write(&path, &code)
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
        println!("[dj inspectdb] wrote {}", path.display());
    } else {
        println!("{code}");
    }
    Ok(())
}

/// Introspects all user tables in `db` (PostgreSQL or SQLite) and returns Rust source code
/// containing `#[derive(Model)]` structs, plus one warning per column whose SQL type has no
/// matching Djangors field type (for example `jsonb`, `bytea`, `inet`, arrays).
pub async fn inspect_database_models(
    db: &djangors_db::Database,
    app_label: &str,
) -> Result<(String, Vec<String>), String> {
    let mut warnings = Vec::new();
    let dialect = db.dialect();
    let mut out = String::from(
        "// Auto-generated by `dj inspectdb`. Review field types and relationships before use.\n\
         use djangors_macros::Model;\n\n",
    );

    match dialect {
        djangors_db::Dialect::Sqlite => {
            let rows = db
                .conn()
                .fetch_all(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name != 'djangors_migrations' ORDER BY name",
                    &[],
                )
                .await
                .map_err(|e| e.to_string())?;

            for row in rows {
                let table_name: String = row
                    .try_string_by_name("name")
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default();
                let pragma_sql = format!("PRAGMA table_info(\"{table_name}\")");
                let cols = db
                    .conn()
                    .fetch_all(&pragma_sql, &[])
                    .await
                    .map_err(|e| e.to_string())?;

                let struct_name = to_pascal_case(&table_name);
                out.push_str(&format!(
                    "#[derive(Model, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]\n\
                     #[djangors(app = \"{app_label}\", table_name = \"{table_name}\")]\n\
                     pub struct {struct_name} {{\n"
                ));

                for col in cols {
                    let col_name: String = col
                        .try_string_by_name("name")
                        .map_err(|e| e.to_string())?
                        .unwrap_or_default();
                    let col_type: String = col
                        .try_string_by_name("type")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let notnull: i64 = col.try_i64_by_name("notnull").ok().flatten().unwrap_or(0);
                    let pk: i64 = col.try_i64_by_name("pk").ok().flatten().unwrap_or(0);
                    let is_pk = pk > 0;
                    let nullable = notnull == 0 && !is_pk;
                    let (rust_ty, max_len) = map_inspected_sql_type(&col_type, is_pk, nullable);
                    if !is_supported_inspected_type(&col_type) {
                        warnings.push(format!(
                            "{table_name}.{col_name}: column type `{col_type}` has no Djangors field type; generated as String (reads and writes will fail until you change it)"
                        ));
                    }

                    let mut attrs = Vec::new();
                    if is_pk {
                        attrs.push("primary_key".to_string());
                        if rust_ty == "i64" || rust_ty == "i32" {
                            attrs.push("auto".to_string());
                        }
                    }
                    if let Some(len) = max_len {
                        attrs.push(format!("max_length = {len}"));
                    }
                    let (field_ident, column_attr) = rust_field_for_column(&col_name);
                    if let Some(attr) = column_attr {
                        attrs.push(attr);
                    }
                    if !attrs.is_empty() {
                        out.push_str(&format!("    #[djangors({})]\n", attrs.join(", ")));
                    }
                    out.push_str(&format!("    pub {field_ident}: {rust_ty},\n"));
                }
                out.push_str("}\n\n");
            }
        }
        djangors_db::Dialect::Postgres => {
            let rows = db
                .conn()
                .fetch_all(
                    "SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' AND table_type = 'BASE TABLE' AND table_name != 'djangors_migrations' ORDER BY table_name",
                    &[],
                )
                .await
                .map_err(|e| e.to_string())?;

            for row in rows {
                let table_name: String = row
                    .try_string_by_name("table_name")
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default();
                let pk_rows = db
                    .conn()
                    .fetch_all(
                        "SELECT a.attname AS col_name FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey) WHERE i.indrelid = $1::regclass AND i.indisprimary",
                        &[djangors_db::BindValue::Text(table_name.clone())],
                    )
                    .await
                    .unwrap_or_default();
                let pk_cols: std::collections::HashSet<String> = pk_rows
                    .iter()
                    .filter_map(|r| r.try_string_by_name("col_name").ok().flatten())
                    .collect();

                let cols = db
                    .conn()
                    .fetch_all(
                        "SELECT column_name, data_type, is_nullable, column_default, character_maximum_length::bigint AS max_len FROM information_schema.columns WHERE table_schema = 'public' AND table_name = $1 ORDER BY ordinal_position",
                        &[djangors_db::BindValue::Text(table_name.clone())],
                    )
                    .await
                    .map_err(|e| e.to_string())?;

                let struct_name = to_pascal_case(&table_name);
                out.push_str(&format!(
                    "#[derive(Model, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]\n\
                     #[djangors(app = \"{app_label}\", table_name = \"{table_name}\")]\n\
                     pub struct {struct_name} {{\n"
                ));

                for col in cols {
                    let col_name: String = col
                        .try_string_by_name("column_name")
                        .map_err(|e| e.to_string())?
                        .unwrap_or_default();
                    let data_type: String = col
                        .try_string_by_name("data_type")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let is_nullable_str: String = col
                        .try_string_by_name("is_nullable")
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let col_default: Option<String> =
                        col.try_string_by_name("column_default").ok().flatten();
                    let max_len_db: Option<i64> = col.try_i64_by_name("max_len").ok().flatten();

                    let is_pk = pk_cols.contains(&col_name);
                    let nullable = is_nullable_str.eq_ignore_ascii_case("YES") && !is_pk;
                    let (mut rust_ty, parsed_len) =
                        map_inspected_sql_type(&data_type, is_pk, nullable);
                    let max_len = max_len_db
                        .and_then(|n| u32::try_from(n).ok())
                        .or(parsed_len);
                    if is_pk && rust_ty == "i32" {
                        rust_ty = "i64".to_string();
                    }

                    let mut attrs = Vec::new();
                    if is_pk {
                        attrs.push("primary_key".to_string());
                        if col_default
                            .as_deref()
                            .is_some_and(|d| d.contains("nextval"))
                            || rust_ty == "i64"
                        {
                            attrs.push("auto".to_string());
                        }
                    }
                    if let Some(len) = max_len {
                        attrs.push(format!("max_length = {len}"));
                    }
                    if !is_supported_inspected_type(&data_type) {
                        warnings.push(format!(
                            "{table_name}.{col_name}: column type `{data_type}` has no Djangors field type; generated as String (reads and writes will fail until you change it)"
                        ));
                    }
                    let (field_ident, column_attr) = rust_field_for_column(&col_name);
                    if let Some(attr) = column_attr {
                        attrs.push(attr);
                    }
                    if !attrs.is_empty() {
                        out.push_str(&format!("    #[djangors({})]\n", attrs.join(", ")));
                    }
                    out.push_str(&format!("    pub {field_ident}: {rust_ty},\n"));
                }
                out.push_str("}\n\n");
            }
        }
        djangors_db::Dialect::MySql => {
            let rows = db
                .conn()
                .fetch_all(
                    "SELECT table_name FROM information_schema.tables WHERE table_schema = DATABASE() AND table_type = 'BASE TABLE' AND table_name != 'djangors_migrations' ORDER BY table_name",
                    &[],
                )
                .await
                .map_err(|e| e.to_string())?;

            for row in rows {
                let table_name: String = row
                    .try_string_by_name("table_name")
                    .or_else(|_| row.try_string_by_name("TABLE_NAME"))
                    .map_err(|e| e.to_string())?
                    .unwrap_or_default();
                let cols = db
                    .conn()
                    .fetch_all(
                        "SELECT column_name, data_type, character_maximum_length, is_nullable, column_key FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = ? ORDER BY ordinal_position",
                        &[djangors_db::BindValue::Text(table_name.clone())],
                    )
                    .await
                    .map_err(|e| e.to_string())?;

                let struct_name = to_pascal_case(&table_name);
                out.push_str(&format!(
                    "#[derive(Model, Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]\n\
                     #[djangors(app = \"{app_label}\", table_name = \"{table_name}\")]\n\
                     pub struct {struct_name} {{\n"
                ));

                for col in cols {
                    let col_name: String = col
                        .try_string_by_name("column_name")
                        .or_else(|_| col.try_string_by_name("COLUMN_NAME"))
                        .map_err(|e| e.to_string())?
                        .unwrap_or_default();
                    let data_type: String = col
                        .try_string_by_name("data_type")
                        .or_else(|_| col.try_string_by_name("DATA_TYPE"))
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let max_len_db: Option<i64> = col
                        .try_i64_by_name("character_maximum_length")
                        .or_else(|_| col.try_i64_by_name("CHARACTER_MAXIMUM_LENGTH"))
                        .ok()
                        .flatten();
                    let is_nullable = col
                        .try_string_by_name("is_nullable")
                        .or_else(|_| col.try_string_by_name("IS_NULLABLE"))
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                        .eq_ignore_ascii_case("YES");
                    let is_pk = col
                        .try_string_by_name("column_key")
                        .or_else(|_| col.try_string_by_name("COLUMN_KEY"))
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                        .eq_ignore_ascii_case("PRI");
                    let (rust_ty, inferred_max_len) =
                        map_inspected_sql_type(&data_type, is_pk, is_nullable && !is_pk);
                    let max_len = max_len_db.map(|n| n as u32).or(inferred_max_len);

                    let mut attrs = Vec::new();
                    if is_pk {
                        attrs.push("primary_key".to_string());
                        if rust_ty == "i64" || rust_ty == "i32" {
                            attrs.push("auto".to_string());
                        }
                    }
                    if let Some(len) = max_len {
                        attrs.push(format!("max_length = {len}"));
                    }
                    let (field_ident, column_attr) = rust_field_for_column(&col_name);
                    if let Some(attr) = column_attr {
                        attrs.push(attr);
                    }
                    if !attrs.is_empty() {
                        out.push_str(&format!("    #[djangors({})]\n", attrs.join(", ")));
                    }
                    out.push_str(&format!("    pub {field_ident}: {rust_ty},\n"));
                }
                out.push_str("}\n\n");
            }
        }
    }

    Ok((out, warnings))
}

/// The Rust type `dj inspectdb` maps a raw SQL column type to, or `None` when Djangors has no
/// field type for it (json/jsonb, bytea/blob, inet, arrays, geometric types, intervals, ...).
fn inspected_base_type(raw_type: &str, is_pk: bool) -> Option<&'static str> {
    let upper = raw_type.trim().to_ascii_uppercase();
    // Strip any `(n)` / `(p, s)` suffix so `VARCHAR(120)` and `NUMERIC(10, 2)` match by name.
    let name = upper.split('(').next().unwrap_or("").trim();
    if name.ends_with("[]") || name == "ARRAY" {
        return None;
    }
    let is_integer = matches!(
        name,
        "INT"
            | "INTEGER"
            | "INT2"
            | "INT4"
            | "INT8"
            | "SMALLINT"
            | "TINYINT"
            | "MEDIUMINT"
            | "BIGINT"
            | "SERIAL"
            | "SMALLSERIAL"
            | "BIGSERIAL"
            | "SERIAL4"
            | "SERIAL8"
            | "UNSIGNED BIG INT"
    );
    let ty = if is_integer {
        if is_pk
            || matches!(
                name,
                "BIGINT" | "INT8" | "BIGSERIAL" | "SERIAL8" | "UNSIGNED BIG INT"
            )
        {
            "i64"
        } else {
            "i32"
        }
    } else if matches!(name, "BOOL" | "BOOLEAN") {
        "bool"
    } else if matches!(
        name,
        "REAL" | "FLOAT" | "FLOAT4" | "FLOAT8" | "DOUBLE" | "DOUBLE PRECISION"
    ) {
        "f64"
    } else if matches!(name, "NUMERIC" | "DECIMAL") {
        "rust_decimal::Decimal"
    } else if name == "UUID" {
        "uuid::Uuid"
    } else if name.starts_with("TIMESTAMP") || name == "DATETIME" || name == "TIMESTAMPTZ" {
        "chrono::DateTime<chrono::Utc>"
    } else if name == "DATE" {
        "chrono::NaiveDate"
    } else if name == "TIME" || name.starts_with("TIME WITH") {
        "chrono::NaiveTime"
    } else if name == "TEXT"
        || name.contains("CHAR")
        || name == "CLOB"
        || name == "CITEXT"
        || name.is_empty()
    {
        "String"
    } else {
        return None;
    };
    Some(ty)
}

fn is_supported_inspected_type(raw_type: &str) -> bool {
    inspected_base_type(raw_type, false).is_some()
}

fn map_inspected_sql_type(raw_type: &str, is_pk: bool, nullable: bool) -> (String, Option<u32>) {
    let upper = raw_type.trim().to_ascii_uppercase();
    let mut max_len = None;
    if let Some(start) = upper.find('(') {
        if let Some(end) = upper[start + 1..].find(')') {
            let inside = &upper[start + 1..start + 1 + end];
            if !inside.contains(',') {
                max_len = inside.trim().parse::<u32>().ok();
            }
        }
    }
    let base = inspected_base_type(raw_type, is_pk).unwrap_or("String");
    if base != "String" {
        max_len = None;
    }

    let full_ty = if nullable {
        format!("Option<{base}>")
    } else {
        base.to_string()
    };
    (full_ty, max_len)
}

/// Field identifier for a database column, plus a `column = "..."` attribute when the
/// identifier had to differ from the column name.
fn rust_field_for_column(column: &str) -> (String, Option<String>) {
    let is_plain_ident = !column.is_empty()
        && column
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !column.starts_with(|c: char| c.is_ascii_digit());
    if is_plain_ident && !matches!(column, "self" | "Self" | "super" | "crate" | "_") {
        return (sanitize_rust_ident(column), None);
    }
    let mut ident: String = column
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if ident.is_empty() || ident.starts_with(|c: char| c.is_ascii_digit()) {
        ident.insert(0, '_');
    }
    if matches!(ident.as_str(), "self" | "super" | "crate" | "_") {
        ident.push('_');
    }
    let escaped = column.replace('\\', "\\\\").replace('"', "\\\"");
    (
        sanitize_rust_ident(&ident),
        Some(format!("column = \"{escaped}\"")),
    )
}

fn sanitize_rust_ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "dyn", "else", "enum", "extern",
        "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
        "pub", "ref", "return", "static", "struct", "trait", "true", "type", "unsafe", "use",
        "where", "while", "abstract", "become", "box", "do", "final", "gen", "macro", "override",
        "priv", "try", "typeof", "unsized", "virtual", "yield",
    ];
    if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.to_string()
    }
}

/// Deletes expired server-side sessions from `djangors_session`.
pub async fn clearsessions(database_url: Option<&str>) -> Result<u64, String> {
    let url = match database_url {
        Some(u) if !u.trim().is_empty() => u.to_string(),
        _ => std::env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL environment variable is not set".to_string())?,
    };
    let config = djangors_db::config::DatabaseConfig::new(url);
    let db = djangors_db::Database::connect(&config)
        .await
        .map_err(|e| format!("failed to connect to database: {e}"))?;
    let store = djangors_sessions::DatabaseStore::new(db);
    store
        .clear_expired()
        .await
        .map_err(|e| format!("failed to clear expired sessions: {e}"))
}

/// Re-encrypts `#[djangors(encrypted)]` columns on `model` (`app.Model`) in
/// transactional batches by invoking the project's compiled binary with
/// `DJANGORS_RUN_COMMAND=rotate-encryption-keys`.
pub fn rotate_encryption_keys(
    model: &str,
    batch: usize,
    database_url: Option<&str>,
) -> Result<(), String> {
    require_project_root()?;
    if batch == 0 {
        return Err("--batch must be at least 1".to_string());
    }
    let batch_str = batch.to_string();
    let mut args = vec!["--", "--model", model, "--batch", &batch_str];
    if let Some(url) = database_url {
        args.push("--database-url");
        args.push(url);
    }
    let status = std::process::Command::new("cargo")
        .args(["run", "--quiet"])
        .args(&args)
        .env("DJANGORS_RUN_COMMAND", "rotate-encryption-keys")
        .current_dir(".")
        .status()
        .map_err(|e| format!("failed to run cargo: {e}"))?;
    if !status.success() {
        return Err("encryption key rotation command failed".to_string());
    }
    Ok(())
}

/// Walks upward from `changed_path` toward `workspace_root` to find the nearest
/// `Cargo.toml` declaring `[package] name = "..."`.
pub(crate) fn find_owning_workspace_package(
    changed_path: &Path,
    workspace_root: &Path,
) -> Option<String> {
    let abs_root = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let mut cur = if changed_path.is_dir() {
        changed_path.to_path_buf()
    } else {
        changed_path.parent()?.to_path_buf()
    };
    if let Ok(c) = cur.canonicalize() {
        cur = c;
    }

    loop {
        let manifest_path = cur.join("Cargo.toml");
        if manifest_path.is_file() {
            if let Ok(content) = std::fs::read_to_string(&manifest_path) {
                if let Ok(doc) = toml::from_str::<toml::Value>(&content) {
                    if let Some(name) = doc
                        .get("package")
                        .and_then(|p| p.get("name"))
                        .and_then(|n| n.as_str())
                    {
                        return Some(name.to_string());
                    }
                }
            }
        }
        if cur == abs_root || !cur.starts_with(&abs_root) {
            break;
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

/// Options for [`check_types_with_options`] (`dj check-types`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckTypesOptions {
    /// Explicit workspace package(s) to check (`-p <pkg>`).
    pub packages: Vec<String>,
    /// Watch Rust files and check only the owning workspace crate on each save.
    pub watch: bool,
    /// Include tests, examples, and benches (`--all-targets`).
    pub all_targets: bool,
    /// Use `target/fast-dev` and `sccache` (and parallel nightly frontend if installed).
    pub fast: bool,
    /// Run `cargo clippy --no-deps -- -D warnings` instead of `cargo check`.
    pub clippy: bool,
    /// Automatically scope `-p <pkg>` to workspace crates with modified files (`git status`).
    pub changed: bool,
    /// Force `+nightly` with `RUSTFLAGS="-Z threads=0"` in `target/fast-check-nightly`.
    pub parallel_frontend: bool,
}

/// Extracts modified/untracked file paths from `git status --porcelain` output.
pub(crate) fn parse_git_status_paths(porcelain: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in porcelain.lines() {
        if line.len() < 4 {
            continue;
        }
        let raw = line[3..].trim();
        let target = raw
            .rsplit_once(" -> ")
            .map(|(_, new)| new.trim())
            .unwrap_or(raw);
        let unquoted = target.trim_matches('"');
        if !unquoted.is_empty() {
            paths.push(PathBuf::from(unquoted));
        }
    }
    paths
}

fn changed_workspace_packages(workspace_root: &Path) -> Option<Vec<String>> {
    let out = std::process::Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(workspace_root)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut pkgs = Vec::new();
    for rel in parse_git_status_paths(&stdout) {
        let abs = workspace_root.join(rel);
        if let Some(pkg) = find_owning_workspace_package(&abs, workspace_root) {
            if !pkgs.contains(&pkg) {
                pkgs.push(pkg);
            }
        }
    }
    pkgs.sort();
    Some(pkgs)
}

/// Builds a `cargo check` or `cargo clippy --no-deps` command for `dj check-types`.
pub(crate) fn build_check_types_command(
    opts: &CheckTypesOptions,
    packages: &[String],
    toolchain: &FastDevToolchain,
) -> std::process::Command {
    let use_parallel_nightly = opts.parallel_frontend || (opts.fast && toolchain.has_nightly);
    let mut cmd = std::process::Command::new("cargo");
    if use_parallel_nightly {
        cmd.arg("+nightly");
        cmd.env("RUSTFLAGS", "-Z threads=0");
        cmd.env("CARGO_TARGET_DIR", "target/fast-check-nightly");
    } else if opts.fast {
        cmd.env("CARGO_TARGET_DIR", "target/fast-dev");
    }

    if opts.clippy {
        cmd.args(["clippy", "--no-deps", "--message-format=short"]);
    } else {
        cmd.args(["check", "--message-format=short"]);
    }

    for pkg in packages {
        cmd.args(["-p", pkg]);
    }
    if opts.all_targets {
        cmd.arg("--all-targets");
    }
    if opts.clippy {
        cmd.args(["--", "-D", "warnings"]);
    }
    if (opts.fast || use_parallel_nightly) && toolchain.has_sccache {
        cmd.env("RUSTC_WRAPPER", "sccache");
    }
    cmd
}

/// Runs fast crate-scoped `cargo check` (`dj check-types`), with optional `--watch` mode.
#[allow(dead_code)]
pub fn check_types(
    packages: &[String],
    watch: bool,
    all_targets: bool,
    fast: bool,
) -> Result<(), String> {
    let opts = CheckTypesOptions {
        packages: packages.to_vec(),
        watch,
        all_targets,
        fast,
        ..Default::default()
    };
    check_types_with_options(&opts)
}

/// Runs fast crate-scoped typechecking or Clippy linting (`dj check-types`) with full options.
pub fn check_types_with_options(opts: &CheckTypesOptions) -> Result<(), String> {
    let manifest = std::fs::read_to_string("Cargo.toml").unwrap_or_default();
    let toolchain = detect_fast_dev_toolchain(&manifest);
    let workspace_root =
        std::env::current_dir().map_err(|e| format!("failed to resolve current directory: {e}"))?;

    let initial_packages = if opts.changed && opts.packages.is_empty() && !opts.watch {
        match changed_workspace_packages(&workspace_root) {
            Some(pkgs) if pkgs.is_empty() => {
                println!("[dj check-types] no changed workspace crates detected");
                return Ok(());
            }
            Some(pkgs) => pkgs,
            None => Vec::new(),
        }
    } else {
        opts.packages.clone()
    };

    let run_check = |pkgs: &[String]| -> Result<(), String> {
        let mut cmd = build_check_types_command(opts, pkgs, &toolchain);
        let status = cmd
            .status()
            .map_err(|e| format!("failed to execute cargo: {e}"))?;
        if !status.success() {
            return Err(if opts.clippy {
                "clippy check failed".to_string()
            } else {
                "typecheck failed".to_string()
            });
        }
        Ok(())
    };

    if !opts.watch {
        return run_check(&initial_packages);
    }

    let _ = run_check(&initial_packages);
    println!("[dj check-types] watching for Rust file changes...");

    use notify::{Config, RecommendedWatcher, RecursiveMode, Watcher};
    let (tx, rx) = std::sync::mpsc::channel();
    let mut watcher = RecommendedWatcher::new(tx, Config::default())
        .map_err(|e| format!("failed to initialize file watcher: {e}"))?;
    watcher
        .watch(Path::new("."), RecursiveMode::Recursive)
        .map_err(|e| format!("failed to watch workspace: {e}"))?;

    while let Ok(first_event) = rx.recv() {
        std::thread::sleep(Duration::from_millis(150));
        let mut events = vec![first_event];
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }

        let mut target_pkgs: Vec<String> = Vec::new();
        let mut any_rs_change = false;
        for res in events {
            let Ok(event) = res else {
                continue;
            };
            for path in event.paths {
                let s = path.to_string_lossy();
                if s.contains("/target/") || s.contains("/.git/") || s.contains("\\target\\") {
                    continue;
                }
                if path.extension().is_some_and(|e| e == "rs")
                    || path.file_name().is_some_and(|n| n == "Cargo.toml")
                {
                    any_rs_change = true;
                    if let Some(pkg) = find_owning_workspace_package(&path, &workspace_root) {
                        if !target_pkgs.contains(&pkg) {
                            target_pkgs.push(pkg);
                        }
                    }
                }
            }
        }

        if !any_rs_change {
            continue;
        }
        let effective = if !opts.packages.is_empty() {
            opts.packages.clone()
        } else {
            target_pkgs
        };
        let label = if effective.is_empty() {
            "workspace".to_string()
        } else {
            effective.join(", ")
        };
        println!("[dj check-types] checking {label}...");
        let _ = run_check(&effective);
    }

    Ok(())
}

fn resolve_postgres_url(database_url: Option<&str>) -> Result<String, String> {
    let url = match database_url {
        Some(u) if !u.trim().is_empty() => u.to_string(),
        _ => std::env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL environment variable is not set".to_string())?,
    };
    if !matches!(
        djangors_db::Dialect::from_url(&url),
        djangors_db::Dialect::Postgres
    ) {
        return Err("dj db snapshot requires a PostgreSQL DATABASE_URL".to_string());
    }
    Ok(url)
}

fn resolve_snapshot_db_name(prefix: &str, name: &str) -> Result<String, String> {
    if name.starts_with(djangors_db::snapshot::USER_SNAPSHOT_PREFIX)
        || name.starts_with(djangors_db::snapshot::SNAPSHOT_PREFIX)
        || name.starts_with(djangors_db::snapshot::WORKER_DB_PREFIX)
    {
        djangors_db::snapshot::validate_pg_ident(name).map_err(|e| e.to_string())?;
        return Ok(name.to_string());
    }
    djangors_db::snapshot::snapshot_db_name(prefix, name).map_err(|e| e.to_string())
}

/// Saves the active PostgreSQL database as a reusable template snapshot (`dj db snapshot save`).
pub async fn db_snapshot_save(
    name: &str,
    force: bool,
    database_url: Option<&str>,
) -> Result<(), String> {
    let url = resolve_postgres_url(database_url)?;
    let source_db = djangors_db::snapshot::extract_db_name(&url)
        .ok_or_else(|| "DATABASE_URL does not contain a database name".to_string())?;
    let snap_db = djangors_db::snapshot::save_named_snapshot(&url, &source_db, name, force)
        .await
        .map_err(|e| e.to_string())?;
    println!("[dj db snapshot] saved {source_db} -> {snap_db}");
    Ok(())
}

/// Restores the active PostgreSQL database from a saved snapshot (`dj db snapshot restore`).
pub async fn db_snapshot_restore(name: &str, database_url: Option<&str>) -> Result<(), String> {
    let url = resolve_postgres_url(database_url)?;
    let target_db = djangors_db::snapshot::extract_db_name(&url)
        .ok_or_else(|| "DATABASE_URL does not contain a database name".to_string())?;
    let normalized = name
        .strip_prefix(djangors_db::snapshot::USER_SNAPSHOT_PREFIX)
        .unwrap_or(name);
    djangors_db::snapshot::restore_named_snapshot(&url, &target_db, normalized)
        .await
        .map_err(|e| e.to_string())?;
    println!("[dj db snapshot] restored {target_db} from {name}");
    Ok(())
}

/// Lists saved PostgreSQL snapshots (`dj db snapshot list`).
pub async fn db_snapshot_list(all: bool, database_url: Option<&str>) -> Result<(), String> {
    let url = resolve_postgres_url(database_url)?;
    let prefixes: &[&str] = if all {
        &[
            djangors_db::snapshot::USER_SNAPSHOT_PREFIX,
            djangors_db::snapshot::SNAPSHOT_PREFIX,
            djangors_db::snapshot::WORKER_DB_PREFIX,
        ]
    } else {
        &[djangors_db::snapshot::USER_SNAPSHOT_PREFIX]
    };
    let mut found = Vec::new();
    for prefix in prefixes {
        let mut items = djangors_db::snapshot::list_snapshots(&url, prefix)
            .await
            .map_err(|e| e.to_string())?;
        found.append(&mut items);
    }
    if found.is_empty() {
        println!("[dj db snapshot] no snapshots found");
        return Ok(());
    }
    for snap in found {
        let size_mb = snap
            .size_bytes
            .map(|b| format!("{:.2} MB", b as f64 / (1024.0 * 1024.0)))
            .unwrap_or_else(|| "-".to_string());
        println!(
            "{}  (template={}, size={})",
            snap.name, snap.is_template, size_mb
        );
    }
    Ok(())
}

/// Drops a PostgreSQL snapshot (`dj db snapshot drop`).
pub async fn db_snapshot_drop(name: &str, database_url: Option<&str>) -> Result<(), String> {
    let url = resolve_postgres_url(database_url)?;
    let db_name = resolve_snapshot_db_name(djangors_db::snapshot::USER_SNAPSHOT_PREFIX, name)?;
    djangors_db::snapshot::drop_snapshot(&url, &db_name)
        .await
        .map_err(|e| e.to_string())?;
    println!("[dj db snapshot] dropped {db_name}");
    Ok(())
}

/// Prunes stale PostgreSQL snapshots (`dj db snapshot prune`).
pub async fn db_snapshot_prune(
    keep: &[String],
    all: bool,
    database_url: Option<&str>,
) -> Result<(), String> {
    let url = resolve_postgres_url(database_url)?;
    let prefixes: &[&str] = if all {
        &[
            djangors_db::snapshot::SNAPSHOT_PREFIX,
            djangors_db::snapshot::WORKER_DB_PREFIX,
        ]
    } else {
        &[djangors_db::snapshot::USER_SNAPSHOT_PREFIX]
    };
    let mut keep_resolved = Vec::with_capacity(keep.len());
    for k in keep {
        keep_resolved.push(resolve_snapshot_db_name(
            djangors_db::snapshot::USER_SNAPSHOT_PREFIX,
            k,
        )?);
    }
    let keep_refs: Vec<&str> = keep_resolved.iter().map(String::as_str).collect();
    let mut total_dropped = Vec::new();
    for prefix in prefixes {
        let mut dropped = djangors_db::snapshot::prune_snapshots(&url, prefix, &keep_refs)
            .await
            .map_err(|e| e.to_string())?;
        total_dropped.append(&mut dropped);
    }
    println!(
        "[dj db snapshot] pruned {} snapshot(s)",
        total_dropped.len()
    );
    Ok(())
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
