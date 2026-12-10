use std::convert::Infallible;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use http_body_util::Full;
use tower::util::BoxCloneService;
use tower::{Layer, Service};

use crate::router::RouterService;
use crate::Router;

/// Type-erased, cheaply cloneable Tower HTTP service used by [`MiddlewareStack`].
pub type BoxedHttpService = BoxCloneService<
    hyper::Request<hyper::body::Incoming>,
    hyper::Response<Full<Bytes>>,
    Infallible,
>;

/// Type-erased middleware builder that keeps user binaries free of deeply nested Tower generics.
///
/// Each `.layer(...)` call erases the wrapped service type immediately into a [`BoxedHttpService`],
/// cutting LLVM monomorphization time when stacking multiple middleware layers while remaining
/// directly passable to [`Djangors::run_service`](crate::Djangors::run_service).
#[derive(Clone)]
pub struct MiddlewareStack {
    inner: BoxedHttpService,
}

impl MiddlewareStack {
    /// Create a new [`MiddlewareStack`] wrapping a [`RouterService`] for `router`.
    pub fn new(router: Router, debug: bool) -> Self {
        Self::from_service(RouterService::new(router, debug))
    }

    /// Create a [`MiddlewareStack`] from any compatible Tower HTTP service.
    pub fn from_service<S>(service: S) -> Self
    where
        S: Service<
                hyper::Request<hyper::body::Incoming>,
                Response = hyper::Response<Full<Bytes>>,
                Error = Infallible,
            > + Clone
            + Send
            + 'static,
        S::Future: Send + 'static,
    {
        Self {
            inner: BoxCloneService::new(service),
        }
    }

    /// Wrap the current service with `layer` and type-erase the resulting service.
    pub fn layer<L>(self, layer: L) -> Self
    where
        L: Layer<BoxedHttpService>,
        L::Service: Service<
                hyper::Request<hyper::body::Incoming>,
                Response = hyper::Response<Full<Bytes>>,
                Error = Infallible,
            > + Clone
            + Send
            + 'static,
        <L::Service as Service<hyper::Request<hyper::body::Incoming>>>::Future: Send + 'static,
    {
        Self {
            inner: BoxCloneService::new(layer.layer(self.inner)),
        }
    }

    /// Unwrap into the underlying [`BoxedHttpService`].
    pub fn into_service(self) -> BoxedHttpService {
        self.inner
    }
}

impl Service<hyper::Request<hyper::body::Incoming>> for MiddlewareStack {
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: hyper::Request<hyper::body::Incoming>) -> Self::Future {
        self.inner.call(req)
    }
}

impl<B> tower::Service<hyper::Request<B>> for Router
where
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: std::fmt::Display + Send + 'static,
{
    type Response = hyper::Response<Full<Bytes>>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: hyper::Request<B>) -> Self::Future {
        let this = self.clone();
        Box::pin(async move { Ok(this.dispatch(req).await) })
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
