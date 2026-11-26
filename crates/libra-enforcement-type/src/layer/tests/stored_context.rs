//! A stored entity is judged by the context the broker compacted the pre-flight answer with, never
//! by the context the request carries.
//!
//! The request here goes through the real context layer, so its context is resolved the way it is
//! in service: from an inline `@context`, or from a context link that is not the request's first
//! `Link` header. The caller's context gives the name `Building` the IRI the restriction allows.
//! The broker holds an entity of the default-vocabulary type `Building` and, asked with no context,
//! answers with that short name. Read under the core context, which is what the broker wrote it
//! in, the stored type is outside the restriction whatever the request's context says.

use crate::layer::tests::*;
use libra_config::jsonld::JsonLd;
use libra_jsonld_context::resolver::ContextResolver;
use libra_jsonld_context_layer::ContextLayer;
use pretty_assertions::assert_eq;
use wiremock::matchers::method;

/// A context document a caller may link, giving `Building` the IRI the restriction allows.
const RENAMING_CONTEXT_URL: &str = "https://example.test/renaming.jsonld";

/// The inline form of the same context.
const RENAMING_CONTEXT: &str = r#"{"Building": "https://uri.fiware.org/ns/data-models#Vehicle"}"#;

/// A link that is not a context link, sent ahead of the context link.
const UNRELATED_LINK: &str = "<https://example.test/terms>; rel=\"describedby\"";

/// A registration whose information names the default-vocabulary type `Building`, as a broker asked
/// with no context spells it.
const REGISTRATION: &str =
    r#"{"id":"urn:r:1","type":"ContextSourceRegistration","endpoint":"http://source.test","information":[{"entities":[{"type":"Building"}]}]}"#;

fn context_link() -> String {
    format!("<{RENAMING_CONTEXT_URL}>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\"")
}

fn vehicles() -> Decision {
    decision(restriction(&["Vehicle"], MemberOnWrite::Optional))
}

/// A broker answering every pre-flight with `stored`, as a broker asked with no context spells it.
async fn holding(stored: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(stored.to_owned(), "application/ld+json"))
        .mount(&server)
        .await;

    server
}

/// A request as it arrives, before any layer has read it, carrying its decision.
fn arriving(method: Method, uri: &str, headers: &[(&str, &str)], body: &str) -> Request {
    let mut builder = Request::builder().method(method).uri(uri).header("NGSILD-Tenant", "acme");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }

    let mut request = builder.body(Body::from(body.to_owned())).unwrap_or_else(|_| Request::new(Body::empty()));
    request.extensions_mut().insert(vehicles());

    request
}

/// An `application/ld+json` request whose context is the body's own `@context`.
fn with_body_context(method: Method, uri: &str, members: &str) -> Request {
    let body = format!(r#"{{"@context":{RENAMING_CONTEXT},{members}}}"#);

    arriving(method, uri, &[("Content-Type", "application/ld+json")], &body)
}

/// An `application/json` request whose context link follows an unrelated `Link` header.
fn with_second_link(method: Method, uri: &str, body: &str) -> Request {
    let context = context_link();

    arriving(
        method,
        uri,
        &[("Content-Type", "application/json"), ("Link", UNRELATED_LINK), ("Link", &context)],
        body,
    )
}

/// The type layer below the layers that classify the request and resolve its context, in their
/// order in service.
async fn judged(broker_url: &str, request: Request, seen: &Seen) -> Response {
    let mut resolver = ContextResolver::new(&JsonLd {
        allow_remote: false,
        ..JsonLd::default()
    })
    .expect("the resolver should build");
    resolver
        .preload(
            Url::parse(RENAMING_CONTEXT_URL).expect("the context address is a URL"),
            &format!(r#"{{"@context": {RENAMING_CONTEXT}}}"#),
        )
        .expect("the renaming context should preload");

    let types = TypeEnforcementLayer::new(preflight(broker_url), 64 * 1024);
    let below_context = RepresentationLayer::new(RepresentationStrictness::default()).layer(LinkedEntityLayer::new().layer(types.layer(upstream(seen))));
    let mut service = OperationLayer::new().layer(QueryLayer::new().layer(ContextLayer::new(Arc::new(resolver), 64 * 1024).layer(below_context)));

    service.call(request).await.unwrap_or_else(|error| match error {})
}

#[tokio::test]
async fn an_attribute_write_carrying_its_context_in_the_body_is_judged_by_the_stored_type() {
    let server = holding(&typed("Building").to_string()).await;
    let seen = Seen::default();

    let response = judged(
        &server.uri(),
        with_body_context(
            Method::PATCH,
            &format!("/ngsi-ld/v1/entities/{ENTITY}/attrs"),
            r#""name":{"type":"Property","value":"changed"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(seen.uri(), None, "nothing reaches the broker's write endpoint");
}

#[tokio::test]
async fn a_read_whose_context_link_is_not_the_first_link_header_is_judged_by_the_stored_type() {
    let server = holding(&typed("Building").to_string()).await;
    let seen = Seen::default();

    let response = judged(
        &server.uri(),
        with_second_link(Method::GET, &format!("/ngsi-ld/v1/entities/{ENTITY}"), ""),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(seen.uri(), None, "the entity is not read");
}

#[tokio::test]
async fn a_batch_update_carrying_its_context_in_the_body_is_judged_by_the_stored_types() {
    // The body's own type is read under the body's context and is allowed; the entity it would
    // change is read under the context the broker answered in, and is not.
    let server = holding(&typed("Building").to_string()).await;
    let seen = Seen::default();
    let body = format!(r#"[{{"@context":{RENAMING_CONTEXT},"id":"{ENTITY}","type":"Building","speed":{{"type":"Property","value":1}}}}]"#);

    let response = judged(
        &server.uri(),
        arriving(
            Method::POST,
            "/ngsi-ld/v1/entityOperations/update",
            &[("Content-Type", "application/ld+json")],
            &body,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_batch_delete_whose_context_link_is_not_the_first_link_header_is_judged_by_the_stored_types() {
    let server = holding(&typed("Building").to_string()).await;
    let seen = Seen::default();

    let response = judged(
        &server.uri(),
        with_second_link(Method::POST, "/ngsi-ld/v1/entityOperations/delete", &format!(r#"["{ENTITY}"]"#)),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_registration_update_carrying_its_context_in_the_body_is_judged_by_the_registration_that_exists() {
    let server = holding(REGISTRATION).await;
    let seen = Seen::default();

    let response = judged(
        &server.uri(),
        with_body_context(
            Method::PATCH,
            "/ngsi-ld/v1/csourceRegistrations/urn:r:1",
            r#""endpoint":"http://elsewhere.test""#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_stored_entity_of_an_allowed_type_passes_whichever_way_the_request_names_its_context() {
    // Asked with no context, the broker writes a type outside the default vocabulary as its full
    // IRI, which every context reads the same way.
    let server = holding(&typed(VEHICLE).to_string()).await;

    for request in [
        with_body_context(
            Method::PATCH,
            &format!("/ngsi-ld/v1/entities/{ENTITY}/attrs"),
            r#""name":{"type":"Property","value":"changed"}"#,
        ),
        with_second_link(Method::GET, &format!("/ngsi-ld/v1/entities/{ENTITY}"), ""),
    ] {
        let seen = Seen::default();
        let response = judged(&server.uri(), request, &seen).await;

        assert_eq!(response.status(), StatusCode::OK);
        assert!(seen.uri().is_some(), "the request is forwarded");
    }
}
