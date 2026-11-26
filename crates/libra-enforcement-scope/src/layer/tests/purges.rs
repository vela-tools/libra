//! A purge is refused under a scope restriction, whatever it selects.

use crate::layer::tests::*;
use pretty_assertions::assert_eq;

/// A restriction to `/Madrid/#` under each `scope-on-write`.
fn madrid() -> [Decision; 2] {
    [
        decision(restriction(&["/Madrid/#"], MemberOnWrite::Required)),
        decision(restriction(&["/Madrid/#"], MemberOnWrite::Optional)),
    ]
}

/// A body naming only allowed scopes, which says nothing about what a purge deletes.
const MADRID_BODY: &str = r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","scope":"/Madrid/A"}"#;

#[tokio::test]
async fn a_purge_is_refused_whatever_it_selects() {
    // Even a filter naming only allowed scopes matches an entity that also carries a forbidden one,
    // and no filter can say every scope has to be allowed.
    for (uri, body) in [
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/%23", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle", ""),
        ("/ngsi-ld/v1/entities", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Secret", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A%7C/Secret", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/%23", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Secret", MADRID_BODY),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A", MADRID_BODY),
    ] {
        for decision in madrid() {
            let seen = Seen::default();

            let response = run("http://127.0.0.1:1", request(Method::DELETE, uri, Some(decision), body), &seen).await;

            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri} {body}");
            assert_eq!(seen.uri(), None, "{uri} {body}: nothing reaches the broker");
        }
    }
}

#[tokio::test]
async fn a_purge_naming_an_entity_map_is_refused() {
    for decision in madrid() {
        let seen = Seen::default();
        let mut request = request(Method::DELETE, "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A", Some(decision), "");
        request
            .headers_mut()
            .insert("NGSILD-EntityMap", HeaderValue::from_static("urn:ngsi-ld:EntityMap:1"));

        let response = run("http://127.0.0.1:1", request, &seen).await;

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(seen.uri(), None);
    }
}

#[tokio::test]
async fn an_unrestricted_purge_is_forwarded_unchanged() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::DELETE,
            "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Secret",
            Some(unrestricted()),
            MADRID_BODY,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.uri().as_deref(), Some("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Secret"));
    assert_eq!(seen.body(), MADRID_BODY);
}

#[tokio::test]
async fn a_create_is_still_judged_by_the_entity_it_carries() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::POST,
            "/ngsi-ld/v1/entities?scopeQ=/Madrid/A",
            Some(allow_decision()),
            r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","scope":"/Secret"}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}
