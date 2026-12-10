use super::*;

use bytes::Bytes;
use hyper::http::{Method, StatusCode};
use tower::Service;
use tower::ServiceExt;

use crate::error::DjangorsError;
use crate::path_params::PathParams;
use crate::request::Request;
use crate::response::Response;

async fn hello_handler(_req: Request, _params: PathParams) -> Result<Response, DjangorsError> {
    Ok(Response::text(StatusCode::OK, "hello from tower"))
}

#[tokio::test]
async fn service_oneshot_direct() {
    let router = Router::new().get("/hello", hello_handler);

    let hyper_req = hyper::Request::builder()
        .method(Method::GET)
        .uri("/hello")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();

    let resp = router.oneshot(hyper_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let body = String::from_utf8(
        http_body_util::BodyExt::collect(resp.into_body())
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert_eq!(body, "hello from tower");
}

#[tokio::test]
async fn service_with_tower_middleware() {
    use crate::middleware::logging_layer;
    use tower::service_fn;
    use tower::ServiceBuilder;

    let router = Router::new().get("/hello", hello_handler);

    let svc_fn = service_fn(move |req: hyper::Request<http_body_util::Full<Bytes>>| {
        let router = router.clone();
        async move { Ok::<_, Infallible>(router.dispatch(req).await) }
    });

    let mut svc = ServiceBuilder::new().layer(logging_layer()).service(svc_fn);

    let hyper_req = hyper::Request::builder()
        .method(Method::GET)
        .uri("/hello")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();

    let resp = svc.ready().await.unwrap().call(hyper_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let body = String::from_utf8(
        http_body_util::BodyExt::collect(resp.into_body())
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert_eq!(body, "hello from tower");
}

#[tokio::test]
async fn service_not_found() {
    let router = Router::new().get("/hello", hello_handler);

    let hyper_req = hyper::Request::builder()
        .method(Method::GET)
        .uri("/nonexistent")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();

    let resp = router.oneshot(hyper_req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn middleware_stack_chains_multiple_layers() {
    use crate::middleware::{request_id_layer, security_headers_layer};
    use hyper::body::Incoming;

    let router = Router::new().get("/hello", hello_handler);
    let stack = MiddlewareStack::new(router, true)
        .layer(security_headers_layer())
        .layer(request_id_layer());

    // Verify MiddlewareStack implements tower::Service<hyper::Request<Incoming>> + Clone
    let _cloned = stack.clone();
    fn assert_service_bound<S>(_: &S)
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
    }
    assert_service_bound(&stack);
    assert_service_bound(&stack.into_service());

    // Exercise request dispatch through boxed layers using security_headers_layer.
    let svc = BoxCloneService::new(tower::service_fn(
        move |req: hyper::Request<Full<Bytes>>| {
            let router = Router::new().get("/hello", hello_handler);
            async move { Ok::<_, Infallible>(router.dispatch(req).await) }
        },
    ));
    let mut layered = BoxCloneService::new(security_headers_layer().layer(svc));

    let hyper_req = hyper::Request::builder()
        .method(Method::GET)
        .uri("/hello")
        .body(http_body_util::Full::new(Bytes::new()))
        .unwrap();

    let resp = layered
        .ready()
        .await
        .unwrap()
        .call(hyper_req)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(resp.headers().contains_key("x-content-type-options"));
}
