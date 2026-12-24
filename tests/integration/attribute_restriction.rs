//! Attribute restrictions, applied to a real broker's answers.
//!
//! `attrs` is a hint the broker is free to ignore, and "everything except these" cannot be written
//! as a request selector at all, so the response is filtered whatever the request asked for. That
//! is the half a unit test cannot show, because it needs a broker that answers with the attributes
//! the policy is supposed to remove.

use crate::group;
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    origin::Origin,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::Endpoints,
};
use reqwest::{Method, StatusCode};
use serde_json::json;

/// The tenant these entities live in.
const TENANT: &str = "fleet";

/// Seeds a vehicle carrying three attributes, and reports its identifier.
fn seed_vehicle(stack: &Endpoints) -> String {
    let id = unique_id("Vehicle");
    create(
        stack,
        Some(TENANT),
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 42 },
            "brand": { "type": "Property", "value": "Example" },
            "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [0.0, 0.0] } }
        }),
    );

    id
}

/// A policy allowing the writer reads under one attribute restriction.
fn policy_with(restriction: &str) -> String {
    format!(
        r#"
[[policy]]
id = "restricted-read"
priority = 100

[policy.condition]
users = ["writer"]
tenants = ["{TENANT}"]
operations = ["read"]

[policy.access]
effect = "allow"

{restriction}
"#
    )
}

#[test]
fn an_omitted_attribute_is_absent_from_the_response() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = seed_vehicle(&stack);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().unwrap_or_default();
    assert!(body.contains("speed"), "everything not omitted should still be there: {body}");
    assert!(!body.contains("location"), "the omitted attribute reached the caller: {body}");
}

/// A context written against release 1.0 of the core context, shaped as the Smart Data Models
/// context is. It restates `description` and `title` with the core-vocabulary IRIs that release gave
/// them, where release 1.9 gives them Dublin Core ones, and it restates the core terms an entity is
/// built from, `datasetId` among them. `name` is release 1.0's as well, and release 1.9 has no such
/// term.
const RELEASE_1_0_RESTATEMENT: &str = r#"{"@context":{
    "name": "https://uri.etsi.org/ngsi-ld/name",
    "description": "https://uri.etsi.org/ngsi-ld/description",
    "title": "https://uri.etsi.org/ngsi-ld/title",
    "id": "@id",
    "type": "@type",
    "Property": "https://uri.etsi.org/ngsi-ld/Property",
    "value": "https://uri.etsi.org/ngsi-ld/hasValue",
    "datasetId": {"@id": "https://uri.etsi.org/ngsi-ld/datasetId", "@type": "@id"},
    "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/"
}}"#;

#[test]
fn an_attribute_written_under_a_release_1_0_restatement_stays_omitted() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    // Libra reads the restatement under the protected core context, so `description` is the Dublin
    // Core one whichever context wrote it. A broker that takes a context restating the core terms as
    // one holding the core context, as Stellio does, appends no core context and files the attribute
    // under the restated IRI instead, which a read without a context then names as
    // `ngsi-ld:description`. The broker fetches the context itself when it stores the entity, so the
    // context is served where the broker reaches it.
    let context = Origin::serving_brokers("application/ld+json", RELEASE_1_0_RESTATEMENT);
    let id = unique_id("Vehicle");
    create(
        &stack,
        Some(TENANT),
        &json!({
            "@context": [format!("{}/context.jsonld", context.url())],
            "id": id,
            "type": "Vehicle",
            "brand": { "type": "Property", "value": "Example" },
            "description": { "type": "Property", "value": "withheld description" },
            "title": { "type": "Property", "value": "withheld title" }
        }),
    );
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"description\", \"title\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    assert_withheld(&proxy, &id);

    // A filter on it would say through which entities come back what the answer withholds.
    for name in ["title", "ngsi-ld:title"] {
        let response = proxy
            .get(&format!("/ngsi-ld/v1/entities?type=Vehicle&q={name}==%22withheld%20title%22"))
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "a filter on {name}");
    }
}

/// The unversioned address of the core context, which serves release 1.0 and which clients name more
/// often than any other. Libra reads it as release 1.9.
const RELEASE_1_0: &str = "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld";

/// Checks that an entity's withheld values reach nobody, whichever release the reader names.
fn assert_withheld(proxy: &Proxy, id: &str) {
    for link in [None, Some(RELEASE_1_0), Some(SEED_CONTEXT)] {
        let mut request = proxy
            .get(&format!("/ngsi-ld/v1/entities/{id}"))
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"));
        if let Some(context) = link {
            request = request.header(
                "Link",
                format!("<{context}>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\""),
            );
        }
        let response = request.send().expect("the proxy should answer");

        assert_eq!(response.status(), StatusCode::OK, "{link:?}");
        let body = response.text().unwrap_or_default();
        assert!(body.contains("brand"), "everything not omitted should still be there, {link:?}: {body}");
        assert!(!body.contains("withheld"), "an omitted attribute reached the caller, {link:?}: {body}");
    }
}

#[test]
fn a_name_only_release_1_0_defines_stays_omitted_whichever_release_wrote_it() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let restating = Origin::serving_brokers("application/ld+json", RELEASE_1_0_RESTATEMENT);
    // `name` is release 1.0's, in the core namespace. Release 1.9 leaves it to the default context.
    // Stellio and Orion-LD apply release 1.0 when a request names it, and every broker applies the
    // restating context, so each of the two IRIs is stored, and an answer can call either one `name`.
    let written: Vec<String> = [
        json!(SEED_CONTEXT),
        json!(RELEASE_1_0),
        json!([format!("{}/context.jsonld", restating.url()), SEED_CONTEXT]),
    ]
    .into_iter()
    .map(|context| {
        let id = unique_id("Vehicle");
        create(
            &stack,
            Some(TENANT),
            &json!({
                "@context": context,
                "id": id,
                "type": "Vehicle",
                "brand": { "type": "Property", "value": "Example" },
                "name": { "type": "Property", "value": "withheld name" }
            }),
        );
        id
    })
    .collect();

    // As a policy declaring no context names it, and as one declaring a Smart Data Models one does.
    for omitted in ["name", "https://uri.etsi.org/ngsi-ld/name"] {
        let policies = policy_with(&format!("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"{omitted}\"]"));
        let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

        for id in &written {
            assert_withheld(&proxy, id);
        }
    }
}

#[test]
fn a_hidden_attribute_cannot_be_changed_under_the_iri_another_core_release_gives_it() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = seed_vehicle(&stack);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"title\"]")
        .replace("operations = [\"read\"]", "operations = [\"read\", \"write\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    for name in [
        "title",
        "http%3A%2F%2Fpurl.org%2Fdc%2Fterms%2Ftitle",
        "https%3A%2F%2Furi.etsi.org%2Fngsi-ld%2Ftitle",
        "ngsi-ld:title",
    ] {
        let path = format!("/ngsi-ld/v1/entities/{id}/attrs/{name}");
        let change = proxy
            .request(Method::PATCH, &path)
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"))
            .json(&json!({ "type": "Property", "value": "changed" }))
            .send()
            .expect("the proxy should answer");
        assert_eq!(change.status(), StatusCode::FORBIDDEN, "changing {name}");

        let removal = proxy
            .request(Method::DELETE, &path)
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");
        assert_eq!(removal.status(), StatusCode::FORBIDDEN, "removing {name}");
    }
}

#[test]
fn an_omitted_attribute_is_absent_where_it_is_a_sub_attribute() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = unique_id("Vehicle");
    create(
        &stack,
        Some(TENANT),
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 42,
                "accuracy": { "type": "Property", "value": 0.9 },
                "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [0.0, 0.0] } } }
        }),
    );
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    // A Property of `speed` is an attribute too, in the normalized representation and the concise
    // one alike.
    for options in ["", "?options=concise"] {
        let response = proxy
            .get(&format!("/ngsi-ld/v1/entities/{id}{options}"))
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(token("writer"))
            .send()
            .expect("the proxy should answer");

        assert_eq!(response.status(), StatusCode::OK, "{options}");
        let body = response.text().unwrap_or_default();
        assert!(body.contains("accuracy"), "a sub-attribute the policy allows should still be there: {body}");
        assert!(!body.contains("location"), "the omitted sub-attribute reached the caller: {body}");
    }

    // Filtering on it would disclose, through which entities come back, what the answer withholds.
    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle&q=speed.location!=null")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn a_pick_list_removes_everything_else() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let id = seed_vehicle(&stack);
    let policies = policy_with("[policy.access.attribute]\naction = \"pick\"\nattributes = [\"speed\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().unwrap_or_default();
    assert!(body.contains("speed"), "the picked attribute should be there: {body}");
    assert!(!body.contains("brand"), "an attribute the pick list does not name reached the caller: {body}");
    assert!(
        !body.contains("location"),
        "an attribute the pick list does not name reached the caller: {body}"
    );
    assert!(body.contains(&id), "the identifier is structural and is never filtered out: {body}");
}

#[test]
fn a_query_filtering_on_a_forbidden_attribute_is_refused() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    // Filtering by an attribute you cannot see still tells you its values, through which entities
    // come back and which do not.
    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle&q=location!=null")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn the_operator_free_existence_form_is_refused_too() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    // `q=location` is a legal filter meaning "entities that have this attribute", and a tokeniser
    // that only recognises a name when an operator follows it does not see it at all.
    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle&q=location")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn an_attrs_parameter_naming_a_forbidden_attribute_is_refused() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let policies = policy_with("[policy.access.attribute]\naction = \"pick\"\nattributes = [\"speed\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle&attrs=location")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn an_attribute_the_policy_allows_is_selectable() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    seed_vehicle(&stack);
    let policies = policy_with("[policy.access.attribute]\naction = \"pick\"\nattributes = [\"speed\", \"brand\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle&attrs=speed")
        .header("NGSILD-Tenant", TENANT)
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "narrowing a request within what the policy allows is not a refusal"
    );
}

/// The same entity as a `GeoJSON` Feature: the geoproperty appears twice, once in `properties` and
/// once projected to a top-level `geometry`.
const FEATURE: &str = r#"{
    "type": "Feature",
    "id": "urn:ngsi-ld:Vehicle:1",
    "geometry": { "type": "Point", "coordinates": [13.4, 52.5] },
    "properties": {
        "type": "Vehicle",
        "speed": { "type": "Property", "value": 42 },
        "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [13.4, 52.5] } }
    }
}"#;

#[test]
fn the_geojson_representation_does_not_carry_the_omitted_attribute() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    // A broker stand-in rather than the broker, because the point is the *shape* of the answer:
    // under `application/geo+json` an entity is a Feature, and a filter that walks an entity's
    // members finds `geometry` and `properties`, decides neither is `location`, and returns the
    // hidden attribute twice over.
    let upstream = Origin::serving("application/geo+json", FEATURE);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let settings = ProxySettings {
        upstream: upstream.address(),
        ..ProxySettings::new(&stack, &policies)
    };
    let proxy = Proxy::start(&settings);

    let response = proxy
        .get("/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1")
        .header("NGSILD-Tenant", TENANT)
        .header("Accept", "application/geo+json")
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().unwrap_or_default();
    assert!(!body.contains("13.4"), "the geometry is the omitted attribute, projected: {body}");
    assert!(!body.contains("\"location\""), "and it is in properties as well: {body}");
    assert!(body.contains("speed"), "everything else survives: {body}");
}

#[test]
fn a_query_body_cannot_filter_on_an_attribute_the_policy_hides() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");

    // `POST /entityOperations/query` is the specification's own way to send a query too long for a
    // URL, and it carries the same selectors. A check that only reads the query string is a check
    // with a documented way around it.
    for body in [
        r#"{"type":"Query","entities":[{"type":"Vehicle"}],"q":"location!=null"}"#,
        r#"{"type":"Query","entities":[{"type":"Vehicle"}],"attrs":["location"]}"#,
        r#"{"type":"Query","entities":[{"type":"Vehicle"}],"geoQ":{"geometry":"Point","coordinates":[0,0],"georel":"near;maxDistance==2000"}}"#,
    ] {
        let response = proxy
            .post("/ngsi-ld/v1/entityOperations/query")
            .header("NGSILD-Tenant", TENANT)
            .header("Content-Type", "application/json")
            .bearer_auth(&bearer)
            .body(body)
            .send()
            .expect("the proxy should answer");

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "the body form must be refused like the query string: {body}"
        );
    }
}

#[test]
fn a_geospatial_query_cannot_filter_on_an_attribute_the_policy_hides() {
    let stack = require_stack!(group::ATTRIBUTE_RESTRICTION);
    let policies = policy_with("[policy.access.attribute]\naction = \"omit\"\nattributes = [\"location\"]");
    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let bearer = token("writer");

    // Named, and not named at all (the case every ordinary geo query uses), where `location` is
    // the default. Which entities come back tells the caller where they are.
    for query in [
        "type=Vehicle&geoproperty=location",
        "type=Vehicle&georel=near%3BmaxDistance%3D%3D2000&geometry=Point&coordinates=%5B0%2C0%5D",
    ] {
        let response = proxy
            .get(&format!("/ngsi-ld/v1/entities?{query}"))
            .header("NGSILD-Tenant", TENANT)
            .bearer_auth(&bearer)
            .send()
            .expect("the proxy should answer");

        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{query}");
    }
}
