//! Temporal window enforcement: which instants a caller may read.
//!
//! Distinct from the recurring interval in a policy condition, which decides *when* a caller may
//! ask. This decides *what* they may ask about, by intersecting the window the request names with
//! the window the policy allows and refusing when the intersection is empty.

use crate::{
    group,
    parity::harness::{direct_get, direct_get_raw},
};
use jiff::{SignedDuration, Timestamp};
use libra_test_harness::{
    broker::{SEED_CONTEXT, create, create_temporal, unique_id},
    identity::token,
    origin::address,
    proxy::Proxy,
    proxy_settings::ProxySettings,
    stack::{BrokerKind, Endpoints},
};
use reqwest::{StatusCode, blocking::RequestBuilder};
use serde_json::{Value, json};

/// Allows the writer the last day of history and no more.
const POLICIES: &str = r#"
[[policy]]
id = "last-day"
priority = 100

[policy.condition]
users = ["writer"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.time]
type = "relative"
duration = "PT24H"
direction = "past"
"#;

/// Allows the writer the last day, with current-state reads answered from inside it.
const VALUES_IN_WINDOW: &str = r#"
[[policy]]
id = "last-day-values"
priority = 100

[policy.condition]
users = ["writer"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.time]
type = "relative"
duration = "PT24H"
direction = "past"
current-state = "values-in-window"
"#;

/// An RFC 3339 instant `hours` before now.
fn hours_ago(hours: i64) -> String {
    let instant = Timestamp::now()
        .checked_sub(SignedDuration::from_hours(hours))
        .expect("the offset should be representable");

    instant.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

#[test]
fn a_temporal_query_inside_the_allowed_window_is_answered() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!(
            "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=between&timeAt={}&endTimeAt={}",
            hours_ago(2),
            hours_ago(1)
        ))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_ne!(
        response.status(),
        StatusCode::FORBIDDEN,
        "the window is inside the allowed one: {}",
        response.text().unwrap_or_default()
    );
}

#[test]
fn a_temporal_query_wholly_outside_the_allowed_window_is_refused() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&format!(
            "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=between&timeAt={}&endTimeAt={}",
            hours_ago(72),
            hours_ago(48)
        ))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "the requested window and the allowed window do not meet"
    );
}

#[test]
fn a_malformed_instant_is_reported_rather_than_quietly_replaced() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // Reading an unparseable bound as the policy's own bound would be safe with respect to the policy
    // but tells the caller nothing about the timestamp they got wrong.
    let response = proxy
        .get("/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=after&timeAt=yesterday")
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[test]
fn a_request_carrying_no_window_cannot_be_narrowed_and_is_refused() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // A plain entity query has no window to intersect with, so a relative restriction has nothing
    // to act on. Serving it would answer with the whole of history under a policy that allows a
    // day of it.
    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle")
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn values_in_window_answers_a_current_state_read_with_the_recent_observations_only() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let id = unique_id("Vehicle");
    create(
        &stack,
        None,
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 42, "observedAt": hours_ago(1) },
            "temperature": { "type": "Property", "value": 20, "observedAt": hours_ago(48) }
        }),
    );
    let proxy = Proxy::start(&ProxySettings::new(&stack, VALUES_IN_WINDOW));

    let response = proxy
        .get(&format!("/ngsi-ld/v1/entities/{id}"))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::OK);
    let answer: Value = response.json().unwrap_or(Value::Null);
    assert_eq!(answer.pointer("/speed/value"), Some(&json!(42)), "{answer}");
    assert!(answer.get("temperature").is_none(), "the observation two days old is withheld: {answer}");
    assert!(
        answer.get("createdAt").is_none(),
        "the system attributes Libra asked for are stripped: {answer}"
    );
    assert!(answer.pointer("/speed/modifiedAt").is_none(), "{answer}");
}

#[test]
fn values_in_window_refuses_key_values_which_carry_nothing_to_date_a_value_by() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, VALUES_IN_WINDOW));

    let response = proxy
        .get("/ngsi-ld/v1/entities?type=Vehicle&options=keyValues")
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// When every sub-attribute a time restriction has to withhold was observed: years before any
/// window the suite allows.
const OLD: &str = "2020-01-01T00:00:00Z";

/// What a test records when the broker keeps no temporal evolution, in the words the temporal parity
/// test records it in.
const NO_TEMPORAL_EVOLUTION: &str = "keeps no temporal evolution: its stack runs without TRoE, which crashed 1.14.0";

/// `@context` documents a caller may link, each giving one of the dates an answer is held to the
/// window by another name: the document's address, the caller's term, and the date it names.
const DATE_RENAMINGS: [(&str, &str, &str); 3] = [
    ("https://contexts.example.test/seen.jsonld", "seen", "observedAt"),
    ("https://contexts.example.test/changed.jsonld", "changed", "modifiedAt"),
    ("https://contexts.example.test/made.jsonld", "made", "createdAt"),
];

/// Whether the broker gives a sub-attribute a `modifiedAt` of its own in a current-state answer
/// under `options=sysAttrs`. A sub-attribute without `observedAt` can be dated by nothing else, so
/// Libra keeps one only behind a broker that does. Stellio 2.40.0 gives a sub-attribute neither
/// `createdAt` nor `modifiedAt`.
const fn dates_sub_attributes(kind: BrokerKind) -> bool {
    !matches!(kind, BrokerKind::Stellio)
}

/// `path` asking for the representation `options` names, or `path` as it is.
fn with_options(path: &str, options: Option<&str>) -> String {
    match options {
        Some(options) => format!("{path}{}options={options}", if path.contains('?') { '&' } else { '?' }),
        None => path.to_owned(),
    }
}

/// The entity `id` in an answer: the answer itself, or the member of an array of entities.
fn entity_in<'a>(answer: &'a Value, id: &str) -> &'a Value {
    answer.as_array().map_or(answer, |entities| {
        entities
            .iter()
            .find(|entity| entity.get("id").and_then(Value::as_str) == Some(id))
            .unwrap_or_else(|| panic!("{id} should be in the answer: {answer}"))
    })
}

/// Whether `date` is the day of [`OLD`]. Orion-LD writes the instant back with milliseconds.
fn is_old(date: Option<&Value>) -> bool {
    date.and_then(Value::as_str).is_some_and(|date| date.starts_with(&OLD[..10]))
}

/// Asserts that `answer` holds nothing observed at [`OLD`], and none of the system attributes Libra
/// asks the broker for to date what has no `observedAt`.
fn assert_nothing_old(read: &str, answer: &str) {
    assert!(!answer.contains(&OLD[..10]), "{read}: nothing observed in 2020 is answered: {answer}");
    assert!(
        !answer.contains("createdAt") && !answer.contains("modifiedAt"),
        "{read}: the system attributes Libra asked for are stripped: {answer}"
    );
}

/// Sends `request` as the writer, and answers its status and body.
fn send(request: RequestBuilder) -> (StatusCode, String) {
    let response = request.bearer_auth(token("writer")).send().expect("the proxy should answer");
    let status = response.status();

    (status, response.text().unwrap_or_default())
}

/// Seeds a Vehicle as a writer may leave it: current attributes holding sub-attributes observed
/// years ago, at every level, beside an attribute observed years ago itself.
///
/// `speed` has no `observedAt`, so it is dated by when it was written. It holds an old Property, an
/// old Relationship, and `source`, which has no date but the `modifiedAt` a broker may give it.
/// `heading`, observed an hour ago, holds an `accuracy` observed an hour ago, which holds an old
/// `method`.
fn seed_vehicle_with_old_sub_attributes(stack: &Endpoints) -> String {
    let id = unique_id("Vehicle");
    create(
        stack,
        None,
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": "Vehicle",
            "speed": {
                "type": "Property",
                "value": 42,
                "accuracy": { "type": "Property", "value": 0.9, "observedAt": OLD },
                "measuredBy": { "type": "Relationship", "object": "urn:ngsi-ld:Device:radar", "observedAt": OLD },
                "source": { "type": "Property", "value": "camera" }
            },
            "heading": {
                "type": "Property",
                "value": 90,
                "observedAt": hours_ago(1),
                "accuracy": {
                    "type": "Property",
                    "value": 5,
                    "observedAt": hours_ago(1),
                    "method": { "type": "Property", "value": "gyroscope", "observedAt": OLD }
                }
            },
            "fuelLevel": { "type": "Property", "value": 0.5, "observedAt": OLD }
        }),
    );

    id
}

#[test]
fn values_in_window_removes_old_sub_attributes_at_every_level_from_every_current_state_read() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let id = seed_vehicle_with_old_sub_attributes(&stack);

    // The broker holds every old value as written, so what reaches the caller is Libra's doing.
    let (status, direct) = direct_get(
        &stack,
        None,
        &format!("/ngsi-ld/v1/entities/{id}?options=sysAttrs"),
        &[("Accept", "application/json")],
    );
    assert_eq!(status, StatusCode::OK, "{direct}");
    for old in ["/speed/accuracy", "/speed/measuredBy", "/heading/accuracy/method", "/fuelLevel"] {
        assert!(is_old(direct.pointer(&format!("{old}/observedAt"))), "the broker holds {old}: {direct}");
    }
    let source_is_dated = dates_sub_attributes(stack.kind);
    assert_eq!(direct.pointer("/speed/source/modifiedAt").is_some(), source_is_dated, "{direct}");

    let proxy = Proxy::start(&ProxySettings::new(&stack, VALUES_IN_WINDOW));
    for options in [None, Some("concise")] {
        let reads = [
            ("retrieve", proxy.get(&with_options(&format!("/ngsi-ld/v1/entities/{id}"), options))),
            (
                "query",
                proxy.get(&with_options(&format!("/ngsi-ld/v1/entities?id={id}&type=Vehicle"), options)),
            ),
            (
                "batch query",
                proxy
                    .post(&with_options("/ngsi-ld/v1/entityOperations/query", options))
                    .header("Content-Type", "application/json")
                    .body(json!({ "type": "Query", "entities": [{ "id": id, "type": "Vehicle" }] }).to_string()),
            ),
        ];

        for (read, request) in reads {
            let read = format!("{read}, {}", options.unwrap_or("normalized"));
            let (status, text) = send(request);
            assert_eq!(status, StatusCode::OK, "{read}: {text}");
            assert_nothing_old(&read, &text);
            let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            let vehicle = entity_in(&answer, &id);

            assert_eq!(vehicle.pointer("/speed/value"), Some(&json!(42)), "{read}: the speed stays: {vehicle}");
            assert_eq!(vehicle.pointer("/speed/accuracy"), None, "{read}: {vehicle}");
            assert_eq!(vehicle.pointer("/speed/measuredBy"), None, "{read}: {vehicle}");
            assert_eq!(
                vehicle.pointer("/speed/source").is_some(),
                source_is_dated,
                "{read}: a sub-attribute without observedAt stays where the broker dates it, and only there: {vehicle}"
            );
            assert_eq!(
                vehicle.pointer("/heading/accuracy/value"),
                Some(&json!(5)),
                "{read}: the current accuracy stays: {vehicle}"
            );
            assert_eq!(vehicle.pointer("/heading/accuracy/method"), None, "{read}: two levels down: {vehicle}");
            assert_eq!(vehicle.get("fuelLevel"), None, "{read}: {vehicle}");
        }
    }
}

#[test]
fn values_in_window_removes_old_sub_attributes_from_linked_entities() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let device = unique_id("Device");
    create(
        &stack,
        None,
        &json!({
            "@context": SEED_CONTEXT,
            "id": device,
            "type": "Device",
            "batteryLevel": {
                "type": "Property",
                "value": 0.8,
                "observedAt": hours_ago(1),
                "calibration": { "type": "Property", "value": "factory", "observedAt": OLD }
            }
        }),
    );
    let vehicle = unique_id("Vehicle");
    create(
        &stack,
        None,
        &json!({
            "@context": SEED_CONTEXT,
            "id": vehicle,
            "type": "Vehicle",
            "observedBy": { "type": "Relationship", "object": device, "objectType": "Device", "observedAt": hours_ago(1) }
        }),
    );

    // The broker links the Device with its old calibration, so what reaches the caller is Libra's
    // doing. Scorpio follows a Relationship only when it has an `objectType` and the request a
    // `joinLevel`, so both are given.
    let query = format!("/ngsi-ld/v1/entities?id={vehicle}&type=Vehicle");
    let (status, direct) = direct_get(&stack, None, &format!("{query}&join=inline&joinLevel=1"), &[("Accept", "application/json")]);
    assert_eq!(status, StatusCode::OK, "{direct}");
    assert!(
        is_old(entity_in(&direct, &vehicle).pointer("/observedBy/entity/batteryLevel/calibration/observedAt")),
        "{direct}"
    );

    let proxy = Proxy::start(&ProxySettings::new(&stack, VALUES_IN_WINDOW));
    for path in [
        format!("{query}&join=inline&joinLevel=1"),
        format!("/ngsi-ld/v1/entities/{vehicle}?join=inline&joinLevel=1"),
    ] {
        let (status, text) = send(proxy.get(&path));
        assert_eq!(status, StatusCode::OK, "{path}: {text}");
        assert_nothing_old(&path, &text);
        let answer: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let linked = entity_in(&answer, &vehicle).pointer("/observedBy/entity");
        assert_eq!(
            linked.and_then(|device| device.pointer("/batteryLevel/value")),
            Some(&json!(0.8)),
            "{path}: the linked Device keeps its current battery level: {answer}"
        );
        assert_eq!(linked.and_then(|device| device.pointer("/batteryLevel/calibration")), None, "{path}: {answer}");
    }

    // A flat join answers the Device beside the Vehicle, as an entity of the answer.
    let path = format!("{query}&join=flat&joinLevel=1");
    let (status, text) = send(proxy.get(&path));
    assert_eq!(status, StatusCode::OK, "{path}: {text}");
    assert_nothing_old(&path, &text);
}

/// Writes the temporal evolution of a Vehicle into the broker: a `speed` and a `location`, observed
/// an hour ago, each carrying an `accuracy` observed at [`OLD`].
///
/// Answers the Vehicle and a window that starts two hours ago, or nothing when the broker keeps no
/// temporal evolution.
fn seed_temporal_vehicle_with_old_accuracy(stack: &Endpoints) -> Option<(String, String)> {
    let id = unique_id("Vehicle");
    let kept = create_temporal(
        stack,
        None,
        &json!({
            "@context": SEED_CONTEXT,
            "id": id,
            "type": "Vehicle",
            "speed": {
                "type": "Property",
                "value": 42,
                "observedAt": hours_ago(1),
                "accuracy": { "type": "Property", "value": 0.9, "observedAt": OLD }
            },
            "location": {
                "type": "GeoProperty",
                "value": { "type": "Point", "coordinates": [13.4, 52.5] },
                "observedAt": hours_ago(1),
                "accuracy": { "type": "Property", "value": 5, "observedAt": OLD }
            }
        }),
    );
    if !kept {
        return None;
    }
    let window = format!("timerel=after&timeAt={}", hours_ago(2));

    // The broker holds the old `accuracy` in the window's instances: that is what the proxy has to
    // withhold.
    let (status, _, held) = direct_get_raw(
        stack,
        None,
        &format!("/ngsi-ld/v1/temporal/entities/{id}?{window}"),
        &[("Accept", "application/json")],
    );
    let held = String::from_utf8_lossy(&held);
    assert!(
        status == StatusCode::OK && held.contains(&OLD[..10]),
        "the broker should hold the old accuracy: {status} {held}"
    );

    Some((id, window))
}

#[test]
fn a_temporal_read_withholds_a_sub_attribute_observed_outside_the_window() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let Some((id, window)) = seed_temporal_vehicle_with_old_accuracy(&stack) else {
        return stack.untested(NO_TEMPORAL_EVOLUTION);
    };

    // `POLICIES` sets no `current-state`: every time restriction narrows a temporal read.
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));
    let reads = [
        ("retrieve", proxy.get(&format!("/ngsi-ld/v1/temporal/entities/{id}?{window}"))),
        ("query", proxy.get(&format!("/ngsi-ld/v1/temporal/entities?id={id}&type=Vehicle&{window}"))),
        (
            "batch query",
            proxy
                .post("/ngsi-ld/v1/temporal/entityOperations/query")
                .header("Content-Type", "application/json")
                .body(json!({ "type": "Query", "entities": [{ "id": id, "type": "Vehicle" }] }).to_string()),
        ),
    ];

    for (read, request) in reads {
        let (status, answer) = send(request);
        assert_eq!(status, StatusCode::OK, "{read}: {answer}");
        assert!(answer.contains(&id), "{read}: the entity is answered: {answer}");
        assert_nothing_old(read, &answer);
    }
}

/// Value pairs hold no sub-attributes, but Scorpio 6.0.1 answers some attributes with whole
/// instances anyway, such as a `GeoProperty` or an attribute with one instance in the window. NGSI-LD
/// v1.9.1 asks for value pairs with `format=temporalValues`, and still defines the deprecated
/// `options=temporalValues`.
#[test]
fn a_temporal_values_read_withholds_a_sub_attribute_observed_outside_the_window() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let Some((id, window)) = seed_temporal_vehicle_with_old_accuracy(&stack) else {
        return stack.untested(NO_TEMPORAL_EVOLUTION);
    };
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    for read in ["format=temporalValues", "options=temporalValues"] {
        let (status, answer) = send(proxy.get(&format!("/ngsi-ld/v1/temporal/entities/{id}?{window}&{read}")));

        let lacking = match (stack.kind, read) {
            (BrokerKind::Scorpio, "format=temporalValues") => Some((StatusCode::INTERNAL_SERVER_ERROR, "no format=temporalValues: 500")),
            (BrokerKind::OrionLd, "options=temporalValues") => {
                Some((StatusCode::BAD_REQUEST, "no options=temporalValues, the deprecated spelling of format: 400"))
            }
            _ => None,
        };
        if let Some((refusal, missing)) = lacking {
            assert_eq!(status, refusal, "{read}: {answer}");
            stack.unsupported(missing);
            continue;
        }
        assert_eq!(status, StatusCode::OK, "{read}: {answer}");
        assert!(answer.contains(&id), "{read}: the entity is answered: {answer}");
        assert_nothing_old(read, &answer);
    }
}

#[test]
fn a_concise_temporal_read_withholds_a_sub_attribute_observed_outside_the_window() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let Some((id, window)) = seed_temporal_vehicle_with_old_accuracy(&stack) else {
        return stack.untested(NO_TEMPORAL_EVOLUTION);
    };
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let (status, answer) = send(proxy.get(&format!("/ngsi-ld/v1/temporal/entities/{id}?{window}&options=concise")));

    match stack.kind {
        BrokerKind::Andromeda => {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
            stack.unsupported("no concise temporal representation: 400");
        }
        BrokerKind::Stellio => {
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{answer}");
            stack.unsupported("no concise temporal representation: 500");
        }
        BrokerKind::Scorpio | BrokerKind::OrionLd => {
            assert_eq!(status, StatusCode::OK, "{answer}");
            assert!(answer.contains(&id), "the entity is answered: {answer}");
            assert_nothing_old("concise", &answer);
        }
    }
}

#[test]
fn a_temporal_answer_too_large_to_date_is_withheld() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let Some((id, window)) = seed_temporal_vehicle_with_old_accuracy(&stack) else {
        return stack.untested(NO_TEMPORAL_EVOLUTION);
    };
    // Libra reads a temporal answer whole to date it, up to the body limit, which the Vehicle's
    // history exceeds.
    let settings = ProxySettings {
        extra_sections: "[payload]\nmax-body-size-bytes = 256\n".to_owned(),
        ..ProxySettings::new(&stack, POLICIES)
    };
    let proxy = Proxy::start(&settings);

    let (status, answer) = send(proxy.get(&format!("/ngsi-ld/v1/temporal/entities/{id}?{window}")));

    assert_eq!(status, StatusCode::BAD_GATEWAY, "an answer that cannot be dated is withheld: {answer}");
    assert!(!answer.contains(&OLD[..10]), "{answer}");
}

#[test]
fn a_time_restricted_read_whose_context_renames_a_date_is_refused() {
    let stack = require_stack!(group::TIME_RESTRICTION);
    let id = seed_vehicle_with_old_sub_attributes(&stack);
    let window = format!("timerel=after&timeAt={}", hours_ago(2));
    // Libra reads each context from disk. The broker is never asked, so it never needs them.
    let settings = ProxySettings {
        preloaded_contexts: DATE_RENAMINGS
            .iter()
            .map(|(url, term, date)| (address(url), format!(r#"{{"@context":{{"{term}":"https://uri.etsi.org/ngsi-ld/{date}"}}}}"#)))
            .collect(),
        ..ProxySettings::new(&stack, VALUES_IN_WINDOW)
    };
    let proxy = Proxy::start(&settings);

    for (url, term, date) in DATE_RENAMINGS {
        let link = format!(r#"<{url}>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json""#);
        let query = json!({ "type": "Query", "entities": [{ "id": id, "type": "Vehicle" }], "@context": url }).to_string();
        let reads = [
            ("retrieve", proxy.get(&format!("/ngsi-ld/v1/entities/{id}")).header("Link", &link)),
            (
                "temporal retrieve",
                proxy.get(&format!("/ngsi-ld/v1/temporal/entities/{id}?{window}")).header("Link", &link),
            ),
            (
                "batch query",
                proxy
                    .post("/ngsi-ld/v1/entityOperations/query")
                    .header("Content-Type", "application/ld+json")
                    .body(query.clone()),
            ),
            (
                "temporal batch query",
                proxy
                    .post("/ngsi-ld/v1/temporal/entityOperations/query")
                    .header("Content-Type", "application/ld+json")
                    .body(query),
            ),
        ];

        for (read, request) in reads {
            let (status, answer) = send(request);
            assert_eq!(status, StatusCode::FORBIDDEN, "{read}, {date} named '{term}': {answer}");
            assert!(
                answer.contains(&format!("names {date} '{term}'")),
                "{read}: refused for the renamed {date}: {answer}"
            );
        }
    }
}
