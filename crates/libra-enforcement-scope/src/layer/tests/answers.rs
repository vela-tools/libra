//! Query answers judged entity by entity, as reads by identifier are.

use crate::layer::tests::*;
use axum::http::header::ACCEPT;
use libra_response_json::withheld::WithheldResults;
use pretty_assertions::assert_eq;

/// The answer a caller restricted to `/Madrid/#` is given when the broker answers `answer`.
async fn answered(method: Method, uri: &str, body: &str, answer: &Value) -> Value {
    let response = run_replying(
        "http://127.0.0.1:1",
        request(method, uri, Some(allow_decision()), body),
        &Seen::default(),
        Reply::json(answer),
    )
    .await;

    body_json(response).await
}

#[tokio::test]
async fn a_collection_answer_withholds_an_entity_outside_the_allowed_scopes() {
    // A broker that ignored the injected `scopeQ` answers with an entity in another scope; it is
    // withheld rather than shown with its `scope` member removed.
    let answer = json!([{ "id": "urn:1", "scope": "/Berlin/x" }, { "id": "urn:2", "scope": "/Madrid/x" }]);

    assert_eq!(
        answered(Method::GET, "/ngsi-ld/v1/entities", "", &answer).await,
        json!([{ "id": "urn:2", "scope": "/Madrid/x" }])
    );
}

#[tokio::test]
async fn a_collection_answer_withholds_an_entity_without_a_scope() {
    let answer = json!([{ "id": "urn:1", "type": "Vehicle" }, { "id": "urn:2", "scope": ["/Madrid/x"] }]);

    assert_eq!(
        answered(Method::GET, "/ngsi-ld/v1/entities", "", &answer).await,
        json!([{ "id": "urn:2", "scope": ["/Madrid/x"] }])
    );
}

#[tokio::test]
async fn a_collection_answer_reduces_the_scopes_of_an_entity_in_two() {
    let answer = json!([{ "id": "urn:1", "scope": ["/Berlin/x", "/Madrid/x"] }]);

    assert_eq!(
        answered(Method::GET, "/ngsi-ld/v1/entities", "", &answer).await,
        json!([{ "id": "urn:1", "scope": ["/Madrid/x"] }])
    );
}

#[tokio::test]
async fn a_batch_query_and_a_temporal_answer_are_judged_per_entity() {
    let answer = json!([{ "id": "urn:1", "scope": "/Berlin/x" }, { "id": "urn:2" }, { "id": "urn:3", "scope": "/Madrid/x" }]);

    for (method, uri, body) in [
        (Method::POST, "/ngsi-ld/v1/entityOperations/query", r#"{"type":"Query","scopeQ":"/Madrid/#"}"#),
        (Method::GET, "/ngsi-ld/v1/temporal/entities?timerel=after&timeAt=2020-01-01T00:00:00Z", ""),
        (
            Method::POST,
            "/ngsi-ld/v1/temporal/entityOperations/query",
            r#"{"type":"Query","scopeQ":"/Madrid/#"}"#,
        ),
    ] {
        assert_eq!(
            answered(method, uri, body, &answer).await,
            json!([{ "id": "urn:3", "scope": "/Madrid/x" }]),
            "{uri}"
        );
    }
}

#[tokio::test]
async fn a_geo_json_feature_collection_is_judged_per_feature() {
    let answer = json!({ "type": "FeatureCollection", "features": [
        { "type": "Feature", "properties": { "scope": "/Berlin/x" } },
        { "type": "Feature", "properties": { "scope": "/Madrid/x" } }
    ] });

    let response = run_replying(
        "http://127.0.0.1:1",
        request(Method::GET, "/ngsi-ld/v1/entities", Some(allow_decision()), ""),
        &Seen::default(),
        Reply {
            content_type: Some("application/geo+json"),
            ..Reply::json(&answer)
        },
    )
    .await;

    assert_eq!(
        body_json(response).await,
        json!({ "type": "FeatureCollection", "features": [{ "type": "Feature", "properties": { "scope": "/Madrid/x" } }] })
    );
}

#[tokio::test]
async fn a_feature_collection_labelled_as_plain_json_is_judged_per_feature() {
    let answer = json!({ "type": "FeatureCollection", "features": [
        { "type": "Feature", "properties": { "scope": "/Berlin/x" }, "geometry": null },
        { "type": "Feature", "properties": { "scope": ["/Madrid/x", "/Berlin/x"] }, "geometry": null }
    ] });
    let mut request = request(Method::GET, "/ngsi-ld/v1/entities", Some(allow_decision()), "");
    request.headers_mut().insert(ACCEPT, HeaderValue::from_static("application/geo+json"));

    let response = run_replying("http://127.0.0.1:1", request, &Seen::default(), Reply::json(&answer)).await;

    assert_eq!(
        body_json(response).await,
        json!({ "type": "FeatureCollection", "features": [{ "type": "Feature", "properties": { "scope": ["/Madrid/x"] }, "geometry": null }] })
    );
}

#[tokio::test]
async fn a_single_entity_answering_a_query_outside_the_allowed_scopes_is_withheld_whole() {
    let response = run_replying(
        "http://127.0.0.1:1",
        request(Method::GET, "/ngsi-ld/v1/entities", Some(allow_decision()), ""),
        &Seen::default(),
        Reply::json(&json!({ "id": "urn:1", "scope": "/Berlin/x" })),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn an_unrestricted_collection_answer_is_forwarded_byte_for_byte() {
    const ANSWER: &str = r#"[ { "id" : "urn:1", "scope" : "/Berlin/x", "speed" : 1.0 }, { "id" : "urn:2" } ]"#;

    let response = run_replying(
        "http://127.0.0.1:1",
        request(Method::GET, "/ngsi-ld/v1/entities", Some(unrestricted()), ""),
        &Seen::default(),
        Reply {
            body: ANSWER.to_owned(),
            ..Reply::json(&json!([]))
        },
    )
    .await;

    let bytes = response.into_body().collect().await.map_or_default(http_body_util::Collected::to_bytes);
    assert_eq!(String::from_utf8_lossy(&bytes), ANSWER);
}

/// A broker answering every request with `status` and `body`, counting three results it matched.
fn counting(status: StatusCode, body: &'static str) -> BoxCloneService<Request, Response, Infallible> {
    BoxCloneService::new(tower::service_fn(move |_request: Request| async move {
        Ok(Response::builder()
            .status(status)
            .header(CONTENT_TYPE, "application/json")
            .header("NGSILD-Results-Count", "3")
            .body(Body::from(body))
            .unwrap_or_else(|_| Response::new(Body::empty())))
    }))
}

/// The answer a caller restricted to `/Madrid/#` is given when the broker answers [`counting`].
async fn counted(method: Method, uri: &str, body: &str, status: StatusCode, answer: &'static str) -> Response {
    run_with(
        "http://127.0.0.1:1",
        request(method, uri, Some(allow_decision()), body),
        counting(status, answer),
    )
    .await
}

#[tokio::test]
async fn a_query_answer_carries_no_count_of_the_entities_it_withheld() {
    // A broker that ignored the injected `scopeQ`, or matched it more widely than NGSI-LD 4.19
    // says, counts the entities this layer withholds as well. What the count says beyond the rows
    // that arrive is what was hidden, so it goes whether or not this page withheld anything.
    const ANSWER: &str = r#"[{"id":"urn:1","scope":"/MadridX/x"},{"id":"urn:2","scope":"/Madrid/x"}]"#;
    let query = r#"{"type":"Query","entities":[{"type":"Vehicle"}]}"#;

    for (method, uri, body) in [
        (Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", ""),
        (Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&limit=0&count=true", ""),
        (Method::POST, "/ngsi-ld/v1/entityOperations/query?count=true", query),
        (
            Method::GET,
            "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=after&timeAt=2020-01-01T00:00:00Z&count=true",
            "",
        ),
        (Method::POST, "/ngsi-ld/v1/temporal/entityOperations/query?count=true", query),
    ] {
        let response = counted(method, uri, body, StatusCode::OK, ANSWER).await;

        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        assert!(!response.headers().contains_key("NGSILD-Results-Count"), "{uri}");
        assert_eq!(WithheldResults::of(response.extensions()), 1, "{uri}: recorded for the paging above");
        assert_eq!(body_json(response).await, json!([{ "id": "urn:2", "scope": "/Madrid/x" }]), "{uri}");
    }
}

#[tokio::test]
async fn a_count_goes_from_an_answer_without_a_body_and_from_a_refusal() {
    // A `HEAD` is a read whose answer has no body to judge, and carries the count all the same.
    let head = counted(Method::HEAD, "/ngsi-ld/v1/entities?type=Vehicle&count=true", "", StatusCode::OK, "").await;
    assert_eq!(head.status(), StatusCode::OK);
    assert!(!head.headers().contains_key("NGSILD-Results-Count"));

    let refused = counted(
        Method::GET,
        "/ngsi-ld/v1/entities?type=Vehicle&count=true",
        "",
        StatusCode::BAD_REQUEST,
        r#"{"type":"https://uri.etsi.org/ngsi-ld/errors/BadRequestData","title":"Bad request"}"#,
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert!(!refused.headers().contains_key("NGSILD-Results-Count"));
}

#[tokio::test]
async fn a_registration_listing_carries_no_count_of_the_registrations_it_withheld() {
    const ANSWER: &str = r#"[
        {"id":"urn:r:1","type":"ContextSourceRegistration","endpoint":"http://source.test","scope":"/Madrid/x","information":[{"entities":[{"type":"Vehicle"}]}]},
        {"id":"urn:r:2","type":"ContextSourceRegistration","endpoint":"http://source.test","scope":"/Berlin/x","information":[{"entities":[{"type":"Vehicle"}]}]}
    ]"#;

    let response = counted(
        Method::GET,
        "/ngsi-ld/v1/csourceRegistrations?type=Vehicle&count=true",
        "",
        StatusCode::OK,
        ANSWER,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("NGSILD-Results-Count"));
    assert_eq!(WithheldResults::of(response.extensions()), 1, "recorded for the paging above");
    let answer = body_json(response).await;
    assert_eq!(answer.as_array().map(<[Value]>::len), Some(1), "{answer:?}");
}

#[tokio::test]
async fn an_unrestricted_answer_keeps_the_brokers_count() {
    let response = run_with(
        "http://127.0.0.1:1",
        request(Method::GET, "/ngsi-ld/v1/entities?count=true", Some(unrestricted()), ""),
        counting(StatusCode::OK, r#"[{"id":"urn:1","scope":"/Berlin/x"}]"#),
    )
    .await;

    assert_eq!(response.headers().get("NGSILD-Results-Count").unwrap(), "3");
}
