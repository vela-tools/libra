//! What a broker under test lacks, or does otherwise than NGSI-LD v1.9.1 says, where several tests
//! depend on it. Each is recorded in the support matrix in the same words wherever it applies.

use libra_test_harness::stack::{BrokerKind, Endpoints};

/// Whether the broker keeps no scopes, recording so when it does. Orion-LD 1.14.0 accepts an
/// entity's `scope` and drops it, and refuses `scopeQ`: 400 on a query, 501 on a subscription.
///
/// Libra narrows a request under a scope restriction with `scopeQ`, and judges a request naming one
/// entity by the scope the broker holds for it. Behind Orion-LD the broker refuses the first, and
/// the second finds no scope, so a scope restriction reaches nothing, not even what it allows. A
/// test that gets `true` checks the refusal its request gets, and stops.
pub fn keeps_no_scopes(stack: &Endpoints) -> bool {
    let lacking = stack.kind == BrokerKind::OrionLd;
    if lacking {
        stack.unsupported("keeps no scopes: `scope` is dropped and `scopeQ` refused");
    }
    lacking
}

/// Whether the broker refuses an entity of several types (NGSI-LD v1.9.1 clause 4.17), recording
/// that the test cannot check Libra against it. Orion-LD 1.14.0 answers a type array with 400 Not a
/// JSON String. A test that gets `true` has no entity to seed, and stops.
pub fn refuses_several_types(stack: &Endpoints) -> bool {
    let lacking = stack.kind == BrokerKind::OrionLd;
    if lacking {
        stack.untested("refuses an entity of several types: 1.14.0 answers a type array with 400 Not a JSON String");
    }
    lacking
}

/// Whether the broker has no API for the `@context`s it hosts (NGSI-LD v1.9.1 clauses 6.29 and
/// 6.30), recording so when it has none. Stellio 2.40.0 answers `/jsonldContexts` with 404, as a path
/// it does not serve.
pub fn has_no_context_api(stack: &Endpoints) -> bool {
    let lacking = stack.kind == BrokerKind::Stellio;
    if lacking {
        stack.unsupported("no `@context` API: `/jsonldContexts` answers 404");
    }
    lacking
}
