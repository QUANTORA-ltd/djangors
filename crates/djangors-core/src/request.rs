use std::collections::HashMap;

use bytes::Bytes;
use hyper::http::{Extensions, HeaderMap, HeaderValue, Method, Uri};
use percent_encoding::percent_decode_str;

use crate::state::AppState;

/// An HTTP request with a fully buffered body.
///
/// Constructed by the router from an incoming hyper request before being
/// passed to handlers. All body bytes are read eagerly at construction time.
#[derive(Debug, Clone)]
pub struct Request {
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
    query_params: HashMap<String, String>,
    state: AppState,
    extensions: Extensions,
}

impl Request {
    /// Create a new `Request` from its component parts.
    ///
    /// The query string (if any) is parsed and URL-decoded at construction
    /// time and will be accessible via `.query(name)`.
    pub fn new(method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Self {
        let query_params = Self::parse_query(uri.query().unwrap_or(""));
        Request {
            method,
            uri,
            headers,
            body,
            query_params,
            state: AppState::default(),
            extensions: Extensions::new(),
        }
    }

    /// Retrieve a piece of shared state attached to the app via
    /// [`Router::with_state`](crate::router::Router::with_state), if any was registered for type `T`.
    pub fn state<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.state.get::<T>()
    }

    /// Retrieve shared state of type `T`, failing with a descriptive
    /// [`DjangorsError::Internal`] when it was never attached.
    ///
    /// Missing state is a wiring mistake, not a request-level failure, and
    /// every handler that needs a database was hand-writing the same
    /// `.ok_or_else(...)`. This names the missing type in the message, so the
    /// error points at the `with_state` call that was forgotten:
    ///
    /// ```no_run
    /// # use djangors_core::request::Request;
    /// # use djangors_core::error::DjangorsError;
    /// # struct Database;
    /// # fn demo(req: &Request) -> Result<(), DjangorsError> {
    /// let db = req.require_state::<Database>()?;
    /// # let _ = db;
    /// # Ok(())
    /// # }
    /// ```
    pub fn require_state<T: Send + Sync + 'static>(
        &self,
    ) -> Result<&T, crate::error::DjangorsError> {
        self.state.get::<T>().ok_or_else(|| {
            crate::error::DjangorsError::Internal(format!(
                "state of type `{}` was not attached; add it with Router::with_state",
                std::any::type_name::<T>()
            ))
        })
    }

    /// Attach the app-wide state to this request.
    pub fn with_state(mut self, state: AppState) -> Self {
        self.state = state;
        self
    }

    /// Merge `fallback` into this request's [`AppState`], keeping any types already
    /// attached to the request (so per-request or test overrides win).
    pub fn merge_state(mut self, fallback: &AppState) -> Self {
        self.state = self.state.merge(fallback);
        self
    }

    /// Retrieve a per-request typed value inserted by upstream middleware
    /// (e.g. a session handle), if any was set for type `T`.
    ///
    /// Distinct from [`Request::state`]: state is app-wide and configured
    /// once via [`Router::with_state`](crate::Router::with_state);
    /// extensions are populated fresh per request by tower [`Layer`](tower::Layer)s
    /// wrapping the router (via the incoming hyper request's own
    /// `Extensions`), which is how `Router::dispatch` picks them up.
    pub fn ext<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.extensions.get::<T>()
    }

    /// Replace this request's per-request extensions, typically propagated
    /// from the incoming hyper request by `Router::dispatch`.
    pub fn with_extensions(mut self, extensions: Extensions) -> Self {
        self.extensions = extensions;
        self
    }

    fn parse_query(query: &str) -> HashMap<String, String> {
        let mut params = HashMap::new();
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let mut parts = pair.splitn(2, '=');
            let key_raw = parts.next().unwrap_or("");
            let val_raw = parts.next().unwrap_or("");
            let key = percent_decode_str(key_raw)
                .decode_utf8()
                .map(|k| k.into_owned())
                .unwrap_or_else(|_| key_raw.to_string());
            let val = percent_decode_str(val_raw)
                .decode_utf8()
                .map(|v| v.into_owned())
                .unwrap_or_else(|_| val_raw.to_string());
            if !key.is_empty() {
                params.insert(key, val);
            }
        }
        params
    }

    /// The HTTP method (GET, POST, etc.).
    pub fn method(&self) -> &Method {
        &self.method
    }

    /// The URI path component (e.g. `"/hello/world"`).
    pub fn path(&self) -> &str {
        self.uri.path()
    }

    /// Access a request header by name.
    ///
    /// Returns `None` if the header is not present.
    pub fn header(&self, name: &str) -> Option<&HeaderValue> {
        self.headers.get(name)
    }

    /// Returns whether this request carries `HX-Request: true`.
    pub fn is_htmx(&self) -> bool {
        self.header("hx-request").is_some_and(|v| v == "true")
    }

    /// Returns whether this request carries `HX-Boosted: true`.
    pub fn is_htmx_boosted(&self) -> bool {
        self.header("hx-boosted").is_some_and(|v| v == "true")
    }

    /// Returns the htmx target element ID, if present.
    pub fn htmx_target(&self) -> Option<&str> {
        self.header("hx-target").and_then(|v| v.to_str().ok())
    }
    /// Returns the htmx trigger element ID, if present.
    pub fn htmx_trigger(&self) -> Option<&str> {
        self.header("hx-trigger").and_then(|v| v.to_str().ok())
    }
    /// Returns the htmx trigger element `name` attribute, if present.
    pub fn htmx_trigger_name(&self) -> Option<&str> {
        self.header("hx-trigger-name").and_then(|v| v.to_str().ok())
    }
    /// Returns the user input submitted via `hx-prompt`, if present.
    pub fn htmx_prompt(&self) -> Option<&str> {
        self.header("hx-prompt").and_then(|v| v.to_str().ok())
    }
    /// Returns the current browser URL reported by htmx, if present.
    pub fn htmx_current_url(&self) -> Option<&str> {
        self.header("hx-current-url").and_then(|v| v.to_str().ok())
    }

    /// Returns whether this request is an Inertia.js XHR request (`X-Inertia: true`).
    pub fn is_inertia(&self) -> bool {
        self.header("x-inertia")
            .is_some_and(|v| v.to_str().is_ok_and(|s| s.eq_ignore_ascii_case("true")))
    }

    /// Returns the `X-Inertia-Version` asset version header, if present.
    pub fn inertia_version(&self) -> Option<&str> {
        self.header("x-inertia-version")
            .and_then(|v| v.to_str().ok())
    }

    /// Returns the `X-Inertia-Partial-Component` header for partial reloads, if present.
    pub fn inertia_partial_component(&self) -> Option<&str> {
        self.header("x-inertia-partial-component")
            .and_then(|v| v.to_str().ok())
    }

    /// Returns the requested prop keys from `X-Inertia-Partial-Data`, if present.
    pub fn inertia_partial_data(&self) -> Option<Vec<&str>> {
        self.header("x-inertia-partial-data")
            .and_then(|v| v.to_str().ok())
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
    }

    /// Get a decoded query-string parameter by name.
    ///
    /// Returns `None` if the parameter is not present.
    pub fn query(&self, name: &str) -> Option<&str> {
        self.query_params.get(name).map(|s| s.as_str())
    }

    /// Get the raw, undecoded query string from the request URI (e.g. `"q=rust&page=2"`).
    ///
    /// Returns `None` if no query string is present.
    pub fn raw_query(&self) -> Option<&str> {
        self.uri.query()
    }

    /// Access all request headers.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// Return the buffered request body bytes.
    ///
    /// This is a trivially async accessor; the body was fully read during
    /// request construction.
    pub async fn body_bytes(&self) -> &[u8] {
        &self.body
    }

    /// Consume the request and return its component parts.
    pub fn into_parts(self) -> (Method, Uri, HeaderMap, Bytes) {
        (self.method, self.uri, self.headers, self.body)
    }
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
