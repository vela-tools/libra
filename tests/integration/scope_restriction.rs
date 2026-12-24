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
    stack::{BrokerKind, Endpoints},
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

/// Seeds an entity of `kind` carrying `scope`, one scope or an array of them, and reports its
/// identifier.
fn seed_typed(stack: &Endpoints, kind: &str, scope: impl Into<Value>) -> String {
    let id = unique_id(kind);
    let scope = scope.into();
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
fn a_geojson_read_names_no_scope_outside_the_allowed_ones() {
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let id = seed_typed(&stack, "Garden", json!(["/Madrid/Gardens/Retiro", "/Barcelona/Port"]));
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    for path in [format!("/ngsi-ld/v1/entities/{id}"), format!("/ngsi-ld/v1/entities?type=Garden&id={id}")] {
        let response = proxy
            .get(&path)
            .header("NGSILD-Tenant", TENANT)
            .header("Accept", "application/geo+json")
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");
        let status = response.status();
        let answer = response.text().unwrap_or_default();

        assert!(!answer.contains("Barcelona"), "{path}: {answer}");
        if !divergence::keeps_no_scopes(&stack) {
            assert_eq!(status, StatusCode::OK, "{path}: {answer}");
            assert!(answer.contains("/Madrid/Gardens/Retiro"), "{path}: {answer}");
        }
    }

    if stack.kind == BrokerKind::Stellio {
        stack.worked_around("labels a GeoJSON answer `application/json`");
    }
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

/// Four entities of a type of their own, in scopes of their own inside the allowed one.
struct ScopedGardens {
    kind: String,
    /// The scope levels `A`, `B`, `C` and `D`, as whole paths.
    scopes: [String; 4],
    in_a_and_b: String,
    in_a_and_c: String,
    in_d: String,
}

impl ScopedGardens {
    fn seed(stack: &Endpoints) -> Self {
        let kind = format!("GroupGarden{}", unique_id("Kind").rsplit(':').next().unwrap_or_default().replace('-', ""));
        // Scorpio answers a disjunction of scopes with entities of every type, so the scopes are
        // this test's own as the type is.
        let scopes = ["A", "B", "C", "D"].map(|level| format!("/Madrid/Gardens/{kind}/{level}"));
        let [a, b, c, d] = &scopes;
        seed_typed(stack, &kind, a.as_str());

        Self {
            in_a_and_b: seed_typed(stack, &kind, json!([a, b])),
            in_a_and_c: seed_typed(stack, &kind, json!([a, c])),
            in_d: seed_typed(stack, &kind, d.as_str()),
            kind,
            scopes,
        }
    }

    /// The status of a query filtered by `scope_q`, and the identifiers it answers with, sorted.
    fn query(&self, proxy: &Proxy, scope_q: &str) -> (StatusCode, Vec<String>) {
        let response = proxy
            .get(&format!("/ngsi-ld/v1/entities?type={}&scopeQ={scope_q}", self.kind))
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");
        let status = response.status();
        let answer: Value = response.json().expect("the answer should be JSON");
        let mut ids: Vec<String> = answer
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entity| entity.get("id")?.as_str().map(str::to_owned))
            .collect();
        ids.sort();

        (status, ids)
    }
}

#[test]
fn a_conjunction_beside_other_scopes_is_answered_wherever_it_is_written() {
    // Scorpio 6.0.1 answers 500 to a filter that goes on after a closing parenthesis, whether the
    // parentheses hold one scope or several. Libra writes the conjunction last and one scope without
    // parentheses, so the caller may write them in any order.
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let gardens = ScopedGardens::seed(&stack);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));
    let [a, b, _, d] = &gardens.scopes;
    let mut expected = vec![gardens.in_a_and_b.clone(), gardens.in_d.clone()];
    expected.sort();

    let lacking = divergence::keeps_no_scopes(&stack);
    for scope_q in [
        format!("({a};{b})|{d}"),
        format!("{d}|({a};{b})"),
        format!("({d})|({a};{b})"),
        format!("({a};{b}),({d})"),
    ] {
        let (status, ids) = gardens.query(&proxy, &scope_q);

        if lacking {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{scope_q}");
            continue;
        }
        assert_eq!((status, &ids), (StatusCode::OK, &expected), "{scope_q}");
    }
    if stack.kind == BrokerKind::Scorpio {
        stack.worked_around("answers 500 to a `scopeQ` that goes on after a closing parenthesis");
    }
}

#[test]
fn several_conjunctions_in_a_query_are_answered() {
    // Clause 4.19 writes each conjunction in parentheses, so one of two is followed by the other
    // and no order avoids what Scorpio 6.0.1 fails on. It takes them without parentheses, which the
    // clause does not allow and the other brokers refuse.
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let gardens = ScopedGardens::seed(&stack);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));
    let [a, b, c, _] = &gardens.scopes;
    let mut expected = vec![gardens.in_a_and_b.clone(), gardens.in_a_and_c.clone()];
    expected.sort();

    let (status, ids) = gardens.query(&proxy, &format!("({a};{b})|({a};{c})"));

    if divergence::keeps_no_scopes(&stack) {
        assert_eq!(status, StatusCode::BAD_REQUEST);
        return;
    }
    if stack.kind == BrokerKind::Scorpio {
        stack.deviates("answers 500 to a `scopeQ` of two conjunctions");
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        return;
    }
    assert_eq!((status, ids), (StatusCode::OK, expected));
}
