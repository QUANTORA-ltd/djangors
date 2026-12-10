//! Deterministic in-memory test doubles for hermetic, fast tests.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};

/// A controllable UTC clock for testing time-sensitive expiry, TTL, and scheduling logic.
#[derive(Debug, Clone)]
pub struct FakeClock {
    now: Arc<Mutex<DateTime<Utc>>>,
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::now()
    }
}

impl FakeClock {
    /// Creates a [`FakeClock`] pinned to `initial`.
    pub fn new(initial: DateTime<Utc>) -> Self {
        Self {
            now: Arc::new(Mutex::new(initial)),
        }
    }

    /// Creates a [`FakeClock`] initialized to the current wall-clock UTC time.
    pub fn now() -> Self {
        Self::new(Utc::now())
    }

    /// Creates a [`FakeClock`] initialized to `secs` seconds since the Unix epoch.
    pub fn at_unix_secs(secs: i64) -> Self {
        let dt = DateTime::from_timestamp(secs, 0).unwrap_or_else(Utc::now);
        Self::new(dt)
    }

    /// Returns the clock's current UTC timestamp.
    pub fn now_utc(&self) -> DateTime<Utc> {
        *self.now.lock().expect("FakeClock mutex poisoned")
    }

    /// Sets the clock to `dt`.
    pub fn set(&self, dt: DateTime<Utc>) {
        *self.now.lock().expect("FakeClock mutex poisoned") = dt;
    }

    /// Advances the clock forward by `duration`.
    pub fn advance(&self, duration: Duration) {
        let delta = TimeDelta::from_std(duration).expect("duration fits chrono::TimeDelta");
        let mut guard = self.now.lock().expect("FakeClock mutex poisoned");
        *guard += delta;
    }

    /// Rewinds the clock backward by `duration`.
    pub fn rewind(&self, duration: Duration) {
        let delta = TimeDelta::from_std(duration).expect("duration fits chrono::TimeDelta");
        let mut guard = self.now.lock().expect("FakeClock mutex poisoned");
        *guard -= delta;
    }
}

/// A thread-safe in-memory outbox for capturing events, emails, webhooks, or jobs in tests.
#[derive(Debug, Clone)]
pub struct TestOutbox<T> {
    items: Arc<Mutex<Vec<T>>>,
}

impl<T> Default for TestOutbox<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> TestOutbox<T> {
    /// Creates an empty [`TestOutbox`].
    pub fn new() -> Self {
        Self {
            items: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Records a new `item` in the outbox.
    pub fn push(&self, item: T) {
        self.items
            .lock()
            .expect("TestOutbox mutex poisoned")
            .push(item);
    }

    /// Returns the number of recorded items.
    pub fn len(&self) -> usize {
        self.items.lock().expect("TestOutbox mutex poisoned").len()
    }

    /// Returns `true` if no items have been recorded.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Clears all recorded items.
    pub fn clear(&self) {
        self.items
            .lock()
            .expect("TestOutbox mutex poisoned")
            .clear();
    }

    /// Asserts that exactly `expected` items were recorded.
    pub fn assert_len(&self, expected: usize) {
        let actual = self.len();
        assert_eq!(
            actual, expected,
            "expected {expected} item(s) in TestOutbox, got {actual}"
        );
    }

    /// Asserts that at least one recorded item satisfies `predicate`.
    pub fn assert_any<F>(&self, predicate: F)
    where
        F: FnMut(&T) -> bool,
    {
        let guard = self.items.lock().expect("TestOutbox mutex poisoned");
        assert!(
            guard.iter().any(predicate),
            "no item in TestOutbox ({} total) matched predicate",
            guard.len()
        );
    }
}

impl<T: Clone> TestOutbox<T> {
    /// Returns a cloned snapshot of all recorded items.
    pub fn items(&self) -> Vec<T> {
        self.items
            .lock()
            .expect("TestOutbox mutex poisoned")
            .clone()
    }
}

/// An outbound HTTP request captured by [`TestHttpSink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedHttpCall {
    /// HTTP method (e.g. `"POST"`).
    pub method: String,
    /// Target URL string.
    pub url: String,
    /// Captured `(name, value)` header pairs.
    pub headers: Vec<(String, String)>,
    /// Captured UTF-8 request body.
    pub body: String,
}

/// A hermetic in-memory sink for outbound HTTP calls (webhooks, payment APIs, etc.).
#[derive(Debug, Clone, Default)]
pub struct TestHttpSink {
    outbox: TestOutbox<RecordedHttpCall>,
}

impl TestHttpSink {
    /// Creates an empty [`TestHttpSink`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an outbound HTTP call.
    pub fn record(
        &self,
        method: impl Into<String>,
        url: impl Into<String>,
        headers: Vec<(String, String)>,
        body: impl Into<String>,
    ) {
        self.outbox.push(RecordedHttpCall {
            method: method.into(),
            url: url.into(),
            headers,
            body: body.into(),
        });
    }

    /// Returns all recorded calls.
    pub fn calls(&self) -> Vec<RecordedHttpCall> {
        self.outbox.items()
    }

    /// Clears all recorded calls.
    pub fn clear(&self) {
        self.outbox.clear();
    }

    /// Asserts that at least one recorded call targeted a URL containing `url_substr`.
    pub fn assert_called(&self, url_substr: &str) {
        let calls = self.calls();
        assert!(
            calls.iter().any(|c| c.url.contains(url_substr)),
            "expected HTTP call containing {url_substr:?}; recorded: {:?}",
            calls.iter().map(|c| &c.url).collect::<Vec<_>>()
        );
    }

    /// Asserts that no recorded call targeted a URL containing `url_substr`.
    pub fn assert_not_called(&self, url_substr: &str) {
        let calls = self.calls();
        assert!(
            !calls.iter().any(|c| c.url.contains(url_substr)),
            "unexpected HTTP call containing {url_substr:?}"
        );
    }
}
