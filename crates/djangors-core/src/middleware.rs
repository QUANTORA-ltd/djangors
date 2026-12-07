use std::convert::Infallible;

use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use tower::layer::Layer;
use tower::Service;

/// Logs each request's method, path, status, and latency via `tracing`.
/// Roughly equivalent to Django's request logging.
pub fn logging_layer() -> tower_http::trace::TraceLayer<tower_http::trace::HttpMakeClassifier> {
    tower_http::trace::TraceLayer::new_for_http()
}

/// Sets security-related response headers mimicking Django's `SecurityMiddleware`:
/// `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`,
/// `Referrer-Policy: same-origin`, `Cross-Origin-Opener-Policy: same-origin`,
/// and `Cross-Origin-Resource-Policy: same-origin`.
/// (`Cross-Origin-Embedder-Policy` is off by default so third-party embeds keep working;
/// use [`SecurityHeadersBuilder`] to enable it or set `Permissions-Policy`.)
#[derive(Clone)]
pub struct SecurityHeadersLayer;

impl<S> Layer<S> for SecurityHeadersLayer {
    type Service = SecurityHeadersService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        SecurityHeadersService {
            inner,
            headers: default_security_headers(),
        }
    }
}

/// Returns a [`SecurityHeadersLayer`].
pub fn security_headers_layer() -> SecurityHeadersLayer {
    SecurityHeadersLayer
}

fn default_security_headers() -> Vec<(hyper::http::HeaderName, hyper::http::HeaderValue)> {
    vec![
        (
            hyper::http::HeaderName::from_static("x-content-type-options"),
            hyper::http::HeaderValue::from_static("nosniff"),
        ),
        (
            hyper::http::HeaderName::from_static("x-frame-options"),
            hyper::http::HeaderValue::from_static("DENY"),
        ),
        (
            hyper::http::HeaderName::from_static("referrer-policy"),
            hyper::http::HeaderValue::from_static("same-origin"),
        ),
        (
            hyper::http::HeaderName::from_static("cross-origin-opener-policy"),
            hyper::http::HeaderValue::from_static("same-origin"),
        ),
        (
            hyper::http::HeaderName::from_static("cross-origin-resource-policy"),
            hyper::http::HeaderValue::from_static("same-origin"),
        ),
    ]
}

/// Builder for the `Permissions-Policy` response header.
#[derive(Clone, Default)]
pub struct PermissionsPolicyBuilder {
    features: Vec<(String, Vec<String>)>,
}

impl PermissionsPolicyBuilder {
    /// Creates an empty [`PermissionsPolicyBuilder`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a feature directive, e.g. `.feature("camera", &[])` -> `camera=()`,
    /// or `.feature("geolocation", &["self"])` -> `geolocation=(self)`.
    pub fn feature(mut self, name: &str, allowlist: &[&str]) -> Self {
        let formatted: Vec<String> = allowlist
            .iter()
            .map(|item| {
                let trimmed = item.trim();
                if trimmed == "self" || trimmed == "'self'" {
                    "self".to_string()
                } else if trimmed == "*" {
                    "*".to_string()
                } else if trimmed.starts_with('"') && trimmed.ends_with('"') {
                    trimmed.to_string()
                } else {
                    format!("\"{trimmed}\"")
                }
            })
            .collect();
        self.features.push((name.to_string(), formatted));
        self
    }

    /// Formats the `Permissions-Policy` header value.
    pub fn build(&self) -> String {
        self.features
            .iter()
            .map(|(name, list)| format!("{name}=({})", list.join(" ")))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Configurable builder for [`CustomSecurityHeadersLayer`].
#[derive(Clone)]
pub struct SecurityHeadersBuilder {
    frame_options: String,
    referrer_policy: String,
    coop: Option<String>,
    coep: Option<String>,
    corp: Option<String>,
    permissions_policy: Option<String>,
}

impl Default for SecurityHeadersBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SecurityHeadersBuilder {
    /// Creates a builder with framework defaults (`COOP: same-origin`, `CORP: same-origin`,
    /// `COEP` disabled).
    pub fn new() -> Self {
        Self {
            frame_options: "DENY".to_string(),
            referrer_policy: "same-origin".to_string(),
            coop: Some("same-origin".to_string()),
            coep: None,
            corp: Some("same-origin".to_string()),
            permissions_policy: None,
        }
    }

    /// Sets `Permissions-Policy` from a [`PermissionsPolicyBuilder`].
    pub fn permissions_policy(mut self, policy: PermissionsPolicyBuilder) -> Self {
        let val = policy.build();
        if !val.is_empty() {
            self.permissions_policy = Some(val);
        }
        self
    }

    /// Sets `Cross-Origin-Opener-Policy` (pass `None` to omit).
    pub fn coop(mut self, value: Option<&str>) -> Self {
        self.coop = value.map(str::to_string);
        self
    }

    /// Sets `Cross-Origin-Embedder-Policy` (pass `Some("require-corp")` to enable).
    pub fn coep(mut self, value: Option<&str>) -> Self {
        self.coep = value.map(str::to_string);
        self
    }

    /// Sets `Cross-Origin-Resource-Policy` (pass `None` to omit).
    pub fn corp(mut self, value: Option<&str>) -> Self {
        self.corp = value.map(str::to_string);
        self
    }

    /// Sets `X-Frame-Options`.
    pub fn frame_options(mut self, value: &str) -> Self {
        self.frame_options = value.to_string();
        self
    }

    /// Sets `Referrer-Policy`.
    pub fn referrer_policy(mut self, value: &str) -> Self {
        self.referrer_policy = value.to_string();
        self
    }

    /// Finalizes into a [`CustomSecurityHeadersLayer`].
    pub fn build(self) -> CustomSecurityHeadersLayer {
        let mut headers = vec![(
            hyper::http::HeaderName::from_static("x-content-type-options"),
            hyper::http::HeaderValue::from_static("nosniff"),
        )];
        if let Ok(v) = hyper::http::HeaderValue::from_str(&self.frame_options) {
            headers.push((hyper::http::HeaderName::from_static("x-frame-options"), v));
        }
        if let Ok(v) = hyper::http::HeaderValue::from_str(&self.referrer_policy) {
            headers.push((hyper::http::HeaderName::from_static("referrer-policy"), v));
        }
        if let Some(coop) = &self.coop {
            if let Ok(v) = hyper::http::HeaderValue::from_str(coop) {
                headers.push((
                    hyper::http::HeaderName::from_static("cross-origin-opener-policy"),
                    v,
                ));
            }
        }
        if let Some(coep) = &self.coep {
            if let Ok(v) = hyper::http::HeaderValue::from_str(coep) {
                headers.push((
                    hyper::http::HeaderName::from_static("cross-origin-embedder-policy"),
                    v,
                ));
            }
        }
        if let Some(corp) = &self.corp {
            if let Ok(v) = hyper::http::HeaderValue::from_str(corp) {
                headers.push((
                    hyper::http::HeaderName::from_static("cross-origin-resource-policy"),
                    v,
                ));
            }
        }
        if let Some(pp) = &self.permissions_policy {
            if let Ok(v) = hyper::http::HeaderValue::from_str(pp) {
                headers.push((
                    hyper::http::HeaderName::from_static("permissions-policy"),
                    v,
                ));
            }
        }
        CustomSecurityHeadersLayer { headers }
    }
}

/// Configurable security-headers middleware built via [`SecurityHeadersBuilder`].
#[derive(Clone)]
pub struct CustomSecurityHeadersLayer {
    headers: Vec<(hyper::http::HeaderName, hyper::http::HeaderValue)>,
}

impl<S> Layer<S> for CustomSecurityHeadersLayer {
    type Service = SecurityHeadersService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        SecurityHeadersService {
            inner,
            headers: self.headers.clone(),
        }
    }
}

/// Tower service applying security response headers.
#[derive(Clone)]
pub struct SecurityHeadersService<S> {
    inner: S,
    headers: Vec<(hyper::http::HeaderName, hyper::http::HeaderValue)>,
}

impl<S, ReqBody> Service<hyper::Request<ReqBody>> for SecurityHeadersService<S>
where
    S: Service<
            hyper::Request<ReqBody>,
            Response = hyper::Response<Full<Bytes>>,
            Error = Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    ReqBody: Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: hyper::Request<ReqBody>) -> Self::Future {
        let mut inner = self.inner.clone();
        let headers = self.headers.clone();
        Box::pin(async move {
            let mut resp = inner.call(req).await?;
            for (name, val) in headers {
                resp.headers_mut().insert(name, val);
            }
            Ok(resp)
        })
    }
}

/// Strict-Transport-Security (HSTS) header middleware.
#[derive(Clone)]
pub struct HstsLayer {
    max_age_seconds: u64,
    include_subdomains: bool,
}

impl HstsLayer {
    /// Creates a new `HstsLayer` with the given `max_age_seconds`.
    /// `include_subdomains` is disabled by default.
    pub fn new(max_age_seconds: u64) -> Self {
        Self {
            max_age_seconds,
            include_subdomains: false,
        }
    }

    /// Configures whether to include the `includeSubDomains` directive in the HSTS header.
    pub fn with_include_subdomains(mut self, yes: bool) -> Self {
        self.include_subdomains = yes;
        self
    }
}

impl<S> Layer<S> for HstsLayer {
    type Service = tower_http::set_header::SetResponseHeader<S, hyper::http::HeaderValue>;

    fn layer(&self, inner: S) -> Self::Service {
        let value_str = if self.include_subdomains {
            format!("max-age={}; includeSubDomains", self.max_age_seconds)
        } else {
            format!("max-age={}", self.max_age_seconds)
        };
        let header_val = hyper::http::HeaderValue::from_str(&value_str)
            .unwrap_or_else(|_| hyper::http::HeaderValue::from_static("max-age=0"));

        tower_http::set_header::SetResponseHeaderLayer::overriding(
            hyper::http::HeaderName::from_static("strict-transport-security"),
            header_val,
        )
        .layer(inner)
    }
}

/// Returns a [`HstsLayer`] with the given `max_age_seconds`.
pub fn hsts_layer(max_age_seconds: u64) -> HstsLayer {
    HstsLayer::new(max_age_seconds)
}

/// Per-request CSP nonce stored in request extensions when [`CspLayer::with_nonce`] is enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CspNonce(pub String);

/// Builds a `Content-Security-Policy` (or `Content-Security-Policy-Report-Only`) header,
/// mirroring `django-csp`.
///
/// Directive values are passed through verbatim, so CSP keyword sources must be quoted
/// exactly as the spec requires (e.g. `"'self'"`, `"'unsafe-inline'"`, `"'nonce-abc123'"`) —
/// this builder only handles directive assembly and header formatting, not source-keyword
/// validation, matching `HstsLayer`'s minimal scope.
///
/// ```ignore
/// let csp = CspBuilder::new()
///     .default_src(&["'self'"])
///     .script_src(&["'self'", "https://cdn.example.com"])
///     .img_src(&["'self'", "data:"])
///     .build();
/// ```
#[derive(Clone, Default)]
pub struct CspBuilder {
    directives: Vec<(&'static str, Vec<String>)>,
    upgrade_insecure_requests: bool,
    report_only: bool,
    use_nonce: bool,
}

impl CspBuilder {
    /// Creates an empty builder with no directives set.
    pub fn new() -> Self {
        Self::default()
    }

    fn directive(mut self, name: &'static str, sources: &[&str]) -> Self {
        self.directives
            .push((name, sources.iter().map(|s| s.to_string()).collect()));
        self
    }

    /// Sets the `default-src` directive (the fallback for any directive not set explicitly).
    pub fn default_src(self, sources: &[&str]) -> Self {
        self.directive("default-src", sources)
    }

    /// Sets the `script-src` directive.
    pub fn script_src(self, sources: &[&str]) -> Self {
        self.directive("script-src", sources)
    }

    /// Sets the `style-src` directive.
    pub fn style_src(self, sources: &[&str]) -> Self {
        self.directive("style-src", sources)
    }

    /// Sets the `img-src` directive.
    pub fn img_src(self, sources: &[&str]) -> Self {
        self.directive("img-src", sources)
    }

    /// Sets the `connect-src` directive.
    pub fn connect_src(self, sources: &[&str]) -> Self {
        self.directive("connect-src", sources)
    }

    /// Sets the `font-src` directive.
    pub fn font_src(self, sources: &[&str]) -> Self {
        self.directive("font-src", sources)
    }

    /// Sets the `frame-ancestors` directive (controls who may embed this site in a frame).
    pub fn frame_ancestors(self, sources: &[&str]) -> Self {
        self.directive("frame-ancestors", sources)
    }

    /// Sets the `form-action` directive (restricts where `<form>` submissions may target).
    pub fn form_action(self, sources: &[&str]) -> Self {
        self.directive("form-action", sources)
    }

    /// Sets the `object-src` directive (controls `<object>`/`<embed>`/`<applet>`).
    pub fn object_src(self, sources: &[&str]) -> Self {
        self.directive("object-src", sources)
    }

    /// Adds the `upgrade-insecure-requests` directive (no source list — it's a bare flag).
    pub fn upgrade_insecure_requests(mut self) -> Self {
        self.upgrade_insecure_requests = true;
        self
    }

    /// Sends the policy as `Content-Security-Policy-Report-Only` instead of enforcing it —
    /// useful for testing a policy's real-world impact before switching it on.
    pub fn report_only(mut self, yes: bool) -> Self {
        self.report_only = yes;
        self
    }

    /// Enables per-request 16-byte cryptographic nonce generation (`CspNonce`),
    /// adding `'nonce-...'` to `script-src` and `style-src` on each request.
    pub fn with_nonce(mut self) -> Self {
        self.use_nonce = true;
        self
    }

    fn header_value(&self) -> String {
        self.header_value_with_nonce(None)
    }

    fn header_value_with_nonce(&self, nonce: Option<&str>) -> String {
        let mut directives = self.directives.clone();
        if let Some(n) = nonce {
            let nonce_src = format!("'nonce-{n}'");
            for dir in ["script-src", "style-src"] {
                if let Some((_, sources)) = directives.iter_mut().find(|(k, _)| *k == dir) {
                    sources.push(nonce_src.clone());
                } else {
                    // Without its own directive the browser falls back to `default-src`;
                    // adding a nonce-only `script-src` would silently drop those sources.
                    let mut sources = directives
                        .iter()
                        .find(|(k, _)| *k == "default-src")
                        .map(|(_, s)| s.clone())
                        .unwrap_or_default();
                    sources.push(nonce_src.clone());
                    directives.push((dir, sources));
                }
            }
        }
        let mut parts: Vec<String> = directives
            .iter()
            .map(|(name, sources)| format!("{} {}", name, sources.join(" ")))
            .collect();
        if self.upgrade_insecure_requests {
            parts.push("upgrade-insecure-requests".to_string());
        }
        parts.join("; ")
    }

    /// Finalizes the builder into a [`CspLayer`].
    pub fn build(self) -> CspLayer {
        let header_name = if self.report_only {
            "content-security-policy-report-only"
        } else {
            "content-security-policy"
        };
        let static_value = self.header_value();
        CspLayer {
            header_name,
            header_value: static_value,
            builder: self,
        }
    }
}

/// `Content-Security-Policy` header middleware. Built via [`CspBuilder`].
#[derive(Clone)]
pub struct CspLayer {
    header_name: &'static str,
    header_value: String,
    builder: CspBuilder,
}

impl CspLayer {
    /// Enables per-request 16-byte cryptographic nonce generation (`CspNonce`),
    /// adding `'nonce-...'` to `script-src` and `style-src` on each request.
    pub fn with_nonce(mut self) -> Self {
        self.builder.use_nonce = true;
        self
    }
}

impl<S> Layer<S> for CspLayer {
    type Service = CspService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        CspService {
            inner,
            header_name: self.header_name,
            header_value: self.header_value.clone(),
            builder: self.builder.clone(),
        }
    }
}

/// Tower service applying `Content-Security-Policy` headers and optional per-request nonces.
#[derive(Clone)]
pub struct CspService<S> {
    inner: S,
    header_name: &'static str,
    header_value: String,
    builder: CspBuilder,
}

fn generate_csp_nonce() -> String {
    use base64::Engine as _;
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

impl<S, ReqBody> Service<hyper::Request<ReqBody>> for CspService<S>
where
    S: Service<
            hyper::Request<ReqBody>,
            Response = hyper::Response<Full<Bytes>>,
            Error = Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    ReqBody: Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: hyper::Request<ReqBody>) -> Self::Future {
        let mut inner = self.inner.clone();
        let header_name = self.header_name;
        let static_val = self.header_value.clone();
        let builder = self.builder.clone();

        let nonce = if builder.use_nonce {
            let n = generate_csp_nonce();
            req.extensions_mut().insert(CspNonce(n.clone()));
            Some(n)
        } else {
            None
        };

        Box::pin(async move {
            let mut resp = inner.call(req).await?;
            let value_str = match &nonce {
                Some(n) => builder.header_value_with_nonce(Some(n)),
                None => static_val,
            };
            let header_val = hyper::http::HeaderValue::from_str(&value_str)
                .unwrap_or_else(|_| hyper::http::HeaderValue::from_static("default-src 'self'"));
            resp.headers_mut().insert(
                hyper::http::HeaderName::from_static(header_name),
                header_val,
            );

            if let Some(n) = nonce {
                let is_html = resp
                    .headers()
                    .get(hyper::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ct| ct.contains("text/html"));
                if is_html {
                    use http_body_util::BodyExt;
                    let (mut parts, body) = resp.into_parts();
                    let bytes = match body.collect().await {
                        Ok(collected) => collected.to_bytes(),
                        Err(never) => match never {},
                    };
                    if let Ok(html) = std::str::from_utf8(&bytes) {
                        if html.contains("<script id=\"__djangors_livereload\">") {
                            let patched = html.replace(
                                "<script id=\"__djangors_livereload\">",
                                &format!("<script nonce=\"{n}\" id=\"__djangors_livereload\">"),
                            );
                            parts.headers.remove(hyper::header::CONTENT_LENGTH);
                            return Ok(hyper::Response::from_parts(
                                parts,
                                Full::new(Bytes::from(patched)),
                            ));
                        }
                    }
                    return Ok(hyper::Response::from_parts(parts, Full::new(bytes)));
                }
            }

            Ok(resp)
        })
    }
}

/// Normalizes request paths by trimming trailing slashes.
/// Roughly equivalent to Django's `CommonMiddleware` trailing-slash behavior.
pub fn normalize_path_layer() -> tower_http::normalize_path::NormalizePathLayer {
    tower_http::normalize_path::NormalizePathLayer::trim_trailing_slash()
}

/// Compresses response bodies using gzip and brotli encoding.
pub fn compression_layer() -> tower_http::compression::CompressionLayer {
    tower_http::compression::CompressionLayer::new()
}

/// Sets and propagates the `X-Request-ID` header on every request/response using a
/// UUID generator. Roughly equivalent to how Django's `CommonMiddleware` or system
/// request-id middleware works.
#[derive(Clone)]
pub struct RequestIdLayer;

impl<S> Layer<S> for RequestIdLayer
where
    S: Service<
            hyper::Request<Incoming>,
            Response = hyper::Response<Full<Bytes>>,
            Error = Infallible,
        > + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
{
    type Service = tower_http::request_id::SetRequestId<
        tower_http::request_id::PropagateRequestId<S>,
        tower_http::request_id::MakeRequestUuid,
    >;

    fn layer(&self, inner: S) -> Self::Service {
        let header = hyper::http::HeaderName::from_static("x-request-id");
        tower_http::request_id::SetRequestIdLayer::new(
            header.clone(),
            tower_http::request_id::MakeRequestUuid,
        )
        .layer(tower_http::request_id::PropagateRequestIdLayer::new(header).layer(inner))
    }
}

/// Returns a [`RequestIdLayer`].
pub fn request_id_layer() -> RequestIdLayer {
    RequestIdLayer
}

/// Extension containing a per-request BREACH-masked CSRF token.
///
/// [`CsrfLayer`] populates this extension on every request with a freshly masked
/// token produced by [`mask_csrf_token`] so HTML forms can embed it without exposing
/// the raw `csrftoken` cookie secret across compressed responses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsrfToken(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CsrfPendingFormCheck(pub String);

/// CSRF protection middleware implementing a BREACH-hardened double-submit cookie scheme.
///
/// On every request, [`CsrfLayer`] reads the `csrftoken` cookie secret (or generates a new
/// 32-byte random hex secret) and attaches a freshly XOR-masked token in the [`CsrfToken`]
/// request extension via [`mask_csrf_token`].
///
/// On an unsafe-method request (`POST`/`PUT`/`PATCH`/`DELETE`), this layer first checks the
/// custom HTTP header (default: `X-CSRFToken`) against the cookie secret using
/// [`verify_csrf_token`], which accepts both per-request masked tokens and (for
/// backwards-compatible client-side JS reading `document.cookie`) the unmasked cookie secret.
/// If the header is missing or doesn't match, the request is **not** rejected
/// immediately — instead a pending-check marker is attached and the request falls through to the
/// framework's own request dispatch, which (for `application/x-www-form-urlencoded` bodies) checks
/// a `csrfmiddlewaretoken` form field against the same secret before allowing the request
/// through. This means both JavaScript-set-header submissions and classic HTML `<form>`
/// submissions (with a hidden `csrfmiddlewaretoken` input) are protected.
#[derive(Clone)]
pub struct CsrfLayer {
    cookie_name: String,
    header_name: String,
    secure: bool,
}

impl CsrfLayer {
    /// Creates a new `CsrfLayer` with default settings:
    /// - Cookie name: `csrftoken`
    /// - Header name: `x-csrftoken`
    pub fn new() -> Self {
        Self {
            cookie_name: "csrftoken".to_string(),
            header_name: "x-csrftoken".to_string(),
            secure: false,
        }
    }

    /// Sets a custom cookie name.
    pub fn with_cookie_name(mut self, name: String) -> Self {
        self.cookie_name = name;
        self
    }

    /// Sets a custom header name.
    pub fn with_header_name(mut self, name: String) -> Self {
        self.header_name = name;
        self
    }

    /// Sets the Secure attribute on the cookie.
    pub fn with_secure(mut self, secure: bool) -> Self {
        self.secure = secure;
        self
    }
}

impl Default for CsrfLayer {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns a default [`CsrfLayer`].
pub fn csrf_layer() -> CsrfLayer {
    CsrfLayer::new()
}

impl<S> Layer<S> for CsrfLayer {
    type Service = CsrfService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        CsrfService {
            inner,
            cookie_name: self.cookie_name.clone(),
            header_name: self.header_name.clone(),
            secure: self.secure,
        }
    }
}

/// Service middleware handling CSRF token validation, per-request masking, and cookie setting.
#[derive(Clone)]
pub struct CsrfService<S> {
    inner: S,
    cookie_name: String,
    header_name: String,
    secure: bool,
}

const MAX_CSRF_SECRET_LEN: usize = 256;

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = decode_hex_nibble(pair[0])?;
        let lo = decode_hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn decode_hex_32(s: &str) -> Option<[u8; 32]> {
    let bytes = s.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = decode_hex_nibble(pair[0])?;
        let lo = decode_hex_nibble(pair[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn decode_hex_64(s: &str) -> Option<[u8; 64]> {
    let bytes = s.as_bytes();
    if bytes.len() != 128 {
        return None;
    }
    let mut out = [0u8; 64];
    for (i, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = decode_hex_nibble(pair[0])?;
        let lo = decode_hex_nibble(pair[1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        write!(&mut s, "{:02x}", b).unwrap();
    }
    s
}

fn extract_cookie(headers: &hyper::HeaderMap, cookie_name: &str) -> Option<String> {
    for cookie_header in headers.get_all(hyper::header::COOKIE) {
        let cookie_str = cookie_header.to_str().ok()?;
        for cookie in cookie_str.split(';') {
            let mut parts = cookie.trim().splitn(2, '=');
            let name = parts.next()?;
            if name == cookie_name {
                let val = parts.next()?;
                return Some(val.to_string());
            }
        }
    }
    None
}

fn generate_csrf_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    encode_hex(&bytes)
}

/// Masks a CSRF cookie secret with a fresh per-request random one-time pad to defend against BREACH.
///
/// For the standard 64-character hex secret generated by [`CsrfLayer`], this generates a random
/// 32-byte `mask`, XORs it with the 32-byte secret, and returns the 128-character lowercase hex
/// encoding of `mask || (secret ^ mask)`. For non-standard secrets (such as custom test cookies),
/// it applies the same `mask || (bytes ^ mask)` construction over the secret's raw UTF-8 bytes.
pub fn mask_csrf_token(secret: &str) -> String {
    use rand::RngCore;
    if let Some(secret_bytes) = decode_hex_32(secret) {
        let mut mask = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut mask);
        let mut out = [0u8; 64];
        out[..32].copy_from_slice(&mask);
        for i in 0..32 {
            out[32 + i] = secret_bytes[i] ^ mask[i];
        }
        return encode_hex(&out);
    }

    let bytes = secret.as_bytes();
    if bytes.is_empty() {
        return String::new();
    }
    let mut mask = vec![0u8; bytes.len()];
    rand::thread_rng().fill_bytes(&mut mask);
    let mut out = Vec::with_capacity(bytes.len() * 2);
    out.extend_from_slice(&mask);
    for (b, m) in bytes.iter().zip(mask.iter()) {
        out.push(b ^ m);
    }
    encode_hex(&out)
}

/// Verifies a submitted CSRF token (masked or unmasked) against the `csrftoken` cookie secret
/// in constant time.
///
/// Accepts both per-request masked tokens produced by [`mask_csrf_token`] and raw unmasked
/// cookie secrets (for backwards-compatible client-side JS reading `document.cookie`).
pub fn verify_csrf_token(submitted: &str, secret: &str) -> bool {
    if submitted.is_empty() || secret.is_empty() {
        return false;
    }

    if let Some(secret_bytes) = decode_hex_32(secret) {
        if let Some(submitted_bytes) = decode_hex_64(submitted) {
            let mut unmasked = [0u8; 32];
            for i in 0..32 {
                unmasked[i] = submitted_bytes[i + 32] ^ submitted_bytes[i];
            }
            if constant_time_eq(&unmasked, &secret_bytes) {
                return true;
            }
        }
    } else if secret.len() <= MAX_CSRF_SECRET_LEN {
        let n = secret.len();
        if submitted.len() == n.saturating_mul(4) {
            if let Some(submitted_bytes) = decode_hex(submitted) {
                let unmasked: Vec<u8> = (0..n)
                    .map(|i| submitted_bytes[i + n] ^ submitted_bytes[i])
                    .collect();
                if constant_time_eq(&unmasked, secret.as_bytes()) {
                    return true;
                }
            }
        }
    }

    constant_time_eq(submitted.as_bytes(), secret.as_bytes())
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

impl<S, B> Service<hyper::Request<B>> for CsrfService<S>
where
    S: Service<hyper::Request<B>, Response = hyper::Response<Full<Bytes>>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: hyper::Request<B>) -> Self::Future {
        let mut inner = self.inner.clone();
        let cookie_name = self.cookie_name.clone();
        let header_name = self.header_name.clone();
        let secure = self.secure;

        let cookie_val = extract_cookie(req.headers(), &cookie_name);
        let mut new_token_generated = false;
        let secret_value = match cookie_val {
            Some(val) if !val.is_empty() && val.len() <= MAX_CSRF_SECRET_LEN => val,
            _ => {
                new_token_generated = true;
                generate_csrf_token()
            }
        };

        let method = req.method();
        let is_unsafe = method == hyper::Method::POST
            || method == hyper::Method::PUT
            || method == hyper::Method::PATCH
            || method == hyper::Method::DELETE;

        if is_unsafe {
            let mut is_valid = false;
            if let Some(header_val) = req.headers().get(&header_name) {
                if header_val
                    .to_str()
                    .ok()
                    .is_some_and(|h| verify_csrf_token(h, &secret_value))
                {
                    is_valid = true;
                }
            }
            if !is_valid {
                req.extensions_mut()
                    .insert(CsrfPendingFormCheck(secret_value.clone()));
            }
        }

        req.extensions_mut()
            .insert(CsrfToken(mask_csrf_token(&secret_value)));

        Box::pin(async move {
            let mut resp = inner.call(req).await?;

            if new_token_generated {
                // Deliberately not setting HttpOnly (unlike the session cookie):
                // the token must be readable by client-side JS to populate
                // the X-CSRFToken header on AJAX requests, matching Django's
                // own default behavior.
                let mut set_cookie_val = format!(
                    "{}={}; Path=/; SameSite=Lax; Max-Age=31536000",
                    cookie_name, secret_value
                );
                if secure {
                    set_cookie_val.push_str("; Secure");
                }
                if let Ok(hdr_val) = hyper::header::HeaderValue::from_str(&set_cookie_val) {
                    resp.headers_mut()
                        .append(hyper::header::SET_COOKIE, hdr_val);
                }
            }

            Ok(resp)
        })
    }
}

/// Host header validation middleware.
/// Checks the incoming request's `Host` header (or URI authority if absent) against an allowed list of hosts.
#[derive(Clone)]
pub struct HostValidationLayer {
    allowed_hosts: Vec<String>,
}

impl HostValidationLayer {
    /// Creates a new `HostValidationLayer` with the given allowed hosts.
    /// Hosts are lowercased at construction time.
    pub fn new(allowed_hosts: Vec<String>) -> Self {
        let allowed_hosts = allowed_hosts
            .into_iter()
            .map(|h| h.to_lowercase())
            .collect();
        Self { allowed_hosts }
    }
}

impl<S> Layer<S> for HostValidationLayer {
    type Service = HostValidationService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        HostValidationService {
            inner,
            allowed_hosts: self.allowed_hosts.clone(),
        }
    }
}

/// Service for `HostValidationLayer`.
#[derive(Clone)]
pub struct HostValidationService<S> {
    inner: S,
    allowed_hosts: Vec<String>,
}

impl<S, B> Service<hyper::Request<B>> for HostValidationService<S>
where
    S: Service<hyper::Request<B>, Response = hyper::Response<Full<Bytes>>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: hyper::Request<B>) -> Self::Future {
        let mut inner = self.inner.clone();
        let allowed_hosts = self.allowed_hosts.clone();

        let host_str = match req.headers().get(hyper::header::HOST) {
            Some(hdr) => hdr.to_str().ok(),
            None => req.uri().authority().map(|a| a.as_str()),
        };

        // If allowed_hosts is empty, unrestricted (always valid)
        let is_valid = if allowed_hosts.is_empty() {
            true
        } else if let Some(h) = host_str {
            // Strip trailing port if present
            let host_without_port = if h.starts_with('[') {
                if let Some(close_bracket_idx) = h.find(']') {
                    &h[..=close_bracket_idx]
                } else {
                    h
                }
            } else {
                h.split(':').next().unwrap_or(h)
            };
            let host_lower = host_without_port.to_lowercase();
            allowed_hosts.iter().any(|allowed| allowed == &host_lower)
        } else {
            false
        };

        if !is_valid {
            let response = hyper::Response::builder()
                .status(400)
                .body(Full::new(Bytes::from("400 Bad Request: Disallowed Host")))
                .unwrap();
            return Box::pin(async move { Ok(response) });
        }

        Box::pin(async move {
            let resp = inner.call(req).await?;
            Ok(resp)
        })
    }
}

/// Configuration for [`cors_layer`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CorsConfig {
    /// Allowed origin strings (e.g. `"https://app.example.com"` or `"*"`).
    pub allowed_origins: Vec<String>,
    /// Allowed HTTP methods for cross-origin requests.
    pub allowed_methods: Vec<hyper::http::Method>,
    /// Allowed request header names (lowercased).
    pub allowed_headers: Vec<String>,
    /// Response headers exposed to browser JavaScript.
    pub expose_headers: Vec<String>,
    /// Whether `Access-Control-Allow-Credentials: true` is sent.
    pub allow_credentials: bool,
    /// Preflight cache duration (`Access-Control-Max-Age`).
    pub max_age: Option<std::time::Duration>,
}

impl Default for CorsConfig {
    fn default() -> Self {
        Self {
            allowed_origins: Vec::new(),
            allowed_methods: vec![
                hyper::http::Method::GET,
                hyper::http::Method::POST,
                hyper::http::Method::PUT,
                hyper::http::Method::PATCH,
                hyper::http::Method::DELETE,
                hyper::http::Method::OPTIONS,
            ],
            allowed_headers: vec![
                "content-type".to_string(),
                "authorization".to_string(),
                "x-api-key".to_string(),
                "x-csrftoken".to_string(),
                "idempotency-key".to_string(),
            ],
            expose_headers: Vec::new(),
            allow_credentials: false,
            max_age: Some(std::time::Duration::from_secs(3600)),
        }
    }
}

impl CorsConfig {
    /// Creates a [`CorsConfig`] with framework defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`CorsConfig`] with framework defaults and the origins from
    /// [`DjangorsSettings::cors_allowed_origins`](crate::settings::DjangorsSettings)
    /// (`cors_allowed_origins` in `djangors.toml` or `DJANGORS_CORS_ALLOWED_ORIGINS`).
    pub fn from_settings(settings: &crate::settings::DjangorsSettings) -> Self {
        Self::default().allowed_origins(settings.cors_allowed_origins.iter().cloned())
    }

    /// Sets the allowed origins (exact origin URLs or `"*"`).
    pub fn allowed_origins(mut self, origins: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.allowed_origins = origins.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the allowed HTTP methods.
    pub fn allowed_methods(
        mut self,
        methods: impl IntoIterator<Item = hyper::http::Method>,
    ) -> Self {
        self.allowed_methods = methods.into_iter().collect();
        self
    }

    /// Sets the allowed request headers.
    pub fn allowed_headers(mut self, headers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.allowed_headers = headers.into_iter().map(Into::into).collect();
        self
    }

    /// Sets the response headers exposed to browser clients.
    pub fn expose_headers(mut self, headers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.expose_headers = headers.into_iter().map(Into::into).collect();
        self
    }

    /// Sets whether credentials (cookies, authorization headers) are allowed.
    pub fn allow_credentials(mut self, allow: bool) -> Self {
        self.allow_credentials = allow;
        self
    }

    /// Sets the preflight `Access-Control-Max-Age` duration.
    pub fn max_age(mut self, max_age: Option<std::time::Duration>) -> Self {
        self.max_age = max_age;
        self
    }
}

/// Builds a [`tower_http::cors::CorsLayer`] from a [`CorsConfig`].
///
/// Rejects `"*"` in `allowed_origins` when `allow_credentials` is `true`
/// (browsers reject wildcard origins with credentials), and rejects malformed
/// origin or header strings.
pub fn cors_layer(
    config: &CorsConfig,
) -> Result<tower_http::cors::CorsLayer, crate::error::DjangorsError> {
    let has_wildcard = config.allowed_origins.iter().any(|o| o.trim() == "*");
    if has_wildcard && config.allow_credentials {
        return Err(crate::error::DjangorsError::Internal(
            "CORS configuration error: allow_credentials cannot be true when allowed_origins contains '*'".to_string(),
        ));
    }

    let mut layer = tower_http::cors::CorsLayer::new()
        .allow_methods(config.allowed_methods.clone())
        .allow_credentials(config.allow_credentials);

    if has_wildcard {
        layer = layer.allow_origin(tower_http::cors::Any);
    } else if !config.allowed_origins.is_empty() {
        let mut origins = Vec::with_capacity(config.allowed_origins.len());
        for origin in &config.allowed_origins {
            let trimmed = origin.trim();
            // An origin is `scheme://host[:port]` with nothing after it. Browsers send it
            // exactly like that, so `https://app.example.com/` would never match.
            let host_part = trimmed.split_once("://").map_or("", |(_, rest)| rest);
            let valid_uri = !host_part.is_empty()
                && !host_part.contains(['/', '?', '#'])
                && trimmed
                    .parse::<hyper::Uri>()
                    .ok()
                    .is_some_and(|uri| uri.scheme().is_some() && uri.authority().is_some());
            if !valid_uri {
                return Err(crate::error::DjangorsError::Internal(format!(
                    "CORS configuration error: invalid origin '{origin}'"
                )));
            }
            let header_val = hyper::http::HeaderValue::from_str(trimmed).map_err(|e| {
                crate::error::DjangorsError::Internal(format!(
                    "CORS configuration error: invalid origin '{origin}': {e}"
                ))
            })?;
            origins.push(header_val);
        }
        layer = layer.allow_origin(tower_http::cors::AllowOrigin::list(origins));
    }

    if !config.allowed_headers.is_empty() {
        let mut headers = Vec::with_capacity(config.allowed_headers.len());
        for h in &config.allowed_headers {
            let name = hyper::http::HeaderName::from_bytes(h.trim().as_bytes()).map_err(|e| {
                crate::error::DjangorsError::Internal(format!(
                    "CORS configuration error: invalid allowed header '{h}': {e}"
                ))
            })?;
            headers.push(name);
        }
        layer = layer.allow_headers(headers);
    }

    if !config.expose_headers.is_empty() {
        let mut headers = Vec::with_capacity(config.expose_headers.len());
        for h in &config.expose_headers {
            let name = hyper::http::HeaderName::from_bytes(h.trim().as_bytes()).map_err(|e| {
                crate::error::DjangorsError::Internal(format!(
                    "CORS configuration error: invalid expose header '{h}': {e}"
                ))
            })?;
            headers.push(name);
        }
        layer = layer.expose_headers(headers);
    }

    if let Some(max_age) = config.max_age {
        layer = layer.max_age(max_age);
    }

    Ok(layer)
}

/// Conditional GET middleware (`ETag` / `If-None-Match` / `If-Modified-Since` -> `304 Not Modified`).
///
/// Mirrors Django's `ConditionalGetMiddleware`:
/// - On `GET` and `HEAD` responses with status `200 OK`, computes a SHA-256 `ETag`
///   if one is not already set on the response.
/// - If the request's `If-None-Match` matches the response `ETag` (using RFC 9110 weak comparison),
///   returns `304 Not Modified` with an empty body.
/// - Otherwise, if `If-None-Match` is absent and both `If-Modified-Since` and `Last-Modified`
///   are present and equal, returns `304 Not Modified` with an empty body.
#[derive(Clone, Default)]
pub struct ConditionalGetLayer {
    weak_etag: bool,
}

impl ConditionalGetLayer {
    /// Creates a new [`ConditionalGetLayer`] emitting strong ETags (`"<sha256>"`).
    pub fn new() -> Self {
        Self { weak_etag: false }
    }

    /// Configures whether generated ETags are weak (`W/"<sha256>"`).
    pub fn weak(mut self, weak: bool) -> Self {
        self.weak_etag = weak;
        self
    }
}

/// Returns a [`ConditionalGetLayer`] with default settings.
pub fn conditional_get_layer() -> ConditionalGetLayer {
    ConditionalGetLayer::new()
}

impl<S> Layer<S> for ConditionalGetLayer {
    type Service = ConditionalGetService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ConditionalGetService {
            inner,
            weak_etag: self.weak_etag,
        }
    }
}

/// Service for [`ConditionalGetLayer`].
#[derive(Clone)]
pub struct ConditionalGetService<S> {
    inner: S,
    weak_etag: bool,
}

fn strip_weak_prefix(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix("W/")
        .or_else(|| trimmed.strip_prefix("w/"))
        .unwrap_or(trimmed)
}

fn etag_matches(if_none_match: &str, response_etag: &str) -> bool {
    let trimmed = if_none_match.trim();
    if trimmed == "*" {
        return true;
    }
    let target = strip_weak_prefix(response_etag);
    trimmed
        .split(',')
        .map(strip_weak_prefix)
        .any(|candidate| candidate == target)
}

impl<S, B> Service<hyper::Request<B>> for ConditionalGetService<S>
where
    S: Service<hyper::Request<B>, Response = hyper::Response<Full<Bytes>>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: hyper::Request<B>) -> Self::Future {
        let mut inner = self.inner.clone();
        let weak_etag = self.weak_etag;

        let is_get_or_head =
            req.method() == hyper::Method::GET || req.method() == hyper::Method::HEAD;
        let if_none_match = req
            .headers()
            .get(hyper::header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let if_modified_since = req
            .headers()
            .get(hyper::header::IF_MODIFIED_SINCE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);

        Box::pin(async move {
            let mut resp = inner.call(req).await?;

            if !is_get_or_head || resp.status() != hyper::StatusCode::OK {
                return Ok(resp);
            }

            let etag = if let Some(existing) = resp
                .headers()
                .get(hyper::header::ETAG)
                .and_then(|v| v.to_str().ok())
            {
                existing.to_owned()
            } else {
                use http_body_util::BodyExt;
                use sha2::{Digest, Sha256};

                let (parts, body) = resp.into_parts();
                let bytes = body
                    .collect()
                    .await
                    .map(|c| c.to_bytes())
                    .unwrap_or_default();
                let digest = Sha256::digest(&bytes);
                let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                let computed = if weak_etag {
                    format!("W/\"{hex}\"")
                } else {
                    format!("\"{hex}\"")
                };
                resp = hyper::Response::from_parts(parts, Full::new(bytes));
                if let Ok(val) = hyper::header::HeaderValue::from_str(&computed) {
                    resp.headers_mut().insert(hyper::header::ETAG, val);
                }
                computed
            };

            let not_modified = if let Some(inm) = if_none_match.as_deref() {
                etag_matches(inm, &etag)
            } else if let (Some(ims), Some(lm)) = (
                if_modified_since.as_deref(),
                resp.headers()
                    .get(hyper::header::LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok()),
            ) {
                ims.trim() == lm.trim()
            } else {
                false
            };

            if not_modified {
                let mut not_mod = hyper::Response::new(Full::new(Bytes::new()));
                *not_mod.status_mut() = hyper::StatusCode::NOT_MODIFIED;
                for header_name in [
                    hyper::header::ETAG,
                    hyper::header::CACHE_CONTROL,
                    hyper::header::EXPIRES,
                    hyper::header::DATE,
                    hyper::header::LOCATION,
                    hyper::header::VARY,
                    hyper::header::LAST_MODIFIED,
                ] {
                    if let Some(val) = resp.headers().get(&header_name) {
                        not_mod.headers_mut().insert(header_name, val.clone());
                    }
                }
                return Ok(not_mod);
            }

            Ok(resp)
        })
    }
}

type AuthCheckFn =
    std::sync::Arc<dyn Fn(&hyper::http::HeaderMap, &hyper::http::Extensions) -> bool + Send + Sync>;

/// Django 5.1-style `LoginRequiredMiddleware` as a Tower [`Layer`].
///
/// Redirects unauthenticated requests to `{login_url}?next={encoded_path}` unless
/// the path matches `login_url`, an explicit [`exempt_path`](Self::exempt_path),
/// or an [`exempt_prefix`](Self::exempt_prefix).
///
/// By default, authentication is checked by looking for a non-empty `sessionid`
/// cookie (customizable via [`session_cookie_name`](Self::session_cookie_name) or
/// replaced completely with [`with_auth_check`](Self::with_auth_check)).
#[derive(Clone)]
pub struct LoginRequiredLayer {
    login_url: String,
    exempt_paths: Vec<String>,
    exempt_prefixes: Vec<String>,
    session_cookie_name: String,
    auth_check: Option<AuthCheckFn>,
}

impl LoginRequiredLayer {
    /// Creates a new [`LoginRequiredLayer`] redirecting unauthenticated requests to `login_url`.
    pub fn new(login_url: impl Into<String>) -> Self {
        Self {
            login_url: login_url.into(),
            exempt_paths: Vec::new(),
            exempt_prefixes: Vec::new(),
            session_cookie_name: "sessionid".to_string(),
            auth_check: None,
        }
    }

    /// Exempts an exact request path from authentication (e.g. `"/healthz"`).
    pub fn exempt_path(mut self, path: impl Into<String>) -> Self {
        self.exempt_paths.push(path.into());
        self
    }

    /// Exempts any request path starting with `prefix` (e.g. `"/static/"`).
    pub fn exempt_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.exempt_prefixes.push(prefix.into());
        self
    }

    /// Overrides the default session cookie name checked for authentication (default `"sessionid"`).
    pub fn session_cookie_name(mut self, name: impl Into<String>) -> Self {
        self.session_cookie_name = name.into();
        self
    }

    /// Replaces the default cookie check with a custom authentication predicate inspecting
    /// request headers and extensions.
    pub fn with_auth_check<F>(mut self, check: F) -> Self
    where
        F: Fn(&hyper::http::HeaderMap, &hyper::http::Extensions) -> bool + Send + Sync + 'static,
    {
        self.auth_check = Some(std::sync::Arc::new(check));
        self
    }
}

/// Returns a [`LoginRequiredLayer`] redirecting unauthenticated requests to `login_url`.
pub fn login_required_layer(login_url: impl Into<String>) -> LoginRequiredLayer {
    LoginRequiredLayer::new(login_url)
}

impl<S> Layer<S> for LoginRequiredLayer {
    type Service = LoginRequiredService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        LoginRequiredService {
            inner,
            login_url: self.login_url.clone(),
            exempt_paths: self.exempt_paths.clone(),
            exempt_prefixes: self.exempt_prefixes.clone(),
            session_cookie_name: self.session_cookie_name.clone(),
            auth_check: self.auth_check.clone(),
        }
    }
}

/// Service for [`LoginRequiredLayer`].
#[derive(Clone)]
pub struct LoginRequiredService<S> {
    inner: S,
    login_url: String,
    exempt_paths: Vec<String>,
    exempt_prefixes: Vec<String>,
    session_cookie_name: String,
    auth_check: Option<AuthCheckFn>,
}

impl<S, B> Service<hyper::Request<B>> for LoginRequiredService<S>
where
    S: Service<hyper::Request<B>, Response = hyper::Response<Full<Bytes>>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
    B: Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: hyper::Request<B>) -> Self::Future {
        let mut inner = self.inner.clone();
        let path = req.uri().path();

        let is_exempt = path == self.login_url
            || self.exempt_paths.iter().any(|p| p == path)
            || self.exempt_prefixes.iter().any(|p| path.starts_with(p));

        if !is_exempt {
            let authenticated = match &self.auth_check {
                Some(check) => check(req.headers(), req.extensions()),
                None => extract_cookie(req.headers(), &self.session_cookie_name)
                    .is_some_and(|v| !v.is_empty()),
            };

            if !authenticated {
                let next_target = req
                    .uri()
                    .path_and_query()
                    .map(|pq| pq.as_str())
                    .unwrap_or(path);
                let encoded_next = percent_encoding::utf8_percent_encode(
                    next_target,
                    percent_encoding::NON_ALPHANUMERIC,
                )
                .to_string();
                let sep = if self.login_url.contains('?') {
                    '&'
                } else {
                    '?'
                };
                let location = format!("{}{sep}next={encoded_next}", self.login_url);
                let response = hyper::Response::builder()
                    .status(hyper::StatusCode::FOUND)
                    .header(hyper::header::LOCATION, location)
                    .body(Full::new(Bytes::new()))
                    .unwrap();
                return Box::pin(async move { Ok(response) });
            }
        }

        Box::pin(async move { inner.call(req).await })
    }
}

#[cfg(test)]
#[path = "middleware_tests.rs"]
mod tests;
