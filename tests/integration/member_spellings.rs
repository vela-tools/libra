//! A member Libra judges, written under another name than its NGSI-LD term, or its value in another
//! shape.
//!
//! A broker reads a body as JSON-LD, by what each member name means: `scope`, `ngsi-ld:scope`, the
//! full IRI and a term the caller's own context maps onto it are one member to it, and expansion
//! gathers the values of all of them into that member. Scorpio 6.0.1 stores an entity written with
//! `"scope": "/Madrid/A"` beside `"ngsi-ld:scope": "/Secret/X"` in both scopes. Libra reads a body
//! by its member names, so every such body is refused before any layer reads it, wherever Libra
//! reads a body. A value has other shapes too: Scorpio stores a subscription written with
//! `"q": {"@value": "secret==1"}` or `"q": [["secret==1"]]` as filtering on `secret`, so a value
//! Libra judges is refused in any shape it does not read.
//!
//! The first tests send each spelling to an origin standing in for the broker, so a refusal shows as
//! a request that never arrived. The last ones send it to the broker itself and read the broker
//! straight afterwards, so they show that nothing was stored on any broker.

use crate::group;
use libra_test_harness::{broker::unique_id, identity::token, origin::Origin, proxy::Proxy, proxy_settings::ProxySettings, stack::Endpoints};
use reqwest::{Method, StatusCode, blocking::Client};

/// The writer reads and writes gardens in Madrid, without their `secret`.
const GARDENS_IN_MADRID: &str = r#"
[[policy]]
id = "gardens-in-madrid"
priority = 100

[policy.condition]
users = ["writer"]
resources = ["entities", "subscriptions", "registrations"]

[policy.access]
effect = "allow"

[policy.access.scope]
allowed = ["/Madrid/#"]

[policy.access.entity-type]
allowed = ["Garden"]

[policy.access.attribute]
action = "omit"
attributes = ["secret"]
"#;

/// The context a request names in its body: the core context, read as the core context of v1.9.1.
const CORE: &str = "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld";

/// A subscription's notification in a format every restriction accepts.
const NOTIFICATION: &str = r#"{"format":"keyValues","endpoint":{"uri":"http://127.0.0.1:9/notify","accept":"application/json"}}"#;

/// Sends `body` as `application/ld+json` as the writer, and reports the status and the body of the
/// answer.
fn send(proxy: &Proxy, method: Method, path: &str, body: &str) -> (StatusCode, String) {
    let response = proxy
        .request(method, path)
        .bearer_auth(token("writer"))
        .header("Content-Type", "application/ld+json")
        .body(body.to_owned())
        .send()
        .expect("the proxy should answer");

    (response.status(), response.text().unwrap_or_default())
}

fn stand_in(stack: &Endpoints, origin: &Origin) -> Proxy {
    Proxy::start(&ProxySettings {
        upstream: origin.address(),
        ..ProxySettings::new(stack, GARDENS_IN_MADRID)
    })
}

/// Every place Libra reads a body from, each with a member it judges written under another name.
fn aliased_bodies() -> Vec<(Method, &'static str, String)> {
    let entity = |members: &str| format!(r#"{{"@context":"{CORE}","id":"urn:ngsi-ld:Garden:g1","type":"Garden",{members}}}"#);
    let batch = |members: &str| format!("[{}]", entity(members));
    let subscription = |members: &str| format!(r#"{{"@context":"{CORE}","type":"Subscription","notification":{NOTIFICATION},{members}}}"#);
    let query = |members: &str| format!(r#"{{"@context":"{CORE}","type":"Query",{members}}}"#);
    let registration = |members: &str| format!(r#"{{"@context":"{CORE}","type":"ContextSourceRegistration","endpoint":"http://127.0.0.1:9",{members}}}"#);

    vec![
        // Entity creation: the compact IRI beside the term, and the full IRI alone.
        (
            Method::POST,
            "/ngsi-ld/v1/entities",
            entity(r#""scope":"/Madrid/A","ngsi-ld:scope":"/Secret/X""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/entities",
            entity(r#""https://uri.etsi.org/ngsi-ld/scope":"/Secret/X""#),
        ),
        // The batch write operations.
        (
            Method::POST,
            "/ngsi-ld/v1/entityOperations/create",
            batch(r#""scope":"/Madrid/A","ngsi-ld:scope":"/Secret/X""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/entityOperations/upsert",
            batch(r#""scope":"/Madrid/A","ngsi-ld:scope":"/Secret/X""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/entityOperations/update",
            batch(r#""scope":"/Madrid/A","ngsi-ld:scope":"/Secret/X""#),
        ),
        // Writes to an entity by its identifier.
        (
            Method::POST,
            "/ngsi-ld/v1/entities/urn:ngsi-ld:Garden:g1/attrs",
            format!(r#"{{"@context":"{CORE}","ngsi-ld:scope":"/Secret/X"}}"#),
        ),
        (
            Method::PATCH,
            "/ngsi-ld/v1/entities/urn:ngsi-ld:Garden:g1",
            format!(r#"{{"@context":"{CORE}","ngsi-ld:scope":"/Secret/X"}}"#),
        ),
        // A subscription: a forbidden type, a filter on a hidden attribute, a forbidden scope.
        (
            Method::POST,
            "/ngsi-ld/v1/subscriptions",
            subscription(r#""entities":[{"type":"Garden"}],"ngsi-ld:entities":[{"type":"Vault"}],"scopeQ":"/Madrid/A""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/subscriptions",
            subscription(r#""entities":[{"type":"Garden"}],"ngsi-ld:q":"secret==1","scopeQ":"/Madrid/A""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/subscriptions",
            subscription(r#""entities":[{"type":"Garden"}],"scopeQ":"/Madrid/A","https://uri.etsi.org/ngsi-ld/scopeQ":"/Secret/X""#),
        ),
        // A plain term the caller's own context maps onto the core `entities`.
        (
            Method::POST,
            "/ngsi-ld/v1/subscriptions",
            format!(
                r#"{{"@context":[{{"ents":"https://uri.etsi.org/ngsi-ld/entities"}},"{CORE}"],"type":"Subscription","entities":[{{"type":"Garden"}}],"ents":[{{"type":"Vault"}}],"scopeQ":"/Madrid/A","notification":{NOTIFICATION}}}"#
            ),
        ),
        // The Query body of a batch query.
        (
            Method::POST,
            "/ngsi-ld/v1/entityOperations/query",
            query(r#""entities":[{"type":"Garden"}],"scopeQ":"/Madrid/A","ngsi-ld:scopeQ":"/Secret/X""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/entityOperations/query",
            query(r#""entities":[{"type":"Garden"}],"ngsi-ld:entities":[{"type":"Vault"}]"#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/entityOperations/query",
            query(r#""entities":[{"type":"Garden"}],"ngsi-ld:q":"secret==1""#),
        ),
        // A context source registration, at its top and inside its information.
        (
            Method::POST,
            "/ngsi-ld/v1/csourceRegistrations",
            registration(r#""information":[{"entities":[{"type":"Garden"}]}],"scope":"/Madrid/A","ngsi-ld:scope":"/Secret/X""#),
        ),
        (
            Method::POST,
            "/ngsi-ld/v1/csourceRegistrations",
            registration(r#""information":[{"entities":[{"type":"Garden"}],"ngsi-ld:entities":[{"type":"Vault"}]}],"scope":"/Madrid/A""#),
        ),
        // A keyword that folds its members into the object around it.
        (
            Method::POST,
            "/ngsi-ld/v1/entities",
            entity(r#""scope":"/Madrid/A","@nest":{"scope":"/Secret/X"}"#),
        ),
    ]
}

#[test]
fn a_judged_member_under_another_name_is_refused_wherever_a_body_is_read() {
    let stack = require_stack!(group::RESTRICTION_BYPASSES);
    let origin = Origin::serving("application/json", "{}");
    let proxy = stand_in(&stack, &origin);

    for (method, path, body) in aliased_bodies() {
        let (status, answer) = send(&proxy, method.clone(), path, &body);

        assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path} {body}: {answer}");
        assert!(origin.last_request().is_none(), "the broker was asked: {method} {path} {body}");
    }
}

/// Every place Libra reads a value it judges from, each with the value in a shape a JSON-LD broker
/// reads as the same value.
fn reshaped_bodies() -> Vec<(&'static str, String)> {
    let subscription = |members: &str| {
        format!(
            r#"{{"@context":"{CORE}","type":"Subscription","entities":[{{"type":"Garden"}}],"scopeQ":"/Madrid/A","notification":{NOTIFICATION},{members}}}"#
        )
    };

    vec![
        ("/ngsi-ld/v1/subscriptions", subscription(r#""q":["secret==1"]"#)),
        ("/ngsi-ld/v1/subscriptions", subscription(r#""q":{"@value":"secret==1"}"#)),
        ("/ngsi-ld/v1/subscriptions", subscription(r#""watchedAttributes":[["secret"]]"#)),
        (
            "/ngsi-ld/v1/subscriptions",
            subscription(r#""geoQ":[{"geometry":"Point","coordinates":[1,2],"georel":"near;maxDistance==1","geoproperty":"secret"}]"#),
        ),
        (
            "/ngsi-ld/v1/entityOperations/query",
            format!(r#"{{"@context":"{CORE}","type":"Query","entities":[{{"type":"Garden"}}],"q":[["secret==1"]]}}"#),
        ),
        (
            "/ngsi-ld/v1/entities",
            format!(r#"{{"@context":"{CORE}","id":"urn:ngsi-ld:Garden:g1","type":"Garden","scope":["/Madrid/A",{{"@value":"/Secret/X"}}]}}"#),
        ),
    ]
}

#[test]
fn a_judged_value_in_another_shape_is_refused() {
    let stack = require_stack!(group::RESTRICTION_BYPASSES);
    let origin = Origin::serving("application/json", "{}");
    let proxy = stand_in(&stack, &origin);

    for (path, body) in reshaped_bodies() {
        let (status, answer) = send(&proxy, Method::POST, path, &body);

        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} {body}: {answer}");
        assert!(origin.last_request().is_none(), "the broker was asked: {path} {body}");
    }
}

#[test]
fn the_same_bodies_written_in_core_terms_are_forwarded() {
    let stack = require_stack!(group::RESTRICTION_BYPASSES);
    let origin = Origin::serving("application/json", "{}");
    let proxy = stand_in(&stack, &origin);

    // The refusals above are about the spelling: written as the core terms, inside the restriction,
    // the same writes reach the broker.
    let allowed = [
        (
            "/ngsi-ld/v1/entities",
            format!(r#"{{"@context":"{CORE}","id":"urn:ngsi-ld:Garden:g1","type":"Garden","scope":"/Madrid/A"}}"#),
        ),
        (
            "/ngsi-ld/v1/subscriptions",
            format!(r#"{{"@context":"{CORE}","type":"Subscription","entities":[{{"type":"Garden"}}],"scopeQ":"/Madrid/A","notification":{NOTIFICATION}}}"#),
        ),
    ];

    for (path, body) in allowed {
        let (status, answer) = send(&proxy, Method::POST, path, &body);

        assert!(status.is_success(), "{path}: {status} {answer}");
        assert_eq!(origin.last_request().map(|request| request.method), Some("POST".to_owned()), "{path}");
    }
}

/// What the broker answers when it is asked for `path` straight, in the default tenant.
fn broker_status(stack: &Endpoints, path: &str) -> StatusCode {
    Client::new()
        .get(stack.broker_endpoint(path))
        .header("Accept", "application/json")
        .send()
        .expect("the broker should answer")
        .status()
}

#[test]
fn an_aliased_scope_reaches_no_broker() {
    let stack = require_stack!(group::RESTRICTION_BYPASSES);
    let proxy = Proxy::start(&ProxySettings::new(&stack, GARDENS_IN_MADRID));
    let id = unique_id("Garden");

    let body = format!(r#"{{"@context":"{CORE}","id":"{id}","type":"Garden","scope":"/Madrid/A","ngsi-ld:scope":"/Secret/X"}}"#);

    assert_eq!(send(&proxy, Method::POST, "/ngsi-ld/v1/entities", &body).0, StatusCode::BAD_REQUEST);
    assert_eq!(
        broker_status(&stack, &format!("/ngsi-ld/v1/entities/{id}")),
        StatusCode::NOT_FOUND,
        "the broker holds the entity"
    );
}

#[test]
fn an_aliased_entity_selector_reaches_no_broker() {
    let stack = require_stack!(group::RESTRICTION_BYPASSES);
    let proxy = Proxy::start(&ProxySettings::new(&stack, GARDENS_IN_MADRID));
    let id = unique_id("Subscription");

    let body = format!(
        r#"{{"@context":"{CORE}","id":"{id}","type":"Subscription","entities":[{{"type":"Garden"}}],"ngsi-ld:entities":[{{"type":"Vault"}}],"scopeQ":"/Madrid/A","notification":{NOTIFICATION}}}"#
    );

    assert_eq!(send(&proxy, Method::POST, "/ngsi-ld/v1/subscriptions", &body).0, StatusCode::BAD_REQUEST);
    assert_eq!(
        broker_status(&stack, &format!("/ngsi-ld/v1/subscriptions/{id}")),
        StatusCode::NOT_FOUND,
        "the broker holds the subscription"
    );
}
