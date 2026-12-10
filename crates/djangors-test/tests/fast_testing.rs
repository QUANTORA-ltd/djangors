use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use djangors_core::{DjangorsError, PathParams, Request, Response, Router, StatusCode};
use djangors_db::Database;
use djangors_orm::Model as _;
use djangors_sessions::Session;
use djangors_test::{
    fingerprint_dir, schema_tag, worker_db_name, worker_key_prefix, worker_redis_url, FakeClock,
    PgSnapshot, SettingsOverride, TestBackend, TestClient, TestDatabase, TestHttpSink, TestOutbox,
    TestTransaction,
};

static SCHEMA_INIT_COUNT: AtomicUsize = AtomicUsize::new(0);

async fn setup_schema(db: &Database) {
    SCHEMA_INIT_COUNT.fetch_add(1, Ordering::SeqCst);
    db.conn()
        .execute(
            "CREATE TABLE IF NOT EXISTS widgets (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
            &[],
        )
        .await
        .unwrap();
}

#[djangors_test::test(schema = setup_schema)]
async fn test_macro_schema_runs_once_and_rolls_back_first(db: TestTransaction) {
    db.conn()
        .execute("INSERT INTO widgets (id, name) VALUES (1, 'first')", &[])
        .await
        .unwrap();
    let rows = db
        .conn()
        .fetch_all("SELECT name FROM widgets", &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
}

#[djangors_test::test(schema = setup_schema)]
async fn test_macro_schema_runs_once_and_rolls_back_second(db: TestTransaction) {
    // Even if the first test ran before us on the same SharedTestDb, its insert
    // was rolled back, and `setup_schema` was only called once.
    let rows = db
        .conn()
        .fetch_all("SELECT name FROM widgets", &[])
        .await
        .unwrap();
    assert!(rows.is_empty());
    assert_eq!(SCHEMA_INIT_COUNT.load(Ordering::SeqCst), 1);
}

#[djangors_test::test]
async fn test_macro_zero_arg_async() {
    assert_eq!(2 + 2, 4);
}

#[tokio::test]
async fn test_client_state_override_json_cookies_and_auth() {
    #[derive(Clone)]
    struct Greeting(&'static str);

    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct EchoPayload {
        greeting: String,
        q: Option<String>,
        auth: Option<String>,
        user_id: Option<i64>,
        cookie_val: Option<String>,
    }

    async fn echo(req: Request, _params: PathParams) -> Result<Response, DjangorsError> {
        let greeting = req.require_state::<Greeting>()?.0.to_string();
        let q = req.query("q").map(str::to_string);
        let auth = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let user_id = req.ext::<Session>().and_then(|s| s.get::<i64>("user_id"));
        let cookie_val = req
            .headers()
            .get("cookie")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        let resp = Response::json(
            StatusCode::OK,
            &EchoPayload {
                greeting,
                q,
                auth,
                user_id,
                cookie_val,
            },
        )?
        .header("set-cookie", "session_tok=abc123; Path=/; HttpOnly");
        Ok(resp)
    }

    let router = Router::new()
        .with_state(Greeting("prod"))
        .post("/echo", echo);

    let client = TestClient::new(router)
        .override_state(Greeting("test-double"))
        .with_bearer_token("secret-jwt")
        .acting_as_user_id(99);

    let resp = client
        .post_json("/echo", &serde_json::json!({ "ok": true }))
        .query(&[("q", "hello")])
        .send()
        .await
        .assert_status(StatusCode::OK);

    resp.assert_json(&EchoPayload {
        greeting: "test-double".to_string(),
        q: Some("hello".to_string()),
        auth: Some("Bearer secret-jwt".to_string()),
        user_id: Some(99),
        cookie_val: None,
    });
    assert_eq!(client.cookie("session_tok").as_deref(), Some("abc123"));

    // Second request automatically sends the cookie jar back.
    let resp2 = client
        .post("/echo")
        .send()
        .await
        .assert_status(StatusCode::OK);
    let body2: EchoPayload = resp2.json().unwrap();
    assert_eq!(body2.cookie_val.as_deref(), Some("session_tok=abc123"));
}

#[test]
fn test_worker_isolation_and_fakes() {
    let _env = SettingsOverride::set("DJANGORS_TEST_WORKER", "gw3");
    assert_eq!(
        worker_redis_url("redis://localhost:6379/0"),
        "redis://localhost:6379/4"
    );
    assert_eq!(
        worker_redis_url("redis://localhost:6379?ssl=true"),
        "redis://localhost:6379/4?ssl=true"
    );
    assert_eq!(worker_key_prefix("cache"), "test:cache:w3:");
    assert_eq!(worker_db_name("app_test"), "app_test_w3");

    let clock = FakeClock::at_unix_secs(1_700_000_000);
    clock.advance(Duration::from_secs(60));
    assert_eq!(clock.now_utc().timestamp(), 1_700_000_060);
    clock.rewind(Duration::from_secs(10));
    assert_eq!(clock.now_utc().timestamp(), 1_700_000_050);

    let outbox = TestOutbox::new();
    outbox.push("event-1");
    outbox.assert_len(1);
    outbox.assert_any(|e| *e == "event-1");

    let sink = TestHttpSink::new();
    sink.record("POST", "https://hooks.example.com/v1", vec![], "{}");
    sink.assert_called("hooks.example.com");
    sink.assert_not_called("stripe.com");
}

#[derive(djangors_macros::Model, djangors_test::Factory, Debug, Clone)]
#[djangors(app = "fast_test", table_name = "test_only_widgets", lean, test_only)]
struct TestOnlyWidget {
    #[djangors(primary_key, auto)]
    id: i64,
    label: String,
}

#[djangors_test::test]
async fn test_reset_fast_and_test_only_factory_and_snapshot_sqlite(db: TestTransaction) {
    db.conn()
        .execute(
            "CREATE TABLE test_only_widgets (id INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL)",
            &[],
        )
        .await
        .unwrap();

    let created = TestOnlyWidget::factory()
        .with_label("alpha")
        .create(&db)
        .await
        .unwrap();
    assert_eq!(created.label, "alpha");
    assert_eq!(TestOnlyWidget::objects().count(&*db).await.unwrap(), 1);

    // Verify reset_fast clears data on an isolated SQLite TestDatabase while keeping schema.
    let isolated = TestDatabase::new_for_backend(TestBackend::Sqlite)
        .await
        .unwrap();
    isolated
        .create_table(
            "CREATE TABLE test_only_widgets (id INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL)",
        )
        .await
        .unwrap();
    TestOnlyWidget::factory()
        .with_label("beta")
        .create(isolated.database())
        .await
        .unwrap();
    let cleared = isolated.reset_fast().await.unwrap();
    assert_eq!(cleared, vec!["test_only_widgets".to_string()]);
    assert_eq!(
        TestOnlyWidget::objects()
            .count(isolated.database())
            .await
            .unwrap(),
        0
    );

    // Verify PgSnapshot SQLite fallback + fingerprint_dir + schema_tag
    let mig_dir = std::env::temp_dir().join(format!("djangors_snap_mig_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&mig_dir);
    std::fs::create_dir_all(&mig_dir).unwrap();
    std::fs::write(
        mig_dir.join("0001_init.sql"),
        "CREATE TABLE test_only_widgets (id INTEGER PRIMARY KEY, label TEXT NOT NULL);",
    )
    .unwrap();
    let fp = fingerprint_dir(&mig_dir).unwrap();
    assert_eq!(fp.len(), 12);

    async fn noop_setup(_d: &Database) {}
    let snap = PgSnapshot::from_migrations_dir("sqlite::memory:", &mig_dir, noop_setup)
        .await
        .unwrap();
    assert_eq!(snap.fingerprint(), fp);
    let _worker = snap.worker_db().await.unwrap();

    fn sample_schema(
        _d: &djangors_db::Database,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
    assert!(schema_tag(&sample_schema).contains("sample_schema"));

    let _ = std::fs::remove_dir_all(&mig_dir);
}
