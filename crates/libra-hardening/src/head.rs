//! Answers a `HEAD` as the `GET` to the same target is answered, without the body.
//!
//! A `HEAD` asks for the status and the headers a `GET` would be answered with (RFC 9110, section
//! 9.3.2). Libra decides much of a `GET`'s answer from its body: a registration a restriction
//! withholds becomes a 404, and an attribute it removes changes the length. A `HEAD` forwarded as
//! itself comes back with no body, so the layers that judge the body have nothing to judge, and the
//! status and headers describe the answer as the broker holds it. A caller could then learn from a
//! `HEAD` what the `GET` withholds, such as that a registration it may not see exists.
//!
//! So no layer below this one meets a `HEAD`. The request continues as a `GET`, every layer below
//! handles it as one, and the body of the answer is dropped here on the way back.

use axum::{
    body::{Body, HttpBody},
    extract::Request,
    http::{HeaderValue, Method, StatusCode, header::CONTENT_LENGTH},
    response::Response,
};
use std::{
    convert::Infallible,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use tower::{Layer, Service, ServiceExt};

/// Layer that sends a `HEAD` on as a `GET` and answers it without the body.
#[derive(Clone, Copy, Default, Debug)]
pub struct HeadAsGetLayer;

impl HeadAsGetLayer {
    /// Creates the layer.
    #[must_use]
    pub const fn new() -> HeadAsGetLayer {
        HeadAsGetLayer
    }
}

impl<S> Layer<S> for HeadAsGetLayer {
    type Service = HeadAsGetService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        HeadAsGetService { inner }
    }
}

/// The service produced by [`HeadAsGetLayer`].
#[derive(Clone, Debug)]
pub struct HeadAsGetService<S> {
    inner: S,
}

impl<S> Service<Request> for HeadAsGetService<S>
where
    S: Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, mut request: Request) -> Self::Future {
        // The future outlives `&mut self`, so it takes its own handle on the inner service.
        let inner = self.inner.clone();

        if request.method() != Method::HEAD {
            return Box::pin(async move { inner.oneshot(request).await });
        }

        *request.method_mut() = Method::GET;

        Box::pin(async move { inner.oneshot(request).await.map(without_body) })
    }
}

/// The answer to a `HEAD`: the status and the headers of the answer to the `GET`, and no body.
///
/// An answer whose body has a known length but no `Content-Length` is given the one the server
/// would have written for the `GET`, so the length of the `GET` is stated either way.
fn without_body(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();

    if states_length(parts.status)
        && !parts.headers.contains_key(CONTENT_LENGTH)
        && let Some(length) = body.size_hint().exact()
    {
        parts.headers.insert(CONTENT_LENGTH, HeaderValue::from(length));
    }

    Response::from_parts(parts, Body::empty())
}

/// Whether an answer with `status` states the length of a body: a `1xx` and a `204` may not, and a
/// `304` describes a body it does not carry (RFC 9110, section 8.6).
fn states_length(status: StatusCode) -> bool {
    !(status.is_informational() || matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header::CONTENT_TYPE;
    use http_body_util::BodyExt;
    use pretty_assertions::assert_eq;
    use std::sync::{Arc, Mutex, PoisonError};

    /// What the inner service saw and what it answers with.
    #[derive(Clone)]
    struct Answer {
        status: StatusCode,
        content_length: Option<&'static str>,
        body: &'static str,
        seen: Arc<Mutex<Vec<Method>>>,
    }

    impl Answer {
        fn new(status: StatusCode, content_length: Option<&'static str>, body: &'static str) -> Self {
            Self {
                status,
                content_length,
                body,
                seen: Arc::default(),
            }
        }

        fn methods_seen(&self) -> Vec<Method> {
            self.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
        }

        async fn send(&self, method: Method) -> Response {
            let answer = self.clone();
            let inner = tower::service_fn(move |request: Request| {
                let answer = answer.clone();
                async move {
                    answer.seen.lock().unwrap_or_else(PoisonError::into_inner).push(request.method().clone());

                    let mut builder = Response::builder().status(answer.status).header(CONTENT_TYPE, "application/json");
                    if let Some(length) = answer.content_length {
                        builder = builder.header(CONTENT_LENGTH, length);
                    }

                    Ok::<_, Infallible>(builder.body(Body::from(answer.body)).unwrap())
                }
            });

            HeadAsGetLayer::new()
                .layer(inner)
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri("/ngsi-ld/v1/csourceRegistrations/urn:r:1")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap_or_else(|never| match never {})
        }
    }

    async fn body_of(response: Response) -> String {
        let bytes = response.into_body().collect().await.map(http_body_util::Collected::to_bytes).unwrap();

        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn a_head_is_sent_on_as_a_get() {
        let answer = Answer::new(StatusCode::OK, None, "{}");

        answer.send(Method::HEAD).await;

        assert_eq!(answer.methods_seen(), vec![Method::GET]);
    }

    #[tokio::test]
    async fn a_head_is_answered_with_the_status_and_headers_of_the_get_without_its_body() {
        // A status decided below from the body, as a withheld registration's 404 is, reaches the
        // caller of a HEAD as it reaches the caller of the GET.
        let answer = Answer::new(StatusCode::NOT_FOUND, Some("21"), r#"{"title":"Not Found"}"#);

        let response = answer.send(Method::HEAD).await;

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers().get(CONTENT_TYPE).unwrap(), "application/json");
        assert_eq!(response.headers().get(CONTENT_LENGTH).unwrap(), "21");
        assert_eq!(body_of(response).await, "");
    }

    #[tokio::test]
    async fn a_head_states_the_length_the_get_would_have_been_sent_with() {
        let response = Answer::new(StatusCode::OK, None, r#"{"id":"urn:r:1"}"#).send(Method::HEAD).await;

        assert_eq!(response.headers().get(CONTENT_LENGTH).unwrap(), "16");
        assert_eq!(body_of(response).await, "");
    }

    #[tokio::test]
    async fn no_length_is_stated_for_an_answer_that_carries_none() {
        for status in [StatusCode::NO_CONTENT, StatusCode::NOT_MODIFIED] {
            let response = Answer::new(status, None, "").send(Method::HEAD).await;

            assert_eq!(response.headers().get(CONTENT_LENGTH), None, "{status}");
        }
    }

    #[tokio::test]
    async fn every_other_method_passes_through_untouched() {
        for method in [Method::GET, Method::OPTIONS, Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            let answer = Answer::new(StatusCode::OK, None, "{}");

            let response = answer.send(method.clone()).await;

            assert_eq!(answer.methods_seen(), vec![method.clone()]);
            assert_eq!(response.headers().get(CONTENT_LENGTH), None, "{method}");
            assert_eq!(body_of(response).await, "{}", "{method}");
        }
    }
}
