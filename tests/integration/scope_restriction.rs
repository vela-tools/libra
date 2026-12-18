//! Scope restriction, enforced against entities a broker really holds.
//!
//! A by-id read carries no scope of its own, so the only way to know whether the entity is inside
//! the allowed scopes is to ask the broker what it is. That preflight is the part a unit test
//! cannot cover, and it must fail closed: a non-2xx answer from the broker is never read as
//! permission.

use crate::{divergence, group};
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::Endpoints,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// The tenant these entities live in.
const TENANT: &str = "gardens";

/// Allows the writer reads inside one branch of the scope tree.
const POLICIES: &str = r#"
[[policy]]
id = "madrid-gardens"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["gardens"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.scope]
allowed = ["/Madrid/Gardens/#"]
"#;

/// Seeds an entity carrying `scope`, and reports its identifier.
fn seed_scoped(stack: &Endpoints, scope: &str) -> String {
    seed_typed(stack, "Garden", scope)
}

/// Seeds an entity of `kind` carrying `scope`, and reports its identifier.
fn seed_typed(stack: &Endpoints, kind: &str, scope: &str) -> String {
    let id = unique_id(kind);
    create(
        stack,
        Some(TENANT),
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": kind,
            "scope": scope,
            "name": { "type": "Property", "value": "seeded" }
        }),
    );

    id
}

#[test]
fn an_entity_inside_the_allowed_scope_is_readable() {
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let id = seed_scoped(&stack, "/Madrid/Gardens/Retiro");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");
    let status = response.status();
    let answer = response.text().unwrap_or_default();

    if divergence::keeps_no_scopes(&stack) {
        // The broker holds no scope for the entity, so it is inside no scope the policy allows.
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
        return;
    }
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[test]
fn an_entity_outside_the_allowed_scope_is_refused() {
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let id = seed_scoped(&stack, "/Barcelona/Port");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::NOT_FOUND, "the entity is outside every scope the policy allows");
}

#[test]
fn an_entity_stored_in_a_scope_outside_the_syntax_is_answered_as_absent() {
    // A scope without its leading `/` is outside the scope syntax, so no pattern covers it, and the
    // entity is answered as an absent identifier is.
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let id = seed_scoped(&stack, "Madrid/Gardens/Retiro");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let answer = response.text().unwrap_or_default();
    assert!(!answer.contains("Retiro"), "a withheld entity is answered as an absent one: {answer}");
}

#[test]
fn a_query_filtering_outside_the_allowed_scope_is_refused() {
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Garden&scopeQ=/Barcelona/%23")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn a_query_filtering_inside_the_allowed_scope_is_answered() {
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    seed_scoped(&stack, "/Madrid/Gardens/Retiro");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Garden&scopeQ=/Madrid/Gardens/Retiro")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");
    let status = response.status();
    let answer = response.text().unwrap_or_default();

    if divergence::keeps_no_scopes(&stack) {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        return;
    }
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[test]
fn a_query_naming_no_scope_at_all_is_narrowed_rather_than_refused() {
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    seed_scoped(&stack, "/Madrid/Gardens/Retiro");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // A caller who names no scope is asking for everything, and the policy allows a branch of it.
    // Refusing would make the restriction unusable; the request is held to the policy's own restriction.
    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Garden")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");
    let status = response.status();
    let answer = response.text().unwrap_or_default();

    if divergence::keeps_no_scopes(&stack) {
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        return;
    }
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[test]
fn a_comma_disjunction_in_a_query_reaches_nothing_outside_the_allowed_scope() {
    // A comma is the disjunction of NGSI-LD clause 4.19 as `|` is, and the broker splits on it, so
    // this filter names a scope outside the restriction. It is narrowed to the side inside it, and
    // the answer carries no count: a broker that matched more than the narrowed filter would count
    // what was withheld.
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let kind = format!("CommaGarden{}", unique_id("Kind").rsplit(':').next().unwrap_or_default().replace('-', ""));
    let inside = seed_typed(&stack, &kind, "/Madrid/Gardens/Retiro");
    seed_typed(&stack, &kind, "/Barcelona/Port");
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!(
            "/ngsi-ld/v1/entities?type={kind}&count=true&scopeQ=/Madrid/Gardens/Retiro,/Barcelona/%23"
        ))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    if divergence::keeps_no_scopes(&stack) {
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        return;
    }
    assert_eq!(response.status(), StatusCode::OK);
    let count = response
        .headers()
        .get("NGSILD-Results-Count")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let answer: Value = response.json().expect("the answer should be JSON");
    let ids: Vec<&str> = answer
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entity| entity.get("id")?.as_str())
        .collect();

    assert_eq!(ids, [inside.as_str()]);
    assert_eq!(count, None, "a scope-restricted answer carries no count of what it withheld");
}
