//! The member of a JSON-LD object that says which types the object has.
//!
//! A JSON-LD processor reads an object's types from the `@type` keyword under whatever name the
//! context gives it. The NGSI-LD core context aliases `type` to it, NGSI-LD v1.9.1 clause 4.4 lets
//! a request write `@type` instead, and a caller's own context may alias the keyword under a name
//! of its choosing. Every one of these names reaches the broker as the type, so the type is read
//! from whichever member the context makes the keyword, never from a fixed member name.
//!
//! An object may assert its types in one member only. JSON-LD 1.1 expansion merges the values of
//! `@type` and its aliases where a JSON-LD 1.0 processor fails on the collision, and a member
//! named twice is one the broker may read either occurrence of. A reader handed two cannot know
//! which types the broker will apply, so it is told there are several rather than given one.

use crate::{name::Term, resolved::ResolvedContext};
use jstrict::{Object, Value, object::Key};
use thiserror::Error;

/// An object asserts its types in more than one member.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the object asserts its types in more than one member")]
pub struct RepeatedTypeMember;

/// The one member of `object` that asserts its types under `context`, if it has one.
///
/// # Errors
///
/// Returns [`RepeatedTypeMember`] when more than one member does.
pub fn type_member<'object>(object: &'object Object, context: &ResolvedContext) -> Result<Option<&'object Value>, RepeatedTypeMember> {
    at_most_one(object.iter().filter(|entry| asserts_type(&entry.key, context)).map(|entry| &entry.value))
}

/// The one member of `object` that asserts its types under `context`, for editing in place.
///
/// # Errors
///
/// Returns [`RepeatedTypeMember`] when more than one member does.
pub fn type_member_mut<'object>(object: &'object mut Object, context: &ResolvedContext) -> Result<Option<&'object mut Value>, RepeatedTypeMember> {
    at_most_one(object.iter_mut().filter(|(key, _)| asserts_type(key, context)).map(|(_, value)| value))
}

/// Whether the member named `key` asserts its object's types.
fn asserts_type(key: &Key, context: &ResolvedContext) -> bool {
    context.asserts_type(&Term::new(key.as_str()))
}

/// The only member `members` yields, or none.
fn at_most_one<M>(mut members: impl Iterator<Item = M>) -> Result<Option<M>, RepeatedTypeMember> {
    let first = members.next();

    match members.next() {
        Some(_) => Err(RepeatedTypeMember),
        None => Ok(first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::json;
    use pretty_assertions::assert_eq;

    /// The core context's two keyword aliases, and a vocabulary for every other name.
    fn core() -> ResolvedContext {
        ResolvedContext::from_json(r#"{"@vocab": "https://example.test/", "id": "@id", "type": "@type"}"#).expect("the test context should process")
    }

    fn object(value: Value) -> Object {
        value.into_object().expect("the test value is an object")
    }

    #[test]
    fn the_core_alias_of_the_keyword_is_the_type_member() {
        let entity = object(json!({ "id": "urn:e:1", "type": "Vehicle", "speed": 1 }));

        assert_eq!(type_member(&entity, &core()), Ok(Some(&json!("Vehicle"))));
    }

    #[test]
    fn the_keyword_itself_is_the_type_member() {
        // NGSI-LD v1.9.1 clause 4.4: `@type` may be used in requests in place of `type`.
        let entity = object(json!({ "id": "urn:e:1", "@type": "Vault" }));

        assert_eq!(type_member(&entity, &core()), Ok(Some(&json!("Vault"))));
    }

    #[test]
    fn a_callers_alias_of_the_keyword_is_the_type_member() {
        let context =
            ResolvedContext::from_json(r#"{"@vocab": "https://example.test/", "type": "@type", "kind": "@type"}"#).expect("the test context should process");
        let entity = object(json!({ "id": "urn:e:1", "kind": "Vault" }));

        assert_eq!(type_member(&entity, &context), Ok(Some(&json!("Vault"))));
    }

    #[test]
    fn an_object_asserting_no_type_has_no_type_member() {
        let entity = object(json!({ "id": "urn:e:1", "speed": { "type": "Property", "value": 1 } }));

        assert_eq!(type_member(&entity, &core()), Ok(None));
    }

    #[test]
    fn a_name_the_context_does_not_alias_to_the_keyword_is_not_the_type_member() {
        // Without the core alias, `type` is an ordinary term under the vocabulary.
        let context = ResolvedContext::from_json(r#"{"@vocab": "https://example.test/"}"#).expect("the test context should process");
        let entity = object(json!({ "type": "Vehicle" }));

        assert_eq!(type_member(&entity, &context), Ok(None));
    }

    #[test]
    fn types_asserted_in_two_members_are_refused_whichever_names_they_use() {
        let context = ResolvedContext::from_json(r#"{"type": "@type", "kind": "@type"}"#).expect("the test context should process");

        for entity in [
            json!({ "type": "Vehicle", "@type": "Vault" }),
            json!({ "@type": "Vehicle", "kind": "Vault" }),
            json!({ "type": "Vehicle", "kind": "Vault" }),
            json!({ "type": "Vehicle", "type": "Vault" }),
        ] {
            assert_eq!(type_member(&object(entity.clone()), &context), Err(RepeatedTypeMember), "{entity}");
            assert_eq!(type_member_mut(&mut object(entity.clone()), &context), Err(RepeatedTypeMember), "{entity}");
        }
    }

    #[test]
    fn the_type_member_is_edited_where_it_stands() {
        let mut selector = object(json!({ "idPattern": "urn:.*", "@type": "Vault" }));

        if let Ok(Some(slot)) = type_member_mut(&mut selector, &core()) {
            *slot = json!("Vehicle");
        }

        assert_eq!(Value::Object(selector), json!({ "idPattern": "urn:.*", "@type": "Vehicle" }));
    }
}
