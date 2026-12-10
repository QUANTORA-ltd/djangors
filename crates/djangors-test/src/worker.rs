//! Worker-scoped isolation helpers for parallel test execution.
//!
//! When running tests across parallel worker processes (such as `cargo-nextest`,
//! `pytest-xdist`, or custom CI shards), each worker receives a deterministic
//! Redis DB index, key prefix, and database name suffix so parallel workers
//! never collide on shared backing services.

/// Returns a deterministic worker index for the current test process.
///
/// Checks `DJANGORS_TEST_WORKER` (accepts `"0"`, `"1"`, or `"gw0"`, `"gw1"`),
/// `PYTEST_XDIST_WORKER`, and `NEXTEST_TEST_GLOBAL_SLOT`, falling back to the
/// OS process ID.
pub fn worker_id() -> usize {
    for var in [
        "DJANGORS_TEST_WORKER",
        "PYTEST_XDIST_WORKER",
        "NEXTEST_TEST_GLOBAL_SLOT",
    ] {
        if let Ok(raw) = std::env::var(var) {
            if let Some(parsed) = parse_worker_token(&raw) {
                return parsed;
            }
        }
    }
    std::process::id() as usize
}

fn parse_worker_token(raw: &str) -> Option<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("gw") {
        return rest.parse::<usize>().ok();
    }
    trimmed.parse::<usize>().ok()
}

/// Maps `base_url` (e.g. `"redis://localhost:6379/0"`) to a worker-isolated
/// Redis logical database index (`1..=15`), preserving any query string.
pub fn worker_redis_url(base_url: &str) -> String {
    let db_index = 1 + (worker_id() % 15);
    let (without_query, query) = match base_url.split_once('?') {
        Some((base, q)) => (base, Some(q)),
        None => (base_url, None),
    };
    let scheme_end = without_query.find("://").map(|i| i + 3).unwrap_or(0);
    let after_scheme = &without_query[scheme_end..];
    let base_without_db = if let Some(rel_slash) = after_scheme.rfind('/') {
        &without_query[..scheme_end + rel_slash]
    } else {
        without_query.trim_end_matches('/')
    };
    match query {
        Some(q) => format!("{base_without_db}/{db_index}?{q}"),
        None => format!("{base_without_db}/{db_index}"),
    }
}

/// Returns a worker-scoped cache/session key prefix: `test:<namespace>:w<id>:`.
pub fn worker_key_prefix(namespace: &str) -> String {
    format!("test:{namespace}:w{}:", worker_id())
}

/// Returns a worker-scoped database name: `<base_name>_w<id>`.
pub fn worker_db_name(base_name: &str) -> String {
    format!("{base_name}_w{}", worker_id())
}
