//! A purge from a type- or scope-restricted caller is refused, end to end.
//!
//! `DELETE /entities` (NGSI-LD clause 5.6.21) deletes whatever its query string selects and answers
//! with no entity, and a selection naming only allowed types and scopes still matches an entity
//! that also carries a forbidden one. An origin stands in for the broker, so a refusal shows as a
//! request that never arrived.

use crate::group;
use libra_test_harness::{identity::token, origin::Origin, proxy::Proxy, proxy_settings::ProxySettings, stack::Endpoints};
use reqwest::{Method, StatusCode};

/// The writer reads and writes vehicles in Madrid only.
const MADRID_VEHICLES: &str = r#"
[[policy]]
id = "madrid-vehicles"
priority = 100

[policy.condition]
users = ["writer"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]

[policy.access.scope]
allowed = ["/Madrid/#"]
"#;

/// The same, with writes that leave their type or scope out allowed.
const MADRID_VEHICLES_UNLABELLED_ON_WRITE: &str = r#"
[[policy]]
id = "madrid-vehicles"
priority = 100

[policy.condition]
users = ["writer"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
type-on-write = "optional"

[policy.access.scope]
allowed = ["/Madrid/#"]
scope-on-write = "optional"
"#;

/// The writer reads and writes vehicles only, with no scope restriction.
const VEHICLES_ONLY: &str = r#"
[[policy]]
id = "vehicles"
priority = 100

[policy.condition]
users = ["writer"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#;

/// The writer reads and writes in Madrid only, with no type restriction.
const MADRID_ONLY: &str = r#"
[[policy]]
id = "madrid"
priority = 100

[policy.condition]
users = ["writer"]

[policy.access]
effect = "allow"

[policy.access.scope]
allowed = ["/Madrid/#"]
"#;

/// The writer may not see `location`, with no type or scope restriction.
const WITHOUT_LOCATION: &str = r#"
[[policy]]
id = "without-location"
priority = 100

[policy.condition]
users = ["writer"]

[policy.access]
effect = "allow"

[policy.access.attribute]
action = "omit"
attributes = ["location"]
"#;

/// The writer may do anything, with no restriction.
const EVERYTHING: &str = r#"
[[policy]]
id = "everything"
priority = 100

[policy.condition]
users = ["writer"]

[policy.access]
effect = "allow"
"#;

/// A body naming only what the restriction allows, which says nothing about what a purge deletes.
const MADRID_VEHICLE: &str = r#"{"id":"urn:ngsi-ld:Vehicle:1","type":"Vehicle","scope":"/Madrid/A"}"#;

fn proxy(stack: &Endpoints, origin: &Origin, policies: &str) -> Proxy {
    Proxy::start(&ProxySettings {
        upstream: origin.address(),
        ..ProxySettings::new(stack, policies)
    })
}

/// Sends a request as the writer and reports the status of the answer.
fn status(proxy: &Proxy, method: Method, path: &str, body: Option<&str>) -> StatusCode {
    let mut request = proxy.request(method, path).bearer_auth(token("writer"));
    if let Some(body) = body {
        request = request.header("Content-Type", "application/json").body(body.to_owned());
    }

    request.send().expect("the proxy should answer").status()
}

#[test]
fn a_restricted_purge_is_refused_whatever_it_selects() {
    let stack = require_stack!(group::PURGE);
    let origin = Origin::serving("application/json", "{}");

    // Each restriction on its own, and type and scope together, so every layer's refusal is reached.
    for policies in [
        MADRID_VEHICLES,
        MADRID_VEHICLES_UNLABELLED_ON_WRITE,
        VEHICLES_ONLY,
        MADRID_ONLY,
        WITHOUT_LOCATION,
    ] {
        let proxy = proxy(&stack, &origin, policies);

        for (path, body) in [
            ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A", None),
            ("/ngsi-ld/v1/entities/?type=Vehicle&scopeQ=/Madrid/A", None),
            ("/ngsi-ld/v1/entities?id=urn:ngsi-ld:Vehicle:1&type=Vehicle&scopeQ=/Madrid/A", None),
            ("/ngsi-ld/v1/entities/?type=Vault&scopeQ=/Secret", Some(MADRID_VEHICLE)),
            ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/%23", None),
            ("/ngsi-ld/v1/entities?idPattern=urn:ngsi-ld:Vehicle:.*", None),
            ("/ngsi-ld/v1/entities?type=Vault&scopeQ=/Secret", None),
            ("/ngsi-ld/v1/entities?type=Vehicle,Vault&scopeQ=/Madrid/A", None),
            ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A%7C/Secret", None),
            ("/ngsi-ld/v1/entities?type=*", None),
            ("/ngsi-ld/v1/entities?type=Vault&scopeQ=/Secret", Some(MADRID_VEHICLE)),
            ("/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A", Some(MADRID_VEHICLE)),
        ] {
            assert_eq!(status(&proxy, Method::DELETE, path, body), StatusCode::FORBIDDEN, "{policies} {path} {body:?}");
            assert!(origin.last_request().is_none(), "{policies} {path} {body:?}");
        }
    }
}

#[test]
fn a_purge_naming_an_entity_map_is_refused() {
    let stack = require_stack!(group::PURGE);
    let origin = Origin::serving("application/json", "{}");
    let proxy = proxy(&stack, &origin, MADRID_VEHICLES);

    let response = proxy
        .request(Method::DELETE, "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A")
        .header("NGSILD-EntityMap", "urn:ngsi-ld:EntityMap:someone-elses")
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(origin.last_request().is_none());
}

#[test]
fn an_unrestricted_purge_is_forwarded_unchanged() {
    let stack = require_stack!(group::PURGE);
    let origin = Origin::serving("application/json", "{}");
    let proxy = proxy(&stack, &origin, EVERYTHING);

    let path = "/ngsi-ld/v1/entities?type=Vault&scopeQ=/Secret";

    assert_eq!(status(&proxy, Method::DELETE, path, Some(MADRID_VEHICLE)), StatusCode::OK);
    let forwarded = origin.last_request().expect("the purge reached the broker");
    assert_eq!((forwarded.method.as_str(), forwarded.target.as_str()), ("DELETE", path));
    assert_eq!(forwarded.body, MADRID_VEHICLE);
}

#[test]
fn a_method_ngsi_ld_defines_no_operation_for_on_a_collection_is_refused_for_every_caller() {
    let stack = require_stack!(group::PURGE);
    let origin = Origin::serving("application/json", "{}");

    for policies in [MADRID_VEHICLES, EVERYTHING] {
        let proxy = proxy(&stack, &origin, policies);

        for (method, path) in [
            (Method::PUT, "/ngsi-ld/v1/entities?type=Vault"),
            (Method::PATCH, "/ngsi-ld/v1/entities?type=Vault"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities?type=Vault"),
            (Method::PUT, "/ngsi-ld/v1/temporal/entities"),
            (Method::DELETE, "/ngsi-ld/v1/subscriptions"),
            (Method::DELETE, "/ngsi-ld/v1/csourceRegistrations?type=Vault"),
            (Method::GET, "/ngsi-ld/v1/entityOperations/delete"),
        ] {
            assert_eq!(
                status(&proxy, method.clone(), path, Some(MADRID_VEHICLE)),
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path}"
            );
            assert!(origin.last_request().is_none(), "{method} {path}");
        }

        // NGSI-LD clause 6.3.2: a wrong verb is a 405 that names the verbs the resource takes.
        let response = proxy
            .request(Method::PUT, "/ngsi-ld/v1/entities")
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(
            response.headers().get("allow").and_then(|value| value.to_str().ok()),
            Some("GET, HEAD, OPTIONS, POST, DELETE")
        );
    }
}
