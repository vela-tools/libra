//! Types a request asserts under the JSON-LD `@type` keyword, or under a caller's alias of it.
//!
//! NGSI-LD v1.9.1 clause 4.4 lets a request write `@type` where it would write `type`, and a
//! caller's context may alias the keyword under any name. The broker applies each of them as the
//! entity's type, so each is judged exactly as `type` is.

use crate::layer::tests::*;
use pretty_assertions::assert_eq;

fn vehicles() -> Decision {
    decision(restriction(&["Vehicle"], MemberOnWrite::Required))
}

/// A request whose context also aliases `@type` as `kind`.
fn aliasing(method: Method, uri: &str, body: &str) -> Request {
    let mut request = request(method, uri, Some(vehicles()), body);
    let context = ResolvedContext::from_json(
        r#"{
            "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
            "id": "@id",
            "type": "@type",
            "kind": "@type",
            "Vehicle": "https://uri.fiware.org/ns/data-models#Vehicle",
            "Building": "https://uri.fiware.org/ns/data-models#Building"
        }"#,
    )
    .expect("the test context should process");
    request.extensions_mut().insert(RequestContextExtension(Arc::new(context)));

    request
}

#[tokio::test]
async fn a_merge_patch_adding_a_forbidden_type_under_the_type_keyword_is_refused() {
    // The stored entity is a Vehicle, so the pre-flight passes; the patch is what would make it a
    // Building as well.
    let server = broker(&typed(VEHICLE)).await;
    let seen = Seen::default();

    let response = run(
        &server.uri(),
        request(
            Method::PATCH,
            &format!("/ngsi-ld/v1/entities/{ENTITY}"),
            Some(vehicles()),
            r#"{"@type":"Building"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None, "nothing reaches the broker's write endpoint");
}

#[tokio::test]
async fn a_merge_patch_naming_an_allowed_type_under_the_type_keyword_is_forwarded() {
    let server = broker(&typed(VEHICLE)).await;
    let seen = Seen::default();

    let response = run(
        &server.uri(),
        request(
            Method::PATCH,
            &format!("/ngsi-ld/v1/entities/{ENTITY}"),
            Some(vehicles()),
            r#"{"@type":"Vehicle"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.uri(), Some(format!("/ngsi-ld/v1/entities/{ENTITY}")));
}

#[tokio::test]
async fn a_merge_patch_adding_a_forbidden_type_under_a_callers_alias_is_refused() {
    let server = broker(&typed(VEHICLE)).await;
    let seen = Seen::default();

    let response = run(
        &server.uri(),
        aliasing(Method::PATCH, &format!("/ngsi-ld/v1/entities/{ENTITY}"), r#"{"kind":"Building"}"#),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn an_append_adding_a_forbidden_type_under_the_type_keyword_is_refused() {
    let server = broker(&typed(VEHICLE)).await;
    let seen = Seen::default();

    let response = run(
        &server.uri(),
        request(
            Method::POST,
            &format!("/ngsi-ld/v1/entities/{ENTITY}/attrs"),
            Some(vehicles()),
            r#"{"@type":"Building","speed":{"type":"Property","value":1}}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_create_declaring_a_forbidden_type_under_the_type_keyword_is_refused() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::POST,
            "/ngsi-ld/v1/entities",
            Some(vehicles()),
            r#"{"id":"urn:ngsi-ld:Building:1","@type":"Building"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_create_declaring_an_allowed_type_under_the_type_keyword_meets_type_on_write() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::POST,
            "/ngsi-ld/v1/entities",
            Some(vehicles()),
            r#"{"id":"urn:ngsi-ld:Vehicle:2","@type":"Vehicle"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.uri().as_deref(), Some("/ngsi-ld/v1/entities"));
}

#[tokio::test]
async fn a_subscription_selecting_a_forbidden_type_under_the_type_keyword_is_refused() {
    // Notifications go from the broker straight to the subscriber, so a selector that slipped
    // through here would never be judged again.
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::POST,
            "/ngsi-ld/v1/subscriptions",
            Some(vehicles()),
            r#"{"type":"Subscription","entities":[{"@type":"Building"}]}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_patch_asserting_its_type_in_two_members_is_refused() {
    let server = broker(&typed(VEHICLE)).await;
    let seen = Seen::default();

    let response = run(
        &server.uri(),
        request(
            Method::PATCH,
            &format!("/ngsi-ld/v1/entities/{ENTITY}"),
            Some(vehicles()),
            r#"{"type":"Vehicle","@type":"Building"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(seen.uri(), None);
}
