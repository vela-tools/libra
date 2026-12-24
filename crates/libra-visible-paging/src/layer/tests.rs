use super::*;
use crate::window::{ALLOWANCE, DEEPEST};
use axum::http::{
    StatusCode,
    header::{ACCEPT, LINK},
};
use http_body_util::BodyExt;
use jstrict::json;
use libra_jsonld_term_expansion::{name::Term, resolved::ResolvedContext};
use libra_ngsi_ld_query::parameters::QueryParameters;
use libra_policy_model::{
    attribute::{AttributeAction, CompiledAttributeRestriction},
    effect::Effect,
    entity_type::TypeRestriction,
    member_on_write::MemberOnWrite,
    policy::PolicyId,
    scope::{ScopePattern, ScopeRestriction},
};
use pretty_assertions::assert_eq;
use std::{
    ops::Range,
    sync::{Arc, Mutex, PoisonError},
};
use tower::util::BoxCloneService;

const CONTEXT_LINK: &str =
    r#"<https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json""#;

/// Which restrictions the decision of a test carries.
#[derive(Clone, Copy)]
enum Restricted {
    Nothing,
    Types,
    Scopes,
    Attributes,
}

fn decision(restricted: Restricted) -> Decision {
    let mut decision = Decision {
        effect: Effect::Allow,
        matched: None,
        scope: None,
        entity_type: None,
        time: None,
        attribute: None,
        aggregation: None,
    };

    match restricted {
        Restricted::Nothing => {}
        Restricted::Types => {
            let context = ResolvedContext::from_json(r#"{ "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/" }"#).unwrap();
            let restriction = TypeRestriction {
                allowed: vec![Term::new("Vehicle")],
                type_on_write: MemberOnWrite::Required,
            };
            decision.entity_type = Some(Arc::new(restriction.compile(&PolicyId::new("test").unwrap(), &context).unwrap()));
        }
        Restricted::Scopes => {
            decision.scope = Some(Arc::new(ScopeRestriction {
                allowed: vec![ScopePattern::new("/Madrid/#").unwrap()],
                scope_on_write: MemberOnWrite::Required,
            }));
        }
        Restricted::Attributes => {
            decision.attribute = Some(Arc::new(CompiledAttributeRestriction::new(AttributeAction::Omit, Vec::new())));
        }
    }

    decision
}

/// A request as the layers above leave it: classified, its query parsed, and authorised.
fn request(method: &Method, uri: &str, restricted: Restricted) -> Request {
    let mut request = Request::builder().method(method.clone()).uri(uri).body(Body::empty()).unwrap();
    let operation = Operation::classify(method, request.uri().path()).unwrap().unwrap();
    let parameters = QueryParameters::parse(request.uri().query().unwrap_or_default()).unwrap();

    request.extensions_mut().insert(parameters.linked_entity_request().unwrap());
    request.extensions_mut().insert(parameters);
    request.extensions_mut().insert(operation);
    request.extensions_mut().insert(decision(restricted));
    request
}

/// What the broker answers with, as the layers below leave it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Array,
    FeatureCollection,
    /// A `FeatureCollection` labelled as plain JSON.
    MislabelledFeatureCollection,
    /// An array that ignores `limit` and holds every result.
    Unlimited,
}

/// A stand-in for the broker and the layers that withhold results from its pages.
///
/// It holds results in order, each visible or withheld. A page holds the visible results among
/// the ones `offset` and `limit` select, and records how many it withheld, as the layers below do.
/// Like a broker that tells when more results follow, it links to a next page when one does.
#[derive(Clone)]
struct Broker {
    results: Arc<Vec<(String, bool)>>,
    shape: Shape,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Broker {
    /// A broker holding the results of `layout`, in order, each visible or not.
    fn new(layout: &[(&str, bool)]) -> Broker {
        Broker {
            results: Arc::new(layout.iter().map(|(id, visible)| ((*id).to_owned(), *visible)).collect()),
            shape: Shape::Array,
            requests: Arc::default(),
        }
    }

    /// A broker holding `count` results, each visible unless `withheld` says otherwise.
    fn numbered(count: usize, withheld: impl Fn(usize) -> bool) -> Broker {
        Broker {
            results: Arc::new((0..count).map(|index| (format!("urn:e:{index}"), !withheld(index))).collect()),
            shape: Shape::Array,
            requests: Arc::default(),
        }
    }

    fn shaped(mut self, shape: Shape) -> Broker {
        self.shape = shape;
        self
    }

    /// The requests it was sent, as method and target.
    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn service(&self) -> BoxCloneService<Request, Response, Infallible> {
        let broker = self.clone();

        BoxCloneService::new(tower::service_fn(move |request: Request| {
            let broker = broker.clone();
            async move { Ok(broker.answer(&request)) }
        }))
    }

    fn answer(&self, request: &Request) -> Response {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("{} {}", request.method(), request.uri()));

        let parameters = QueryParameters::parse(request.uri().query().unwrap_or_default()).unwrap();
        let number = |name: &ParameterName, default: usize| parameters.get(name).map_or(default, |value| value.parse().unwrap());
        let offset = number(&ParameterName::OFFSET, 0);
        let limit = if self.shape == Shape::Unlimited {
            usize::MAX
        } else {
            number(&ParameterName::LIMIT, 20)
        };

        let selected: Vec<&(String, bool)> = self.results.iter().skip(offset).take(limit).collect();
        let withheld = selected.iter().filter(|(_, visible)| !visible).count();
        let shown: Vec<Value> = selected
            .iter()
            .filter(|(_, visible)| *visible)
            .map(|(id, _)| match self.shape {
                Shape::Array | Shape::Unlimited => json!({ "id": id.as_str(), "type": "Vehicle" }),
                Shape::FeatureCollection | Shape::MislabelledFeatureCollection => {
                    json!({ "id": id.as_str(), "type": "Feature", "properties": { "type": "Vehicle" }, "geometry": null })
                }
            })
            .collect();

        let (content_type, document) = match self.shape {
            Shape::Array | Shape::Unlimited => ("application/json", Value::Array(Array::from(shown))),
            Shape::FeatureCollection | Shape::MislabelledFeatureCollection => (
                if self.shape == Shape::FeatureCollection {
                    "application/geo+json"
                } else {
                    "application/json"
                },
                json!({ "type": "FeatureCollection", "features": Value::Array(Array::from(shown)) }),
            ),
        };

        let mut response = Response::builder()
            .header(CONTENT_TYPE, content_type)
            .header("NGSILD-Results-Count", self.results.len())
            .header(LINK, CONTEXT_LINK)
            .body(Body::from(print(&document)))
            .unwrap();

        if offset.saturating_add(limit) < self.results.len() {
            let next = format!(r#"</ngsi-ld/v1/entities?offset={}&limit={limit}>; rel="next""#, offset + limit);
            response.headers_mut().append(LINK, HeaderValue::from_str(&next).unwrap());
        }
        WithheldResults::record(response.extensions_mut(), withheld);

        response
    }
}

async fn run(broker: &Broker, request: Request) -> Response {
    VisiblePagingLayer::new(1024 * 1024).layer(broker.service()).oneshot(request).await.unwrap()
}

async fn body(response: Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();

    parse(&bytes).unwrap()
}

async fn ids(response: Response) -> Vec<String> {
    body(response)
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|entity| entity.as_object().unwrap().get_unique("id").unwrap().unwrap().as_str().unwrap().to_owned())
        .collect()
}

fn links(response: &Response) -> Vec<String> {
    response
        .headers()
        .get_all(LINK)
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .collect()
}

fn numbered(range: Range<usize>) -> Vec<String> {
    range.map(|index| format!("urn:e:{index}")).collect()
}

#[tokio::test]
async fn an_unrestricted_query_is_forwarded_as_it_came() {
    let broker = Broker::numbered(30, |_| false);

    let response = run(
        &broker,
        request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", Restricted::Nothing),
    )
    .await;

    assert_eq!(broker.requests(), ["GET /ngsi-ld/v1/entities?type=Vehicle&count=true"]);
    assert_eq!(response.headers().get("NGSILD-Results-Count").unwrap(), "30");
    assert_eq!(links(&response).len(), 2, "the broker's links reach the caller");
}

#[tokio::test]
async fn an_entity_query_under_an_attribute_restriction_alone_is_forwarded_as_it_came() {
    // The attribute restriction removes attributes, never an entity, so the broker's pages are the
    // caller's.
    let broker = Broker::numbered(30, |_| false);

    run(&broker, request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", Restricted::Attributes)).await;

    assert_eq!(broker.requests(), ["GET /ngsi-ld/v1/entities?type=Vehicle"]);
}

#[tokio::test]
async fn only_a_query_answer_or_a_registration_listing_is_paged() {
    // Each of these is judged by the layers below, if at all, as one answer rather than a list.
    for (method, uri, restricted) in [
        (Method::GET, "/ngsi-ld/v1/entities/urn:e:1", Restricted::Types),
        (Method::GET, "/ngsi-ld/v1/types", Restricted::Types),
        (Method::GET, "/ngsi-ld/v1/types", Restricted::Attributes),
        (Method::POST, "/ngsi-ld/v1/csourceRegistrations", Restricted::Types),
        (Method::POST, "/ngsi-ld/v1/csourceRegistrations", Restricted::Attributes),
        (Method::GET, "/ngsi-ld/v1/csourceRegistrations/urn:r:1", Restricted::Scopes),
        (Method::GET, "/ngsi-ld/v1/csourceRegistrations", Restricted::Nothing),
    ] {
        let broker = Broker::numbered(3, |_| false);

        run(&broker, request(&method, uri, restricted)).await;

        assert_eq!(broker.requests(), [format!("{method} {uri}")], "{method} {uri}");
    }
}

#[tokio::test]
async fn the_page_is_cut_from_the_visible_results_of_a_window_read_whole() {
    // Every third result is withheld.
    let broker = Broker::numbered(400, |index| index % 3 == 0);
    let visible: Vec<String> = (0..400).filter(|index| index % 3 != 0).map(|index| format!("urn:e:{index}")).collect();

    let response = run(
        &broker,
        request(
            &Method::GET,
            "/ngsi-ld/v1/entities?type=Vehicle&offset=40&limit=30&count=true",
            Restricted::Types,
        ),
    )
    .await;

    assert_eq!(
        broker.requests(),
        [
            "GET /ngsi-ld/v1/entities?limit=100&offset=0&type=Vehicle",
            "GET /ngsi-ld/v1/entities?limit=100&offset=100&type=Vehicle",
        ],
        "the window ends 50 past the page, rounded up to whole broker pages, and asks for no count"
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get("NGSILD-Results-Count").is_none());
    assert_eq!(
        links(&response),
        [
            CONTEXT_LINK,
            r#"</ngsi-ld/v1/entities?count=true&limit=30&offset=10&type=Vehicle>; rel="prev"; type="application/json""#,
            r#"</ngsi-ld/v1/entities?count=true&limit=30&offset=70&type=Vehicle>; rel="next"; type="application/json""#,
        ]
    );
    assert_eq!(ids(response).await, visible[40..70]);
}

#[tokio::test]
async fn one_withheld_entity_changes_neither_the_answer_nor_the_requests_to_the_broker() {
    // The proof of concept: a `q` that matches the withheld entity or does not, ahead of a visible
    // one, on a page of one.
    let matched = Broker::new(&[("urn:mixed", false), ("urn:visible", true)]);
    let unmatched = Broker::new(&[("urn:visible", true)]);
    let uri = "/ngsi-ld/v1/entities?type=Vehicle&q=pin%3E4000%7Cspeed%3D%3D2&limit=1";

    let with = run(&matched, request(&Method::GET, uri, Restricted::Types)).await;
    let without = run(&unmatched, request(&Method::GET, uri, Restricted::Types)).await;

    assert_eq!(matched.requests(), unmatched.requests());
    assert_eq!(with.status(), without.status());
    assert_eq!(with.headers(), without.headers());
    assert_eq!(body(with).await, body(without).await);
}

#[tokio::test]
async fn one_withheld_entity_changes_nothing_on_a_page_the_visible_results_end_on() {
    // The caller pads the query with visible results up to the end of the window. The withheld one
    // is the result that would fill it.
    let page = "/ngsi-ld/v1/entities?type=Vehicle&offset=49&limit=1";
    let visible = numbered(0..99);
    let short: Vec<(&str, bool)> = visible.iter().map(|id| (id.as_str(), true)).collect();
    let filled: Vec<(&str, bool)> = [("urn:secret", false)].into_iter().chain(short.iter().copied()).collect();
    let (filled, short) = (Broker::new(&filled), Broker::new(&short));

    let with = run(&filled, request(&Method::GET, page, Restricted::Types)).await;
    let without = run(&short, request(&Method::GET, page, Restricted::Types)).await;

    assert_eq!(filled.requests(), short.requests());
    assert_eq!(with.status(), without.status());
    assert_eq!(links(&with), links(&without));
    assert_eq!(body(with).await, body(without).await);
}

#[tokio::test]
async fn a_window_filled_short_of_the_page_is_refused() {
    let page = "/ngsi-ld/v1/entities?type=Vehicle&limit=20";

    // More withheld results come before the end of the page than the window reaches past it.
    let crowded = Broker::numbered(300, |index| index < 81);
    let response = run(&crowded, request(&Method::GET, page, Restricted::Types)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    // As many as it reaches past still leave a full page.
    let tolerated = Broker::numbered(300, |index| index < 80);
    let response = run(&tolerated, request(&Method::GET, page, Restricted::Types)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(ids(response).await, numbered(80..100));
}

#[tokio::test]
async fn the_refusal_takes_more_withheld_results_than_the_allowance() {
    // This page ends where its window leaves exactly the allowance after it.
    let page = format!("/ngsi-ld/v1/entities?type=Vehicle&limit={}", 100 - ALLOWANCE);

    let at_allowance = Broker::numbered(300, |index| index < ALLOWANCE);
    let response = run(&at_allowance, request(&Method::GET, &page, Restricted::Types)).await;
    assert_eq!(response.status(), StatusCode::OK);

    let past_allowance = Broker::numbered(300, |index| index <= ALLOWANCE);
    let response = run(&past_allowance, request(&Method::GET, &page, Restricted::Types)).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_last_page_links_back_and_not_forward() {
    let broker = Broker::numbered(25, |index| index % 2 == 0);

    let response = run(
        &broker,
        request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&offset=10&limit=10", Restricted::Types),
    )
    .await;

    assert_eq!(
        links(&response),
        [
            CONTEXT_LINK,
            r#"</ngsi-ld/v1/entities?limit=10&offset=0&type=Vehicle>; rel="prev"; type="application/json""#,
        ]
    );
    assert_eq!(ids(response).await, ["urn:e:21", "urn:e:23"]);
}

#[tokio::test]
async fn the_links_keep_the_query_the_caller_sent() {
    let broker = Broker::numbered(30, |_| false);
    let mut narrowed = request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&timeAt=narrowed", Restricted::Types);
    narrowed
        .extensions_mut()
        .insert(OriginalUri("/ngsi-ld/v1/entities?type=Vehicle&timeAt=asked".parse().unwrap()));

    let response = run(&broker, narrowed).await;

    assert_eq!(
        links(&response),
        [
            CONTEXT_LINK,
            r#"</ngsi-ld/v1/entities?limit=20&offset=20&timeAt=asked&type=Vehicle>; rel="next"; type="application/json""#,
        ]
    );
}

#[tokio::test]
async fn a_feature_collection_is_paged_by_its_features() {
    let broker = Broker::numbered(10, |index| index < 3).shaped(Shape::FeatureCollection);

    let response = run(
        &broker,
        request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&offset=1&limit=2", Restricted::Scopes),
    )
    .await;

    let document = body(response).await;
    let features = document.as_object().unwrap().get_unique("features").unwrap().unwrap().as_array().unwrap();
    let ids: Vec<&str> = features
        .iter()
        .map(|feature| feature.as_object().unwrap().get_unique("id").unwrap().unwrap().as_str().unwrap())
        .collect();
    assert_eq!(ids, ["urn:e:4", "urn:e:5"]);
}

#[tokio::test]
async fn a_feature_collection_labelled_as_plain_json_is_paged_only_when_geojson_was_asked_for() {
    for (accept, status) in [
        ("application/geo+json", StatusCode::OK),
        ("application/geo+json, application/json", StatusCode::BAD_GATEWAY),
        ("application/json", StatusCode::BAD_GATEWAY),
    ] {
        let broker = Broker::numbered(10, |index| index < 3).shaped(Shape::MislabelledFeatureCollection);
        let mut request = request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&offset=1&limit=2", Restricted::Scopes);
        request.headers_mut().insert(ACCEPT, HeaderValue::from_static(accept));

        let response = run(&broker, request).await;

        assert_eq!(response.status(), status, "{accept}");
        if status == StatusCode::OK {
            let document = body(response).await;
            let features = document.as_object().unwrap().get_unique("features").unwrap().unwrap();
            assert_eq!(features.as_array().unwrap().len(), 2);
        }
    }
}

#[tokio::test]
async fn a_batch_query_and_a_temporal_query_are_paged_too() {
    for (method, path) in [
        (Method::POST, "/ngsi-ld/v1/entityOperations/query"),
        (Method::GET, "/ngsi-ld/v1/temporal/entities"),
        (Method::POST, "/ngsi-ld/v1/temporal/entityOperations/query"),
    ] {
        let broker = Broker::numbered(10, |index| index == 0);

        let response = run(&broker, request(&method, &format!("{path}?limit=2"), Restricted::Scopes)).await;

        assert_eq!(broker.requests(), [format!("{method} {path}?limit=100&offset=0")], "{path}");
        assert_eq!(ids(response).await, ["urn:e:1", "urn:e:2"], "{path}");
    }
}

#[tokio::test]
async fn a_registration_listing_is_paged_under_any_restriction_that_withholds_registrations() {
    for restricted in [Restricted::Types, Restricted::Scopes, Restricted::Attributes] {
        let broker = Broker::numbered(10, |index| index == 1);

        let response = run(&broker, request(&Method::GET, "/ngsi-ld/v1/csourceRegistrations?limit=2", restricted)).await;

        assert_eq!(broker.requests(), ["GET /ngsi-ld/v1/csourceRegistrations?limit=100&offset=0"]);
        assert_eq!(ids(response).await, ["urn:e:0", "urn:e:2"]);
    }
}

#[tokio::test]
async fn a_limit_of_zero_is_forwarded_once_without_links_to_other_pages() {
    let broker = Broker::numbered(30, |index| index == 0);

    let response = run(
        &broker,
        request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&limit=0&count=true", Restricted::Types),
    )
    .await;

    assert_eq!(broker.requests(), ["GET /ngsi-ld/v1/entities?type=Vehicle&limit=0&count=true"]);
    assert_eq!(links(&response), [CONTEXT_LINK]);
}

#[tokio::test]
async fn a_head_is_read_as_a_get_and_answered_with_its_headers() {
    let broker = Broker::numbered(5, |index| index == 0);

    let response = run(&broker, request(&Method::HEAD, "/ngsi-ld/v1/entities?type=Vehicle", Restricted::Types)).await;

    assert_eq!(broker.requests(), ["GET /ngsi-ld/v1/entities?limit=100&offset=0&type=Vehicle"]);
    let length: usize = response.headers().get(CONTENT_LENGTH).unwrap().to_str().unwrap().parse().unwrap();
    assert!(length > 2, "the length of the GET answer");
    assert!(response.into_body().collect().await.unwrap().to_bytes().is_empty());
}

#[tokio::test]
async fn the_answer_states_its_own_length_and_no_count_of_what_was_withheld() {
    let broker = Broker::numbered(5, |index| index == 0);

    let response = run(&broker, request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", Restricted::Types)).await;

    assert!(response.extensions().get::<WithheldResults>().is_none());
    let length: usize = response.headers().get(CONTENT_LENGTH).unwrap().to_str().unwrap().parse().unwrap();
    assert_eq!(response.into_body().collect().await.unwrap().to_bytes().len(), length);
}

#[tokio::test]
async fn a_page_the_layers_below_refuse_is_the_answer() {
    let refusing = BoxCloneService::new(tower::service_fn(|_request: Request| async {
        Ok::<_, Infallible>(Response::builder().status(StatusCode::FORBIDDEN).body(Body::from("refused")).unwrap())
    }));

    let response = VisiblePagingLayer::new(1024)
        .layer(refusing)
        .oneshot(request(&Method::GET, "/ngsi-ld/v1/entities?type=Building", Restricted::Types))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.into_body().collect().await.unwrap().to_bytes(), "refused");
}

#[tokio::test]
async fn a_broker_that_ignores_the_limit_is_not_paged() {
    let broker = Broker::numbered(150, |_| false).shaped(Shape::Unlimited);

    let response = run(&broker, request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", Restricted::Types)).await;

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn paging_parameters_the_window_cannot_be_read_for_are_refused_before_the_broker_is_asked() {
    for query in ["limit=-1".to_owned(), "offset=ten".to_owned(), format!("offset={DEEPEST}&limit=1")] {
        let broker = Broker::numbered(5, |_| false);

        let response = run(
            &broker,
            request(&Method::GET, &format!("/ngsi-ld/v1/entities?type=Vehicle&{query}"), Restricted::Types),
        )
        .await;

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
        assert!(broker.requests().is_empty(), "{query}");
    }
}

#[tokio::test]
async fn an_inline_join_is_paged() {
    let broker = Broker::numbered(5, |_| false);

    let response = run(
        &broker,
        request(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&join=inline&limit=2", Restricted::Types),
    )
    .await;

    assert_eq!(broker.requests(), ["GET /ngsi-ld/v1/entities?join=inline&limit=100&offset=0&type=Vehicle"]);
    assert_eq!(ids(response).await, ["urn:e:0", "urn:e:1"]);
}

#[tokio::test]
async fn a_request_nobody_authorised_is_refused() {
    let broker = Broker::numbered(5, |_| false);
    let mut unauthorised = request(&Method::GET, "/ngsi-ld/v1/entities", Restricted::Types);
    unauthorised.extensions_mut().remove::<Decision>();

    let response = run(&broker, unauthorised).await;

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(broker.requests(), Vec::<String>::new());
}
