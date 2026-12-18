//! Subscription notifications and read-back leaks.
//!
//! Subscriptions cause the broker to push entity notifications out of band to a callback endpoint
//! that bypasses Libra. The tests here use a live [`NotificationSink`] to assert whether
//! out-of-band notifications are narrowed to the caller's attribute, scope, and type allows, and pin
//! whether reading back a subscription filters nested notification attribute lists.

use crate::{divergence, group, leak_surfaces::sink::NotificationSink};
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, unique_id},
    identity::token,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::{BrokerKind, Endpoints},
};
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
};
use serde_json::{Value, json};
use std::time::Duration;

/// An attribute-restricted caller creating a subscription has the subscription narrowed so the
/// broker omits the hidden attribute when delivering notifications out of band. The notifications
/// are simplified, so the hidden attribute is not delivered as a sub-attribute either.
#[test]
fn a_restricted_caller_cannot_subscribe_past_an_attribute_restriction() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    let tenant = stack.own_tenant("sub-attr");
    let sink = NotificationSink::start();

    let proxy = Proxy::start(&ProxySettings::new(&stack, &omit_brand_policies(&tenant)));
    let mut asked = subscription("Vehicle", &sink.endpoint_uri());
    asked["notification"]["format"] = json!("simplified");
    let sub_response = post_subscription(&proxy, &tenant, &token("writer"), &asked);
    if stack.kind == BrokerKind::OrionLd {
        // Libra narrows the notification with `notification.omit`, which Orion-LD refuses, so no
        // subscription is created and nothing is notified.
        stack.unsupported("refuses `notification.omit` and `notification.pick` (400)");
        assert_eq!(sub_response.status(), StatusCode::BAD_REQUEST);
        return;
    }
    if stack.kind == BrokerKind::Stellio {
        // The omitted attribute reaches the subscriber, so this test fails against Stellio.
        stack.deviates("stores `notification.omit` but does not apply it");
    }
    assert!(
        sub_response.status().is_success(),
        "subscription creation failed with status: {}",
        sub_response.status()
    );

    let entity_id = unique_id("Vehicle");
    let entity = json!({
        "@context": SEED_CONTEXT,
        "id": entity_id,
        "type": "Vehicle",
        "brand": { "type": "Property", "value": "Volvo" },
        "speed": { "type": "Property", "value": 75, "brand": { "type": "Property", "value": "Saab" } }
    });

    create(&stack, Some(&tenant), &entity);

    let notification = sink
        .wait_for_notification(Duration::from_secs(5))
        .expect("broker should deliver a notification for the matching vehicle entity");

    let data = notification
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .expect("notification should contain entity data");

    assert_eq!(
        data.get("speed"),
        Some(&json!(75)),
        "allowed attribute 'speed' must be present in notification, as its value alone: {notification}"
    );
    assert!(
        data.get("brand").is_none(),
        "omitted attribute 'brand' must not be disclosed in out-of-band notification: {notification}"
    );
    let delivered = notification.to_string();
    assert!(
        !delivered.contains("Volvo") && !delivered.contains("Saab"),
        "no value of 'brand', at any level, may reach the endpoint: {notification}"
    );
}

/// A notification in the normalized or concise representation would carry the sub-attributes of
/// every attribute it keeps, which no projection can remove, so such a subscription is refused
/// under an attribute restriction and never reaches the broker.
#[test]
fn a_restricted_caller_cannot_subscribe_to_notifications_that_carry_sub_attributes() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    let tenant = stack.own_tenant("sub-attr-format");
    let sink = NotificationSink::start();

    let proxy = Proxy::start(&ProxySettings::new(&stack, &omit_brand_policies(&tenant)));
    for format in [None, Some("normalized"), Some("concise")] {
        let mut asked = subscription("Vehicle", &sink.endpoint_uri());
        if let Some(format) = format {
            asked["notification"]["format"] = json!(format);
        }
        let response = post_subscription(&proxy, &tenant, &token("writer"), &asked);
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{format:?}");
    }

    let entity = json!({
        "@context": SEED_CONTEXT,
        "id": unique_id("Vehicle"),
        "type": "Vehicle",
        "speed": { "type": "Property", "value": 75, "brand": { "type": "Property", "value": "Saab" } }
    });
    create(&stack, Some(&tenant), &entity);

    let notification = sink.wait_for_notification(Duration::from_secs(3));
    assert!(notification.is_none(), "a refused subscription must not notify: {notification:?}");
}

/// A broker that expands a subscription as JSON-LD reads a member written under another name as the
/// member it means: Scorpio 6.0.1 stores `"fmt": "normalized"` beside `"format": "simplified"` as
/// both, and a second `ngsi-ld:notification` as a second notification without the projection. Each
/// such body is refused, and nothing is notified.
#[test]
fn a_restricted_caller_cannot_subscribe_under_another_name_for_a_member() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    let tenant = stack.own_tenant("sub-attr-alias");
    let sink = NotificationSink::start();

    let proxy = Proxy::start(&ProxySettings::new(&stack, &omit_brand_policies(&tenant)));
    let format_iri = "https://uri.etsi.org/ngsi-ld/format";
    let aliases = [
        json!({ "ngsi-ld:format": "normalized" }),
        json!({ format_iri: "normalized" }),
        json!({ "fmt": "normalized" }),
    ];
    for (index, alias) in aliases.into_iter().enumerate() {
        let mut asked = subscription("Vehicle", &sink.endpoint_uri());
        asked["notification"]["format"] = json!("simplified");
        if index == 2 {
            asked["@context"] = json!([{ "fmt": format_iri }, "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld"]);
        }
        if let (Some(notification), Some(alias)) = (asked["notification"].as_object_mut(), alias.as_object()) {
            notification.extend(alias.clone());
        }
        let response = post_subscription(&proxy, &tenant, &token("writer"), &asked);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{asked}");
    }

    let mut doubled = subscription("Vehicle", &sink.endpoint_uri());
    doubled["notification"]["format"] = json!("simplified");
    doubled["ngsi-ld:notification"] = json!({ "format": "normalized", "endpoint": { "uri": sink.endpoint_uri(), "accept": "application/json" } });
    let response = post_subscription(&proxy, &tenant, &token("writer"), &doubled);
    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{doubled}");

    let entity = json!({
        "@context": SEED_CONTEXT,
        "id": unique_id("Vehicle"),
        "type": "Vehicle",
        "speed": { "type": "Property", "value": 75, "brand": { "type": "Property", "value": "Saab" } }
    });
    create(&stack, Some(&tenant), &entity);

    let notification = sink.wait_for_notification(Duration::from_secs(3));
    assert!(notification.is_none(), "a refused subscription must not notify: {notification:?}");
}

/// The writer may read and write in `tenant`, everything but `brand`.
fn omit_brand_policies(tenant: &str) -> String {
    format!(
        r#"
[[policy]]
id = "write-omit-brand"
priority = 100

[policy.condition]
resources = ["entities", "temporal", "discovery", "subscriptions", "registrations", "registration-subscriptions", "entity-maps", "contexts"]
users = ["writer"]
tenants = ["{tenant}"]
operations = ["read", "write"]

[policy.access]
effect = "allow"

[policy.access.attribute]
action = "omit"
attributes = ["brand"]
"#
    )
}

/// A scope-restricted caller has their restriction injected into the subscription's `scopeQ`, so the
/// broker never delivers notifications for entities outside the scope restriction.
#[test]
fn a_restricted_caller_cannot_subscribe_past_a_scope_restriction() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    assert_notified_only_inside_the_scope_restriction(&stack, "sub-scope", None);
}

/// A comma is the disjunction of NGSI-LD clause 4.19 as `|` is, and the broker splits on it, so this
/// subscription names two scopes and the second lies outside the restriction. It is narrowed to the
/// first, and the broker never notifies on the second.
#[test]
fn a_comma_disjunction_cannot_subscribe_past_a_scope_restriction() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    assert_notified_only_inside_the_scope_restriction(&stack, "sub-scope-comma", Some("/Madrid/Gardens/Retiro,/Barcelona/#"));
}

/// Creates a Garden subscription carrying `scope_q` under a `/Madrid/Gardens/#` restriction, in a
/// tenant of the test's own named `tenant_name`, then writes a Garden outside the restriction and
/// one inside it straight to the broker, and asserts that only the second is notified.
fn assert_notified_only_inside_the_scope_restriction(stack: &Endpoints, tenant_name: &str, scope_q: Option<&str>) {
    let tenant = stack.own_tenant(tenant_name);
    let sink = NotificationSink::start();

    let policies = format!(
        r#"
[[policy]]
id = "madrid-only"
priority = 100

[policy.condition]
resources = ["entities", "temporal", "discovery", "subscriptions", "registrations", "registration-subscriptions", "entity-maps", "contexts"]
users = ["writer"]
tenants = ["{tenant}"]
operations = ["read", "write"]

[policy.access]
effect = "allow"

[policy.access.scope]
allowed = ["/Madrid/Gardens/#"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(stack, &policies));
    let mut asked = subscription("Garden", &sink.endpoint_uri());
    if let Some(scope_q) = scope_q {
        asked["scopeQ"] = json!(scope_q);
    }
    let sub_response = post_subscription(&proxy, &tenant, &token("writer"), &asked);
    if divergence::keeps_no_scopes(stack) {
        // Libra narrows the subscription with `scopeQ`, which Orion-LD refuses, so none is created.
        assert_eq!(sub_response.status(), StatusCode::NOT_IMPLEMENTED, "{scope_q:?}");
        return;
    }
    assert!(
        sub_response.status().is_success(),
        "{scope_q:?}: subscription creation failed with status: {}",
        sub_response.status()
    );

    let out_id = unique_id("Garden");
    let out_of_scope = json!({
        "@context": SEED_CONTEXT,
        "id": out_id,
        "type": "Garden",
        "scope": "/Barcelona/Parks/Guell",
        "name": { "type": "Property", "value": "Guell" }
    });
    create(stack, Some(&tenant), &out_of_scope);

    let early_notification = sink.wait_for_notification(Duration::from_secs(2));
    assert!(
        early_notification.is_none(),
        "out-of-scope entity must not trigger notification: {early_notification:?}"
    );

    let in_id = unique_id("Garden");
    let in_scope = json!({
        "@context": SEED_CONTEXT,
        "id": in_id,
        "type": "Garden",
        "scope": "/Madrid/Gardens/Retiro",
        "name": { "type": "Property", "value": "Retiro" }
    });
    create(stack, Some(&tenant), &in_scope);

    let notification = sink
        .wait_for_notification(Duration::from_secs(5))
        .expect("in-scope entity must trigger notification");

    let data = notification
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .expect("notification payload must contain entity");
    assert_eq!(
        data.get("id").and_then(Value::as_str),
        Some(in_id.as_str()),
        "notification should be for the in-scope entity"
    );
}

fn subscribe(proxy: &Proxy, tenant: &str, token: &str, entity_type: &str, endpoint_uri: &str) -> Response {
    post_subscription(proxy, tenant, token, &subscription(entity_type, endpoint_uri))
}

/// A subscription to `entity_type`, notifying `endpoint_uri`.
fn subscription(entity_type: &str, endpoint_uri: &str) -> Value {
    json!({
        "@context": "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld",
        "id": unique_id("Subscription"),
        "type": "Subscription",
        "entities": [ { "type": entity_type } ],
        "notification": {
            "endpoint": {
                "uri": endpoint_uri,
                "accept": "application/json"
            }
        }
    })
}

/// Creates `subscription` through `proxy`.
fn post_subscription(proxy: &Proxy, tenant: &str, token: &str, subscription: &Value) -> Response {
    proxy
        .post("/ngsi-ld/v1/subscriptions")
        .header("NGSILD-Tenant", tenant)
        .header("Content-Type", "application/ld+json")
        .bearer_auth(token)
        .json(subscription)
        .send()
        .expect("the proxy should answer")
}

/// A type-restricted caller cannot create subscriptions selecting a forbidden type (refused 403),
/// preventing out-of-band notification leaks of forbidden types.
#[test]
fn a_restricted_caller_cannot_subscribe_past_a_type_restriction() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    let tenant = stack.own_tenant("sub-type");
    let sink = NotificationSink::start();

    let policies = format!(
        r#"
[[policy]]
id = "vehicles-only"
priority = 100

[policy.condition]
resources = ["entities", "temporal", "discovery", "subscriptions", "registrations", "registration-subscriptions", "entity-maps", "contexts"]
users = ["writer"]
tenants = ["{tenant}"]
operations = ["read", "write"]

[policy.access]
effect = "allow"

[policy.access.entity-type]
allowed = ["Vehicle"]
"#
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, &policies));
    let writer_token = token("writer");

    let forbidden_response = subscribe(&proxy, &tenant, &writer_token, "Device", &sink.endpoint_uri());
    assert_eq!(
        forbidden_response.status(),
        StatusCode::FORBIDDEN,
        "subscription selecting forbidden type Device must be refused with 403"
    );

    let allowed_response = subscribe(&proxy, &tenant, &writer_token, "Vehicle", &sink.endpoint_uri());
    assert!(
        allowed_response.status().is_success(),
        "subscription for allowed Vehicle type should succeed: {}",
        allowed_response.status()
    );

    let device_id = unique_id("Device");
    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": device_id,
            "type": "Device"
        }),
    );
    let early_notification = sink.wait_for_notification(Duration::from_secs(2));
    assert!(
        early_notification.is_none(),
        "forbidden type Device must not trigger notification: {early_notification:?}"
    );

    let vehicle_id = unique_id("Vehicle");
    create(
        &stack,
        Some(&tenant),
        &json!({
            "@context": SEED_CONTEXT,
            "id": vehicle_id,
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 60 }
        }),
    );
    let notification = sink
        .wait_for_notification(Duration::from_secs(5))
        .expect("allowed Vehicle entity must trigger notification");
    let data = notification
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .expect("notification payload must contain entity");
    assert_eq!(
        data.get("id").and_then(Value::as_str),
        Some(vehicle_id.as_str()),
        "notification should be for the allowed vehicle entity"
    );
}

/// The broker answers a subscription read with any subscription of the tenant, whoever created it,
/// with its endpoint and the attributes it watches. Under a restriction, reading one is refused.
#[test]
fn a_restricted_caller_cannot_read_a_subscription_back() {
    let stack = require_stack!(group::SUBSCRIPTIONS);
    let tenant = stack.own_tenant("sub-readback");
    let sub_id = unique_id("Subscription");

    let subscription = json!({
        "@context": SEED_CONTEXT,
        "id": sub_id,
        "type": "Subscription",
        "entities": [ { "type": "Vehicle" } ],
        "notification": {
            "attributes": ["speed", "location"],
            "endpoint": {
                "uri": "http://sink.test/notify",
                "accept": "application/json"
            }
        }
    });

    let client = Client::new();
    let direct_create = client
        .post(stack.broker_endpoint("/ngsi-ld/v1/subscriptions"))
        .header("NGSILD-Tenant", &tenant)
        .header("Content-Type", "application/ld+json")
        .json(&subscription)
        .send()
        .expect("direct subscription seeding should succeed");
    assert!(
        direct_create.status().is_success(),
        "broker rejected subscription seeding: {}",
        direct_create.status()
    );

    let policies = format!(
        r#"
[[policy]]
id = "read-omit-location"
priority = 100

[policy.condition]
resources = ["entities", "temporal", "discovery", "subscriptions", "registrations", "registration-subscriptions", "entity-maps", "contexts"]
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
        .get(&format!("/ngsi-ld/v1/subscriptions/{sub_id}"))
        .header("NGSILD-Tenant", &tenant)
        .bearer_auth(token("writer"))
        .send()
        .expect("proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}
