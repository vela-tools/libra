//! Omit restriction parity.
//!
//! An omit restriction removes precisely the named attribute from the returned
//! representation, while leaving every other member completely deep-equal to the
//! direct Scorpio response.

use crate::{
    group,
    parity::harness::{assert_same_except, attribute_policy, direct_get, proxied_get, proxied_get_raw, seed_standard_vehicle},
};
use libra_test_harness::{broker::unique_id, identity::token, proxy::Proxy, proxy_settings::ProxySettings, stack::BrokerKind};
use reqwest::{
    Method,
    StatusCode,
    blocking::{Client, RequestBuilder},
};
use serde_json::{Value, json};

const TENANT: &str = "fleet";

/// What Stellio does with a `GeoJSON` answer. Libra reads it by its shape, and passes the label on.
const MISLABELLED_GEOJSON: &str = "labels a GeoJSON answer `application/json`";

#[test]
fn an_omit_removes_exactly_the_named_attribute_normalized() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let policies = attribute_policy(TENANT, "omit", &["speed"]);
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");
    let path = format!("/ngsi-ld/v1/entities/{id}");
    let headers = [("Accept", "application/json")];

    let (direct_status, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
    let (proxied_status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&bearer), &path, &headers);

    assert_eq!(direct_status, StatusCode::OK);
    assert_eq!(proxied_status, StatusCode::OK);
    assert!(direct.get("speed").is_some(), "direct entity must have speed");
    assert!(proxied.get("speed").is_none(), "proxied entity must not have speed");
    assert_same_except(&direct, &proxied, &["speed"]);
}

#[test]
fn an_omit_removes_exactly_the_named_attribute_concise() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let policies = attribute_policy(TENANT, "omit", &["speed"]);
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");
    let path = format!("/ngsi-ld/v1/entities/{id}?options=concise");
    let headers = [("Accept", "application/json")];

    let (direct_status, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
    let (proxied_status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&bearer), &path, &headers);

    assert_eq!(direct_status, StatusCode::OK);
    assert_eq!(proxied_status, StatusCode::OK);
    assert!(direct.get("speed").is_some(), "direct entity must have speed");
    assert!(proxied.get("speed").is_none(), "proxied entity must not have speed");
    assert_same_except(&direct, &proxied, &["speed"]);
}

#[test]
fn an_omit_removes_exactly_the_named_attribute_key_values() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let policies = attribute_policy(TENANT, "omit", &["speed"]);
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");
    let path = format!("/ngsi-ld/v1/entities/{id}?options=keyValues");
    let headers = [("Accept", "application/json")];

    let (direct_status, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
    let (proxied_status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&bearer), &path, &headers);

    assert_eq!(direct_status, StatusCode::OK);
    assert_eq!(proxied_status, StatusCode::OK);
    assert!(direct.get("speed").is_some(), "direct entity must have speed");
    assert!(proxied.get("speed").is_none(), "proxied entity must not have speed");
    assert_same_except(&direct, &proxied, &["speed"]);
}

#[test]
fn an_omit_in_geojson_removes_the_property_and_the_geometry() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let policies = attribute_policy(TENANT, "omit", &["location"]);
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");
    let path = format!("/ngsi-ld/v1/entities/{id}");
    let headers = [("Accept", "application/geo+json")];

    let (direct_status, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
    let (proxied_status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&bearer), &path, &headers);

    assert_eq!(direct_status, StatusCode::OK);
    assert_eq!(proxied_status, StatusCode::OK);

    if stack.kind == BrokerKind::Stellio {
        stack.worked_around(MISLABELLED_GEOJSON);
    }
    assert!(
        direct.get("properties").and_then(|p| p.get("location")).is_some(),
        "direct GeoJSON feature must have location in properties"
    );
    assert!(direct.get("geometry").is_some(), "direct GeoJSON feature must have geometry");
    assert!(
        proxied.get("properties").and_then(|p| p.get("location")).is_none(),
        "proxied GeoJSON feature must have location removed from properties"
    );
    assert!(
        proxied.get("geometry").is_none() || proxied.get("geometry") == Some(&serde_json::Value::Null),
        "proxied GeoJSON feature must have top-level geometry stripped"
    );

    assert_same_except(&direct, &proxied, &["location"]);
}

/// The body of a `POST /entityOperations/query` for `id` that accepts `accept`, sent to `request`.
fn batch_query(request: RequestBuilder, id: &str, accept: &str) -> (StatusCode, Value) {
    let response = request
        .header("NGSILD-Tenant", TENANT)
        .header("Accept", accept)
        .header("Content-Type", "application/json")
        .body(json!({ "type": "Query", "entities": [{ "id": id, "type": "Vehicle" }] }).to_string())
        .send()
        .expect("the query should be answered");

    (response.status(), response.json().expect("the answer should be JSON"))
}

#[test]
fn an_omit_in_geojson_reaches_every_feature_of_a_query() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let proxy = Proxy::start(&ProxySettings::new(&stack, &attribute_policy(TENANT, "omit", &["location"])));
    let bearer = token("writer");

    if stack.kind == BrokerKind::Stellio {
        stack.worked_around(MISLABELLED_GEOJSON);
    }

    for options in ["", "&options=keyValues", "&options=concise", "&options=sysAttrs"] {
        let path = format!("/ngsi-ld/v1/entities?type=Vehicle&id={id}{options}");
        let headers = [("Accept", "application/geo+json")];
        let (direct_status, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
        let (proxied_status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&bearer), &path, &headers);

        assert_eq!((direct_status, proxied_status), (StatusCode::OK, StatusCode::OK), "{path}: {proxied}");
        assert!(direct.to_string().contains("13.4"), "the broker should answer with the location: {direct}");
        assert!(!proxied.to_string().contains("13.4"), "{path}: {proxied}");
        assert_same_except(&direct, &proxied, &["location"]);
    }

    let query = "/ngsi-ld/v1/entityOperations/query";
    let (_, direct) = batch_query(Client::new().post(stack.broker_endpoint(query)), &id, "application/geo+json");
    let (status, proxied) = batch_query(proxy.request(Method::POST, query).bearer_auth(&bearer), &id, "application/geo+json");

    assert_eq!(status, StatusCode::OK, "{proxied}");
    assert!(direct.to_string().contains("13.4") && !proxied.to_string().contains("13.4"), "{proxied}");
    assert_same_except(&direct, &proxied, &["location"]);
}

#[test]
fn an_omitted_attribute_never_shows_however_an_accept_ranks_geojson() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let proxy = Proxy::start(&ProxySettings::new(&stack, &attribute_policy(TENANT, "omit", &["location"])));
    let bearer = token("writer");

    // Brokers rank these differently, so what comes back is plain JSON on some and GeoJSON on
    // others. Whichever it is, it is filtered, or refused where Libra cannot tell.
    for accept in [
        "application/geo+json;q=0",
        "application/geo+json, application/json",
        "application/json, application/geo+json",
        "application/geo+json;q=0.1, application/json",
        "application/geo+json, application/json;q=0.5",
        "*/*, application/geo+json",
        "application/json;q=0, */*",
        "application/geo+json;profile=x",
        "application/*+json",
    ] {
        for options in ["", "?options=keyValues,concise", "?options=someExtension"] {
            let path = format!("/ngsi-ld/v1/entities/{id}{options}");
            let (status, _, body) = proxied_get_raw(&proxy, Some(TENANT), Some(&bearer), &path, &[("Accept", accept)]);
            let body = String::from_utf8_lossy(&body);

            assert!(!body.contains("13.4"), "{accept} on {path}: {status} {body}");
        }
    }

    // A tie is the broker's to break, and a plain answer to one is served.
    let (status, direct) = direct_get(
        &stack,
        Some(TENANT),
        &format!("/ngsi-ld/v1/entities/{id}"),
        &[("Accept", "application/json, application/geo+json")],
    );
    let (proxied_status, proxied) = proxied_get(
        &proxy,
        Some(TENANT),
        Some(&bearer),
        &format!("/ngsi-ld/v1/entities/{id}"),
        &[("Accept", "application/json, application/geo+json")],
    );
    assert_eq!((status, proxied_status), (StatusCode::OK, StatusCode::OK), "{proxied}");
    assert_same_except(&direct, &proxied, &["location"]);
}

#[test]
fn a_geojson_query_under_a_type_restriction_is_paged_and_judged_by_its_features() {
    let stack = require_stack!(group::ENTITY_TYPE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let policy = format!(
        "{}\n[policy.access.entity-type]\nallowed = [\"Vehicle\"]\n",
        attribute_policy(TENANT, "omit", &["location"])
    );
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policy));
    let path = format!("/ngsi-ld/v1/entities?type=Vehicle&id={id}");
    let headers = [("Accept", "application/geo+json")];

    if stack.kind == BrokerKind::Stellio {
        stack.worked_around(MISLABELLED_GEOJSON);
    }

    let (_, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
    let (status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&token("writer")), &path, &headers);

    assert_eq!(status, StatusCode::OK, "{proxied}");
    assert_eq!(proxied["features"].as_array().map(Vec::len), Some(1), "{proxied}");
    assert_same_except(&direct, &proxied, &["location"]);
}

#[test]
fn an_omit_leaves_the_term_in_the_inline_context() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(TENANT), &id);

    let policies = attribute_policy(TENANT, "omit", &["speed"]);
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");
    let path = format!("/ngsi-ld/v1/entities/{id}");
    let headers = [("Accept", "application/ld+json")];

    let (direct_status, direct) = direct_get(&stack, Some(TENANT), &path, &headers);
    let (proxied_status, proxied) = proxied_get(&proxy, Some(TENANT), Some(&bearer), &path, &headers);

    assert_eq!(direct_status, StatusCode::OK);
    assert_eq!(proxied_status, StatusCode::OK);

    assert!(direct.get("speed").is_some());
    assert!(proxied.get("speed").is_none());

    let direct_context = direct.get("@context").expect("direct entity has @context");
    let proxied_context = proxied.get("@context").expect("proxied entity keeps @context");
    assert_eq!(
        direct_context, proxied_context,
        "an omit leaves @context untouched even when an attribute is filtered"
    );

    assert_same_except(&direct, &proxied, &["speed"]);
}

#[test]
fn an_omit_over_a_collection_removes_the_attribute_from_every_entity() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let tenant = stack.own_tenant("collomit");
    let id1 = unique_id("Vehicle");
    let id2 = unique_id("Vehicle");
    seed_standard_vehicle(&stack, Some(&tenant), &id1);
    seed_standard_vehicle(&stack, Some(&tenant), &id2);

    let policies = attribute_policy(&tenant, "omit", &["speed"]);
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");
    let path = "/ngsi-ld/v1/entities?type=Vehicle";
    let headers = [("Accept", "application/json")];

    let (direct_status, direct) = direct_get(&stack, Some(&tenant), path, &headers);
    let (proxied_status, proxied) = proxied_get(&proxy, Some(&tenant), Some(&bearer), path, &headers);

    assert_eq!(direct_status, StatusCode::OK);
    assert_eq!(proxied_status, StatusCode::OK);

    let direct_arr = direct.as_array().expect("direct collection is an array");
    let proxied_arr = proxied.as_array().expect("proxied collection is an array");
    assert_eq!(direct_arr.len(), 2);
    assert_eq!(proxied_arr.len(), 2);

    for entity in direct_arr {
        assert!(entity.get("speed").is_some(), "direct entities must have speed");
    }
    for entity in proxied_arr {
        assert!(entity.get("speed").is_none(), "proxied entities must not have speed");
    }

    assert_same_except(&direct, &proxied, &["speed"]);
}
