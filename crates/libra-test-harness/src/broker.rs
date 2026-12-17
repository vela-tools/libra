//! Entities, put into the broker directly.
//!
//! Seeding goes around the proxy on purpose. A test about reading is about what the policy allows
//! to be read, and it should not first have to satisfy a policy about writing, nor should a
//! failure to write be reported as a failure to read.

use crate::{stack::Endpoints, tenant_creation};
use reqwest::blocking::Client;
use serde_json::Value;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The `@context` an entity seeded straight into the broker names: the NGSI-LD core context, at the
/// address NGSI-LD v1.9.1 gives it (clause 4.4), so that every broker reads a seed the same way.
///
/// The unversioned address, `…/ngsi-ld-core-context.jsonld`, serves the core context of NGSI-LD 1.3,
/// which has no `scope` and maps `name` into the core vocabulary. Scorpio, Orion-LD and Andromeda
/// read it as their own core context. Stellio applies the 1.3 document it serves, so a seed naming
/// it gets a different `name` there, and a `scope` Stellio refuses. A request sent through the
/// proxy keeps the unversioned address, which is the core context Libra itself holds.
pub const SEED_CONTEXT: &str = "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld";

/// Distinguishes two identifiers minted in the same clock tick, which the suite does whenever two
/// tests seed at once and the platform's clock is coarser than a nanosecond.
static MINTED: AtomicU64 = AtomicU64::new(0);

/// An entity identifier nothing else in the suite will use.
///
/// The broker outlives a single run, so a fixed identifier would make the second run fail on the
/// first run's leftovers.
///
/// # Panics
///
/// Panics if the system clock is before the Unix epoch, which no machine a suite runs on is.
#[must_use]
pub fn unique_id(kind: &str) -> String {
    format!("urn:ngsi-ld:{kind}:{}", unique_suffix())
}

/// A suffix nothing else in the suite has minted: the time, and a sequence for two minted in the
/// same tick.
///
/// # Panics
///
/// Panics if the system clock is before the Unix epoch, which no machine a suite runs on is.
pub(crate) fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock should be after the epoch")
        .as_nanos();
    let sequence = MINTED.fetch_add(1, Ordering::Relaxed);

    format!("{nanos}-{sequence}")
}

/// How many times a seed is sent before a server error is taken as the broker's answer.
const SEED_ATTEMPTS: u32 = 3;

/// Creates an entity in the broker, in the named tenant or in none.
///
/// A server error is retried. Stellio answers 500 when two writes into one tenant deadlock in its
/// database, which tests seeding in parallel cause, and a seed is the test's setup, not what it
/// tests.
///
/// # Panics
///
/// Panics unless the broker accepts it, because every assertion that follows would otherwise be
/// about an entity that is not there.
pub fn create(stack: &Endpoints, tenant: Option<&str>, entity: &Value) {
    let send = || {
        let mut request = Client::new()
            .post(stack.broker_endpoint("/ngsi-ld/v1/entities"))
            .header("Content-Type", "application/ld+json")
            .body(entity.to_string());
        if let Some(tenant) = tenant {
            request = request.header("NGSILD-Tenant", tenant);
        }
        tenant_creation::write_into(tenant, || request.send().expect("the broker should answer"))
    };

    let mut response = send();
    for attempt in 1..SEED_ATTEMPTS {
        if !response.status().is_server_error() {
            break;
        }
        thread::sleep(Duration::from_millis(100 * u64::from(attempt)));
        response = send();
    }
    let status = response.status();

    assert!(
        status.is_success(),
        "the broker refused the seed entity: {status} {}",
        response.text().unwrap_or_default()
    );
}
