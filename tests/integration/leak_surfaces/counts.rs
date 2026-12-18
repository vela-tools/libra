//! What a broker's count says about the results a restriction withholds.
//!
//! Asked with `count=true`, a broker sets `NGSILD-Results-Count` to the number of results its query
//! matched, on every page (NGSI-LD 6.3.13). A restriction that withholds results from an answer
//! would leave that number counting the hidden ones, and a `q` steers it over their own attributes,
//! so a restricted answer that withholds results carries no count. Each test asks an unrestricted
//! caller first, to show the broker does count, so a missing count is Libra's doing.

use crate::{divergence, group};
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::{BrokerKind, Endpoints},
    tenant_creation,
};
use reqwest::{
    Method,
    StatusCode,
    blocking::{Client, Response},
};
use serde_json::{Value, json};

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

/// The count an answer carries, if it carries one.
fn count(response: &Response) -> Option<String> {
    response
        .headers()
        .get("NGSILD-Results-Count")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// The identifiers a listing answers with.
fn ids(response: Response) -> Vec<String> {
    let answer: Value = response.json().expect("the answer should be JSON");

    answer
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("id")?.as_str().map(str::to_owned))
        .collect()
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
fn a_type_restriction_forwards_no_count_of_the_entities_it_withholds() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    if divergence::refuses_several_types(&stack) {
        return;
    }
    let tenant = stack.own_tenant("counts-type");
    let plain = unique_id("Vehicle");
    let mixed = unique_id("Vault");
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": plain, "type": "Vehicle", "speed": { "type": "Property", "value": 1 } }),
    );
    // Selected by `type=Vehicle` (NGSI-LD 4.17), and withheld for also being a Vault.
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": mixed, "type": ["Vehicle", "Vault"], "pin": { "type": "Property", "value": 4721 } }),
    );
    let policies =
        policy("writer", &tenant, r#""entities""#, "[policy.access.entity-type]\nallowed = [\"Vehicle\"]") + &policy("auditor", &tenant, r#""entities""#, "");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let control = ask(&proxy, "auditor", &tenant, &Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", None);
    assert_eq!(count(&control).as_deref(), Some("2"), "the broker counts both entities");

    let listed = ask(&proxy, "writer", &tenant, &Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", None);
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(count(&listed), None, "the count would say an entity was withheld");
    assert_eq!(ids(listed), [plain]);

    let query = json!({ "type": "Query", "entities": [{ "type": "Vehicle" }] });
    for (method, path, body) in [
        // Steered by `q` over the withheld entity's own attribute, the count would read its value.
        (
            Method::GET,
            format!("/ngsi-ld/v1/entities?type=Vehicle&id={mixed}&q=pin%3E4000&count=true"),
            None,
        ),
        (Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&limit=0&count=true".to_owned(), None),
        (Method::HEAD, "/ngsi-ld/v1/entities?type=Vehicle&count=true".to_owned(), None),
        (Method::POST, "/ngsi-ld/v1/entityOperations/query?count=true".to_owned(), Some(&query)),
    ] {
        let response = ask(&proxy, "writer", &tenant, &method, &path, body);

        assert_eq!(response.status(), StatusCode::OK, "{method} {path}");
        assert_eq!(count(&response), None, "{method} {path}");
    }
}

#[test]
fn a_scope_restriction_forwards_no_count_of_the_entities_it_withholds() {
    // Clause 4.19 matches `/Madrid/#` to `/Madrid` and what lies below it. Scorpio 6.0.1 matches
    // the sibling `/MadridX/A` too, and counts it; a conformant broker neither returns nor counts it.
    let stack = require_stack!(group::SCOPE_RESTRICTION);
    let tenant = stack.own_tenant("counts-scope");
    let inside = unique_id("Vehicle");
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": inside, "type": "Vehicle", "scope": "/Madrid/A" }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": unique_id("Vehicle"), "type": "Vehicle", "scope": "/MadridX/A" }),
    );
    let policies =
        policy("writer", &tenant, r#""entities""#, "[policy.access.scope]\nallowed = [\"/Madrid/#\"]") + &policy("auditor", &tenant, r#""entities""#, "");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let control = ask(&proxy, "auditor", &tenant, &Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", None);
    assert_eq!(count(&control).as_deref(), Some("2"), "the broker counts both entities");

    let listed = ask(&proxy, "writer", &tenant, &Method::GET, "/ngsi-ld/v1/entities?type=Vehicle&count=true", None);
    if divergence::keeps_no_scopes(&stack) {
        assert_eq!(listed.status(), StatusCode::BAD_REQUEST);
        return;
    }
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(count(&listed), None, "a broker matching more than the scope filter counts what was withheld");
    assert_eq!(ids(listed), [inside]);
}

#[test]
fn a_restricted_registration_listing_forwards_no_count() {
    // Each restriction withholds a registration of this listing: one also registering a Building,
    // one in Berlin, one naming only `pin`. The broker counts all four.
    let stack = require_stack!(group::CONTEXT_SOURCE_REGISTRATIONS);
    let tenant = stack.own_tenant("counts-registrations");
    for (types, scope, names) in [
        (vec!["Vehicle"], "/Madrid/A", ["speed"]),
        (vec!["Vehicle", "Building"], "/Madrid/A", ["speed"]),
        (vec!["Vehicle"], "/Berlin/A", ["speed"]),
        (vec!["Vehicle"], "/Madrid/A", ["pin"]),
    ] {
        let entities: Vec<Value> = types.iter().map(|entity_type| json!({ "type": entity_type })).collect();
        register(
            &stack,
            &tenant,
            &json!({
                "id": unique_id("ContextSourceRegistration"),
                "type": "ContextSourceRegistration",
                "endpoint": "http://source.test",
                "scope": scope,
                "information": [{ "entities": entities, "propertyNames": names }]
            }),
        );
    }
    let registrations = r#""registrations""#;
    let restricted = [
        ("typed", "[policy.access.entity-type]\nallowed = [\"Vehicle\"]"),
        ("scoped", "[policy.access.scope]\nallowed = [\"/Madrid/#\"]"),
        ("picked", "[policy.access.attribute]\naction = \"pick\"\nattributes = [\"speed\"]"),
    ];
    let policies = restricted
        .iter()
        .map(|(user, restriction)| policy(user, &tenant, registrations, restriction))
        .collect::<String>()
        + &policy("auditor", &tenant, registrations, "");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let listing = "/ngsi-ld/v1/csourceRegistrations?type=Vehicle&count=true";

    let control = ask(&proxy, "auditor", &tenant, &Method::GET, listing, None);
    assert_eq!(count(&control).as_deref(), Some("4"), "the broker counts every registration");

    for (user, _) in restricted {
        let listed = ask(&proxy, user, &tenant, &Method::GET, listing, None);

        assert_eq!(listed.status(), StatusCode::OK, "{user}");
        assert_eq!(count(&listed), None, "{user}");
        if user == "scoped" && stack.kind == BrokerKind::Stellio {
            // Stellio holds no scope for any registration, so none is inside an allowed scope.
            stack.unsupported("keeps no `scope` on a registration");
            assert_eq!(ids(listed).len(), 0, "{user} sees none of the four");
        } else {
            assert_eq!(ids(listed).len(), 3, "{user} sees three of the four");
        }
    }
}
