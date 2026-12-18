//! Where the broker under test is, which broker it is, and whether there is one.
//!
//! The suite needs a context broker. It is named by environment variable so an ordinary
//! `cargo test` does not need one. The identity provider is the suite's own (see
//! [`crate::identity`]), so nothing else needs to be running.
//!
//! A broker that is named but unreachable is a failure, not a skip. The skip exists so a developer
//! without Docker can still run the rest of the workspace, not so a broken service can produce a
//! green run.
//!
//! One run of the suite is against one broker. Running it against several brokers at once is
//! several runs, each naming its own, so a failure is always a failure against a named broker.
//!
//! The stack also carries what the test running on it found the broker to do, for the support
//! matrix (see [`crate::support`]), and writes it to the run's report when the test ends.

use crate::{
    broker::unique_suffix,
    support::{self, Report, Status},
};
use std::{env, thread};
use url::Url;

/// The variable that holds the broker's address.
const BROKER: &str = "LIBRA_INTEGRATION_BROKER";

/// The variable that says which broker that address is.
const KIND: &str = "LIBRA_INTEGRATION_BROKER_KIND";

/// The variable that says which version of that broker it is, for the support matrix. A status is
/// tied to the version it was observed on, so the matrix names it; the stack pins it by digest.
const VERSION: &str = "LIBRA_INTEGRATION_BROKER_VERSION";

/// The brokers the suite runs against, each from its stack in `tests/brokers`.
///
/// The brokers differ where the specification leaves them room, and in where they depart from it.
/// A test whose expectation depends on the broker matches on this and names each broker's answer,
/// so a difference is written down where it is relied on rather than skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerKind {
    Scorpio,
    Stellio,
    OrionLd,
    Andromeda,
}

impl BrokerKind {
    /// Every broker, in the order the documentation lists them.
    pub const ALL: [Self; 4] = [Self::Scorpio, Self::Stellio, Self::OrionLd, Self::Andromeda];

    /// The name the environment, the CI matrix and the stack's file in `tests/brokers` use.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Scorpio => "scorpio",
            Self::Stellio => "stellio",
            Self::OrionLd => "orion-ld",
            Self::Andromeda => "andromeda",
        }
    }

    /// The broker of that name, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// The broker's name as its project writes it.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Scorpio => "Scorpio",
            Self::Stellio => "Stellio",
            Self::OrionLd => "Orion-LD",
            Self::Andromeda => "Andromeda",
        }
    }

    /// Whether the broker creates a tenant on the first write into it, as the specification allows.
    /// Stellio does not: it serves only the tenants it was started with.
    #[must_use]
    pub const fn creates_tenants(self) -> bool {
        !matches!(self, Self::Stellio)
    }
}

/// The services the suite runs against.
pub struct Endpoints {
    /// The NGSI-LD context broker the proxy fronts.
    pub broker: Url,
    /// Which broker that is.
    pub kind: BrokerKind,
    /// The broker's version, as its stack pins it, for the support matrix. Empty when the run did
    /// not name one.
    version: String,
    /// What the test running on this stack has found, written to the run's report when the stack
    /// is dropped. `None` until [`Endpoints::reporting`] names the test.
    report: Option<Report>,
}

impl Endpoints {
    /// Reads the broker from the environment, or reports that there is no stack.
    ///
    /// # Panics
    ///
    /// Panics when the broker's address is set and is not a URL, or when it is set and the kind
    /// does not name one of [`BrokerKind::ALL`]. Skipping on either would turn the suite green
    /// while it ran nothing, and guessing the kind would hold one broker to another's answers.
    #[must_use]
    pub fn from_environment() -> Option<Self> {
        let broker = named(BROKER)?;
        let kind = env::var(KIND).unwrap_or_default();
        let kind = BrokerKind::from_name(kind.trim()).unwrap_or_else(|| {
            let names: Vec<&str> = BrokerKind::ALL.into_iter().map(BrokerKind::name).collect();
            panic!("{KIND} must say which broker {BROKER} is, one of {}: it is {kind:?}", names.join(", "))
        });
        let version = env::var(VERSION).unwrap_or_default().trim().to_owned();

        Some(Self {
            broker,
            kind,
            version,
            report: None,
        })
    }

    /// The same stack, reporting for the test `marker` is declared in, under `group`.
    /// `require_stack!` calls it; a test does not.
    #[must_use]
    pub fn reporting<F>(mut self, group: &'static str, marker: &F) -> Self {
        self.report = Some(Report::new(group, support::test_path(marker)));
        self
    }

    /// Records that the broker departs from the specification here and that Libra makes up for it,
    /// so a caller gets what the specification says. `quirk` says what the broker does.
    pub fn worked_around(&self, quirk: &str) {
        self.note(Status::WorkedAround, quirk);
    }

    /// Records that the broker departs from the specification here in a way a caller sees.
    /// `departure` says how.
    pub fn deviates(&self, departure: &str) {
        self.note(Status::Deviates, departure);
    }

    /// Records that the broker lacks what the test exercises. The test still checks what Libra does
    /// with the broker's refusal. `missing` says what the broker lacks.
    pub fn unsupported(&self, missing: &str) {
        self.note(Status::Unsupported, missing);
    }

    /// Records that the test cannot check Libra against this broker, and why. The test returns
    /// next, so a call can be its return value:
    ///
    /// ```ignore
    /// return stack.untested("the broker refuses the seed entity");
    /// ```
    pub fn untested(&self, reason: &str) {
        self.note(Status::Untested, reason);
    }

    fn note(&self, status: Status, reason: &str) {
        if let Some(report) = &self.report {
            report.note(status, reason);
        }
    }

    /// An address on the broker, from an absolute path with its query, such as
    /// `/ngsi-ld/v1/entities?type=Vehicle`.
    ///
    /// # Panics
    ///
    /// Panics if `path_and_query` does not make a URL, which is a mistake in the test.
    #[must_use]
    pub fn broker_endpoint(&self, path_and_query: &str) -> Url {
        self.broker.join(path_and_query).expect("a path on the broker should make a URL")
    }

    /// A tenant only the calling test writes into, for a test that must not see another test's
    /// entities. `name` is unique to the call: no two tests ask for the same one.
    ///
    /// Where the broker creates a tenant on its first write, the tenant is new on every run, so an
    /// earlier run's entities are not in it either. Stellio creates none, so there the tenant is
    /// `name` itself, which its stack declares; a run against Stellio starts from a fresh stack.
    ///
    /// The name holds only the characters Libra allows in a tenant (`A-Z a-z 0-9 - . _ ~`), and
    /// stays within the 52 characters Orion-LD allows one.
    #[must_use]
    pub fn own_tenant(&self, name: &str) -> String {
        if self.kind.creates_tenants() {
            format!("{name}-{}", unique_suffix())
        } else {
            name.to_owned()
        }
    }
}

/// A non-empty environment variable that is a URL, or nothing.
///
/// # Panics
///
/// Panics if the variable is set and is not a URL.
fn named(variable: &str) -> Option<Url> {
    env::var(variable)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(|value| Url::parse(&value).unwrap_or_else(|error| panic!("{variable} must be a URL: {error}")))
}

impl Drop for Endpoints {
    /// Writes the test's status to the run's report. A test whose stack is dropped while it panics
    /// is failing.
    fn drop(&mut self) {
        let Some(report) = &self.report else {
            return;
        };
        let failed = thread::panicking();
        if let Err(error) = support::write(&report.finish(self.kind, self.version.clone(), failed)) {
            // A second panic while the test unwinds would abort the whole run, so a failing test
            // only says that its status was lost.
            if failed {
                eprintln!("the support report could not be written: {error}");
            } else {
                panic!("the support report could not be written: {error}");
            }
        }
    }
}

/// Binds the test to a running stack, or skips it, and names the group the test belongs to in the
/// support matrix.
///
/// Expands to the [`Endpoints`], so a test body reads as though the stack were always there:
///
/// ```ignore
/// let stack = require_stack!(group::ENTITY_MAPS);
/// ```
#[macro_export]
macro_rules! require_stack {
    ($group:expr) => {
        match $crate::stack::Endpoints::from_environment() {
            Some(endpoints) => {
                // Declared in the test, so its path names the test.
                fn support_marker() {}
                endpoints.reporting($group, &support_marker)
            }
            None => {
                eprintln!("skipping: set LIBRA_INTEGRATION_BROKER and LIBRA_INTEGRATION_BROKER_KIND to run the integration suite");
                return;
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(kind: BrokerKind) -> Endpoints {
        Endpoints {
            broker: Url::parse("http://broker.test:9090").expect("the test address is a URL"),
            kind,
            version: String::new(),
            report: None,
        }
    }

    #[test]
    fn broker_endpoints_are_addressed_by_absolute_path() {
        assert_eq!(
            stack(BrokerKind::Scorpio).broker_endpoint("/ngsi-ld/v1/entities?type=Vehicle").as_str(),
            "http://broker.test:9090/ngsi-ld/v1/entities?type=Vehicle"
        );
    }

    #[test]
    fn every_broker_is_found_by_its_own_name() {
        for kind in BrokerKind::ALL {
            assert_eq!(BrokerKind::from_name(kind.name()), Some(kind));
        }
        assert_eq!(BrokerKind::from_name("orion"), None);
    }

    #[test]
    fn a_broker_that_creates_tenants_gets_a_new_one_on_every_call() {
        let stack = stack(BrokerKind::Scorpio);
        let first = stack.own_tenant("sub-attr");

        assert_ne!(first, stack.own_tenant("sub-attr"));
        assert!(first.contains("sub-attr"), "{first} should say whose tenant it is");
        assert!(
            first.chars().all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c)),
            "{first} holds a character Libra refuses in a tenant"
        );
    }

    #[test]
    fn the_longest_name_a_test_asks_for_makes_a_tenant_orion_ld_accepts() {
        let tenant = stack(BrokerKind::OrionLd).own_tenant("join-simplified-flat");

        assert!(tenant.len() <= 52, "{tenant} is {} characters long", tenant.len());
    }

    #[test]
    fn stellio_gets_the_declared_tenant_of_that_name() {
        assert_eq!(stack(BrokerKind::Stellio).own_tenant("sub-attr"), "sub-attr");
    }
}
