use super::*;
use djangors_auth::{verify_password, User};
use djangors_db::Database;
use djangors_orm::Model as _;

static DB_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());
static FS_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Persistent target directory inside the workspace `target/` folder so CLI tests
/// that invoke `cargo` on temporary generated projects reuse compiled dependencies
/// across tests and runs instead of rebuilding the entire dependency tree in `/tmp`.
fn shared_cli_target_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/cli-test-cache")
}

struct CargoTargetDirGuard {
    prev: Option<String>,
}

impl CargoTargetDirGuard {
    fn enter() -> (Self, PathBuf) {
        let dir = shared_cli_target_dir();
        let prev = std::env::var("CARGO_TARGET_DIR").ok();
        std::env::set_var("CARGO_TARGET_DIR", &dir);
        (Self { prev }, dir)
    }
}

impl Drop for CargoTargetDirGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var("CARGO_TARGET_DIR", v),
            None => std::env::remove_var("CARGO_TARGET_DIR"),
        }
    }
}

async fn superuser_test_database() -> Database {
    let sqlite = matches!(
        std::env::var("TEST_BACKEND").as_deref(),
        Ok(value) if value.eq_ignore_ascii_case("sqlite")
    );
    let config = if sqlite {
        djangors_db::config::DatabaseConfig::new("sqlite::memory:")
            .max_connections(1)
            .min_connections(1)
    } else {
        djangors_db::config::DatabaseConfig::new(
            std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://postgres:postgres@localhost/djangors_test".into()),
        )
    };
    let db = Database::connect(&config).await.unwrap();
    let mut conn = db.conn();
    conn.execute("DROP TABLE IF EXISTS auth_user", &[])
        .await
        .unwrap();
    let dialect = db.dialect();
    let id = if dialect == djangors_db::Dialect::Sqlite {
        "INTEGER PRIMARY KEY"
    } else {
        "BIGSERIAL PRIMARY KEY"
    };
    let timestamp = dialect.timestamp_type();
    let sql = format!(
        "CREATE TABLE auth_user (\
                id {id}, \
                username VARCHAR(150) NOT NULL, \
                email VARCHAR(254) NOT NULL, \
                password TEXT NOT NULL, \
                is_active BOOLEAN NOT NULL, \
                is_staff BOOLEAN NOT NULL, \
                is_superuser BOOLEAN NOT NULL, \
                date_joined {timestamp} NOT NULL, \
                last_login {timestamp}\
            )"
    );
    conn.execute(&sql, &[]).await.unwrap();
    db
}

async fn drop_superuser_test_table(db: &Database) {
    db.conn()
        .execute("DROP TABLE IF EXISTS auth_user", &[])
        .await
        .unwrap();
}

// Regression tests for a real bug: `dj new`, when compiled as a standalone `cargo install
// djangors-cli` from crates.io (not run from inside the cloned monorepo), used to bake in a
// path dependency on a sibling `djangors-core` directory that only exists in a workspace
// checkout - the generated project's `cargo build` failed immediately with a genuine
// "No such file or directory". Reproduced live: packaged djangors-cli with `cargo package`
// (the exact manifest crates.io would serve, path deps already stripped by cargo itself),
// installed it, ran `dj new` from that binary, and confirmed the generated project builds
// and serves real HTTP traffic end-to-end.
#[test]
fn test_resolve_core_dependency_uses_path_when_sibling_checkout_exists() {
    let temp_dir = std::env::temp_dir().join(format!(
        "dj_test_resolve_core_dep_path_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(temp_dir.join("djangors-core")).unwrap();
    std::fs::write(
        temp_dir.join("djangors-core").join("Cargo.toml"),
        "[package]\nname = \"djangors-core\"\n",
    )
    .unwrap();

    match resolve_core_dependency_at(temp_dir.clone()) {
        CoreDependency::Path(p) => assert_eq!(p, temp_dir),
        CoreDependency::Version(v) => panic!("expected Path, got Version({v})"),
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_resolve_core_dependency_falls_back_to_version_when_no_sibling_checkout() {
    // A registry cache / packaged-crate directory never has an unversioned `djangors-core`
    // sibling (real on-disk names are always `djangors-core-X.Y.Z`), so this must fall back
    // to a version pin rather than generating a path that can never resolve.
    let temp_dir = std::env::temp_dir().join(format!(
        "dj_test_resolve_core_dep_version_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    match resolve_core_dependency_at(temp_dir.clone()) {
        CoreDependency::Version(v) => assert_eq!(v, env!("CARGO_PKG_VERSION")),
        CoreDependency::Path(p) => panic!("expected Version, got Path({})", p.display()),
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_create_superuser_success() {
    let _guard = DB_MUTEX.lock().unwrap();
    let db = superuser_test_database().await;

    let username = "admin_test_user";
    let email = "admin_test@example.com";
    let password = "super_secure_password";

    let result = create_superuser_impl(&db, username, email, password).await;
    assert!(result.is_ok(), "Expected Ok, got Err: {:?}", result);

    // Fetch from database
    let user = User::objects()
        .filter(djangors_orm::q!(username = username))
        .unwrap()
        .get(&db)
        .await
        .unwrap();

    assert_eq!(user.username, username);
    assert_eq!(user.email, email);
    assert!(user.is_active);
    assert!(user.is_staff);
    assert!(user.is_superuser);

    // Verify password is correct using real auth verify function
    let is_valid = verify_password(password, &user.password).unwrap();
    assert!(is_valid, "Password verification failed");

    drop_superuser_test_table(&db).await;
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_create_superuser_duplicate_username() {
    let _guard = DB_MUTEX.lock().unwrap();
    let db = superuser_test_database().await;

    let username = "admin_test_dup";
    let email1 = "admin1@example.com";
    let email2 = "admin2@example.com";
    let password = "password";

    let result1 = create_superuser_impl(&db, username, email1, password).await;
    if let Err(ref e) = result1 {
        println!("result1 error: {:?}", e);
    }
    assert!(result1.is_ok());

    let result2 = create_superuser_impl(&db, username, email2, password).await;
    assert!(
        result2.is_err(),
        "Expected Err for duplicate username, got Ok"
    );
    let err_msg = result2.unwrap_err();
    assert!(
        err_msg.contains("already exists"),
        "Err message: {}",
        err_msg
    );

    drop_superuser_test_table(&db).await;
}

#[test]
fn test_new_generates_expected_files() {
    let temp_dir = std::env::temp_dir().join(format!("dj_test_new_gen_{}", std::process::id()));
    let project_path = temp_dir.join("my_test_proj");

    let _ = std::fs::remove_dir_all(&project_path);
    let _ = std::fs::remove_dir_all(&temp_dir);

    let res = new(project_path.to_str().unwrap());
    assert!(res.is_ok(), "new() failed: {:?}", res);

    assert!(project_path.join("Cargo.toml").exists());
    assert!(project_path.join("src/main.rs").exists());
    assert!(project_path.join("src/views.rs").exists());
    assert!(project_path.join(".gitignore").exists());
    assert!(project_path.join("djangors.toml").exists());
    assert!(project_path.join("README.md").exists());
    assert!(project_path.join("Dockerfile").exists());
    assert!(project_path.join("deploy/djangors.service").exists());

    let readme_content = std::fs::read_to_string(project_path.join("README.md")).unwrap();
    assert!(readme_content.contains("## Deploying"));

    // `/healthz` and `/readyz` come from `Router::health`, not a hand-written view.
    let views_content = std::fs::read_to_string(project_path.join("src/views.rs")).unwrap();
    assert!(!views_content.contains("pub async fn healthz"));

    let seed_content = std::fs::read_to_string(project_path.join("src/bin/seed.rs")).unwrap();
    assert!(seed_content.contains("DATABASE_URL"));
    assert!(seed_content.contains("Nothing to seed yet"));

    let main_content = std::fs::read_to_string(project_path.join("src/main.rs")).unwrap();
    assert!(main_content.contains(".health("));
    // App code is in the library crate so the seed binary can use it.
    assert!(main_content.contains("use my_test_proj::views;"));
    let lib_content = std::fs::read_to_string(project_path.join("src/lib.rs")).unwrap();
    assert!(lib_content.contains("pub mod views;"));
    assert!(seed_content.contains("use my_test_proj::"));

    let cargo_toml_content = std::fs::read_to_string(project_path.join("Cargo.toml")).unwrap();
    assert!(cargo_toml_content.contains("name = \"my_test_proj\""));
    assert!(cargo_toml_content.contains("default-run = \"my_test_proj\""));
    assert!(cargo_toml_content.contains("djangors-core = { path = "));
    assert!(cargo_toml_content.contains("djangors-db = { path = "));
    assert!(cargo_toml_content.contains("[profile.dev]"));
    assert!(cargo_toml_content.contains("debug = \"line-tables-only\""));
    assert!(cargo_toml_content.contains("[profile.dev.package.\"*\"]"));
    assert!(cargo_toml_content.contains("[profile.release]"));
    assert!(cargo_toml_content.contains("opt-level = \"z\""));
    assert!(cargo_toml_content.contains("lto = \"thin\""));
    assert!(cargo_toml_content.contains("strip = true"));
    assert!(cargo_toml_content.contains("codegen-units = 1"));
    assert!(cargo_toml_content.contains("panic = \"abort\""));

    let path_line = cargo_toml_content
        .lines()
        .find(|l| l.contains("djangors-core ="))
        .expect("Cargo.toml missing djangors-core line");
    let start_quote = path_line.find('"').unwrap();
    let end_quote = path_line.rfind('"').unwrap();
    let extracted_core_path = &path_line[start_quote + 1..end_quote];

    assert!(
        std::path::Path::new(extracted_core_path)
            .join("Cargo.toml")
            .exists(),
        "Extracted djangors-core path '{}' does not exist",
        extracted_core_path
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_new_rejects_existing_directory() {
    let temp_dir = std::env::temp_dir().join(format!("dj_test_new_exists_{}", std::process::id()));
    let project_path = temp_dir.join("existing_proj");

    let _ = std::fs::remove_dir_all(&project_path);
    let _ = std::fs::remove_dir_all(&temp_dir);

    std::fs::create_dir_all(&project_path).unwrap();

    let res = new(project_path.to_str().unwrap());
    assert!(res.is_err());
    let err = res.unwrap_err();
    assert!(err.contains("already exists"), "Error message: {err}");

    let entry_count = std::fs::read_dir(&project_path).unwrap().count();
    assert_eq!(
        entry_count, 0,
        "Directory should remain empty after rejection"
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_new_invalid_project_name() {
    assert!(new("123invalid").is_err());
    assert!(new("invalid name!").is_err());
    assert!(new("").is_err());
}

#[test]
fn test_new_rejects_seed_as_project_name() {
    // Checked before anything is written, so no directory is created.
    let err = new("seed").unwrap_err();
    assert!(err.contains("reserved"), "Error message: {err}");
}

#[test]
fn test_seed_blocked_by_debug_env_values() {
    assert!(seed_blocked_by_debug_env(Some("false")));
    assert!(seed_blocked_by_debug_env(Some("FALSE")));
    assert!(seed_blocked_by_debug_env(Some("0")));
    assert!(!seed_blocked_by_debug_env(Some("true")));
    assert!(!seed_blocked_by_debug_env(Some("1")));
    assert!(!seed_blocked_by_debug_env(None));
}

#[test]
fn test_seed_requires_seed_script() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_seed_missing_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    std::fs::remove_file(project.join("src/bin/seed.rs")).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let res = seed(false);

    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);

    let err = res.unwrap_err();
    assert!(err.contains("src/bin/seed.rs"), "Error message: {err}");
}

#[test]
fn test_seed_refused_when_debug_is_false() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_seed_debug_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let old_debug = std::env::var("DJANGORS_DEBUG").ok();
    std::env::set_var("DJANGORS_DEBUG", "false");

    let res = seed(false);

    match old_debug {
        Some(value) => std::env::set_var("DJANGORS_DEBUG", value),
        None => std::env::remove_var("DJANGORS_DEBUG"),
    }
    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);

    let err = res.unwrap_err();
    assert!(err.contains("DJANGORS_DEBUG"), "Error message: {err}");
    assert!(err.contains("--force"), "Error message: {err}");
}

/// Slow because it builds a generated standalone project; run with `--ignored`.
#[test]
#[ignore]
fn test_new_app_generates_module() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_app_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();
    new_app("accounts").unwrap();
    assert!(project.join("src/accounts/mod.rs").exists());
    assert!(project.join("src/accounts/models.rs").exists());
    assert!(project.join("src/accounts/views.rs").exists());
    assert!(project.join("src/accounts/admin.rs").exists());
    std::fs::write(
        project.join("src/main.rs"),
        format!(
            "{}\nmod accounts;\n",
            std::fs::read_to_string(project.join("src/main.rs")).unwrap()
        ),
    )
    .unwrap();
    let status = std::process::Command::new("cargo")
        .args(["build", "--offline"])
        .env("CARGO_TARGET_DIR", shared_cli_target_dir())
        .current_dir(&project)
        .status()
        .unwrap();
    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);
    assert!(status.success());
}

#[test]
fn test_check_generated_project_and_invalid_settings() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_check_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();
    assert!(check(false).unwrap().is_empty());
    std::fs::write("djangors.toml", "debug = false\n").unwrap();
    let issues = check(false).unwrap();
    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);
    assert!(issues
        .iter()
        .any(|issue| issue.contains("SECRET_KEY cannot be empty")));
}

#[test]
fn test_check_deploy_clean_and_invalid() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_check_deploy_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let bad_issues = check(true).unwrap();
    assert!(bad_issues
        .iter()
        .any(|issue| issue.contains("DEBUG is true; must be false in production")));

    std::fs::write(
        "djangors.toml",
        r#"
debug = false
secret_key = "123456789012345678901234567890123"
allowed_hosts = ["example.com"]
"#,
    )
    .unwrap();

    let clean_issues = check(true).unwrap();
    assert!(
        clean_issues.is_empty(),
        "Expected zero deploy issues, got: {:?}",
        clean_issues
    );

    std::fs::write(
        "djangors.toml",
        r#"
debug = false
secret_key = "123456789012345678901234567890123"
allowed_hosts = ["example.com"]
cors_allowed_origins = ["*"]
"#,
    )
    .unwrap();
    let cors_issues = check(true).unwrap();
    assert!(cors_issues
        .iter()
        .any(|issue| issue.contains("CORS_ALLOWED_ORIGINS")));

    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn test_makemigrations_generated_project_introspects() {
    let _guard = FS_MUTEX.lock().unwrap();
    let (_target_guard, _target_dir) = CargoTargetDirGuard::enter();
    let root = std::env::temp_dir().join(format!("dj_test_makemigrations_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let res1 = makemigrations(false);
    assert!(res1.is_ok(), "makemigrations failed: {res1:?}");

    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn test_dbshell_missing_database_url() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_dbshell_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let old_url = std::env::var("DATABASE_URL").ok();
    std::env::remove_var("DATABASE_URL");

    let res = dbshell();
    if let Some(url) = old_url {
        std::env::set_var("DATABASE_URL", url);
    }
    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);

    assert!(res.is_err());
    assert!(res
        .unwrap_err()
        .contains("DATABASE_URL environment variable is not set"));
}

#[test]
fn test_dbshell_psql_uri_connection() {
    if matches!(
        std::env::var("TEST_BACKEND").as_deref(),
        Ok(value) if value.eq_ignore_ascii_case("sqlite")
    ) {
        return; // `dbshell` is intentionally a PostgreSQL `psql` integration.
    }
    let db_url = "postgres://postgres:postgres@localhost/djangors_test";
    let status = std::process::Command::new("psql")
        .arg(db_url)
        .args(["-c", "SELECT 1;"])
        .status()
        .expect("failed to execute psql");
    assert!(status.success(), "psql URI connection failed");
}

#[test]
fn test_dj_test_command() {
    let _guard = FS_MUTEX.lock().unwrap();
    let (_target_guard, _target_dir) = CargoTargetDirGuard::enter();
    let root = std::env::temp_dir().join(format!("dj_test_cmd_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(project.join("src")).unwrap();
    // Minimal zero-dep crate: `commands::test()` delegates to `cargo test` in the
    // project root, so compiling the entire djangors dependency graph is unnecessary.
    std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"dj_test_smoke\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(project.join("djangors.toml"), "debug = true\n").unwrap();
    std::fs::write(
        project.join("src/main.rs"),
        "fn main() {}\n#[test]\nfn smoke() { assert_eq!(2 + 2, 4); }\n",
    )
    .unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let res = test();

    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);

    assert!(res.is_ok(), "test() failed: {:?}", res);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_dj_shell_missing_evcxr() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_shell_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let old_url = std::env::var("DATABASE_URL").ok();
    let db_url = if matches!(
        std::env::var("TEST_BACKEND").as_deref(),
        Ok(value) if value.eq_ignore_ascii_case("sqlite")
    ) {
        "sqlite::memory:"
    } else {
        "postgres://postgres:postgres@localhost/djangors_test"
    };
    std::env::set_var("DATABASE_URL", db_url);
    let old_path = std::env::var("PATH").ok();
    std::env::set_var("PATH", "/bin:/usr/bin");

    let res = shell().await;

    if let Some(path) = old_path {
        std::env::set_var("PATH", path);
    }
    if let Some(url) = old_url {
        std::env::set_var("DATABASE_URL", url);
    } else {
        std::env::remove_var("DATABASE_URL");
    }
    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);

    assert!(res.is_err());
    assert!(res.unwrap_err().contains("failed to execute 'evcxr'"));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn test_dj_shell_missing_db_url() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_shell_nodb_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project).unwrap();

    let old_url = std::env::var("DATABASE_URL").ok();
    std::env::remove_var("DATABASE_URL");

    let res = shell().await;

    if let Some(url) = old_url {
        std::env::set_var("DATABASE_URL", url);
    }
    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(root);

    assert!(res.is_err());
    assert!(res
        .unwrap_err()
        .contains("DATABASE_URL environment variable is not set"));
}

/// End-to-end proof that a generated project compiles and serves the welcome page over HTTP.
/// Run explicitly via `cargo test -p djangors-cli -- --ignored`.
#[test]
#[ignore]
fn test_new_generated_project_builds_and_serves() {
    let _guard = FS_MUTEX.lock().unwrap();
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};

    let temp_dir = std::env::temp_dir().join(format!("dj_test_e2e_{}", std::process::id()));
    let project_path = temp_dir.join("test_e2e_serves");

    let _ = std::fs::remove_dir_all(&project_path);
    let _ = std::fs::remove_dir_all(&temp_dir);

    let res = new(project_path.to_str().unwrap());
    assert!(res.is_ok(), "new() failed: {:?}", res);

    let target_dir = shared_cli_target_dir();
    let build_status = std::process::Command::new("cargo")
        .args(["build", "--offline"])
        .env("CARGO_TARGET_DIR", &target_dir)
        .current_dir(&project_path)
        .status()
        .expect("failed to run cargo build on generated project");
    assert!(
        build_status.success(),
        "cargo build failed for generated project"
    );

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("failed to bind port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let bin_path = target_dir.join("debug").join("test_e2e_serves");
    let mut child = std::process::Command::new(&bin_path)
        .env("DJANGORS_PORT", port.to_string())
        .spawn()
        .expect("failed to spawn generated binary");

    let start = Instant::now();
    let mut stream_opt = None;
    while start.elapsed() < Duration::from_secs(15) {
        if let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) {
            stream_opt = Some(stream);
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let mut stream = match stream_opt {
        Some(s) => s,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("Generated server did not start and bind to port {port} within 15 seconds");
        }
    };

    let request = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .expect("failed to send request");

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("failed to read response");

    let health_req =
        format!("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let mut health_response = String::new();
    if let Ok(mut health_stream) = TcpStream::connect(("127.0.0.1", port)) {
        health_stream
            .write_all(health_req.as_bytes())
            .expect("failed to send health request");
        health_stream
            .read_to_string(&mut health_response)
            .expect("failed to read health response");
    }

    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&temp_dir);

    assert!(
        response.contains("200 OK"),
        "Expected 200 OK for /, got: {response}"
    );
    assert!(
        response.contains("It worked!"),
        "Expected 'It worked!', got: {response}"
    );
    assert!(
        health_response.contains("200 OK"),
        "Expected 200 OK for /healthz, got: {health_response}"
    );
    assert!(
        health_response.contains("ok"),
        "Expected 'ok' for /healthz body, got: {health_response}"
    );
}

/// Slow end-to-end proof of the hand-rolled build/watch/restart loop.
/// Run with `cargo test -p djangors-cli -- --ignored`.
#[test]
#[ignore]
fn test_run_rebuilds_after_source_change() {
    let _guard = FS_MUTEX.lock().unwrap();
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::{Duration, Instant};
    let root = std::env::temp_dir().join(format!("dj_test_run_{}", std::process::id()));
    let project = root.join("project");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    new(project.to_str().unwrap()).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let mut runner = std::process::Command::new("cargo")
        .args(["run", "--manifest-path"])
        .arg(&manifest)
        .args([
            "-p",
            "djangors-cli",
            "--",
            "run",
            "--port",
            &port.to_string(),
        ])
        .current_dir(&project)
        .spawn()
        .unwrap();
    let request = |expected: &str| -> bool {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = stream.write_all(
                "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n".as_bytes(),
            );
            let mut body = String::new();
            let _ = stream.read_to_string(&mut body);
            body.contains(expected)
        } else {
            false
        }
    };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(90) && !request("It worked!") {
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(request("It worked!"), "watch server did not start");
    let views = project.join("src/views.rs");
    let content = std::fs::read_to_string(&views)
        .unwrap()
        .replace("It worked!", "Changed by watcher");
    std::fs::write(views, content).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(90) && !request("Changed by watcher") {
        std::thread::sleep(Duration::from_millis(250));
    }
    let changed = request("Changed by watcher");
    let _ = runner.kill();
    let _ = runner.wait();
    // `runner` is the `cargo run` process; `dj run`'s own watch loop spawns the
    // generated server binary as ITS child. A hard kill of `runner` does not
    // cascade to that grandchild (SIGKILL never propagates to descendants), so
    // it survives as an orphan holding the port (and, inheriting this test
    // process's stdio, would otherwise hang anything piping this test's output
    // waiting for EOF that never comes). Find and kill it directly by matching
    // its cmdline against this test's own unique binary path.
    kill_processes_matching(&project.join("target/debug"));
    let _ = std::fs::remove_dir_all(root);
    assert!(changed, "watch server did not serve rebuilt content");
}

/// Best-effort: SIGKILL any running process whose *resolved executable path*
/// is under `dir` (Linux-only, via /proc — acceptable since this whole test
/// suite already assumes a Linux/Postgres environment). Must check
/// `/proc/<pid>/exe` (which always resolves to the real absolute path, even
/// for a since-deleted binary), not `cmdline` — `dj run` spawns the built
/// binary via a *relative* path (`target/debug/<pkg>`, since it runs with the
/// project directory as its cwd), so `cmdline` alone would never match an
/// absolute `dir`.
fn kill_processes_matching(dir: &Path) {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let pid_str = entry.file_name();
        let Some(pid_str) = pid_str.to_str() else {
            continue;
        };
        if pid_str.parse::<u32>().is_err() {
            continue;
        }
        let exe_path = entry.path().join("exe");
        let Ok(resolved) = std::fs::read_link(&exe_path) else {
            continue;
        };
        if resolved.starts_with(dir) {
            let _ = std::process::Command::new("kill")
                .args(["-9", pid_str])
                .status();
        }
    }
}

#[test]
fn test_format_showmigrations_output() {
    let statuses = vec![
        MigrationStatus {
            name: "0001_initial".to_string(),
            applied: true,
            missing_from_disk: false,
        },
        MigrationStatus {
            name: "0002_add_field".to_string(),
            applied: false,
            missing_from_disk: false,
        },
        MigrationStatus {
            name: "0003_deleted".to_string(),
            applied: true,
            missing_from_disk: true,
        },
    ];
    let formatted = format_showmigrations("polls", &statuses);
    let expected =
        "polls\n [X] 0001_initial\n [ ] 0002_add_field\n [?] 0003_deleted (missing from disk)\n";
    assert_eq!(formatted, expected);
}

#[test]
fn test_render_openapi_typescript_client() {
    let snapshot = djangors_orm::ModelSnapshot {
        struct_name: "Post".to_string(),
        app_label: "posts".to_string(),
        table_name: "posts_post".to_string(),
        fields: vec![
            djangors_orm::FieldSnapshot {
                name: "id".to_string(),
                column_name: "id".to_string(),
                kind: djangors_orm::FieldKind::BigInt,
                nullable: false,
                primary_key: true,
                auto: true,
                unique: true,
                db_index: true,
                default: djangors_orm::SnapshotDefault::None,
                max_length: None,
            },
            djangors_orm::FieldSnapshot {
                name: "title".to_string(),
                column_name: "title".to_string(),
                kind: djangors_orm::FieldKind::Char,
                nullable: false,
                primary_key: false,
                auto: false,
                unique: false,
                db_index: false,
                default: djangors_orm::SnapshotDefault::None,
                max_length: Some(255),
            },
            djangors_orm::FieldSnapshot {
                name: "published".to_string(),
                column_name: "published".to_string(),
                kind: djangors_orm::FieldKind::Boolean,
                nullable: false,
                primary_key: false,
                auto: false,
                unique: false,
                db_index: false,
                default: djangors_orm::SnapshotDefault::Bool(false),
                max_length: None,
            },
        ],
        relations: Vec::new(),
        unique_together: Vec::new(),
        ordering: Vec::new(),
        indexes: Vec::new(),
    };

    let ts =
        render_openapi_from_snapshots(&[snapshot], true, "Blog API", "1.0.0", "/api", &[]).unwrap();
    assert!(ts.contains("export interface ProblemDetails {"));
    assert!(ts.contains("export class ProblemDetailsError extends Error {"));
    assert!(ts.contains("export interface Post {"));
    assert!(ts.contains("  id: number;"));
    assert!(ts.contains("  title: string;"));
    assert!(ts.contains("  published: boolean;"));
    assert!(ts.contains("export interface PostCreateInput {"));
    assert!(ts.contains("  id?: number;"));
    assert!(ts.contains("export class DjangorsApiClient {"));
    assert!(ts.contains("async listPost("));
    assert!(ts.contains("async createPost(data: PostCreateInput): Promise<Post>"));
}

#[test]
fn openapi_routes_file_sets_real_paths_and_only_served_ops() {
    let model = |name: &str| djangors_orm::ModelSnapshot {
        struct_name: name.into(),
        app_label: "billing".into(),
        table_name: name.to_lowercase(),
        fields: vec![],
        relations: vec![],
        unique_together: vec![],
        ordering: vec![],
        indexes: vec![],
    };
    let mut routes = std::collections::BTreeMap::new();
    routes.insert(
        "FeeItem".to_string(),
        OpenApiRoute {
            path: "/api/v1/billing/fee-items".into(),
            ops: vec!["list".into(), "create".into(), "retrieve".into()],
        },
    );
    let models = [model("FeeItem"), model("Ledger")];

    let ts = render_openapi_with_routes(&models, true, "API", "1", &routes, &[]).unwrap();
    assert!(ts.contains("async listFeeItem("));
    assert!(ts.contains("async createFeeItem("));
    assert!(ts.contains("async retrieveFeeItem("));
    assert!(ts.contains("`/api/v1/billing/fee-items${qs}`"));
    assert!(!ts.contains("async updateFeeItem("));
    assert!(!ts.contains("async partialUpdateFeeItem("));
    assert!(!ts.contains("async destroyFeeItem("));
    // unmapped model: types only
    assert!(ts.contains("export interface Ledger {"));
    assert!(!ts.contains("async listLedger("));
    assert!(ts.contains("  page?: number;"));

    let spec = render_openapi_with_routes(&models, false, "API", "1", &routes, &[]).unwrap();
    let spec: serde_json::Value = serde_json::from_str(&spec).unwrap();
    assert!(spec["paths"]["/api/v1/billing/fee-items/{pk}"]["get"].is_object());
    assert!(spec["paths"]["/api/v1/billing/fee-items/{pk}"]["delete"].is_null());
    assert!(spec["components"]["schemas"]["Ledger"].is_object());

    routes.insert(
        "Nope".to_string(),
        OpenApiRoute {
            path: "/x".into(),
            ops: vec![],
        },
    );
    assert!(
        render_openapi_with_routes(&models, true, "API", "1", &routes, &[])
            .unwrap_err()
            .contains("Nope")
    );
    routes.remove("Nope");
    routes
        .get_mut("FeeItem")
        .unwrap()
        .ops
        .push("explode".into());
    assert!(
        render_openapi_with_routes(&models, true, "API", "1", &routes, &[])
            .unwrap_err()
            .contains("explode")
    );
}

#[test]
fn openapi_includes_typed_endpoint_snapshots() {
    let endpoints = vec![djangors_core::EndpointSnapshot {
        fn_name: "health_ping".into(),
        module_path: "my_app::views".into(),
        method: "GET".into(),
        path: "/ping".into(),
        prefix: None,
        tag: Some("ops".into()),
        operation_name: None,
        summary: Some("Health ping".into()),
        description: None,
        status: 200,
        handler_type_name: "my_app::views::health_ping".into(),
        mounted_prefix: Some("/api/v1".into()),
        mounted_full_path: Some("/api/v1/ping".into()),
        mounted_app: Some("ops".into()),
        request_schema: None,
        query_schema: None,
        response_schema: Some(djangors_core::EndpointSchema {
            name: Some("PingOut".into()),
            schema: serde_json::json!({
                "type": "object",
                "properties": { "ok": { "type": "boolean" } },
                "required": ["ok"]
            }),
            definitions: Default::default(),
        }),
    }];
    let ts = render_openapi_from_snapshots_and_endpoints(
        &[],
        &endpoints,
        true,
        "API",
        "1.0.0",
        "/api",
        &[],
    )
    .unwrap();
    assert!(ts.contains("export interface PingOut {"));
    assert!(ts.contains("async healthPing(): Promise<PingOut>"));
}

#[test]
fn openapi_strips_typed_path_params_from_paths_and_client_args() {
    let endpoints = vec![djangors_core::EndpointSnapshot {
        fn_name: "toggle".into(),
        module_path: "my_app::views".into(),
        method: "POST".into(),
        path: "/jobs/{id:i64}/toggle".into(),
        prefix: None,
        tag: Some("ops".into()),
        operation_name: None,
        summary: Some("Toggle a job".into()),
        description: None,
        status: 200,
        handler_type_name: "my_app::views::toggle".into(),
        mounted_prefix: Some("/api/v1".into()),
        mounted_full_path: Some("/api/v1/jobs/{id:i64}/toggle".into()),
        mounted_app: Some("ops".into()),
        request_schema: None,
        query_schema: None,
        response_schema: None,
    }];
    let json = render_openapi_from_snapshots_and_endpoints(
        &[],
        &endpoints,
        false,
        "API",
        "1.0.0",
        "/api",
        &[],
    )
    .unwrap();
    let spec: serde_json::Value = serde_json::from_str(&json).unwrap();
    let op = &spec["paths"]["/api/v1/jobs/{id}/toggle"]["post"];
    assert!(op.is_object(), "typed key must be normalized: {json}");
    assert_eq!(op["parameters"][0]["name"], "id");
    let ts = render_openapi_from_snapshots_and_endpoints(
        &[],
        &endpoints,
        true,
        "API",
        "1.0.0",
        "/api",
        &[],
    )
    .unwrap();
    assert!(!ts.contains("id:i64"), "{ts}");
    assert!(ts.contains("encodeURIComponent(String(id))"), "{ts}");
}

#[test]
fn openapi_typescript_client_has_no_duplicate_methods() {
    let model = djangors_orm::ModelSnapshot {
        struct_name: "Post".into(),
        app_label: "posts".into(),
        table_name: "posts".into(),
        fields: vec![],
        relations: vec![],
        unique_together: vec![],
        ordering: vec![],
        indexes: vec![],
    };
    let endpoint = |fn_name: &str, path: &str| djangors_core::EndpointSnapshot {
        fn_name: fn_name.into(),
        module_path: "my_app::views".into(),
        method: "POST".into(),
        path: path.into(),
        prefix: None,
        tag: None,
        operation_name: None,
        summary: None,
        description: None,
        status: 200,
        handler_type_name: format!("my_app::views::{fn_name}"),
        mounted_prefix: None,
        mounted_full_path: Some(path.into()),
        mounted_app: None,
        request_schema: None,
        query_schema: None,
        response_schema: None,
    };
    // A real endpoint named like the model's guessed CRUD method, and two handlers sharing a name.
    let endpoints = vec![
        endpoint("create_post", "/api/v1/posts/new"),
        endpoint("ping", "/api/v1/a/ping"),
        endpoint("ping", "/api/v1/b/ping"),
    ];
    let ts = render_openapi_from_snapshots_and_endpoints(
        &[model],
        &endpoints,
        true,
        "API",
        "1",
        "/api",
        &[],
    )
    .unwrap();
    assert_eq!(ts.matches("async createPost(").count(), 1, "{ts}");
    assert!(
        ts.contains("/api/v1/posts/new"),
        "the real endpoint wins: {ts}"
    );
    assert!(
        ts.contains("async ping(") && ts.contains("async ping2("),
        "{ts}"
    );
    assert!(
        ts.contains("async listPost("),
        "non-colliding model methods stay: {ts}"
    );
}

#[test]
fn openapi_prefix_and_model_filter_are_applied() {
    let snapshot = djangors_orm::ModelSnapshot {
        struct_name: "Post".into(),
        app_label: "posts".into(),
        table_name: "posts".into(),
        fields: vec![],
        relations: vec![],
        unique_together: vec![],
        ordering: vec![],
        indexes: vec![],
    };
    let other = djangors_orm::ModelSnapshot {
        struct_name: "User".into(),
        app_label: "users".into(),
        table_name: "users".into(),
        fields: vec![],
        relations: vec![],
        unique_together: vec![],
        ordering: vec![],
        indexes: vec![],
    };
    let rendered = render_openapi_from_snapshots(
        &[snapshot.clone(), other],
        false,
        "API",
        "1",
        "/v2",
        &["Post".into()],
    )
    .unwrap();
    assert!(rendered.contains("/v2/posts"));
    assert!(!rendered.contains("/v2/users"));
    assert!(rendered.contains("Paths assume each model is mounted at /v2/<plural>/."));
    let error =
        render_openapi_from_snapshots(&[snapshot], false, "API", "1", "/api", &["Missing".into()])
            .unwrap_err();
    assert!(error.contains("Missing") && error.contains("Post"));
}

#[test]
fn test_generate_resource_scaffolds_full_stack_files() {
    let temp = std::env::temp_dir().join(format!("dj_gen_resource_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(temp.join("src")).unwrap();

    let specs = vec![
        "title:string".to_string(),
        "body:text".to_string(),
        "published:bool".to_string(),
    ];
    generate_resource_in_dir(&temp, "Post", &specs, None, djangors_db::Dialect::Postgres).unwrap();

    let models = std::fs::read_to_string(temp.join("src/posts/models.rs")).unwrap();
    assert!(models.contains("pub struct Post"));
    assert!(models.contains("#[djangors(max_length = 255)]"));
    assert!(models.contains("pub title: String"));
    assert!(models.contains("pub body: String"));
    assert!(models.contains("pub published: bool"));

    let serializers = std::fs::read_to_string(temp.join("src/posts/serializers.rs")).unwrap();
    assert!(serializers.contains("pub fn post_serializer() -> ModelSerializer<Post>"));

    let views = std::fs::read_to_string(temp.join("src/posts/views.rs")).unwrap();
    assert!(views.contains("\"/api/posts\""));

    let admin = std::fs::read_to_string(temp.join("src/posts/admin.rs")).unwrap();
    assert!(admin.contains("site.register_with::<Post>"));

    let tests = std::fs::read_to_string(temp.join("src/posts/tests.rs")).unwrap();
    assert!(tests.contains("fn post_metadata_and_json_roundtrip()"));

    let mig = std::fs::read_to_string(temp.join("migrations/0001_create_posts_post.sql")).unwrap();
    assert!(mig.contains("CREATE TABLE \"posts_post\""));
    assert!(mig.contains("DROP TABLE \"posts_post\""));
    assert!(mig.contains("BIGSERIAL PRIMARY KEY"));

    let _ = std::fs::remove_dir_all(&temp);
}

#[tokio::test]
async fn test_generate_resource_sqlite_migration_applies() {
    let temp = std::env::temp_dir().join(format!("dj_gen_resource_sqlite_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(temp.join("src")).unwrap();

    let specs: Vec<String> = [
        "title:string",
        "body:text",
        "published:bool",
        "views:int",
        "score:float",
        "created:datetime",
        "token:uuid",
        "price:decimal",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    generate_resource_in_dir(&temp, "Post", &specs, None, djangors_db::Dialect::Sqlite).unwrap();

    let mig = std::fs::read_to_string(temp.join("migrations/0001_create_posts_post.sql")).unwrap();
    assert!(mig.contains("INTEGER PRIMARY KEY AUTOINCREMENT"));
    assert!(!mig.contains("BIGSERIAL"));
    assert!(!mig.contains("TIMESTAMPTZ"));
    let up = mig
        .split("-- down")
        .next()
        .unwrap()
        .trim_start_matches("-- up")
        .trim();

    let config = djangors_db::config::DatabaseConfig::new("sqlite::memory:")
        .max_connections(1)
        .min_connections(1);
    let db = Database::connect(&config).await.unwrap();
    db.conn().execute(up, &[]).await.unwrap();

    let _ = std::fs::remove_dir_all(&temp);
}

#[tokio::test]
async fn test_inspectdb_sqlite_generates_derive_model_structs() {
    let config = djangors_db::config::DatabaseConfig::new("sqlite::memory:")
        .max_connections(1)
        .min_connections(1);
    let db = Database::connect(&config).await.unwrap();
    db.conn()
        .execute(
            "CREATE TABLE blog_article (id INTEGER PRIMARY KEY AUTOINCREMENT, title VARCHAR(120) NOT NULL, views INTEGER NOT NULL, summary TEXT)",
            &[],
        )
        .await
        .unwrap();

    let (generated, _) = inspect_database_models(&db, "blog").await.unwrap();
    assert!(generated.contains("#[djangors(app = \"blog\", table_name = \"blog_article\")]"));
    assert!(generated.contains("pub struct BlogArticle {"));
    assert!(generated.contains("#[djangors(primary_key, auto)]"));
    assert!(generated.contains("pub id: i64,"));
    assert!(generated.contains("#[djangors(max_length = 120)]"));
    assert!(generated.contains("pub title: String,"));
    assert!(generated.contains("pub views: i32,"));
    assert!(generated.contains("pub summary: Option<String>,"));
}

#[test]
fn test_live_reload_server_starts_and_broadcasts() {
    let (port, tx) = start_live_reload_server(0);
    assert!(port.is_some());
    assert!(tx.is_some());
}

#[test]
fn test_inspected_type_mapping_does_not_match_int_substrings() {
    assert_eq!(inspected_base_type("integer", false), Some("i32"));
    assert_eq!(inspected_base_type("bigint", false), Some("i64"));
    assert_eq!(inspected_base_type("integer", true), Some("i64"));
    assert_eq!(
        inspected_base_type("character varying", false),
        Some("String")
    );
    assert_eq!(inspected_base_type("VARCHAR(120)", false), Some("String"));
    assert_eq!(
        inspected_base_type("numeric(10, 2)", false),
        Some("rust_decimal::Decimal")
    );
    assert_eq!(
        inspected_base_type("timestamp without time zone", false),
        Some("chrono::DateTime<chrono::Utc>")
    );
    assert_eq!(
        inspected_base_type("time without time zone", false),
        Some("chrono::NaiveTime")
    );
    // Names containing "INT" that are not integers.
    assert_eq!(inspected_base_type("interval", false), None);
    assert_eq!(inspected_base_type("point", false), None);
    assert_eq!(inspected_base_type("jsonb", false), None);
    assert_eq!(inspected_base_type("bytea", false), None);
    assert_eq!(inspected_base_type("integer[]", false), None);
}

#[test]
fn test_rust_field_for_column_handles_reserved_and_invalid_names() {
    assert_eq!(rust_field_for_column("title"), ("title".to_string(), None));
    assert_eq!(rust_field_for_column("type"), ("r#type".to_string(), None));
    assert_eq!(
        rust_field_for_column("self"),
        ("self_".to_string(), Some("column = \"self\"".to_string()))
    );
    assert_eq!(
        rust_field_for_column("First Name"),
        (
            "first_name".to_string(),
            Some("column = \"First Name\"".to_string())
        )
    );
    assert_eq!(
        rust_field_for_column("2fa"),
        ("_2fa".to_string(), Some("column = \"2fa\"".to_string()))
    );
}

#[tokio::test]
async fn test_inspectdb_warns_on_unsupported_column_types() {
    let config = djangors_db::config::DatabaseConfig::new("sqlite::memory:")
        .max_connections(1)
        .min_connections(1);
    let db = Database::connect(&config).await.unwrap();
    db.conn()
        .execute(
            "CREATE TABLE files (id INTEGER PRIMARY KEY, data BLOB NOT NULL, \"self\" TEXT)",
            &[],
        )
        .await
        .unwrap();

    let (code, warnings) = inspect_database_models(&db, "app").await.unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("files.data"));
    assert!(code.contains("#[djangors(column = \"self\")]"));
    assert!(code.contains("pub self_: Option<String>,"));
    assert!(!code.contains("TODO"));
}

#[test]
fn test_new_with_starter_minimal_matches_new() {
    let root = std::env::temp_dir().join(format!("dj_test_starter_min_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let proj_default = root.join("app_default");
    let proj_minimal = root.join("app_minimal");
    new(proj_default.to_str().unwrap()).unwrap();
    new_with_starter(
        proj_minimal.to_str().unwrap(),
        crate::cli::StarterKit::Minimal,
    )
    .unwrap();

    for rel in ["Cargo.toml", "djangors.toml", "src/main.rs"] {
        let a = std::fs::read_to_string(proj_default.join(rel))
            .unwrap()
            .replace("app_default", "app");
        let b = std::fs::read_to_string(proj_minimal.join(rel))
            .unwrap()
            .replace("app_minimal", "app");
        assert_eq!(a, b, "mismatch in {rel}");
    }
    assert!(!proj_minimal.join("templates/index.html").exists());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_new_with_starter_api_htmx_inertia_saas() {
    let root = std::env::temp_dir().join(format!("dj_test_starters_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    // Api
    let api_dir = root.join("my_api");
    new_with_starter(api_dir.to_str().unwrap(), crate::cli::StarterKit::Api).unwrap();
    let api_cargo = std::fs::read_to_string(api_dir.join("Cargo.toml")).unwrap();
    let api_main = std::fs::read_to_string(api_dir.join("src/main.rs")).unwrap();
    assert!(api_cargo.contains("djangors-core = { path = "));
    assert!(api_cargo.contains("djangors-rest = { path = "));
    assert!(api_main.contains("#[endpoint("));
    assert!(api_main.contains("OpenApiBuilder"));
    assert!(api_main.contains("HealthChecks::new()"));
    assert!(!api_dir.join("templates/index.html").exists());

    // Htmx
    let htmx_dir = root.join("my_htmx");
    new_with_starter(htmx_dir.to_str().unwrap(), crate::cli::StarterKit::Htmx).unwrap();
    let htmx_cargo = std::fs::read_to_string(htmx_dir.join("Cargo.toml")).unwrap();
    let htmx_main = std::fs::read_to_string(htmx_dir.join("src/main.rs")).unwrap();
    let htmx_html = std::fs::read_to_string(htmx_dir.join("templates/index.html")).unwrap();
    assert!(htmx_cargo.contains("djangors-core = { path = "));
    assert!(htmx_cargo.contains("djangors-template = { path = "));
    assert!(htmx_main.contains("req.is_htmx()"));
    assert!(htmx_main.contains(".hx_trigger("));
    assert!(htmx_html.contains("htmx.org"));

    // Inertia
    let inertia_dir = root.join("my_inertia");
    new_with_starter(
        inertia_dir.to_str().unwrap(),
        crate::cli::StarterKit::Inertia,
    )
    .unwrap();
    let inertia_cargo = std::fs::read_to_string(inertia_dir.join("Cargo.toml")).unwrap();
    let inertia_main = std::fs::read_to_string(inertia_dir.join("src/main.rs")).unwrap();
    let inertia_html = std::fs::read_to_string(inertia_dir.join("templates/index.html")).unwrap();
    assert!(inertia_cargo.contains("djangors-core = { path = "));
    assert!(inertia_main.contains("InertiaConfig"));
    assert!(inertia_main.contains("Inertia::with_config"));
    assert!(inertia_html.contains("<div id=\"app\" data-page=\"{{page}}\"></div>"));

    // Saas
    let saas_dir = root.join("my_saas");
    new_with_starter(saas_dir.to_str().unwrap(), crate::cli::StarterKit::Saas).unwrap();
    let saas_cargo = std::fs::read_to_string(saas_dir.join("Cargo.toml")).unwrap();
    let saas_main = std::fs::read_to_string(saas_dir.join("src/main.rs")).unwrap();
    let saas_html = std::fs::read_to_string(saas_dir.join("templates/index.html")).unwrap();
    assert!(saas_cargo.contains("djangors = { path = "));
    assert!(saas_main.contains("AuthBackend"));
    assert!(saas_main.contains("SessionLayer"));
    assert!(saas_main.contains("FeatureFlags"));
    assert!(saas_main.contains("NotificationService"));
    assert!(saas_main.contains("ConsoleBackend"));
    assert!(saas_main.contains("AdminSite"));
    assert!(saas_main.contains("HealthChecks::new()"));
    assert!(saas_html.contains("my_saas"));
    assert!(saas_cargo.contains("default-features = false"));
    assert!(saas_cargo.contains("fast-dev = [\"djangors/dynamic_linking\"]"));
    for cargo_toml in [&api_cargo, &htmx_cargo, &inertia_cargo, &saas_cargo] {
        assert!(
            !cargo_toml.contains("features = [\"full\"]"),
            "starter should not enable tokio full: {cargo_toml}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_add_workspace_member_to_manifest() {
    let single = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";
    let with_ws = add_workspace_member_to_manifest(single, "apps/billing").unwrap();
    assert!(with_ws.contains("[workspace]\nmembers = [\".\", \"apps/billing\"]"));

    let with_second = add_workspace_member_to_manifest(&with_ws, "apps/users").unwrap();
    assert!(with_second.contains("members = [\".\", \"apps/billing\", \"apps/users\"]"));

    let idempotent = add_workspace_member_to_manifest(&with_second, "apps/users").unwrap();
    assert_eq!(idempotent, with_second);
}

#[test]
fn test_new_app_crate_scaffolds_workspace_member() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_new_app_crate_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let project_dir = root.join("my_site");
    new(project_dir.to_str().unwrap()).unwrap();

    let prev_dir = std::env::current_dir().unwrap();
    std::env::set_current_dir(&project_dir).unwrap();
    let res = new_app_with_options("billing", true);
    std::env::set_current_dir(&prev_dir).unwrap();

    res.unwrap();
    assert!(project_dir.join("apps/billing/Cargo.toml").exists());
    assert!(project_dir.join("apps/billing/src/lib.rs").exists());
    assert!(project_dir.join("apps/billing/src/models.rs").exists());
    assert!(project_dir.join("apps/billing/src/views.rs").exists());
    assert!(project_dir.join("apps/billing/src/admin.rs").exists());

    let root_cargo = std::fs::read_to_string(project_dir.join("Cargo.toml")).unwrap();
    assert!(root_cargo.contains("[workspace]"));
    assert!(root_cargo.contains("\"apps/billing\""));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_classify_changed_path_separates_assets_and_rust() {
    assert_eq!(
        classify_changed_path(Path::new("templates/index.html")),
        Some(ChangeKind::AssetOnly)
    );
    assert_eq!(
        classify_changed_path(Path::new("static/app.css")),
        Some(ChangeKind::AssetOnly)
    );
    assert_eq!(
        classify_changed_path(Path::new("src/views.rs")),
        Some(ChangeKind::RustRebuild)
    );
    assert_eq!(
        classify_changed_path(Path::new("apps/billing/src/views.rs")),
        Some(ChangeKind::RustRebuild)
    );
    assert_eq!(
        classify_changed_path(Path::new("Cargo.toml")),
        Some(ChangeKind::RustRebuild)
    );
    assert_eq!(classify_changed_path(Path::new("target/debug/app")), None);
}

#[test]
fn test_fast_dev_toolchain_command_and_dylib_env() {
    let manifest = r#"
[package]
name = "demo"
[dependencies]
djangors = { version = "1.2.0" }
[features]
fast-dev = ["djangors/dynamic_linking"]
"#;
    assert_eq!(
        manifest_fast_dev_feature(manifest).as_deref(),
        Some("fast-dev")
    );

    let tc = FastDevToolchain {
        dylib_feature: Some("fast-dev".to_string()),
        linker: Some("wild"),
        has_cranelift: false,
        has_sccache: false,
    };
    let (cmd, target_dir) = build_cargo_command("demo", true, &tc);
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec!["build", "--bin", "demo", "--features", "fast-dev"]
    );
    if std::env::var_os("CARGO_TARGET_DIR").is_none() {
        assert_eq!(target_dir, PathBuf::from("target/fast-dev"));
    }

    let (env_k, env_v) = dylib_env_for_target(
        Path::new("target/fast-dev"),
        Some(Path::new("/usr/lib/rust")),
        Some("/usr/local/lib"),
    );
    assert!(env_k == "LD_LIBRARY_PATH" || env_k == "DYLD_LIBRARY_PATH");
    assert!(env_v.contains("target/fast-dev/debug/deps"));
    assert!(env_v.contains("/usr/lib/rust"));
    assert!(env_v.contains("/usr/local/lib"));
}

#[test]
fn test_format_doctor_report_flags_full_tokio() {
    let tc = FastDevToolchain {
        dylib_feature: None,
        linker: Some("mold"),
        has_cranelift: true,
        has_sccache: true,
    };
    let report = format_doctor_report(
        &tc,
        Some("[package]\nname = \"x\"\ntokio = { version = \"1\", features = [\"full\"] }\n"),
    );
    assert!(report.contains("mold detected"));
    assert!(report.contains("OK (nightly rustc-codegen-cranelift installed)"));
    assert!(report.contains("WARN: tokio uses features = [\"full\"]"));
    assert!(report.contains("WARN: [profile.dev] missing"));
}

#[test]
fn test_parse_cgroup_v2_and_build_test_command() {
    assert_eq!(parse_cgroup_v2_cpu_max("200000 100000\n"), Some(2));
    assert_eq!(parse_cgroup_v2_cpu_max("50000 100000\n"), Some(1));
    assert_eq!(parse_cgroup_v2_cpu_max("max 100000\n"), None);

    let tc = FastDevToolchain {
        dylib_feature: Some("fast-dev".to_string()),
        linker: Some("wild"),
        has_cranelift: false,
        has_sccache: false,
    };
    let opts = TestRunOptions {
        workers: Some(3),
        sqlite: true,
        postgres: false,
        fast: true,
        no_nextest: false,
        junit: Some(PathBuf::from("junit.xml")),
        args: vec!["auth::".to_string()],
    };
    let cmd_nextest = build_test_command(&opts, true, &tc);
    let nextest_args: Vec<String> = cmd_nextest
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        nextest_args,
        vec![
            "nextest",
            "run",
            "--test-threads",
            "3",
            "--profile",
            "ci",
            "--features",
            "fast-dev",
            "auth::"
        ]
    );

    let cmd_cargo = build_test_command(&opts, false, &tc);
    let cargo_args: Vec<String> = cmd_cargo
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        cargo_args,
        vec![
            "test",
            "--features",
            "fast-dev",
            "auth::",
            "--",
            "--test-threads",
            "3"
        ]
    );
}

#[test]
fn test_makemigrations_check_linear_and_new_ci_scaffolding() {
    let _guard = FS_MUTEX.lock().unwrap();
    let root = std::env::temp_dir().join(format!("dj_test_ci_lin_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let api_proj = root.join("api_ci");
    new_with_options(
        api_proj.to_str().unwrap(),
        crate::cli::StarterKit::Api,
        Some(crate::cli::CiProvider::Circleci),
    )
    .unwrap();
    assert!(api_proj.join(".config/nextest.toml").is_file());
    assert!(api_proj.join(".circleci/config.yml").is_file());
    let main_rs = std::fs::read_to_string(api_proj.join("src/main.rs")).unwrap();
    assert!(main_rs.contains("mount_on("));
    assert!(main_rs.contains("\"/docs\""));

    let gh_proj = root.join("gh_ci");
    new_with_options(
        gh_proj.to_str().unwrap(),
        crate::cli::StarterKit::Minimal,
        Some(crate::cli::CiProvider::Github),
    )
    .unwrap();
    assert!(gh_proj.join(".github/workflows/ci.yml").is_file());

    // Verify makemigrations --check-linear passes on linear migrations and fails on duplicate prefix.
    std::fs::create_dir_all(gh_proj.join("migrations")).unwrap();
    std::fs::write(
        gh_proj.join("migrations/0001_init.sql"),
        "-- up\nSELECT 1;\n",
    )
    .unwrap();
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&gh_proj).unwrap();
    assert!(makemigrations_with_options(false, true).is_ok());

    std::fs::write(
        gh_proj.join("migrations/0001_conflict.sql"),
        "-- up\nSELECT 1;\n",
    )
    .unwrap();
    let err = makemigrations_with_options(false, true).unwrap_err();
    assert!(err.contains("duplicate migration prefix '0001'"));

    std::env::set_current_dir(old).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_check_types_helpers_and_doctor_tips() {
    let root = std::env::temp_dir().join(format!("dj_test_check_types_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let pkg_src = root.join("apps/billing/src");
    std::fs::create_dir_all(&pkg_src).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"apps/billing\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("apps/billing/Cargo.toml"),
        "[package]\nname = \"app-billing\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let changed_file = pkg_src.join("models.rs");
    std::fs::write(&changed_file, "// models").unwrap();

    let owner = find_owning_workspace_package(&changed_file, &root);
    assert_eq!(owner.as_deref(), Some("app-billing"));

    let tc = FastDevToolchain::default();
    let cmd = build_check_types_command(&["app-billing".to_string()], true, true, &tc);
    let args: Vec<String> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.contains(&"check".to_string()));
    assert!(args.contains(&"-p".to_string()));
    assert!(args.contains(&"app-billing".to_string()));
    assert!(args.contains(&"--all-targets".to_string()));

    let report = format_doctor_report(&tc, None);
    assert!(report.contains("#[djangors(lean)]"));
    assert!(report.contains("dj check-types --watch"));
    assert!(report.contains("dj db snapshot"));
    assert!(report.contains("tmpfs"));

    let _ = std::fs::remove_dir_all(&root);
}
