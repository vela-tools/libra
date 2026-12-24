//! The Tower layer that pages a restricted query over the results its caller may see.
//!
//! Placement: below authorization and every layer that narrows a request without withholding
//! results, and above the attribute, scope and entity type layers, which withhold them. Each page it
//! reads passes through those three, so it sees a page as they leave it, with the number of results
//! they withheld recorded on it.

use crate::{
    error::PagingError,
    links::{PageLinks, remove_paging_links},
    rows::results_mut,
    window::{Answer, BROKER_PAGE, Page, Window, answer},
};
use axum::{
    body::{Body, Bytes, to_bytes},
    extract::{OriginalUri, Request},
    http::{
        HeaderValue,
        Method,
        Uri,
        header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
        request,
        response,
    },
    response::{IntoResponse, Response},
};
use jstrict::{Array, Value};
use libra_json_body::strict::{parse, print};
use libra_ngsi_ld_operation::{
    operation::{Mode, Operation},
    resource::Resource,
    target::EntityTarget,
};
use libra_ngsi_ld_operation_layer::classified::operation;
use libra_ngsi_ld_query::parameter_name::ParameterName;
use libra_ngsi_ld_query_layer::parsed::{parameters, replace_query};
use libra_ngsi_ld_representation::accept::{GeoJsonAnswer, MediaType};
use libra_policy_engine::decision::Decision;
use libra_response_json::{
    media_type::{geojson_answer, labelled, settle},
    results_count::withhold_count,
    withheld::WithheldResults,
};
use std::{
    convert::Infallible,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use tower::{Layer, Service, ServiceExt};
use tracing::{debug, warn};

/// Pages a query whose results a restriction withholds over the results the caller may see.
#[derive(Debug, Clone, Copy)]
pub struct VisiblePagingLayer {
    max_body_bytes: usize,
}

impl VisiblePagingLayer {
    /// Builds the layer.
    ///
    /// `max_body_bytes` bounds each page of the broker's answer this layer reads, and should be the
    /// limit the payload-limit layer enforces, which the layers below read the same pages under.
    #[must_use]
    pub const fn new(max_body_bytes: usize) -> Self {
        Self { max_body_bytes }
    }
}

impl<S> Layer<S> for VisiblePagingLayer {
    type Service = VisiblePagingService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        VisiblePagingService {
            inner,
            max_body_bytes: self.max_body_bytes,
        }
    }
}

/// The service produced by [`VisiblePagingLayer`].
#[derive(Debug, Clone)]
pub struct VisiblePagingService<S> {
    inner: S,
    max_body_bytes: usize,
}

impl<S> Service<Request> for VisiblePagingService<S>
where
    S: Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = Response;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Response, Infallible>> + Send>>;

    /// Always ready. The inner service's readiness is driven by `oneshot` in [`Self::call`], on
    /// the clone that actually serves each request.
    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: Request) -> Self::Future {
        let inner = self.inner.clone(); // the boxed future outlives `&mut self`
        let max_body_bytes = self.max_body_bytes;

        Box::pin(async move {
            match apply(inner, request, max_body_bytes).await {
                Ok(response) => Ok(response),
                Err(error) => {
                    warn!(error = %error, "paging over the visible results refused the request");

                    Ok(error.to_problem().into_response())
                }
            }
        })
    }
}

/// Pages the request over its visible results when a restriction withholds some, and forwards it
/// untouched otherwise.
async fn apply<S>(inner: S, request: Request, max_body_bytes: usize) -> Result<Response, PagingError>
where
    S: Service<Request, Response = Response, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    let (Some(decision), Ok(operation)) = (request.extensions().get::<Decision>(), operation(request.extensions())) else {
        // Authorization attaches a decision to every request it lets through, and the operation is
        // classified above it, so one without either reached here past both.
        return Err(PagingError::Unresolved);
    };

    if !withholds_results(operation, decision) {
        return Ok(forward(inner, request).await);
    }

    let requested = parameters(request.extensions()).map_err(|_| PagingError::Unresolved)?;

    let Some(page) = Page::requested(requested)? else {
        // `limit=0` asks for no result, so the answer is empty whatever the broker holds. Only its
        // links to other pages could still count the results, so they go.
        let mut response = forward(inner, request).await;
        remove_paging_links(response.headers_mut());

        return Ok(response);
    };

    let (parts, body) = request.into_parts();
    // The context layer above read the body whole and attached it again, so this reads it from
    // memory. Every page carries it.
    let body = to_bytes(body, max_body_bytes).await.map_err(|_| PagingError::Unresolved)?;

    let asked = geojson_answer(&parts.headers);
    let window = Window::of(page);
    let mut found = Found::default();

    for index in 0..window.pages() {
        let response = forward(inner.clone(), page_request(&parts, &body, index * BROKER_PAGE)?).await;

        if !response.status().is_success() {
            // A refusal or a failure of the layers below or of the broker, which every page of the
            // window would share. It is the caller's answer.
            return Ok(response);
        }

        found.take(response, asked, page, max_body_bytes).await?;
    }

    debug!(
        pages = window.pages(),
        read = found.read,
        visible = found.visible,
        "paged a restricted query over the results its caller may see"
    );

    let next = match answer(page, window, found.visible, found.read) {
        Answer::Results { next } => next,
        Answer::TooManyWithheld => return Err(PagingError::TooManyWithheld),
    };

    let original_uri = parts.extensions.get::<OriginalUri>().map_or(&parts.uri, |original| &original.0);
    let head = parts.method == Method::HEAD;

    found.into_response(original_uri, page, next, head)
}

/// Whether a restriction of `decision` withholds results from the answer to `operation`.
///
/// The entity type and scope restrictions withhold entities from a query's answer, and those two
/// and the attribute restriction withhold registrations from a listing of them. The attribute
/// restriction withholds no entity: it removes attributes from each.
fn withholds_results(operation: &Operation, decision: &Decision) -> bool {
    let restricts_members = decision.entity_type.is_some() || decision.scope.is_some();

    if EntityTarget::of(operation).answers_with_entities() {
        return restricts_members;
    }

    matches!(operation.resource, Resource::ContextSourceRegistrations) && operation.mode == Mode::Read && (restricts_members || decision.attribute.is_some())
}

/// The request for the broker page at `offset`: the caller's request, with the broker's paging
/// parameters in place of the caller's.
///
/// The page carries no `count`, whose header the layers below remove anyway, and a `HEAD` is sent
/// as a `GET`, because its page has to be read. No compressed answer is asked for, because a
/// compressed page cannot be read.
fn page_request(parts: &request::Parts, body: &Bytes, offset: usize) -> Result<Request, PagingError> {
    let mut request = Request::new(Body::from(body.clone()));
    *request.method_mut() = if parts.method == Method::HEAD { Method::GET } else { parts.method.clone() };
    *request.uri_mut() = parts.uri.clone();
    *request.version_mut() = parts.version;
    *request.headers_mut() = parts.headers.clone();
    *request.extensions_mut() = parts.extensions.clone();
    request.headers_mut().remove(ACCEPT_ENCODING);

    let (mut page_parts, body) = request.into_parts();
    let mut paged = parameters(&page_parts.extensions).map_err(|_| PagingError::Unresolved)?.clone();
    paged.set(ParameterName::OFFSET, offset.to_string());
    paged.set(ParameterName::LIMIT, BROKER_PAGE.to_string());
    paged.remove(&ParameterName::COUNT);
    replace_query(&mut page_parts, paged).map_err(|_| PagingError::Unresolved)?;

    Ok(Request::from_parts(page_parts, body))
}

/// What the pages of a window held, so far.
#[derive(Default)]
struct Found {
    /// The first page as it came back, which the answer is built on.
    first: Option<(response::Parts, Value, MediaType)>,
    /// The visible results that fall on the requested page, in order.
    results: Vec<Value>,
    /// How many visible results the window held.
    visible: usize,
    /// How many results the broker answered with in all, the withheld ones among them.
    read: usize,
}

impl Found {
    /// Reads one page of the window, as the layers below left it.
    async fn take(&mut self, response: Response, asked: GeoJsonAnswer, page: Page, max_body_bytes: usize) -> Result<(), PagingError> {
        let withheld = WithheldResults::of(response.extensions());
        let (parts, mut document, media_type) = read_page(response, asked, max_body_bytes).await?;
        let results = results_mut(&mut document, media_type)?;

        let answered = results.len().saturating_add(withheld);
        if answered > BROKER_PAGE {
            // A broker that ignored the page's `limit` answers with results the next page holds too.
            return Err(PagingError::Unpageable {
                reason: "it held more results than were asked for",
            });
        }
        self.read += answered;

        for result in results.drain(..) {
            if (page.offset..page.end()).contains(&self.visible) {
                self.results.push(result);
            }
            self.visible += 1;
        }

        if self.first.is_none() {
            self.first = Some((parts, document, media_type));
        }

        Ok(())
    }

    /// The answer: the first page as it came back, holding the results of the requested page, with
    /// links to the pages around it in place of the broker's.
    fn into_response(self, original_uri: &Uri, page: Page, next: bool, head: bool) -> Result<Response, PagingError> {
        let Some((mut parts, mut document, media_type)) = self.first else {
            return Err(PagingError::Unpageable { reason: "no page was read" });
        };

        *results_mut(&mut document, media_type)? = Array::from(self.results);
        let printed = print(&document);

        remove_paging_links(&mut parts.headers);
        withhold_count(&mut parts.headers);
        if let Some(links) = PageLinks::new(original_uri, parts.headers.get(CONTENT_TYPE)) {
            links.append(&mut parts.headers, page, next);
        }

        parts.extensions.remove::<WithheldResults>();
        parts.headers.insert(CONTENT_LENGTH, HeaderValue::from(printed.len()));

        // A `HEAD` is answered with the headers of the `GET` it was read as.
        let body = if head { Body::empty() } else { Body::from(printed) };

        Ok(Response::from_parts(parts, body))
    }
}

/// The parts and document of a successful page.
async fn read_page(response: Response, asked: GeoJsonAnswer, max_body_bytes: usize) -> Result<(response::Parts, Value, MediaType), PagingError> {
    let unpageable = |reason| PagingError::Unpageable { reason };
    let (mut parts, body) = response.into_parts();

    if parts.headers.contains_key(CONTENT_ENCODING) {
        return Err(unpageable("it was compressed"));
    }

    let bytes = to_bytes(body, max_body_bytes)
        .await
        .map_err(|_| unpageable("it was larger than the body limit"))?;
    labelled(&parts).map_err(|_| unpageable("it was not JSON"))?;
    let document = parse(&bytes).map_err(|_| unpageable("it could not be parsed"))?;
    let media_type = settle(&mut parts, &document, asked).map_err(|_| unpageable("it may be GeoJSON labelled as something else"))?;

    Ok((parts, document, media_type))
}

/// Hands the request to the inner service.
async fn forward<S>(inner: S, request: Request) -> Response
where
    S: Service<Request, Response = Response, Error = Infallible> + Send + 'static,
    S::Future: Send + 'static,
{
    inner.oneshot(request).await.unwrap_or_else(|error| match error {})
}

#[cfg(test)]
mod tests;
