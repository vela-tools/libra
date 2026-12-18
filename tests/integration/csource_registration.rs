//! Context source registrations under type, scope and attribute restrictions, against a broker that
//! really holds them.
//!
//! A registration (NGSI-LD 5.2.9) says which entity types and attributes a context source provides,
//! and in which scope. Each restriction judges it by the part it is about: a type restriction by the
//! types it registers, a scope restriction by its own `scope`, an attribute restriction by the names
//! in its `propertyNames` and `relationshipNames`. Scorpio refuses a registration query that names
//! no selector, so every listing here carries `type`.

use crate::group;
use libra_test_harness::{
    broker::unique_id,
    identity::token,
    origin::{CannedResponse, Origin},
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::{BrokerKind, Endpoints},
    tenant_creation,
};
use reqwest::{StatusCode, blocking::Client, header::CONTENT_TYPE};
use serde_json::{Value, json};

/// The tenant these registrations live in.
const TENANT: &str = "registry";

/// The registration query every listing sends: Scorpio refuses one without a selector.
const LISTING: &str = "/ngsi-ld/v1/csourceRegistrations?type=Vehicle,Building";

/// A policy allowing the writer reads and writes under one restriction.
fn policy_with(restriction: &str) -> String {
    format!(
        r#"
[[policy]]
id = "registry"
priority = 100

[policy.condition]
resources = ["entities", "temporal", "discovery", "subscriptions", "registrations", "registration-subscriptions", "entity-maps", "contexts"]
users = ["writer"]
tenants = ["registry"]

[policy.access]
effect = "allow"

{restriction}
"#
    )
}

/// A registration of `entity_type` in `scope`, carrying `speed` and `location`.
fn registration(id: &str, entity_type: &str, scope: &str) -> Value {
    json!({
        "id": id,
        "type": "ContextSourceRegistration",
        "endpoint": "http://source.test",
        "scope": scope,
        "information": [{ "entities": [{ "type": entity_type }], "propertyNames": ["speed", "location"] }]
    })
}

/// Creates a registration in the broker directly, around the proxy.
fn seed(stack: &Endpoints, registration: &Value) {
    let response = tenant_creation::write_into(Some(TENANT), || {
        Client::new()
            .post(stack.broker_endpoint("/ngsi-ld/v1/csourceRegistrations"))
            .header("Content-Type", "application/json")
            .header("NGSILD-Tenant", TENANT)
            .body(registration.to_string())
            .send()
            .expect("the broker should answer")
    });

    assert!(
        response.status().is_success(),
        "the broker refused the seed registration: {} {}",
        response.status(),
        response.text().unwrap_or_default()
    );
}

/// Seeds a Vehicle registration in `/Madrid/Gardens/A` and a Building registration in `/Berlin/B`,
/// and reports their identifiers.
fn seed_both(stack: &Endpoints) -> (String, String) {
    let vehicle = unique_id("ContextSourceRegistration");
    let building = unique_id("ContextSourceRegistration");
    seed(stack, &registration(&vehicle, "Vehicle", "/Madrid/Gardens/A"));
    seed(stack, &registration(&building, "Building", "/Berlin/B"));

    (vehicle, building)
}

/// The registrations of a listing among `seeded`, by identifier.
fn listed<'answer>(answer: &'answer Value, seeded: &[&str]) -> Vec<&'answer Value> {
    answer.as_array().map_or_default(|registrations| {
        registrations
            .iter()
            .filter(|registration| registration.get("id").and_then(Value::as_str).is_some_and(|id| seeded.contains(&id)))
            .collect()
    })
}

/// Reads through the proxy and reports the status and the body.
fn read(proxy: &Proxy, path: &str) -> (StatusCode, Value) {
    let response = proxy
        .get(path)
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");
    let status = response.status();

    (status, response.json().unwrap_or(Value::Null))
}

/// Reads one registration through the proxy and reports what a caller can compare between two
/// answers: the status, the media type and the body, with the identifier read replaced by `{id}`.
fn answer(proxy: &Proxy, id: &str) -> (StatusCode, Option<String>, String) {
    let response = proxy
        .get(&format!("/ngsi-ld/v1/csourceRegistrations/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");
    let status = response.status();
    let media_type = response.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()).map(str::to_owned);

    (status, media_type, response.text().unwrap_or_default().replace(id, "{id}"))
}

/// Asserts that the registration `hidden` is answered exactly as one the broker does not hold.
///
/// A broker's 404 is its own: other media type, problem type and wording than Libra's. Passed on,
/// it would tell an identifier that exists from one that does not.
fn assert_answered_as_absent(proxy: &Proxy, hidden: &str) {
    let answered = answer(proxy, hidden);

    assert_eq!(answered.0, StatusCode::NOT_FOUND, "{answered:?}");
    assert_eq!(answer(proxy, &unique_id("ContextSourceRegistration")), answered);
}

/// Asks through the proxy with a `HEAD` and reports the status.
fn probe(proxy: &Proxy, path: &str) -> StatusCode {
    proxy
        .request(reqwest::Method::HEAD, path)
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer")
        .status()
}

/// Creates a registration through the proxy and reports the status.
fn create_through(proxy: &Proxy, registration: &Value) -> StatusCode {
    proxy
        .post("/ngsi-ld/v1/csourceRegistrations")
        .header("NGSILD-Tenant", TENANT)
        .header("Content-Type", "application/json")
        .bearer_auth(token("writer"))
        .body(registration.to_string())
        .send()
        .expect("the proxy should answer")
        .status()
}

#[test]
fn a_type_restriction_shows_and_accepts_only_registrations_of_allowed_types() {
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    let (vehicle, building) = seed_both(&stack);
    let proxy = Proxy::start(&ProxySettings::new(
        &stack,
        &policy_with("[policy.access.entity-type]\nallowed = [\"Vehicle\"]"),
    ));

    let (status, answer) = read(&proxy, LISTING);
    assert_eq!(status, StatusCode::OK, "{answer}");
    let shown = listed(&answer, &[&vehicle, &building]);
    assert_eq!(shown.len(), 1, "only the Vehicle registration is shown: {answer}");
    assert_eq!(shown[0].get("id").and_then(Value::as_str), Some(vehicle.as_str()));

    // A hidden registration is answered exactly as an absent one, so its identifier discloses nothing.
    assert_answered_as_absent(&proxy, &building);

    // A HEAD is answered as the GET is, so its status discloses nothing the GET withholds.
    assert_eq!(probe(&proxy, &format!("/ngsi-ld/v1/csourceRegistrations/{building}")), StatusCode::NOT_FOUND);
    assert_eq!(probe(&proxy, &format!("/ngsi-ld/v1/csourceRegistrations/{vehicle}")), StatusCode::OK);

    let allowed = registration(&unique_id("ContextSourceRegistration"), "Vehicle", "/Madrid/Gardens/A");
    let forbidden = registration(&unique_id("ContextSourceRegistration"), "Building", "/Madrid/Gardens/A");
    assert_eq!(create_through(&proxy, &allowed), StatusCode::CREATED);
    assert_eq!(create_through(&proxy, &forbidden), StatusCode::FORBIDDEN);
}

#[test]
fn a_scope_restriction_shows_and_accepts_only_registrations_in_allowed_scopes() {
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    let (vehicle, building) = seed_both(&stack);
    let proxy = Proxy::start(&ProxySettings::new(
        &stack,
        &policy_with("[policy.access.scope]\nallowed = [\"/Madrid/Gardens/#\"]\nscope-on-write = \"required\""),
    ));

    let (status, answer) = read(&proxy, LISTING);
    assert_eq!(status, StatusCode::OK, "{answer}");
    let shown = listed(&answer, &[&vehicle, &building]);
    if stack.kind == BrokerKind::Stellio {
        // Stellio holds no scope for either registration, so neither is inside an allowed scope.
        stack.unsupported("keeps no `scope` on a registration, and refuses `scopeQ` on registrations (501)");
        assert!(shown.is_empty(), "no registration is shown: {answer}");
    } else {
        assert_eq!(shown.len(), 1, "only the Madrid registration is shown: {answer}");
        assert_eq!(shown[0].get("id").and_then(Value::as_str), Some(vehicle.as_str()));
    }

    // A hidden registration is answered exactly as an absent one, so its identifier discloses nothing.
    assert_answered_as_absent(&proxy, &building);

    // A HEAD is answered as the GET is, so its status discloses nothing the GET withholds.
    let vehicle_status = if stack.kind == BrokerKind::Stellio {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::OK
    };
    assert_eq!(probe(&proxy, &format!("/ngsi-ld/v1/csourceRegistrations/{building}")), StatusCode::NOT_FOUND);
    assert_eq!(probe(&proxy, &format!("/ngsi-ld/v1/csourceRegistrations/{vehicle}")), vehicle_status);

    let allowed = registration(&unique_id("ContextSourceRegistration"), "Vehicle", "/Madrid/Gardens/B");
    let forbidden = registration(&unique_id("ContextSourceRegistration"), "Vehicle", "/Berlin/B");
    assert_eq!(create_through(&proxy, &allowed), StatusCode::CREATED);
    assert_eq!(create_through(&proxy, &forbidden), StatusCode::FORBIDDEN);
}

#[test]
fn an_attribute_restriction_narrows_the_names_a_registration_lists() {
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    let (vehicle, _) = seed_both(&stack);
    let location_only = unique_id("ContextSourceRegistration");
    seed(
        &stack,
        &json!({
            "id": location_only,
            "type": "ContextSourceRegistration",
            "endpoint": "http://source.test",
            "information": [{ "entities": [{ "type": "Vehicle" }], "propertyNames": ["location"] }]
        }),
    );
    let proxy = Proxy::start(&ProxySettings::new(
        &stack,
        &policy_with("[policy.access.attribute]\naction = \"pick\"\nattributes = [\"speed\"]"),
    ));

    let (status, answer) = read(&proxy, &format!("/ngsi-ld/v1/csourceRegistrations/{vehicle}"));

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer.get("endpoint"),
        Some(&json!("http://source.test")),
        "the registration's structure stays: {answer}"
    );
    assert_eq!(answer.pointer("/information/0/propertyNames"), Some(&json!(["speed"])), "{answer}");

    // A registration of no allowed attribute is hidden, and answered exactly as an absent one.
    assert_answered_as_absent(&proxy, &location_only);
}

/// A policy allowing the writer entity reads under `entities` and registration reads under
/// `registrations`, each the body of its `[policy.access]` table.
fn reads_with(entities: &str, registrations: &str) -> String {
    let policy = |id: &str, resource: &str, access: &str| {
        format!(
            r#"
[[policy]]
id = "{id}"
priority = 100

[policy.condition]
resources = ["{resource}"]
operations = ["read"]
users = ["writer"]
tenants = ["registry"]

[policy.access]
{access}
"#
        )
    };

    policy("entities", "entities", entities) + &policy("registrations", "registrations", registrations)
}

#[test]
fn a_broker_warning_naming_a_registration_reaches_only_a_caller_who_may_read_every_registration() {
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    // What Andromeda answers a read of a Vehicle when a source registered for Building did not
    // respond: the Vehicle, and the Building registration named in a warning (NGSI-LD 6.3.17).
    let hidden = "urn:ngsi-ld:ContextSourceRegistration:building";
    let origin = Origin::replying(&CannedResponse {
        headers: vec![("NGSILD-Warning".to_owned(), format!(r#"199 - "context source {hidden} did not respond""#))],
        ..CannedResponse::ok(
            "application/json",
            r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","scope":"/Madrid/Gardens/A","speed":{"type":"Property","value":50}}"#,
        )
    });
    let allow = "effect = \"allow\"";
    let vehicles = "effect = \"allow\"\n[policy.access.entity-type]\nallowed = [\"Vehicle\"]";

    for (policies, shown) in [
        (policy_with(""), true),
        (policy_with("[policy.access.entity-type]\nallowed = [\"Vehicle\"]"), false),
        (policy_with("[policy.access.scope]\nallowed = [\"/Madrid/Gardens/#\"]"), false),
        (policy_with("[policy.access.attribute]\naction = \"pick\"\nattributes = [\"speed\"]"), false),
        // The warnings are about registrations, so what decides is how the caller may read those.
        (reads_with(allow, "effect = \"deny\""), false),
        (reads_with(allow, vehicles), false),
        (reads_with(vehicles, allow), true),
    ] {
        let proxy = Proxy::start(&ProxySettings {
            upstream: origin.address(),
            ..ProxySettings::new(&stack, &policies)
        });

        let response = proxy
            .get("/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1")
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");

        assert_eq!(response.status(), StatusCode::OK, "under {policies}");
        let warnings: Vec<&str> = response
            .headers()
            .get_all("NGSILD-Warning")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .collect();
        assert_eq!(warnings.iter().any(|warning| warning.contains(hidden)), shown, "under {policies}: {warnings:?}");
    }
}

#[test]
fn an_attribute_restriction_refuses_a_registration_that_names_no_attribute() {
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    let proxy = Proxy::start(&ProxySettings::new(
        &stack,
        &policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]"),
    ));
    let names = |information: Value| {
        json!({
            "id": unique_id("ContextSourceRegistration"),
            "type": "ContextSourceRegistration",
            "endpoint": "http://source.test",
            "information": information
        })
    };

    // An info that names no attribute matches a query for any of them, `location` included.
    assert_eq!(
        create_through(&proxy, &names(json!([{ "entities": [{ "type": "Vehicle" }] }]))),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create_through(&proxy, &names(json!([{ "entities": [{ "type": "Vehicle" }], "propertyNames": null }]))),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create_through(&proxy, &names(json!([{ "entities": [{ "type": "Vehicle" }], "propertyNames": ["speed"] }]))),
        StatusCode::CREATED
    );
}
