//! What the pages of a restricted answer say about the results a restriction withholds.
//!
//! The broker pages over every result its query matched, the withheld ones too, so a page it fills
//! comes back short, empty, or linked to a next page according to results the caller may not see.
//! Under a restriction that withholds results, Libra pages over the visible ones itself. Each test
//! asks an unrestricted caller first, to show what the broker's own pages would have told.

use crate::{divergence, group};
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::Endpoints,
    tenant_creation,
};
use reqwest::{
    Method,
    StatusCode,
    blocking::{Client, Response},
};
use serde_json::{Value, json};
use std::slice;

/// A policy letting `user` read `resources` in `tenant` under `restriction`, which may be empty.
fn policy(user: &str, tenant: &str, resources: &str, restriction: &str) -> String {
    format!(
        r#"
[[policy]]
id = "{user}"
priority = 100

[policy.condition]
users = ["{user}"]
tenants = ["{tenant}"]
operations = ["read"]
resources = [{resources}]

[policy.access]
effect = "allow"

{restriction}
"#
    )
}

/// Sends `method` to `path` in `tenant` as `user`, with `body` as JSON when there is one.
fn ask(proxy: &Proxy, user: &str, tenant: &str, method: &Method, path: &str, body: Option<&Value>) -> Response {
    let mut request = proxy.request(method.clone(), path).header("NGSILD-Tenant", tenant).bearer_auth(token(user));
    if let Some(body) = body {
        request = request.header("Content-Type", "application/json").body(body.to_string());
    }

    request.send().expect("the proxy should answer")
}

/// The target of the link with relation type `relation`, if the answer carries one.
fn link(response: &Response, relation: &str) -> Option<String> {
    response
        .headers()
        .get_all("Link")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(", <"))
        .find(|link| link.contains(&format!("rel=\"{relation}\"")))
        .and_then(|link| link.trim_start_matches('<').split_once('>').map(|(target, _)| target.to_owned()))
}

/// The identifiers an answer lists.
fn ids(response: Response) -> Vec<String> {
    let answer: Value = response.json().expect("the answer should be JSON");

    answer
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("id")?.as_str().map(str::to_owned))
        .collect()
}

/// Every answer from `first` on, following the links to the next page, as status, identifiers,
/// and whether a previous page was linked.
fn walk(proxy: &Proxy, user: &str, tenant: &str, first: &str) -> Vec<(StatusCode, Vec<String>, bool)> {
    let mut pages = Vec::new();
    let mut next = Some(first.to_owned());

    while let Some(path) = next {
        assert!(pages.len() < 20, "the links never ended");
        let response = ask(proxy, user, tenant, &Method::GET, &path, None);
        next = link(&response, "next");
        let previous = link(&response, "prev").is_some();
        pages.push((response.status(), ids(response), previous));
    }

    pages
}

/// Creates a registration in the broker directly, around the proxy.
fn register(stack: &Endpoints, tenant: &str, registration: &Value) {
    let response = tenant_creation::write_into(Some(tenant), || {
        Client::new()
            .post(stack.broker_endpoint("/ngsi-ld/v1/csourceRegistrations"))
            .header("Content-Type", "application/json")
            .header("NGSILD-Tenant", tenant)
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

#[test]
fn a_type_restricted_page_does_not_tell_whether_a_withheld_entity_matched() {
    // The broker orders the mixed entity first. On a page of one, a `q` that matches it fills the
    // page with it, and one that does not leaves the page to the visible entity.
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    if divergence::refuses_several_types(&stack) {
        return;
    }
    let tenant = stack.own_tenant("paging-type");
    let mixed = unique_id("Vault");
    let visible = unique_id("Vehicle");
    // Selected by `type=Vehicle` (NGSI-LD 4.17), and withheld for also being a Vault.
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": mixed, "type": ["Vehicle", "Vault"], "pin": { "type": "Property", "value": 4721 } }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": visible, "type": "Vehicle", "speed": { "type": "Property", "value": 2 } }),
    );
    let policies =
        policy("writer", &tenant, r#""entities""#, "[policy.access.entity-type]\nallowed = [\"Vehicle\"]") + &policy("auditor", &tenant, r#""entities""#, "");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let page = |guess: u32| format!("/ngsi-ld/v1/entities?type=Vehicle&id={mixed},{visible}&q=pin%3E{guess}%7Cspeed%3D%3D2&limit=1");

    let matched = ask(&proxy, "auditor", &tenant, &Method::GET, &page(4000), None);
    assert_eq!(
        ids(matched),
        slice::from_ref(&mixed),
        "the broker fills the page with the mixed entity when it matches"
    );
    let unmatched = ask(&proxy, "auditor", &tenant, &Method::GET, &page(5000), None);
    assert_eq!(ids(unmatched), slice::from_ref(&visible));

    let mut answers = Vec::new();
    for guess in [4000, 5000] {
        let response = ask(&proxy, "writer", &tenant, &Method::GET, &page(guess), None);
        let status = response.status();
        let next = link(&response, "next");
        answers.push((status, next, ids(response)));
    }

    assert_eq!(answers[0], answers[1], "the answer would read the withheld pin");
    assert_eq!(answers[0], (StatusCode::OK, None, vec![visible]));
}

#[test]
fn a_type_restricted_batch_query_does_not_tell_whether_a_withheld_entity_matched() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    if divergence::refuses_several_types(&stack) {
        return;
    }
    let tenant = stack.own_tenant("paging-batch");
    let mixed = unique_id("Vault");
    let visible = unique_id("Vehicle");
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": mixed, "type": ["Vehicle", "Vault"], "pin": { "type": "Property", "value": 4721 } }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": visible, "type": "Vehicle", "speed": { "type": "Property", "value": 2 } }),
    );
    let policies = policy("writer", &tenant, r#""entities""#, "[policy.access.entity-type]\nallowed = [\"Vehicle\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let query = |guess: u32| {
        json!({ "type": "Query", "entities": [{ "id": mixed, "type": "Vehicle" }, { "id": visible, "type": "Vehicle" }],
            "q": format!("pin>{guess}|speed==2") })
    };

    let mut answers = Vec::new();
    for guess in [4000, 5000] {
        let response = ask(
            &proxy,
            "writer",
            &tenant,
            &Method::POST,
            "/ngsi-ld/v1/entityOperations/query?limit=1",
            Some(&query(guess)),
        );
        let status = response.status();
        let next = link(&response, "next");
        answers.push((status, next, ids(response)));
    }

    assert_eq!(answers[0], answers[1], "the answer would read the withheld pin");
    assert_eq!(answers[0], (StatusCode::OK, None, vec![visible]));
}

#[test]
fn a_restricted_caller_pages_through_the_visible_entities_by_libras_links() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    if divergence::refuses_several_types(&stack) {
        return;
    }
    let tenant = stack.own_tenant("paging-walk");
    let mut seeded = Vec::new();
    for index in 0..10 {
        let id = unique_id("Vehicle");
        let types = if index % 3 == 0 { json!(["Vehicle", "Vault"]) } else { json!("Vehicle") };
        create(&stack, Some(&tenant), &json!({ "@context": SEED_CONTEXT, "id": id, "type": types }));
        seeded.push((id, index % 3 != 0));
    }
    let policies =
        policy("writer", &tenant, r#""entities""#, "[policy.access.entity-type]\nallowed = [\"Vehicle\"]") + &policy("auditor", &tenant, r#""entities""#, "");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    // In the broker's order, without the withheld ones.
    let everything = ids(ask(
        &proxy,
        "auditor",
        &tenant,
        &Method::GET,
        "/ngsi-ld/v1/entities?type=Vehicle&limit=100",
        None,
    ));
    let visible: Vec<String> = everything
        .into_iter()
        .filter(|id| seeded.iter().any(|(seeded, shown)| seeded == id && *shown))
        .collect();
    assert_eq!(visible.len(), 6);

    let pages = walk(&proxy, "writer", &tenant, "/ngsi-ld/v1/entities?type=Vehicle&limit=4");

    assert_eq!(
        pages,
        [(StatusCode::OK, visible[..4].to_vec(), false), (StatusCode::OK, visible[4..].to_vec(), true),],
        "two pages of the visible entities: full, then the rest"
    );
}

#[test]
fn a_restricted_registration_listing_is_paged_over_the_visible_registrations() {
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    let tenant = stack.own_tenant("paging-registrations");
    let mut shown = Vec::new();
    for index in 0..5 {
        let id = unique_id("ContextSourceRegistration");
        let types = if index % 2 == 0 { vec!["Vehicle"] } else { vec!["Vehicle", "Building"] };
        let entities: Vec<Value> = types.iter().map(|entity_type| json!({ "type": entity_type })).collect();
        register(
            &stack,
            &tenant,
            &json!({
                "id": id,
                "type": "ContextSourceRegistration",
                "endpoint": "http://source.test",
                "information": [{ "entities": entities }]
            }),
        );
        if index % 2 == 0 {
            shown.push(id);
        }
    }
    let registrations = r#""registrations""#;
    let policies =
        policy("typed", &tenant, registrations, "[policy.access.entity-type]\nallowed = [\"Vehicle\"]") + &policy("auditor", &tenant, registrations, "");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let everything = ids(ask(
        &proxy,
        "auditor",
        &tenant,
        &Method::GET,
        "/ngsi-ld/v1/csourceRegistrations?type=Vehicle&limit=100",
        None,
    ));
    let visible: Vec<String> = everything.into_iter().filter(|id| shown.contains(id)).collect();
    assert_eq!(visible.len(), 3);

    let pages = walk(&proxy, "typed", &tenant, "/ngsi-ld/v1/csourceRegistrations?type=Vehicle&limit=2");

    assert_eq!(
        pages,
        [(StatusCode::OK, visible[..2].to_vec(), false), (StatusCode::OK, visible[2..].to_vec(), true),]
    );
}
