//! An attribute the index lists under an allowed type, held only by entities also of a forbidden
//! one.
//!
//! The broker lists such an attribute with both types in `typeNames`, as it lists one that a
//! Vehicle and a Building each hold. So each attribute a forbidden type shares is asked about in a
//! query of its own, and listed only when an entity the restriction shows holds it.

use crate::layer::tests::*;
use pretty_assertions::assert_eq;
use wiremock::matchers::{method, path, query_param};

const BUILDING: &str = "https://uri.fiware.org/ns/data-models#Building";
const ALARM: &str = "https://uri.etsi.org/ngsi-ld/default-context/alarmCode";
const SPEED: &str = "https://uri.etsi.org/ngsi-ld/default-context/speed";

/// An entity of both types, which the restriction withholds whole, holding `alarmCode` and `speed`.
fn mixed() -> Value {
    json!({
        "id": "urn:ngsi-ld:Vehicle:mixed",
        "type": [VEHICLE, BUILDING],
        "alarmCode": { "type": "Property", "value": "1234" },
        "speed": { "type": "Property", "value": 2 }
    })
}

/// A Vehicle alone, holding `speed`.
fn plain() -> Value {
    json!({ "id": "urn:ngsi-ld:Vehicle:plain", "type": VEHICLE, "speed": { "type": "Property", "value": 1 } })
}

/// A broker holding the two entities: it answers a query for the holders of `alarmCode` with the
/// mixed entity, one for `speed` with both, and the detailed attribute list with `details`.
async fn holding_broker(details: &Value) -> MockServer {
    let server = MockServer::start().await;

    for (attribute, holders) in [(ALARM, json!([mixed()])), (SPEED, json!([mixed(), plain()]))] {
        Mock::given(method("GET"))
            .and(path("/ngsi-ld/v1/entities"))
            .and(query_param("type", VEHICLE))
            .and(query_param("attrs", attribute))
            .and(query_param("limit", "51"))
            .and(header("NGSILD-Tenant", "acme"))
            .respond_with(json_response(&holders))
            .mount(&server)
            .await;
    }

    Mock::given(method("GET"))
        .and(path("/ngsi-ld/v1/attributes"))
        .and(query_param("details", "true"))
        .respond_with(json_response(details))
        .mount(&server)
        .await;

    server
}

/// The detailed attribute list of the two entities, compacted under the request's context, as the
/// broker answers a forwarded request.
fn details() -> Value {
    json!([
        { "id": "ngsi-ld:default-context/alarmCode", "type": "Attribute", "attributeName": "alarmCode", "typeNames": ["Vehicle", "Building"] },
        { "id": "ngsi-ld:default-context/speed", "type": "Attribute", "attributeName": "speed", "typeNames": ["Building", "Vehicle"] }
    ])
}

/// The queries the broker received for the holders of an attribute, by their `attrs`.
async fn asked_about(server: &MockServer) -> Vec<String> {
    let received = server.received_requests().await.unwrap_or_default();
    let mut asked: Vec<String> = received
        .iter()
        .filter(|request| request.url.path() == "/ngsi-ld/v1/entities")
        .filter_map(|request| request.url.query_pairs().find(|(name, _)| name == "attrs").map(|(_, value)| value.into_owned()))
        .collect();
    asked.sort();

    asked
}

#[tokio::test]
async fn the_detailed_list_drops_an_attribute_only_withheld_entities_hold() {
    let server = holding_broker(&json!([])).await;

    let response = attribute_index(
        &server.uri(),
        "/ngsi-ld/v1/attributes?details=true",
        index_upstream("application/ld+json", details().to_string()),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        strict::parse(body_of(response).await.as_bytes()).expect("JSON"),
        json!([{ "id": "ngsi-ld:default-context/speed", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle"] }])
    );
    assert_eq!(asked_about(&server).await, vec![ALARM.to_owned(), SPEED.to_owned()]);
}

#[tokio::test]
async fn the_attribute_list_drops_an_attribute_only_withheld_entities_hold() {
    // The pre-flight's detailed list is compacted under the core context, which writes the types by
    // IRI.
    let server = holding_broker(&json!([
        { "id": "ngsi-ld:default-context/alarmCode", "type": "Attribute", "attributeName": "alarmCode", "typeNames": [VEHICLE, BUILDING] },
        { "id": "ngsi-ld:default-context/speed", "type": "Attribute", "attributeName": "speed", "typeNames": [BUILDING, VEHICLE] }
    ]))
    .await;
    let list = r#"{"id":"urn:ngsi-ld:AttributeList:1","type":"AttributeList","attributeList":["alarmCode","speed"]}"#;

    let response = attribute_index(&server.uri(), "/ngsi-ld/v1/attributes", index_upstream("application/json", list)).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_of(response).await,
        r#"{"id":"urn:ngsi-ld:AttributeList:1","type":"AttributeList","attributeList":["speed"]}"#
    );
    assert_eq!(asked_about(&server).await, vec![ALARM.to_owned(), SPEED.to_owned()]);
}

#[tokio::test]
async fn a_single_attribute_only_withheld_entities_hold_is_answered_as_unknown() {
    let server = holding_broker(&json!([])).await;
    let held = r#"{"id":"ngsi-ld:default-context/alarmCode","type":"Attribute","attributeCount":1,"attributeName":"alarmCode","attributeTypes":["Property"],"typeNames":["Building","Vehicle"]}"#;
    let unknown = r#"{"type":"https://uri.etsi.org/ngsi-ld/errors/ResourceNotFound","title":"alarmCode not found","status":404}"#;

    let hidden = attribute_index(&server.uri(), "/ngsi-ld/v1/attributes/alarmCode", index_upstream("application/json", held)).await;
    let absent = attribute_index(
        &server.uri(),
        "/ngsi-ld/v1/attributes/alarmCode",
        answering(StatusCode::NOT_FOUND, "application/json", unknown),
    )
    .await;

    assert_eq!((hidden.status(), absent.status()), (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND));
    assert_eq!(body_of(hidden).await, body_of(absent).await);
}

#[tokio::test]
async fn an_attribute_no_forbidden_type_shares_is_not_asked_about() {
    // The broker URL leads nowhere, so a query would fail the request.
    let only_allowed = r#"[{"id":"ngsi-ld:default-context/speed","type":"Attribute","attributeName":"speed","attributeCount":1,"typeNames":["Vehicle"]}]"#;

    let response = attribute_index(
        "http://127.0.0.1:1",
        "/ngsi-ld/v1/attributes?details=true",
        index_upstream("application/json", only_allowed),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_of(response).await, only_allowed);
}

#[tokio::test]
async fn an_answer_holding_a_shown_entity_without_the_attribute_does_not_keep_it() {
    // A broker that reads `attrs` as a projection alone answers with every Vehicle.
    let server = broker(&json!([mixed(), json!({ "id": "urn:ngsi-ld:Vehicle:bare", "type": VEHICLE })])).await;
    let held = r#"{"id":"ngsi-ld:default-context/alarmCode","type":"Attribute","attributeName":"alarmCode","typeNames":["Building","Vehicle"]}"#;

    let response = attribute_index(&server.uri(), "/ngsi-ld/v1/attributes/alarmCode", index_upstream("application/json", held)).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_index_is_refused_when_the_holders_cannot_be_asked_about() {
    for uri in ["/ngsi-ld/v1/attributes?details=true", "/ngsi-ld/v1/attributes/alarmCode"] {
        let server = failing_broker(500).await;
        let answer = if uri.contains("details") {
            details()
        } else {
            json!({ "id": "ngsi-ld:default-context/alarmCode", "type": "Attribute", "attributeName": "alarmCode", "typeNames": ["Vehicle", "Building"] })
        };

        let response = attribute_index(&server.uri(), uri, index_upstream("application/json", answer.to_string())).await;

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY, "{uri}");
    }
}

#[tokio::test]
async fn an_attribute_list_is_not_forwarded_when_the_holders_cannot_be_asked_about() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ngsi-ld/v1/attributes"))
        .respond_with(json_response(&json!([
            { "id": "ngsi-ld:default-context/alarmCode", "type": "Attribute", "attributeName": "alarmCode", "typeNames": [VEHICLE, BUILDING] }
        ])))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/ngsi-ld/v1/entities"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let seen = Seen::default();

    let response = run(
        &server.uri(),
        request(
            Method::GET,
            "/ngsi-ld/v1/attributes",
            Some(decision(restriction(&["Vehicle"], MemberOnWrite::Optional))),
            "",
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(seen.uri(), None, "the request is not forwarded");
}

/// The detailed attribute list a pre-flight reads beside a type index request, compacted under the
/// core context, which writes the types by IRI.
fn core_details() -> Value {
    json!([
        { "id": "ngsi-ld:default-context/alarmCode", "type": "Attribute", "attributeName": "alarmCode", "typeNames": [VEHICLE, BUILDING] },
        { "id": "ngsi-ld:default-context/speed", "type": "Attribute", "attributeName": "speed", "typeNames": [BUILDING, VEHICLE] },
        { "id": "ngsi-ld:default-context/plate", "type": "Attribute", "attributeName": "plate", "typeNames": [VEHICLE] }
    ])
}

#[tokio::test]
async fn the_detailed_type_list_drops_an_attribute_only_withheld_entities_of_the_type_hold() {
    let server = holding_broker(&core_details()).await;
    let types = json!([
        { "id": VEHICLE, "type": "EntityType", "typeName": "Vehicle", "attributeNames": ["alarmCode", "speed", "plate"] },
        { "id": BUILDING, "type": "EntityType", "typeName": "Building", "attributeNames": ["alarmCode", "speed"] }
    ]);

    let response = attribute_index(
        &server.uri(),
        "/ngsi-ld/v1/types?details=true",
        index_upstream("application/json", types.to_string()),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        strict::parse(body_of(response).await.as_bytes()).expect("JSON"),
        json!([{ "id": VEHICLE, "type": "EntityType", "typeName": "Vehicle", "attributeNames": ["speed", "plate"] }])
    );
    assert_eq!(asked_about(&server).await, vec![ALARM.to_owned(), SPEED.to_owned()]);
}

#[tokio::test]
async fn a_types_details_drop_an_attribute_only_withheld_entities_of_it_hold() {
    let server = holding_broker(&core_details()).await;
    let vehicle = json!({
        "id": VEHICLE,
        "type": "EntityTypeInfo",
        "typeName": "Vehicle",
        "entityCount": 2,
        "attributeDetails": [
            { "id": "ngsi-ld:default-context/alarmCode", "type": "Attribute", "attributeName": "alarmCode", "attributeTypes": ["Property"] },
            { "id": "ngsi-ld:default-context/speed", "type": "Attribute", "attributeName": "speed", "attributeTypes": ["Property"] },
            { "id": "ngsi-ld:default-context/plate", "type": "Attribute", "attributeName": "plate", "attributeTypes": ["Property"] }
        ]
    });

    let response = attribute_index(
        &server.uri(),
        "/ngsi-ld/v1/types/Vehicle",
        index_upstream("application/json", vehicle.to_string()),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        strict::parse(body_of(response).await.as_bytes()).expect("JSON"),
        json!({
            "id": VEHICLE,
            "type": "EntityTypeInfo",
            "typeName": "Vehicle",
            "entityCount": 2,
            "attributeDetails": [
                { "id": "ngsi-ld:default-context/speed", "type": "Attribute", "attributeName": "speed", "attributeTypes": ["Property"] },
                { "id": "ngsi-ld:default-context/plate", "type": "Attribute", "attributeName": "plate", "attributeTypes": ["Property"] }
            ]
        }),
        "the count is the broker's: the index cannot split it"
    );
    assert_eq!(asked_about(&server).await, vec![ALARM.to_owned(), SPEED.to_owned()]);
}

#[tokio::test]
async fn the_plain_type_list_reads_no_holders() {
    // The broker URL leads nowhere, so a pre-flight would fail the request.
    let list = r#"{"id":"urn:ngsi-ld:EntityTypeList:1","type":"EntityTypeList","typeList":["Vehicle","Building"]}"#;

    let response = attribute_index("http://127.0.0.1:1", "/ngsi-ld/v1/types", index_upstream("application/json", list)).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_of(response).await,
        r#"{"id":"urn:ngsi-ld:EntityTypeList:1","type":"EntityTypeList","typeList":["Vehicle"]}"#
    );
}

#[tokio::test]
async fn the_type_index_is_refused_when_the_holders_cannot_be_read() {
    for uri in ["/ngsi-ld/v1/types?details=true", "/ngsi-ld/v1/types/Vehicle"] {
        let server = failing_broker(500).await;
        let seen = Seen::default();

        let response = run(
            &server.uri(),
            request(Method::GET, uri, Some(decision(restriction(&["Vehicle"], MemberOnWrite::Optional))), ""),
            &seen,
        )
        .await;

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY, "{uri}");
        assert_eq!(seen.uri(), None, "{uri} is not forwarded");
    }
}
