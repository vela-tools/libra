//! Query answers judged entity by entity, as reads by identifier are.

use crate::layer::tests::*;
use axum::http::{HeaderValue, header::ACCEPT};
use libra_response_json::withheld::WithheldResults;
use pretty_assertions::assert_eq;

/// The answer a type-restricted caller is given when the broker answers `answer` labelled
/// `content_type`.
async fn answered(method: Method, uri: &str, body: &str, content_type: &'static str, answer: &Value) -> Response {
    run_with(
        "http://127.0.0.1:1",
        request(method, uri, Some(decision(restriction(&["Vehicle"], MemberOnWrite::Optional))), body),
        index_upstream(content_type, answer.to_string()),
    )
    .await
}

async fn answer_of(response: Response) -> Value {
    strict::parse(body_of(response).await.as_bytes()).expect("JSON")
}

#[tokio::test]
async fn a_collection_answer_withholds_an_entity_with_a_type_outside_the_restriction() {
    // A broker matches `type=Vehicle` against any one of an entity's types (NGSI-LD 4.17), so an
    // entity that is also a `Secret` comes back. A read of it by identifier is refused.
    let answer = json!([{ "id": "urn:1", "type": ["Vehicle", "Secret"] }, { "id": "urn:2", "type": "Vehicle" }]);

    let response = answered(Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", "", "application/json", &answer).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(answer_of(response).await, json!([{ "id": "urn:2", "type": "Vehicle" }]));
}

#[tokio::test]
async fn a_collection_answer_keeps_entities_of_allowed_types() {
    let answer = json!([{ "id": "urn:1", "type": "Vehicle" }, { "id": "urn:2", "type": ["Car", VEHICLE] }]);

    let response = answered(Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", "", "application/json", &answer).await;

    assert_eq!(answer_of(response).await, answer);
}

#[tokio::test]
async fn an_answer_entity_without_a_readable_type_is_withheld() {
    let answer = json!([{ "id": "urn:none" }, { "id": "urn:number", "type": 7 }, { "id": "urn:v", "type": "Vehicle" }]);

    let response = answered(Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", "", "application/json", &answer).await;

    assert_eq!(answer_of(response).await, json!([{ "id": "urn:v", "type": "Vehicle" }]));
}

#[tokio::test]
async fn a_batch_query_answer_is_judged_per_entity() {
    let answer = json!([{ "id": "urn:1", "type": "Building" }, { "id": "urn:2", "type": "Vehicle" }]);

    let response = answered(
        Method::POST,
        "/ngsi-ld/v1/entityOperations/query",
        r#"{"type":"Query","entities":[{"type":"Vehicle"}]}"#,
        "application/json",
        &answer,
    )
    .await;

    assert_eq!(answer_of(response).await, json!([{ "id": "urn:2", "type": "Vehicle" }]));
}

#[tokio::test]
async fn a_temporal_answer_is_judged_per_entity() {
    let answer = json!([
        { "id": "urn:1", "type": ["Vehicle", "Building"], "speed": [{ "type": "Property", "value": 1 }] },
        { "id": "urn:2", "type": "Vehicle", "speed": [{ "type": "Property", "value": 2 }] }
    ]);

    for (method, uri, body) in [
        (
            Method::GET,
            "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=after&timeAt=2020-01-01T00:00:00Z",
            "",
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/temporal/entityOperations/query",
            r#"{"type":"Query","entities":[{"type":"Vehicle"}]}"#,
        ),
    ] {
        let response = answered(method, uri, body, "application/json", &answer).await;

        assert_eq!(
            answer_of(response).await,
            json!([{ "id": "urn:2", "type": "Vehicle", "speed": [{ "type": "Property", "value": 2 }] }]),
            "{uri}"
        );
    }
}

#[tokio::test]
async fn a_geo_json_feature_collection_is_judged_per_feature() {
    let answer = json!({ "type": "FeatureCollection", "features": [
        { "id": "urn:1", "type": "Feature", "properties": { "type": "Building" }, "geometry": null },
        { "id": "urn:2", "type": "Feature", "properties": { "type": "Vehicle" }, "geometry": null }
    ] });

    let response = answered(Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", "", "application/geo+json", &answer).await;

    assert_eq!(
        answer_of(response).await,
        json!({ "type": "FeatureCollection", "features": [{ "id": "urn:2", "type": "Feature", "properties": { "type": "Vehicle" }, "geometry": null }] })
    );
}

/// The answer to `uri` accepting `GeoJSON`, from a broker that labels its `GeoJSON` as plain JSON.
async fn mislabelled(uri: &str, answer: &Value) -> Response {
    let mut request = request(Method::GET, uri, Some(decision(restriction(&["Vehicle"], MemberOnWrite::Optional))), "");
    request.headers_mut().insert(ACCEPT, HeaderValue::from_static("application/geo+json"));

    run_with("http://127.0.0.1:1", request, index_upstream("application/json", answer.to_string())).await
}

#[tokio::test]
async fn a_feature_collection_labelled_as_plain_json_is_judged_per_feature() {
    let answer = json!({ "type": "FeatureCollection", "features": [
        { "id": "urn:1", "type": "Feature", "properties": { "type": "Building" }, "geometry": null },
        { "id": "urn:2", "type": "Feature", "properties": { "type": "Vehicle" }, "geometry": null }
    ] });

    assert_eq!(
        answer_of(mislabelled("/ngsi-ld/v1/entities?type=Vehicle", &answer).await).await,
        json!({ "type": "FeatureCollection", "features": [{ "id": "urn:2", "type": "Feature", "properties": { "type": "Vehicle" }, "geometry": null }] })
    );
}

#[tokio::test]
async fn an_unrestricted_collection_answer_is_forwarded_byte_for_byte() {
    const ANSWER: &str = r#"[ { "id" : "urn:1", "type" : [ "Vehicle", "Secret" ], "speed" : 1.0 } ]"#;

    let response = run_with(
        "http://127.0.0.1:1",
        request(Method::GET, "/ngsi-ld/v1/entities?type=Vehicle", Some(unrestricted()), ""),
        index_upstream("application/json", ANSWER),
    )
    .await;

    assert_eq!(body_of(response).await, ANSWER);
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

/// The answer a type-restricted caller is given when the broker answers [`counting`].
async fn counted(method: Method, uri: &str, body: &str, status: StatusCode, answer: &'static str) -> Response {
    run_with(
        "http://127.0.0.1:1",
        request(method, uri, Some(decision(restriction(&["Vehicle"], MemberOnWrite::Optional))), body),
        counting(status, answer),
    )
    .await
}

#[tokio::test]
async fn a_query_answer_carries_no_count_of_the_entities_it_withheld() {
    // The broker counts every entity it matched, on every page (NGSI-LD 6.3.13), the mixed one this
    // layer withholds included. What the count says beyond the rows that arrive is what was hidden,
    // and a `q` steers it, so it goes whether or not this page withheld anything.
    const ANSWER: &str = r#"[{"id":"urn:1","type":["Vehicle","Secret"]},{"id":"urn:2","type":"Vehicle"}]"#;
    let query = r#"{"type":"Query","entities":[{"type":"Vehicle"}]}"#;

    for (method, uri, body) in [
        (Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", ""),
        (Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&q=pin%3E4000&limit=0&count=true", ""),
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
        assert_eq!(answer_of(response).await, json!([{ "id": "urn:2", "type": "Vehicle" }]), "{uri}");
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
        {"id":"urn:r:1","type":"ContextSourceRegistration","endpoint":"http://source.test","information":[{"entities":[{"type":"Vehicle"}]}]},
        {"id":"urn:r:2","type":"ContextSourceRegistration","endpoint":"http://source.test","information":[{"entities":[{"type":"Building"}]}]}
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
    let answer = answer_of(response).await;
    assert_eq!(answer.as_array().map(<[Value]>::len), Some(1), "{answer:?}");
}

#[tokio::test]
async fn an_unrestricted_answer_keeps_the_brokers_count() {
    let response = run_with(
        "http://127.0.0.1:1",
        request(Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", Some(unrestricted()), ""),
        counting(StatusCode::OK, r#"[{"id":"urn:1","type":["Vehicle","Secret"]}]"#),
    )
    .await;

    assert_eq!(response.headers().get("NGSILD-Results-Count").unwrap(), "3");
}
