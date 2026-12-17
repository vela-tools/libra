//! Which entity types a registration registers.

use crate::{
    error::Unreadable,
    registration::{ENTITIES_MEMBER, INFORMATION_MEMBER, objects, unique},
};
use jstrict::{Object, Value};
use libra_jsonld_term_expansion::{name::Term, resolved::ResolvedContext, type_member::type_member};

/// The refusal for an `EntityInfo` that asserts its types in more than one member.
const REPEATED_TYPE: Unreadable = Unreadable {
    reason: "an EntityInfo asserts its type in more than one member",
};

/// The entity types a registration registers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coverage {
    /// Entities of these types, and of no other, as authored.
    Types(Vec<Term>),
    /// Entities of every type: some `RegistrationInfo` names no `entities`, so it registers its
    /// attributes for whatever entity has them (NGSI-LD 5.2.10).
    Every,
}

/// The entity types a registration, or an update fragment carrying `information`, registers.
///
/// Every `EntityInfo` of every `RegistrationInfo` contributes its type (NGSI-LD 5.2.8), which
/// NGSI-LD allows to be one name or several. One `RegistrationInfo` without `entities` makes the
/// coverage [`Coverage::Every`].
///
/// An `EntityInfo`'s type is read from whichever of its members asserts the JSON-LD `@type` under
/// `context`, the context the registration is written in: `type` under the core context, `@type`
/// itself (NGSI-LD v1.9.1 clause 4.4), or an alias the caller's context defines. The broker
/// registers every one of them.
///
/// # Errors
///
/// Returns [`Unreadable`] when `information` is absent, empty or not a list of objects, when an
/// `entities` member is empty or not a list of objects, when an `EntityInfo` has no type, asserts
/// it in more than one member, or gives one that is neither a string nor a non-empty list of
/// strings, and when any of the members it reads is named twice.
pub fn entity_types(registration: &Object, context: &ResolvedContext) -> Result<Coverage, Unreadable> {
    let information = objects(
        unique(registration, INFORMATION_MEMBER)?,
        "its information is not a list of RegistrationInfo objects",
    )?
    .ok_or(Unreadable {
        reason: "it carries no information",
    })?;

    let mut types = Vec::new();

    for info in information {
        let Some(entities) = objects(unique(info, ENTITIES_MEMBER)?, "its entities are not a list of EntityInfo objects")? else {
            return Ok(Coverage::Every);
        };

        for entity in entities {
            types.extend(types_of(entity, context)?);
        }
    }

    Ok(Coverage::Types(types))
}

/// The types one `EntityInfo` names.
fn types_of(entity: &Object, context: &ResolvedContext) -> Result<Vec<Term>, Unreadable> {
    let unreadable = Unreadable {
        reason: "an EntityInfo type is not an entity type name or a list of them",
    };

    match type_member(entity, context).map_err(|_| REPEATED_TYPE)? {
        Some(Value::String(name)) => Ok(vec![Term::new(name.as_str())]),
        Some(Value::Array(names)) if !names.is_empty() => names.iter().map(|name| name.as_str().map(Term::new).ok_or(unreadable)).collect(),
        None | Some(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => Err(unreadable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::json;
    use pretty_assertions::assert_eq;

    /// The core context's keyword aliases, which every request's context carries.
    fn context() -> ResolvedContext {
        ResolvedContext::from_json(r#"{"@vocab": "https://example.test/", "id": "@id", "type": "@type"}"#).expect("the test context should process")
    }

    fn coverage(registration: &Value) -> Result<Coverage, Unreadable> {
        entity_types(registration.as_object().expect("the test registration is an object"), &context())
    }

    fn types(names: &[&str]) -> Coverage {
        Coverage::Types(names.iter().map(|name| Term::new(*name)).collect())
    }

    #[test]
    fn the_types_of_the_entity_selectors_are_the_coverage() {
        assert_eq!(
            coverage(&json!({ "information": [{ "entities": [{ "type": "Vehicle" }] }] })),
            Ok(types(&["Vehicle"]))
        );
    }

    #[test]
    fn several_infos_and_several_types_are_one_union() {
        let registration = json!({ "information": [
            { "entities": [{ "type": "Vehicle" }, { "type": ["Building", "Sensor"], "idPattern": ".*" }] },
            { "entities": [{ "type": "Garage" }], "propertyNames": ["name"] }
        ] });

        assert_eq!(coverage(&registration), Ok(types(&["Vehicle", "Building", "Sensor", "Garage"])));
    }

    #[test]
    fn an_info_compacted_out_of_its_array_is_read_as_one() {
        assert_eq!(
            coverage(&json!({ "information": { "entities": { "type": "Vehicle" } } })),
            Ok(types(&["Vehicle"]))
        );
    }

    #[test]
    fn an_info_without_entities_registers_every_type() {
        let registration = json!({ "information": [
            { "entities": [{ "type": "Vehicle" }] },
            { "propertyNames": ["speed"] }
        ] });

        assert_eq!(coverage(&registration), Ok(Coverage::Every));
    }

    #[test]
    fn a_registration_whose_types_cannot_be_read_is_unreadable() {
        for registration in [
            json!({ "information": [{ "entities": [{ "type": 7 }] }] }),
            json!({ "information": [{ "entities": [{ "id": "urn:e:1" }] }] }),
            json!({ "information": [{ "entities": [{ "type": [] }] }] }),
            json!({ "information": [{ "entities": [{ "type": ["Vehicle", 1] }] }] }),
            json!({ "information": [{ "entities": [] }] }),
            json!({ "information": [] }),
            json!({ "information": "Vehicle" }),
            json!({ "endpoint": "http://source.test" }),
            json!({ "information": [{ "entities": [{ "type": "Vehicle", "type": "Building" }] }] }),
            json!({ "information": [{ "entities": [{ "type": "Vehicle" }], "entities": [{ "type": "Building" }] }] }),
            json!({ "information": [], "information": [{ "entities": [{ "type": "Vehicle" }] }] }),
            json!({ "information": [{ "entities": [{ "type": "Vehicle", "@type": "Building" }] }] }),
        ] {
            assert!(coverage(&registration).is_err(), "{registration}");
        }
    }

    #[test]
    fn an_entity_info_typed_under_the_type_keyword_registers_that_type() {
        // NGSI-LD v1.9.1 clause 4.4: a request may use `@type` in place of `type`.
        assert_eq!(
            coverage(&json!({ "information": [{ "entities": [{ "@type": "Vault" }] }] })),
            Ok(types(&["Vault"]))
        );
    }

    #[test]
    fn an_entity_info_typed_under_a_callers_alias_registers_that_type() {
        let context = ResolvedContext::from_json(r#"{"type": "@type", "kind": "@type"}"#).expect("the test context should process");
        let registration = json!({ "information": [{ "entities": [{ "kind": "Vault" }] }] });

        assert_eq!(
            entity_types(registration.as_object().expect("the test registration is an object"), &context),
            Ok(types(&["Vault"]))
        );
    }

    #[test]
    fn an_entity_info_asserting_its_type_twice_is_refused_as_such() {
        let registration = json!({ "information": [{ "entities": [{ "type": "Vehicle", "@type": "Vault" }] }] });

        assert_eq!(coverage(&registration), Err(REPEATED_TYPE));
    }
}
