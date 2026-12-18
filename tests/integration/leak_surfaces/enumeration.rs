//! Types and attributes enumeration parity vs restriction.
//!
//! NGSI-LD 5.7.5 to 5.7.10 specify type and attribute catalog endpoints (`/types`, `/attributes`).
//! This module asserts parity between what a caller is allowed and what the enumeration endpoints
//! return through Libra: type and attribute dimensions are narrowed to the restriction, while scope
//! remains documented residue.

use crate::group;
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::BrokerKind,
};
use reqwest::StatusCode;
use serde_json::json;

/// Under a type restriction, the `/types` enumeration lists only allowed entity types and single-type
/// detail requests for forbidden types are refused (NGSI-LD 5.7.5, 5.7.7).
#[test]
fn the_types_index_matches_the_type_restriction() {
    let stack = require_stack!(group::TYPE_AND_ATTRIBUTE_LISTINGS);
    let tenant = stack.own_tenant("types-restriction");

    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Vehicle"),
            "type": "Vehicle"
        }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Device"),
            "type": "Device"
        }),
    );

    let policies = format!(
        r#"
[[policy]]
id = "vehicles-only"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["{tenant}"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get("/ngsi-ld/v1/types")
        .header("NGSILD-Tenant", &tenant)
        .bearer_auth(token("writer"))
        .send()
        .expect("proxy should answer");

    let status = response.status();
    let body = response.text().unwrap_or_default();
    assert!(status.is_success(), "types index read failed with status {status}");
    assert!(body.contains("Vehicle"), "allowed type Vehicle must appear in types index: {body}");
    assert!(!body.contains("Device"), "forbidden type Device must not appear in types index: {body}");

    let single_forbidden = proxy
        .get("/ngsi-ld/v1/types/Device")
        .header("NGSILD-Tenant", &tenant)
        .bearer_auth(token("writer"))
        .send()
        .expect("proxy should answer");
    assert_eq!(
        single_forbidden.status(),
        StatusCode::FORBIDDEN,
        "single-type detail read for forbidden type Device must be refused"
    );
}

/// Under an attribute omit restriction, the `/attributes` catalog excludes the hidden attribute name
/// and path access to that attribute is refused (NGSI-LD 5.7.8, 5.7.10).
#[test]
fn the_attributes_index_matches_the_attribute_restriction() {
    let stack = require_stack!(group::TYPE_AND_ATTRIBUTE_LISTINGS);
    let tenant = stack.own_tenant("attrs-restriction");

    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Vehicle"),
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 55 },
            "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1.0, 2.0] } }
        }),
    );

    let policies = format!(
        r#"
[[policy]]
id = "omit-location"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["{tenant}"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.attribute]
action = "omit"
attributes = ["location"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get("/ngsi-ld/v1/attributes")
        .header("NGSILD-Tenant", &tenant)
        .bearer_auth(token("writer"))
        .send()
        .expect("proxy should answer");

    let status = response.status();
    let body = response.text().unwrap_or_default();
    assert!(status.is_success(), "attributes index read failed with status {status}");
    assert!(body.contains("speed"), "allowed attribute 'speed' must appear in attributes index: {body}");
    assert!(
        !body.to_lowercase().contains("location"),
        "omitted attribute 'location' must not appear in attributes index: {body}"
    );

    let single_forbidden = proxy
        .get("/ngsi-ld/v1/attributes/location")
        .header("NGSILD-Tenant", &tenant)
        .bearer_auth(token("writer"))
        .send()
        .expect("proxy should answer");
    assert_eq!(
        single_forbidden.status().as_u16(),
        403,
        "single-attribute detail read for omitted attribute must be refused with 403"
    );
}

/// Under a type restriction, the attribute index names only the attributes an allowed type holds
/// (NGSI-LD 5.7.8 to 5.7.10). An attribute only a forbidden type has is left out of both lists and
/// answered as one the broker does not know, and one a forbidden type shares loses the count and
/// kinds that type adds to it.
#[test]
fn the_attributes_index_matches_the_type_restriction() {
    let stack = require_stack!(group::TYPE_AND_ATTRIBUTE_LISTINGS);
    let tenant = stack.own_tenant("attrs-types");
    let elsewhere = stack.own_tenant("attrs-types-none");

    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": unique_id("Vehicle"), "type": "Vehicle", "speed": { "type": "Property", "value": 55 } }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Vault"),
            "type": "Vault",
            "vaultCode": { "type": "Property", "value": "0451" },
            "speed": { "type": "Relationship", "object": "urn:ngsi-ld:Thing:1" }
        }),
    );
    // A tenant where no entity has `vaultCode`, for the broker's own answer about it.
    create(
        &stack,
        Some(&elsewhere),
        &json!({ "@context": SEED_CONTEXT, "id": unique_id("Vehicle"), "type": "Vehicle", "speed": { "type": "Property", "value": 1 } }),
    );

    let policies = format!(
        r#"
[[policy]]
id = "vehicles-only"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["{tenant}", "{elsewhere}"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let read = |tenant: &str, path: &str| {
        let response = proxy
            .get(&format!("/ngsi-ld/v1{path}"))
            .header("NGSILD-Tenant", tenant)
            .header("Accept", "application/json")
            .bearer_auth(token("writer"))
            .send()
            .expect("proxy should answer");
        let status = response.status();

        (status, response.text().unwrap_or_default())
    };

    for path in ["/attributes", "/attributes?details=true"] {
        let (status, body) = read(&tenant, path);
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert!(body.contains("speed"), "{path} must list 'speed', which a Vehicle has: {body}");
        assert!(!body.contains("vaultCode"), "{path} must not list 'vaultCode', which only a Vault has: {body}");
        assert!(!body.contains("Vault"), "{path} must not name the Vault type: {body}");
    }

    let (status, body) = read(&tenant, "/attributes/speed");
    assert_eq!(status, StatusCode::OK, "{body}");
    let speed: serde_json::Value = serde_json::from_str(&body).expect("an Attribute");
    assert_eq!(speed["typeNames"], json!(["Vehicle"]), "{body}");
    assert!(
        speed.get("attributeCount").is_none() && speed.get("attributeTypes").is_none(),
        "the count and kinds a Vault adds to 'speed' must not be answered: {body}"
    );

    let (hidden_status, hidden) = read(&tenant, "/attributes/vaultCode");
    let (absent_status, absent) = read(&elsewhere, "/attributes/vaultCode");
    assert_eq!(absent_status, StatusCode::NOT_FOUND, "{absent}");
    assert_eq!(
        (hidden_status, hidden.as_str()),
        (absent_status, absent.as_str()),
        "an attribute only a forbidden type has must be answered as one the broker does not know"
    );
}

/// An entity may have several types (NGSI-LD 4.17), and the attribute and type indexes list its
/// attributes under each. Under a type restriction an entity also of a forbidden type is withheld
/// whole, so an attribute only such entities hold is left out of both indexes as one only forbidden
/// types have, although an allowed type is listed for it. One that an entity of the allowed type
/// alone also holds stays.
#[test]
fn the_attributes_index_leaves_out_what_only_withheld_entities_of_an_allowed_type_hold() {
    let stack = require_stack!(group::TYPE_AND_ATTRIBUTE_LISTINGS);
    if stack.kind == BrokerKind::OrionLd {
        return stack.untested("refuses an entity of several types: 1.14.0 answers a type array with 400 Not a JSON String");
    }
    let tenant = stack.own_tenant("attrs-mixed");
    let elsewhere = stack.own_tenant("attrs-mixed-none");

    create(
        &stack,
        Some(&tenant),
        &json!({ "@context": SEED_CONTEXT, "id": unique_id("Vehicle"), "type": "Vehicle", "speed": { "type": "Property", "value": 55 } }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Vehicle"),
            "type": ["Vehicle", "Vault"],
            "alarmCode": { "type": "Property", "value": "0451" },
            "speed": { "type": "Property", "value": 0 }
        }),
    );
    // A tenant where no entity has `alarmCode`, for the broker's own answer about it.
    create(
        &stack,
        Some(&elsewhere),
        &json!({ "@context": SEED_CONTEXT, "id": unique_id("Vehicle"), "type": "Vehicle", "speed": { "type": "Property", "value": 1 } }),
    );

    let policies = format!(
        r#"
[[policy]]
id = "vehicles-only"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["{tenant}", "{elsewhere}"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let read = |tenant: &str, path: &str| {
        let response = proxy
            .get(&format!("/ngsi-ld/v1{path}"))
            .header("NGSILD-Tenant", tenant)
            .header("Accept", "application/json")
            .bearer_auth(token("writer"))
            .send()
            .expect("proxy should answer");
        let status = response.status();

        (status, response.text().unwrap_or_default())
    };

    for path in ["/attributes", "/attributes?details=true"] {
        let (status, body) = read(&tenant, path);
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert!(body.contains("speed"), "{path} must list 'speed', which a Vehicle alone has: {body}");
        assert!(
            !body.contains("alarmCode"),
            "{path} must not list 'alarmCode', which only an entity that is also a Vault has: {body}"
        );
    }

    let (hidden_status, hidden) = read(&tenant, "/attributes/alarmCode");
    let (absent_status, absent) = read(&elsewhere, "/attributes/alarmCode");
    assert_eq!(absent_status, StatusCode::NOT_FOUND, "{absent}");
    assert_eq!(
        (hidden_status, hidden.as_str()),
        (absent_status, absent.as_str()),
        "an attribute only withheld entities hold must be answered as one the broker does not know"
    );

    for path in ["/types?details=true", "/types/Vehicle"] {
        let (status, body) = read(&tenant, path);
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        assert!(body.contains("speed"), "{path} must list 'speed' under Vehicle: {body}");
        assert!(
            !body.contains("alarmCode"),
            "{path} must not list 'alarmCode' under Vehicle, as only an entity that is also a Vault has it: {body}"
        );
        assert!(!body.contains("Vault"), "{path} must not name the Vault type: {body}");
    }
}

/// Under a scope-only restriction, `/types` returns the full aggregate index because NGSI-LD 5.7.5 does
/// not accept `scopeQ` and the response carries no scope to filter.
#[test]
fn the_types_index_under_a_scope_restriction_is_unscoped_residue() {
    let stack = require_stack!(group::TYPE_AND_ATTRIBUTE_LISTINGS);
    let tenant = stack.own_tenant("scope-types-residue");

    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Garden"),
            "type": "Garden",
            "scope": "/Madrid/Gardens/Retiro"
        }),
    );
    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": unique_id("Park"),
            "type": "Park",
            "scope": "/Barcelona/Parks/Guell"
        }),
    );

    let policies = format!(
        r#"
[[policy]]
id = "madrid-only"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["{tenant}"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.scope]
allowed = ["/Madrid/Gardens/#"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get("/ngsi-ld/v1/types")
        .header("NGSILD-Tenant", &tenant)
        .bearer_auth(token("writer"))
        .send()
        .expect("proxy should answer");

    let status = response.status();
    let body = response.text().unwrap_or_default();
    assert!(status.is_success(), "types index read failed with status {status}");
    // Documenting the residue: Park exists only in /Barcelona, but appears in unscoped /types.
    assert!(
        body.contains("Garden") && body.contains("Park"),
        "types index under scope restriction returns unscoped index; body was: {body}"
    );
}
