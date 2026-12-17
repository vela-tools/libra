//! Aggregation restrictions on temporal reads.
//!
//! A policy can insist that history is only ever read in aggregate: an average per hour rather than
//! every instant that made it. The restriction is worth nothing unless the method and the period
//! are both checked, because either one alone lets the caller reconstruct what the other hides.

use crate::group;
use jiff::Timestamp;
use libra_test_harness::{
    broker::{SEED_CONTEXT, unique_id},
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
use std::{thread, time::Duration};

/// Allows the writer aggregated reads only, by one method, at no finer than an hour.
const POLICIES: &str = r#"
[[policy]]
id = "hourly-averages"
priority = 100

[policy.condition]
users = ["writer"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.aggregation]
unaggregated = "disallowed"
allowed-methods = ["avg"]
min-period-duration = "PT1H"
"#;

/// Allows the writer every read, aggregated ones by one method at no finer than an hour.
const AVERAGES_AND_READINGS: &str = r#"
[[policy]]
id = "averages-and-readings"
priority = 100

[policy.condition]
users = ["writer"]
operations = ["read"]

[policy.access]
effect = "allow"

[policy.access.aggregation]
allowed-methods = ["avg"]
min-period-duration = "PT1H"
"#;

/// A temporal query for the last two hours, with whatever aggregation the test is about.
fn query(aggregation: &str) -> String {
    // A closed window on the hour grid, two periods long: under a minimum period of `PT1H` an
    // aggregated read is answered only on that grid, so a test about the method or the period is
    // not refused for its window first.
    let hour = 3600;
    let start = Timestamp::from_second((Timestamp::now().as_second() / hour - 3) * hour).expect("the hour should be representable");
    let end = Timestamp::from_second(start.as_second() + 2 * hour).expect("the hour should be representable");
    let format = |instant: Timestamp| instant.strftime("%Y-%m-%dT%H:%M:%SZ");

    format!(
        "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=between&timeAt={}&endTimeAt={}{aggregation}",
        format(start),
        format(end)
    )
}

#[test]
fn a_temporal_query_asking_for_no_aggregation_is_refused() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy.get(&query("")).bearer_auth(token("writer")).send().expect("the proxy should answer");

    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "reading every instant is what the policy exists to prevent"
    );
}

#[test]
fn methods_without_aggregated_values_are_refused() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // Without `aggregatedValues` the broker ignores the methods and answers with every instance.
    let response = proxy
        .get(&query("&aggrMethods=avg&aggrPeriodDuration=PT1H"))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn a_method_the_policy_does_not_allow_is_refused() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&query("&options=aggregatedValues&aggrMethods=max&aggrPeriodDuration=PT1H"))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "a maximum is not an average, and the policy names one of them"
    );
}

#[test]
fn a_period_finer_than_the_minimum_is_refused() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    // Per-minute averages over a slow-moving series are the series. The minimum period is the
    // half of the restriction that stops the aggregate being a reconstruction.
    let response = proxy
        .get(&query("&options=aggregatedValues&aggrMethods=avg&aggrPeriodDuration=PT1M"))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[test]
fn an_aggregation_the_policy_allows_is_answered() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));

    let response = proxy
        .get(&query("&options=aggregatedValues&aggrMethods=avg&aggrPeriodDuration=PT1H"))
        .bearer_auth(token("writer"))
        .send()
        .expect("the proxy should answer");

    assert_ne!(
        response.status(),
        StatusCode::FORBIDDEN,
        "the method and the period are both within the restriction: {}",
        response.text().unwrap_or_default()
    );
}

/// The temporal batch query, asking for the aggregated representation.
const BATCH_AGGREGATED: &str = "/ngsi-ld/v1/temporal/entityOperations/query?options=aggregatedValues";

/// The hour the batch queries read: closed, and on the grid of a one-hour period.
const HOUR: &str = r#""temporalQ":{"timerel":"between","timeAt":"2026-01-01T10:00:00Z","endTimeAt":"2026-01-01T11:00:00Z"}"#;

/// The same hour, written in the query string, where the batch query takes no parameter for it.
const HOUR_IN_QUERY_STRING: &str = "&timerel=between&timeAt=2026-01-01T10:00:00Z&endTimeAt=2026-01-01T11:00:00Z";

/// Hourly averages, in the member NGSI-LD gives a `Query` for them (clause 5.2.23).
const HOURLY_AVERAGES: &str = r#""aggrParams":{"aggrMethods":"avg","aggrPeriodDuration":"PT1H"}"#;

/// Hourly averages, in the member Scorpio reads in its place, which NGSI-LD does not define.
const HOURLY_AVERAGES_AS_AGGR_Q: &str = r#""aggrQ":{"aggrMethods":"avg","aggrPeriodDuration":"PT1H"}"#;

/// What Stellio lacks for these tests.
const STELLIO_HAS_NO_BATCH_AGGREGATION: &str = "no aggregation in a temporal batch query: `aggrParams` and `aggrQ` are refused (400)";

/// What Orion-LD lacks for these tests, in the stack the suite runs it in.
const ORION_LD_HAS_NO_BATCH_AGGREGATION: &str = "refuses `options=aggregatedValues` (400), and keeps no temporal history without TRoE (501)";

/// Every aggregation method, as a key of an aggregated attribute.
const METHODS: [&str; 8] = ["avg", "distinctCount", "max", "min", "stddev", "sum", "sumsq", "totalCount"];

/// A temporal batch query for one vehicle, with the members `members` adds to it.
fn batch(id: &str, members: &str) -> String {
    format!(r#"{{"type":"Query","entities":[{{"id":"{id}","type":"Vehicle"}}],{members}}}"#)
}

/// Writes a vehicle's speed history straight into the broker, and returns its identifier: two
/// readings in [`HOUR`], and one from the year before that no query for the hour should return.
///
/// Orion-LD keeps no history unless started with `-troe`, which its stack is not, and refuses the
/// write. None of its answers below depends on one.
fn seed_history(stack: &Endpoints) -> String {
    let id = unique_id("Vehicle");
    if stack.kind == BrokerKind::OrionLd {
        return id;
    }

    let history = json!({
        "@context": SEED_CONTEXT,
        "id": id,
        "type": "Vehicle",
        "speed": [
            { "type": "Property", "value": 132, "observedAt": "2025-06-01T08:00:00Z" },
            { "type": "Property", "value": 40, "observedAt": "2026-01-01T10:15:00Z" },
            { "type": "Property", "value": 60, "observedAt": "2026-01-01T10:45:00Z" }
        ]
    })
    .to_string();
    let send = || {
        Client::new()
            .post(stack.broker_endpoint("/ngsi-ld/v1/temporal/entities"))
            .header("Content-Type", "application/ld+json")
            .body(history.clone())
            .send()
            .expect("the broker should answer")
    };

    // Stellio answers 500 when two writes into one tenant deadlock, which tests seeding in
    // parallel cause.
    let mut response = send();
    for attempt in 1..3 {
        if !response.status().is_server_error() {
            break;
        }
        thread::sleep(Duration::from_millis(100 * attempt));
        response = send();
    }
    let status = response.status();
    assert!(
        status.is_success(),
        "the broker refused the seed history: {status} {}",
        response.text().unwrap_or_default()
    );

    id
}

/// How a temporal batch query for the seeded vehicle was answered.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// Aggregates, by the methods named.
    Aggregated(Vec<String>),
    /// That many attribute instances.
    Instances(usize),
    /// An error, with its status.
    Refused(StatusCode),
}

impl Answer {
    fn of(response: Response) -> Self {
        let status = response.status();
        if !status.is_success() {
            return Self::Refused(status);
        }

        let body: Value = response.json().expect("a batch query should be answered with JSON");
        // Scorpio writes an aggregated attribute as an array of one object, Andromeda as the object.
        let speed = &body[0]["speed"];
        let parts: Vec<&Value> = speed.as_array().map_or_else(|| vec![speed], |parts| parts.iter().collect());
        let methods: Vec<String> = parts
            .iter()
            .filter_map(|part| part.as_object())
            .flat_map(|part| part.keys())
            .filter(|key| METHODS.contains(&key.as_str()))
            .cloned()
            .collect();
        if !methods.is_empty() {
            return Self::Aggregated(methods);
        }

        let instances = parts.iter().filter(|part| part.get("value").is_some()).count();
        assert!(instances > 0, "neither aggregates nor instances: {body}");
        Self::Instances(instances)
    }

    fn averages() -> Self {
        Self::Aggregated(vec!["avg".to_owned()])
    }
}

/// Asks the broker itself, past Libra.
fn ask_broker(stack: &Endpoints, target: &str, body: &str) -> Answer {
    Answer::of(
        Client::new()
            .post(stack.broker_endpoint(target))
            .header("Content-Type", "application/json")
            .body(body.to_owned())
            .send()
            .expect("the broker should answer"),
    )
}

/// Asks through Libra, as the writer.
fn ask_through(proxy: &Proxy, target: &str, body: &str) -> Answer {
    Answer::of(
        proxy
            .post(target)
            .header("Content-Type", "application/json")
            .bearer_auth(token("writer"))
            .body(body.to_owned())
            .send()
            .expect("the proxy should answer"),
    )
}

#[test]
fn a_temporal_batch_query_is_refused() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, POLICIES));
    let id = seed_history(&stack);

    // NGSI-LD selects the representation of a batch query by `options` and carries its methods in
    // `aggrParams` (clauses 6.3.12 and 5.2.23). Brokers read them in different places, so no
    // request is one every broker answers in aggregate, and Libra forwards none.
    let averages = batch(&id, &format!("{HOUR},{HOURLY_AVERAGES}"));
    let averages_as_aggr_q = batch(&id, &format!("{HOUR},{HOURLY_AVERAGES_AS_AGGR_Q}"));
    let direct = ask_broker(&stack, BATCH_AGGREGATED, &averages);
    match stack.kind {
        BrokerKind::Scorpio => {
            assert_eq!(direct, Answer::Instances(2), "the readings of the hour, not their average");
            assert_eq!(ask_broker(&stack, BATCH_AGGREGATED, &averages_as_aggr_q), Answer::averages());
            stack.worked_around(
                "answers a temporal batch query with instances whatever `options` and `aggrParams` ask for, and aggregates only for a body member `aggrQ` the specification does not define",
            );
        }
        BrokerKind::Andromeda => assert_eq!(direct, Answer::averages()),
        BrokerKind::Stellio => {
            assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(STELLIO_HAS_NO_BATCH_AGGREGATION);
        }
        BrokerKind::OrionLd => {
            assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(ORION_LD_HAS_NO_BATCH_AGGREGATION);
        }
    }

    // Each body is refused however the path is spelled. A spelling the broker reads as the batch
    // query is the batch query to Libra too, and one the two could read apart is refused before
    // authorization.
    let unbounded = batch(&id, HOURLY_AVERAGES);
    for (target, body, refusal) in [
        (format!("{BATCH_AGGREGATED}{HOUR_IN_QUERY_STRING}"), &unbounded, StatusCode::FORBIDDEN),
        (BATCH_AGGREGATED.to_owned(), &averages, StatusCode::FORBIDDEN),
        (BATCH_AGGREGATED.to_owned(), &averages_as_aggr_q, StatusCode::FORBIDDEN),
        (
            "/ngsi-ld/v1/temporal/entityOperations/query/?options=aggregatedValues".to_owned(),
            &averages_as_aggr_q,
            StatusCode::FORBIDDEN,
        ),
        (
            "/ngsi-ld/v1/temporal/entityOperations/%71uery?options=aggregatedValues".to_owned(),
            &averages_as_aggr_q,
            StatusCode::FORBIDDEN,
        ),
        (
            "/ngsi-ld/v1/temporal//entityOperations/query?options=aggregatedValues".to_owned(),
            &averages_as_aggr_q,
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(ask_through(&proxy, &target, body), Answer::Refused(refusal), "{target} {body}");
    }
}

#[test]
fn the_window_of_a_temporal_batch_query_is_the_one_in_its_body() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, AVERAGES_AND_READINGS));
    let id = seed_history(&stack);

    // The batch query takes no query parameters (clause 6.24.3.1), and one without a `temporalQ` is
    // a `BadRequestData` (clause 5.7.4.4). So bounds in the query string close no window, and a
    // body without a `temporalQ` names an open one.
    let in_query_string = format!("{BATCH_AGGREGATED}{HOUR_IN_QUERY_STRING}");
    let unbounded = batch(&id, HOURLY_AVERAGES);
    let direct = ask_broker(&stack, &in_query_string, &unbounded);
    match stack.kind {
        BrokerKind::Scorpio => {
            assert_eq!(direct, Answer::Instances(3), "the reading from the year before is answered too");
            stack.worked_around("answers a temporal batch query without `temporalQ` with every instance it holds, and applies no bound in its query string");
        }
        BrokerKind::Andromeda => assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST)),
        BrokerKind::Stellio => {
            assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(STELLIO_HAS_NO_BATCH_AGGREGATION);
        }
        BrokerKind::OrionLd => {
            assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(ORION_LD_HAS_NO_BATCH_AGGREGATION);
        }
    }
    assert_eq!(ask_through(&proxy, &in_query_string, &unbounded), Answer::Refused(StatusCode::FORBIDDEN));
}

#[test]
fn an_aggregated_temporal_batch_query_over_its_window_is_forwarded() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, AVERAGES_AND_READINGS));
    let id = seed_history(&stack);

    // A `temporalQ` closed and on the grid is the window the broker applies, so the query is within
    // the restriction and forwarded, to be answered however the broker answers it.
    let bounded = ask_through(&proxy, BATCH_AGGREGATED, &batch(&id, &format!("{HOUR},{HOURLY_AVERAGES}")));
    match stack.kind {
        BrokerKind::Andromeda => assert_eq!(bounded, Answer::averages()),
        BrokerKind::Scorpio => {
            // The policy allows instances, so they are forwarded as the broker answers them.
            assert_eq!(bounded, Answer::Instances(2));
            stack.deviates("answers a temporal batch query with instances for `options=aggregatedValues` and `aggrParams`");
        }
        BrokerKind::Stellio => {
            assert_eq!(bounded, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(STELLIO_HAS_NO_BATCH_AGGREGATION);
        }
        BrokerKind::OrionLd => {
            assert_eq!(bounded, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(ORION_LD_HAS_NO_BATCH_AGGREGATION);
        }
    }
}

#[test]
fn every_aggregation_member_of_a_temporal_batch_query_is_checked() {
    let stack = require_stack!(group::AGGREGATION_RESTRICTION);
    let proxy = Proxy::start(&ProxySettings::new(&stack, AVERAGES_AND_READINGS));
    let id = seed_history(&stack);

    // A method the policy allows in `aggrParams`, and one it does not in `aggrQ`.
    let maxima = batch(
        &id,
        &format!(r#"{HOUR},{HOURLY_AVERAGES},"aggrQ":{{"aggrMethods":"max","aggrPeriodDuration":"PT1H"}}"#),
    );
    let direct = ask_broker(&stack, BATCH_AGGREGATED, &maxima);
    match stack.kind {
        BrokerKind::Scorpio => {
            assert_eq!(direct, Answer::Aggregated(vec!["max".to_owned()]));
            stack.worked_around(
                "reads the aggregation of a temporal batch query from a body member `aggrQ` the specification does not define, over `aggrParams`",
            );
        }
        BrokerKind::Andromeda => assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST)),
        BrokerKind::Stellio => {
            assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(STELLIO_HAS_NO_BATCH_AGGREGATION);
        }
        BrokerKind::OrionLd => {
            assert_eq!(direct, Answer::Refused(StatusCode::BAD_REQUEST));
            stack.unsupported(ORION_LD_HAS_NO_BATCH_AGGREGATION);
        }
    }

    assert_eq!(ask_through(&proxy, BATCH_AGGREGATED, &maxima), Answer::Refused(StatusCode::FORBIDDEN));
    assert_eq!(
        ask_through(&proxy, BATCH_AGGREGATED, &batch(&id, &format!(r#"{HOUR},{HOURLY_AVERAGES},"aggrQ":"max""#))),
        Answer::Refused(StatusCode::BAD_REQUEST)
    );
}
