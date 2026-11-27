//! A `scopeQ` read the way the broker reads it, at every place a request carries one, and a scope
//! the broker stored judged by the same syntax.
//!
//! Clause 4.19 has two spellings of the disjunction, `|` and `,`, and a broker splits on both. A
//! filter is judged scope by scope here, so each place must read `,` as the broker does, and a
//! scope the grammar cannot hold is refused rather than read as one scope. A stored scope outside
//! the syntax, such as one without its leading `/`, is one the restriction does not cover.

use crate::layer::tests::*;
use pretty_assertions::assert_eq;

/// The `scopeQ` member of the body the broker received.
fn forwarded_body_filter(seen: &Seen) -> Option<String> {
    let body = strict::parse(seen.body().as_bytes()).ok()?;

    member(&body, "scopeQ")?.as_str().map(str::to_owned)
}

/// A subscription to Vehicles, carrying `scope_q`.
fn subscription(scope_q: &str) -> String {
    json!({
        "type": "Subscription",
        "entities": [{ "type": "Vehicle" }],
        "scopeQ": scope_q,
        "notification": { "endpoint": { "uri": "http://sink.test/notify", "accept": "application/json" } }
    })
    .to_string()
}

#[tokio::test]
async fn a_comma_disjunction_in_a_collection_query_is_judged_side_by_side() {
    // Read as one scope, `/Madrid/A,/Secret/#` lies inside `/Madrid/#`; the broker reads it as
    // `/Madrid/A` or `/Secret/#`. The comma arrives written out or percent-encoded alike.
    for path in [
        "/ngsi-ld/v1/entities?type=Vehicle",
        "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=after&timeAt=2020-01-01T00:00:00Z",
    ] {
        for comma in [",", "%2C"] {
            let seen = Seen::default();

            let response = run(
                "http://127.0.0.1:1",
                request(Method::GET, &format!("{path}&scopeQ=/Madrid/A{comma}/Secret/%23"), Some(allow_decision()), ""),
                &seen,
            )
            .await;

            assert_eq!(response.status(), StatusCode::OK, "{path} {comma}");
            assert_eq!(seen.scope_filter().as_deref(), Some("/Madrid/A"), "{path} {comma}");
        }
    }
}

#[tokio::test]
async fn a_comma_disjunction_reaching_only_outside_the_restriction_is_refused() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::GET,
            "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Secret/%23,/Berlin/%23",
            Some(allow_decision()),
            "",
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_root_wildcard_after_a_comma_is_narrowed_to_the_restriction() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::GET,
            "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A,/%23",
            Some(allow_decision()),
            "",
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.scope_filter().as_deref(), Some("/Madrid/A|/Madrid/#"));
}

#[tokio::test]
async fn a_comma_disjunction_in_a_batch_query_url_is_judged_side_by_side() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::POST,
            "/ngsi-ld/v1/entityOperations/query?scopeQ=/Madrid/A,/Secret/%23",
            Some(allow_decision()),
            r#"{"type":"Query","entities":[{"type":"Vehicle"}]}"#,
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.scope_filter().as_deref(), Some("/Madrid/A"));
    assert_eq!(forwarded_body_filter(&seen).as_deref(), Some("/Madrid/#"));
}

#[tokio::test]
async fn a_comma_disjunction_in_a_query_body_is_judged_side_by_side() {
    for path in ["/ngsi-ld/v1/entityOperations/query", "/ngsi-ld/v1/temporal/entityOperations/query"] {
        let seen = Seen::default();

        let response = run(
            "http://127.0.0.1:1",
            request(
                Method::POST,
                path,
                Some(allow_decision()),
                r#"{"type":"Query","entities":[{"type":"Vehicle"}],"scopeQ":"/Madrid/A,/Secret/#"}"#,
            ),
            &seen,
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(forwarded_body_filter(&seen).as_deref(), Some("/Madrid/A"), "{path}: {}", seen.body());
    }
}

#[tokio::test]
async fn a_comma_disjunction_in_a_subscription_is_judged_side_by_side() {
    // The subscription's notifications go to an endpoint that never passes through Libra, so the
    // `scopeQ` written into it is the whole of the restriction.
    for (asked, forwarded) in [
        ("/Madrid/A,/#", "/Madrid/A|/Madrid/#"),
        ("/Madrid/A,/Secret/#", "/Madrid/A"),
        ("/Madrid/A,/Madrid/B", "/Madrid/A|/Madrid/B"),
    ] {
        let seen = Seen::default();

        let response = run(
            "http://127.0.0.1:1",
            request(Method::POST, "/ngsi-ld/v1/subscriptions", Some(allow_decision()), &subscription(asked)),
            &seen,
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK, "{asked}");
        assert_eq!(forwarded_body_filter(&seen).as_deref(), Some(forwarded), "{asked}: {}", seen.body());
    }
}

#[tokio::test]
async fn a_subscription_whose_comma_disjunction_reaches_only_outside_is_refused() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::POST,
            "/ngsi-ld/v1/subscriptions",
            Some(allow_decision()),
            &subscription("/Secret/#,/Berlin/#"),
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(seen.uri(), None);
}

#[tokio::test]
async fn a_scope_q_outside_the_scope_grammar_is_refused_in_the_query_string() {
    // `%252C` reaches Libra as `%2C`: a percent sign is outside the scope grammar, as `.` and `!` are.
    for scope_q in ["/Madrid/A%252C/Secret/%2523", "/Madrid/A.B", "/Madrid/A!B", "/Madrid/A%23"] {
        for (method, uri, body) in [
            (Method::GET, format!("/ngsi-ld/v1/entities?type=Vehicle&scopeQ={scope_q}"), ""),
            (
                Method::POST,
                format!("/ngsi-ld/v1/entityOperations/query?scopeQ={scope_q}"),
                r#"{"type":"Query"}"#,
            ),
        ] {
            let seen = Seen::default();

            let response = run("http://127.0.0.1:1", request(method, &uri, Some(allow_decision()), body), &seen).await;

            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(seen.uri(), None, "{uri}");
        }
    }
}

#[tokio::test]
async fn a_scope_q_outside_the_scope_grammar_is_refused_in_a_body() {
    for scope_q in ["/Madrid/A%2C/Secret/%23", "/Madrid/A.B", "/Madrid/A#"] {
        for (path, body) in [
            ("/ngsi-ld/v1/subscriptions", subscription(scope_q)),
            ("/ngsi-ld/v1/entityOperations/query", json!({ "type": "Query", "scopeQ": scope_q }).to_string()),
        ] {
            let seen = Seen::default();

            let response = run("http://127.0.0.1:1", request(Method::POST, path, Some(allow_decision()), &body), &seen).await;

            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path} {scope_q}");
            assert_eq!(seen.uri(), None, "{path} {scope_q}");
        }
    }
}

#[tokio::test]
async fn a_scope_level_deployments_use_beyond_the_grammar_is_forwarded() {
    let seen = Seen::default();

    let response = run(
        "http://127.0.0.1:1",
        request(
            Method::GET,
            "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/North-East/2026",
            Some(allow_decision()),
            "",
        ),
        &seen,
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(seen.scope_filter().as_deref(), Some("/Madrid/North-East/2026"));
}

#[tokio::test]
async fn an_entity_written_with_a_scope_holding_an_operator_is_refused() {
    // Judged as one scope it would lie inside `/Madrid/#`, but it is not a scope the grammar can
    // hold, so a write carrying it is refused.
    for scope in ["/Madrid/A,/Secret/B", "/Madrid/A|/Secret/B"] {
        let seen = Seen::default();
        let entity = json!({ "id": ENTITY, "type": "Vehicle", "scope": scope }).to_string();

        let response = run(
            "http://127.0.0.1:1",
            request(Method::POST, "/ngsi-ld/v1/entities", Some(allow_decision()), &entity),
            &seen,
        )
        .await;

        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{scope}");
        assert_eq!(seen.uri(), None, "{scope}");
    }
}

/// A stored scope Libra cannot read: one without its leading `/`, and one with a level outside the
/// scope grammar.
const UNREADABLE_STORED: [&str; 2] = ["Secret/Vault", "/Secret/A.B"];

#[tokio::test]
async fn an_entity_stored_in_a_scope_libra_cannot_read_is_answered_as_absent() {
    let absent = run(
        &failing_broker(404).await.uri(),
        request(Method::GET, &by_id(), Some(allow_decision()), ""),
        &Seen::default(),
    )
    .await;
    let absent_status = absent.status();
    let absent_body = body_json(absent).await;

    for stored in UNREADABLE_STORED {
        let server = broker(scoped(json!(stored))).await;

        for (method, uri, body) in [
            (Method::GET, by_id(), String::new()),
            (
                Method::PATCH,
                format!("{}/attrs", by_id()),
                r#"{"speed":{"type":"Property","value":1}}"#.to_owned(),
            ),
            (
                Method::POST,
                "/ngsi-ld/v1/entityOperations/upsert".to_owned(),
                format!(r#"[{{"id":"{ENTITY}","type":"Vehicle","scope":"/Madrid/x"}}]"#),
            ),
        ] {
            let seen = Seen::default();

            let response = run(&server.uri(), request(method.clone(), &uri, Some(allow_decision()), &body), &seen).await;

            assert_eq!(response.status(), absent_status, "{method} {uri}, stored in {stored}");
            assert_eq!(body_json(response).await, absent_body, "{method} {uri}, stored in {stored}");
            assert_eq!(seen.uri(), None, "{method} {uri}, stored in {stored}");
        }
    }
}

#[tokio::test]
async fn an_entity_stored_in_an_allowed_scope_and_one_libra_cannot_read_is_read_but_not_written() {
    // Read by its allowed scope, with the other taken out of the answer; written only when every
    // scope is shown to be allowed, which the unreadable one is not.
    let server = broker(scoped(json!(["/Madrid/A", "Madrid/B"]))).await;

    let read = run(&server.uri(), request(Method::GET, &by_id(), Some(allow_decision()), ""), &Seen::default()).await;
    let written = run(
        &server.uri(),
        request(
            Method::PATCH,
            &format!("{}/attrs", by_id()),
            Some(allow_decision()),
            r#"{"speed":{"type":"Property","value":1}}"#,
        ),
        &Seen::default(),
    )
    .await;

    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(written.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_entity_of_a_query_answer_stored_in_a_scope_libra_cannot_read_is_withheld() {
    for path in [
        "/ngsi-ld/v1/entities?type=Vehicle",
        "/ngsi-ld/v1/temporal/entities?type=Vehicle&timerel=after&timeAt=2020-01-01T00:00:00Z",
    ] {
        let seen = Seen::default();
        let answer = json!([
            { "id": "urn:ngsi-ld:Vehicle:unreadable", "type": "Vehicle", "scope": "Secret/Vault" },
            { "id": "urn:ngsi-ld:Vehicle:dotted", "type": "Vehicle", "scope": ["/Madrid/A.B"] },
            { "id": "urn:ngsi-ld:Vehicle:mixed", "type": "Vehicle", "scope": ["/Madrid/A", "Madrid/B", "/Madrid/C.D"] }
        ]);

        let response = run_replying(
            "http://127.0.0.1:1",
            request(Method::GET, path, Some(allow_decision()), ""),
            &seen,
            Reply::json(&answer),
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(
            body_json(response).await,
            json!([{ "id": "urn:ngsi-ld:Vehicle:mixed", "type": "Vehicle", "scope": ["/Madrid/A"] }]),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_registration_stored_in_a_scope_libra_cannot_read_is_answered_as_absent() {
    for stored in UNREADABLE_STORED {
        let server = broker(scoped_registration("urn:r:1", Some(json!(stored)))).await;

        for (method, body) in [(Method::PATCH, r#"{"endpoint":"http://elsewhere.test"}"#), (Method::DELETE, "")] {
            let seen = Seen::default();

            let response = run(
                &server.uri(),
                request(method.clone(), "/ngsi-ld/v1/csourceRegistrations/urn:r:1", Some(allow_decision()), body),
                &seen,
            )
            .await;

            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} of a registration stored in {stored}");
            let answer = body_json(response).await.to_string();
            assert!(
                !answer.contains("Secret"),
                "{method}: a withheld registration is answered as an absent one: {answer}"
            );
            assert_eq!(seen.uri(), None, "{method} of a registration stored in {stored}");
        }
    }
}
