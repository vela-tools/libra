//! Which members of an NGSI-LD document are attributes and which are its shape.
//!
//! This distinction decides whether a policy that names `location` does anything. Exempting a list
//! of "core attributes" (`id`, `type`, `@context`, but also `location`, `createdAt`, `modifiedAt`,
//! `observationSpace`, `operationSpace`, `instanceId`) from the policy would let a policy written
//! to hide a device's position load cleanly, report itself as in force, and do nothing at all.
//!
//! The correct line is narrower. `id`, `type` and `@context` are not attributes: they are how a
//! document says what it is, and removing them produces something no client can read. Everything
//! else, `location` included, is an attribute, and a policy that names one means it.
//!
//! The same line runs through an attribute's own members. NGSI-LD gives an attribute a fixed set of
//! members that describe it: its value, its `type`, which instance it is, and when and how its value
//! was observed. Every other member is a sub-attribute, a Property or Relationship of the attribute,
//! and a sub-attribute is an attribute like any other. A policy that names `location` means the
//! `location` inside `speed` too.

use libra_ngsi_ld_entity_document::linked::{LINKED_MEMBERS, VALUE_MEMBERS};

/// The members that are document structure rather than data.
///
/// Deliberately three. Adding a fourth is adding a name no policy can ever restrict, so it needs a
/// reason that is about the shape of the document and not about how useful the value is.
pub const STRUCTURAL_MEMBERS: [&str; 3] = ["id", "type", "@context"];

/// Whether `member` is document structure rather than an attribute.
#[must_use]
pub fn is_structural(member: &str) -> bool {
    STRUCTURAL_MEMBERS.contains(&member)
}

/// The members NGSI-LD defines for an attribute instance besides its value and its linked
/// entities: which instance it is, how its value reads, and when it was observed, written, deleted
/// or expires (NGSI-LD clauses 4.5.2.2, 4.5.3.2, 4.15 and 4.22).
const ATTRIBUTE_METADATA: [&str; 11] = [
    "datasetId",
    "instanceId",
    "lang",
    "objectType",
    "unitCode",
    "valueType",
    "observedAt",
    "createdAt",
    "modifiedAt",
    "deletedAt",
    "expiresAt",
];

/// Whether `member` of an attribute instance describes the attribute rather than naming a
/// sub-attribute of it.
///
/// A member that describes the attribute goes where the attribute goes. Every other member is a
/// sub-attribute, which a restriction judges by its name.
#[must_use]
pub fn describes_attribute(member: &str) -> bool {
    is_structural(member) || VALUE_MEMBERS.contains(&member) || LINKED_MEMBERS.contains(&member) || ATTRIBUTE_METADATA.contains(&member)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_members_that_say_what_a_document_is_are_structural() {
        assert!(is_structural("id"));
        assert!(is_structural("type"));
        assert!(is_structural("@context"));
    }

    #[test]
    fn location_is_an_attribute_and_a_policy_may_hide_it() {
        // `location` is an attribute like any other, so a geo-privacy policy that names it takes effect.
        assert!(!is_structural("location"));
    }

    #[test]
    fn the_system_timestamps_are_attributes_too() {
        // `createdAt` and `modifiedAt` say when a reading was taken, which is exactly what a
        // policy limiting temporal detail is trying to withhold.
        assert!(!is_structural("createdAt"));
        assert!(!is_structural("modifiedAt"));
        assert!(!is_structural("observedAt"));
        assert!(!is_structural("observationSpace"));
        assert!(!is_structural("operationSpace"));
        assert!(!is_structural("instanceId"));
        assert!(!is_structural("scope"));
    }

    #[test]
    fn an_attribute_is_described_by_its_value_its_type_and_its_metadata() {
        for member in [
            "type",
            "value",
            "object",
            "languageMap",
            "entity",
            "datasetId",
            "observedAt",
            "unitCode",
            "modifiedAt",
            "lang",
        ] {
            assert!(describes_attribute(member), "{member}");
        }
    }

    #[test]
    fn every_other_member_of_an_attribute_is_a_sub_attribute() {
        // `location` inside `speed` is a Property of `speed`, and a policy that hides `location`
        // means it there too.
        for member in ["location", "accuracy", "providedBy", "scope", "values", "max"] {
            assert!(!describes_attribute(member), "{member}");
        }
    }
}
