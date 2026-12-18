//! What a caller is shown of the tenant's context source registrations, beyond a registration read.
//!
//! A registration's `contextSourceInfo` (NGSI-LD clause 5.2.9) holds the key-value pairs the broker
//! sends to the source on every request it forwards there (clause 4.3.6.5), which is where a source's
//! credentials go. Allowing registration reads is much weaker than allowing writes, and a reader who
//! could not have written a registration is not shown what one carries for its source.
//!
//! A broker also names registrations in the answers to other requests. When a source it forwarded
//! a retrieval to fails, or its cached answer is used, it says so in an `NGSILD-Warning` header
//! (clause 6.3.17), which names the registration and sometimes the source's address. A read of an
//! allowed entity can therefore name a registration the caller may not read, so the warnings reach
//! only a caller who could read any registration of the tenant whole.

use crate::decision::Decision;

/// What a registration read may show of each registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistrationDisclosure {
    /// The caller may also write registrations, and sees them whole.
    Whole,
    /// The caller may not write registrations, and sees them without `contextSourceInfo`.
    WithoutSourceInfo,
}

/// Whether the broker's `NGSILD-Warning` headers reach the caller, whatever the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningDisclosure {
    /// The caller could read any registration of the tenant, with nothing hidden.
    Shown,
    /// A registration a warning names may be one the caller may not read.
    Withheld,
}

impl WarningDisclosure {
    /// The disclosure that follows from how a read of one registration by its identifier is decided
    /// for the caller.
    ///
    /// Shown only when that read is allowed under no restriction that hides a registration: an entity
    /// type, a scope or an attribute restriction. A warning names one registration, and judging which
    /// would take a read of each, so a restriction that hides any of them withholds them all.
    #[must_use]
    pub const fn for_registration_read(decision: &Decision) -> Self {
        if !decision.is_deny() && decision.entity_type.is_none() && decision.scope.is_none() && decision.attribute.is_none() {
            Self::Shown
        } else {
            Self::Withheld
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libra_jsonld_term_expansion::{
        name::{ExpandedIri, Term},
        resolved::ResolvedContext,
    };
    use libra_policy_model::{
        attribute::{AttributeAction, CompiledAttributeRestriction},
        effect::Effect,
        entity_type::TypeRestriction,
        member_on_write::MemberOnWrite,
        policy::PolicyId,
        scope::{ScopePattern, ScopeRestriction},
    };
    use pretty_assertions::assert_eq;
    use std::sync::Arc;

    fn allowed() -> Decision {
        Decision {
            effect: Effect::Allow,
            matched: None,
            scope: None,
            entity_type: None,
            time: None,
            attribute: None,
            aggregation: None,
        }
    }

    #[test]
    fn warnings_reach_only_a_caller_who_may_read_every_registration() {
        let vocabulary = ResolvedContext::from_json(r#"{ "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/" }"#).unwrap();
        let vehicles = TypeRestriction {
            allowed: vec![Term::new("Vehicle")],
            type_on_write: MemberOnWrite::Optional,
        }
        .compile(&PolicyId::new("test").unwrap(), &vocabulary)
        .unwrap();
        let madrid = ScopeRestriction {
            allowed: vec![ScopePattern::new("/Madrid/#").unwrap()],
            scope_on_write: MemberOnWrite::Optional,
        };
        let without_pin = CompiledAttributeRestriction::new(
            AttributeAction::Omit,
            vec![ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/pin")],
        );

        assert_eq!(WarningDisclosure::for_registration_read(&allowed()), WarningDisclosure::Shown);
        assert_eq!(WarningDisclosure::for_registration_read(&Decision::deny(None)), WarningDisclosure::Withheld);
        assert_eq!(
            WarningDisclosure::for_registration_read(&Decision {
                entity_type: Some(Arc::new(vehicles)),
                ..allowed()
            }),
            WarningDisclosure::Withheld
        );
        assert_eq!(
            WarningDisclosure::for_registration_read(&Decision {
                scope: Some(Arc::new(madrid)),
                ..allowed()
            }),
            WarningDisclosure::Withheld
        );
        assert_eq!(
            WarningDisclosure::for_registration_read(&Decision {
                attribute: Some(Arc::new(without_pin)),
                ..allowed()
            }),
            WarningDisclosure::Withheld
        );
    }
}
