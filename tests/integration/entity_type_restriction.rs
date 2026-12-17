//! Entity-type restriction, including the by-id read that carries no type.
//!
//! `GET /entities/{id}` says nothing about what it is fetching, so the type has to come from the
//! broker. The restriction is therefore only as good as what that preflight does when the broker
//! answers something other than the entity, which must never let the request through.

use crate::group;
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    origin::address,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::Endpoints,
};
use reqwest::{Method, StatusCode, blocking::Client};
use serde_json::{Value, json};

/// The tenant these entities live in.
const TENANT: &str = "fleet";

/// Allows the writer reads of one type and nothing else.
const POLICIES: &str = r#"
[[policy]]
id = "vehicles-only"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["fleet"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#;

/// Seeds an entity of `kind`, and reports its identifier.
fn seed(stack: &Endpoints, kind: &str) -> String {
    let id = unique_id(kind);
    create(
        stack,
        Some(TENANT),
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": kind,
            "name": { "type": "Property", "value": "seeded" }
        }),
    );

    id
}

#[test]
fn a_query_for_the_allowed_type_is_answered() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    seed(&stack, "Vehicle");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::OK, "{}", response.text().unwrap_or_default());
}

#[test]
fn a_query_for_another_type_is_refused() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Building")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn a_by_id_read_of_the_allowed_type_is_answered() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = seed(&stack, "Vehicle");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::OK, "{}", response.text().unwrap_or_default());
}

/// Reads one entity by identifier through `proxy` and reports the status and the body.
fn read_by_id(proxy: &Proxy, id: &str) -> (StatusCode, String) {
    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    (response.status(), response.text().unwrap_or_default())
}

#[test]
fn a_by_id_read_of_another_type_is_refused() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = seed(&stack, "Building");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // The request names no type at all. Only the broker knows what this identifier is, and the
    // answer decides whether the restriction allows the read.
    let (status, body) = read_by_id(&proxy, &id);

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    // The identifier spells the type, so it is taken out before looking for the type in the refusal.
    let refusal = body.replace(&id, "ID");
    assert!(!refusal.contains("Building"), "the refusal names the stored type: {body}");
}

#[test]
fn an_entity_of_another_type_is_answered_exactly_as_one_that_does_not_exist() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let hidden = seed(&stack, "Building");
    let absent = unique_id("Building");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let (hidden_status, hidden_body) = read_by_id(&proxy, &hidden);
    let (absent_status, absent_body) = read_by_id(&proxy, &absent);

    assert_eq!(hidden_status, absent_status);
    // The bodies differ only in the identifier the caller sent.
    assert_eq!(hidden_body.replace(&hidden, "ID"), absent_body.replace(&absent, "ID"));
}

/// Allows the writer reads and writes of one type and nothing else.
const VEHICLE_READS_AND_WRITES: &str = r#"
[[policy]]
id = "vehicles-read-write"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["fleet"]
operations = ["read", "write"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#;

/// A caller's context giving the name `Building` the IRI the restriction allows.
const RENAMING_CONTEXT: &str = r#"{"Building": "https://uri.etsi.org/ngsi-ld/default-context/Vehicle"}"#;

/// Where a caller links the same context from. Libra reads it from disk; the broker never needs it.
const RENAMING_CONTEXT_URL: &str = "https://contexts.example.test/renaming.jsonld";

/// The entity the broker holds as `id`, read from the broker itself.
fn stored(stack: &Endpoints, id: &str) -> Value {
    Client::new()
        .get(stack.broker_endpoint(&format!("/ngsi-ld/v1/entities/{id}")))
        .header("NGSILD-Tenant", TENANT)
        .header("Accept", "application/json")
        .send()
        .expect("the broker should answer")
        .json()
        .expect("the broker should answer with JSON")
}

/// The value of the `name` the broker holds for `id`, read from the broker itself.
fn stored_name(stack: &Endpoints, id: &str) -> Option<Value> {
    stored(stack, id).get("name")?.get("value").cloned()
}

/// Sends a merge patch of `id` as the writer, and reports the status Libra answered.
fn merge_patch(proxy: &Proxy, id: &str, content_type: &str, body: &str) -> StatusCode {
    proxy
        .request(Method::PATCH, &format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .header("Content-Type", content_type)
        .bearer_auth(token("writer"))
        .body(body.to_owned())
        .send()
        .expect("the proxy should answer")
        .status()
}

#[test]
fn a_merge_patch_cannot_add_a_forbidden_type_under_the_type_keyword() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = seed(&stack, "Vehicle");
    let proxy = Proxy::start(&ProxySettings::new(&stack, VEHICLE_READS_AND_WRITES));

    // NGSI-LD v1.9.1 clause 4.4 lets a request write `@type` in place of `type`, and the broker
    // applies it to the stored entity as a type.
    let status = merge_patch(&proxy, &id, "application/json", r#"{"@type":"Building"}"#);

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        stored(&stack, &id).get("type"),
        Some(&json!("Vehicle")),
        "the stored entity must keep its one type"
    );
}

#[test]
fn a_merge_patch_cannot_add_a_forbidden_type_under_a_callers_alias_of_the_type_keyword() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = seed(&stack, "Vehicle");
    let proxy = Proxy::start(&ProxySettings::new(&stack, VEHICLE_READS_AND_WRITES));

    let status = merge_patch(
        &proxy,
        &id,
        "application/ld+json",
        r#"{"@context":[{"kind":"@type"},"https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld"],"kind":"Building"}"#,
    );

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        stored(&stack, &id).get("type"),
        Some(&json!("Vehicle")),
        "the stored entity must keep its one type"
    );
}

#[test]
fn a_write_whose_context_is_in_the_body_is_judged_by_the_type_the_broker_stores() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = seed(&stack, "Building");
    let proxy = Proxy::start(&ProxySettings::new(&stack, VEHICLE_READS_AND_WRITES));

    // The body's context decides what the body's own names mean. The stored entity is judged by
    // the type the broker answers the pre-flight with, under the context it answered in.
    let response = proxy
        .request(Method::PATCH, &format!("/ngsi-ld/v1/entities/{id}/attrs"))
        .header("NGSILD-Tenant", TENANT)
        .header("Content-Type", "application/ld+json")
        .bearer_auth(token("writer"))
        .body(format!(
            r#"{{"@context":{RENAMING_CONTEXT},"name":{{"type":"Property","value":"overwritten"}}}}"#
        ))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::NOT_FOUND, "{}", response.text().unwrap_or_default());
    assert_eq!(stored_name(&stack, &id), Some(json!("seeded")), "the stored entity must be unchanged");
}

#[test]
fn a_read_whose_context_link_is_not_the_first_link_header_is_judged_by_the_type_the_broker_stores() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = seed(&stack, "Building");
    let settings = ProxySettings {
        preloaded_contexts: vec![(address(RENAMING_CONTEXT_URL), format!(r#"{{"@context":{RENAMING_CONTEXT}}}"#))],
        ..ProxySettings::new(&stack, VEHICLE_READS_AND_WRITES)
    };
    let proxy = Proxy::start(&settings);

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .header("Link", "<https://contexts.example.test/terms>; rel=\"describedby\"")
        .header(
            "Link",
            format!("<{RENAMING_CONTEXT_URL}>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\""),
        )
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");
    let status = response.status();
    let body = response.text().unwrap_or_default();

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!body.contains("seeded"), "the stored entity was served: {body}");
}

#[test]
fn a_by_id_read_of_an_entity_that_is_not_there_is_not_permission() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // The preflight cannot establish the type, so the restriction cannot be applied. Reading a
    // failed lookup as permission would turn a missing entity into a bypass.
    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{}", unique_id("Nothing")))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_ne!(response.status(), StatusCode::OK, "an entity nothing could identify must not be served");
}
