//! A purge is refused under a type restriction, whatever it selects.

use crate::layer::tests::*;
use pretty_assertions::assert_eq;

/// A restriction to vehicles under each `type-on-write`.
fn vehicles() -> [Decision; 2] {
    [
        decision(restriction(&["Vehicle"], MemberOnWrite::Required)),
        decision(restriction(&["Vehicle"], MemberOnWrite::Optional)),
    ]
}

/// A body naming only types the restriction allows, which says nothing about what a purge deletes.
const VEHICLE_BODY: &str = r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle"}"#;

#[tokio::test]
async fn a_purge_is_refused_whatever_it_selects() {
    // Even a selection naming only allowed types matches an entity that also carries a forbidden
    // one, and no selection can say every type has to be allowed.
    for (uri, body) in [
        ("/ngsi-ld/v1/entities?type=Vehicle", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid", ""),
        ("/ngsi-ld/v1/entities?idPattern=urn:ngsi-ld:Vehicle:.*", ""),
        ("/ngsi-ld/v1/entities", ""),
        ("/ngsi-ld/v1/entities?type=Building", ""),
        ("/ngsi-ld/v1/entities?type=Vehicle,Building", ""),
        ("/ngsi-ld/v1/entities?type=*", ""),
        ("/ngsi-ld/v1/entities?type=Building", VEHICLE_BODY),
        ("/ngsi-ld/v1/entities?type=Vehicle", VEHICLE_BODY),
    ] {
        for decision in vehicles() {
            let seen = Seen::default();

            let response = run("http://127.0.0.1:1", request(Method::DELETE, uri, Some(decision), body), &seen).await;

            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri} {body}");
            assert_eq!(seen.uri(), None, "{uri} {body}: nothing reaches the broker");
        }
    }
}

#[tokio::test]
async fn a_purge_naming_an_entity_map_is_refused() {
    for decision in vehicles() {
        let seen = Seen::default();
        let mut request = request(Method::DELETE, "/ngsi-ld/v1/entities?type=Vehicle", Some(decision), "");
        request
            .headers_mut()
            .insert("NGSILD-EntityMap", http::HeaderValue::from_static("urn:ngsi-ld:EntityMap:1"));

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
        request(Method::DELETE, "/ngsi-ld/v1/entities?type=Building", Some(unrestricted()), VEHICLE_BODY),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.uri().as_deref(), Some("/ngsi-ld/v1/entities?type=Building"));
    assert_eq!(seen.body(), VEHICLE_BODY);
}

#[tokio::test]
async fn a_create_is_still_judged_by_the_entity_it_carries() {
    for (body, status) in [
        (r#"{"id":"urn:ngsi-ld:Building:1","type":"Building"}"#, StatusCode::FORBIDDEN),
        (VEHICLE_BODY, StatusCode::OK),
    ] {
        let seen = Seen::default();
        let [decision, _] = vehicles();

        let response = run("http://127.0.0.1:1", request(Method::POST, "/ngsi-ld/v1/entities", Some(decision), body), &seen).await;

        assert_eq!(response.status(), status, "{body}");
    }
}
