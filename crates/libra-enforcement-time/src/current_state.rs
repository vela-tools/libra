//! Removing from a current-state entity every attribute instance outside the allowed window.
//!
//! Under `current-state = "values-in-window"` a current-state read is answered, and what the
//! answer holds is bounded instead of the request. An attribute instance is dated by its
//! `observedAt` (NGSI-LD 4.8), the instant the value was observed, or by its `modifiedAt` when it
//! has none, the instant the value was last written. An instance with neither cannot be shown to be
//! inside the window, and is removed with the ones that are outside it. An attribute left with no
//! instance is removed whole.
//!
//! A sub-attribute, a Property or Relationship of an attribute (NGSI-LD 4.5.2.2 and 4.5.3.2), is an
//! attribute instance with a value and a date of its own, and is dated the same way at every level.
//! A current observation can carry an old one: a sub-attribute dated outside the window is removed
//! from an instance kept inside it. The members NGSI-LD defines for an instance (its `type`, its
//! value, its linked entities and its metadata) are not sub-attributes and are not dated, and a
//! value is never walked.
//!
//! A temporal answer is held to the window the same way, one level down. Its instances are the ones
//! the broker selected inside the narrowed window, so they are not dated again, but what each one
//! carries is: every sub-attribute of every instance is dated as above.
//!
//! The system attributes `createdAt` and `modifiedAt` are asked for upstream whenever the caller did
//! not ask for them, because without them an instance with no `observedAt` could not be dated. They
//! are then taken out again at every level they were added at, so the caller gets the
//! representation they asked for.

use crate::window::Window;
use jiff::Timestamp;
use jstrict::{Value, object::Object};
use libra_ngsi_ld_entity_document::linked::{ATTRIBUTE_METADATA, ENTITY_STRUCTURE, LINKED_MEMBERS, MAX_DEPTH, VALUE_MEMBERS};
use libra_ngsi_ld_query::aggregation::AggregationMethod;
use std::mem;
use thiserror::Error;

/// The member that dates an attribute instance by when its value was observed (NGSI-LD 4.8).
const OBSERVED_AT: &str = "observedAt";

/// The system attribute that dates a value by when it was last written (NGSI-LD 4.8).
const MODIFIED_AT: &str = "modifiedAt";

/// The system attributes `options=sysAttrs` adds to entities and attributes.
const SYSTEM_ATTRIBUTES: [&str; 2] = ["createdAt", MODIFIED_AT];

/// The members of an entity that are system members rather than attributes.
const SYSTEM_MEMBERS: [&str; 3] = ["createdAt", MODIFIED_AT, "deletedAt"];

/// The member that says whether an attribute instance is a Property or a Relationship.
const TYPE: &str = "type";

/// The member of an entity that holds its JSON-LD context.
const CONTEXT: &str = "@context";

/// The members that hold an attribute's value and time pairs in the simplified temporal
/// representation (NGSI-LD 4.5.9), one for each kind of attribute.
const VALUE_PAIRS: [&str; 7] = ["values", "objects", "languageMaps", "valueLists", "objectLists", "jsons", "vocabs"];

/// Whether the system attributes in an answer were asked for by Libra rather than by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddedSystemAttributes {
    /// Libra asked for them; they are removed once the instances are dated.
    Strip,
    /// The caller asked for them; they stay.
    Keep,
}

/// An entity nested deeper than [`MAX_DEPTH`] levels, which is not walked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the entity nests deeper than the walk is bounded to")]
pub struct TooDeep;

/// Removes every attribute instance of an entity that lies outside `window`, and returns how many
/// were removed.
///
/// Only the entity's own attributes, and their sub-attributes, are dated. A linked entity nested
/// under a Relationship by an inline join is an entity of its own and is left to be filtered as one.
/// Every occurrence of a repeated attribute is dated on its own, so no occurrence outside the window
/// survives.
///
/// # Errors
///
/// Returns [`TooDeep`] when dating the sub-attributes or stripping the system attributes would
/// recurse past [`MAX_DEPTH`].
pub fn filter_entity(entity: &mut Object, window: Window, added: AddedSystemAttributes) -> Result<usize, TooDeep> {
    let removed = retain_attributes(entity, is_entity_member, window, 0)?;

    match added {
        AddedSystemAttributes::Strip => strip_system_attributes(entity, 0)?,
        AddedSystemAttributes::Keep => {}
    }

    Ok(removed)
}

/// Removes from a temporal entity every sub-attribute of its instances that lies outside `window`,
/// and returns how many sub-attribute instances were removed.
///
/// An attribute of a temporal entity is its list of instances, or one instance (NGSI-LD 4.5.7 and
/// 4.5.8). The instances are left as the broker selected them, and the sub-attributes of each are
/// dated at every level, as [`filter_entity`] dates them. An attribute in the simplified or the
/// aggregated temporal representation holds no instance and is passed over. It is told apart by its
/// shape and not by what the request asked for, because a broker may answer a request for value
/// pairs with instances.
///
/// # Errors
///
/// Returns [`TooDeep`] when dating the sub-attributes or stripping the system attributes would
/// recurse past [`MAX_DEPTH`].
pub fn filter_temporal_entity(entity: &mut Object, window: Window, added: AddedSystemAttributes) -> Result<usize, TooDeep> {
    let mut removed = 0;

    for (member, attribute) in entity.iter_mut() {
        if is_entity_member(member.as_str()) {
            continue;
        }

        let instances = match attribute {
            Value::Array(instances) => instances.iter_mut().filter_map(Value::as_object_mut).collect(),
            Value::Object(instance) => vec![instance],
            Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => Vec::new(),
        };

        for instance in instances.into_iter().filter(|instance| !holds_rows(instance)) {
            removed += retain_attributes(instance, describes_instance, window, 1)?;
        }
    }

    match added {
        AddedSystemAttributes::Strip => strip_system_attributes(entity, 0)?,
        AddedSystemAttributes::Keep => {}
    }

    Ok(removed)
}

/// Whether an attribute of a temporal entity is in the simplified (NGSI-LD 4.5.9) or the aggregated
/// (4.5.19) representation: a `type`, and lists of rows under the members those representations
/// define, each row a value with its instants.
///
/// Such an attribute holds values but no instance, and so no sub-attribute. An instance always
/// carries a value member, which is none of these, and a sub-attribute is an object rather than a
/// row, so neither is mistaken for one.
fn holds_rows(attribute: &Object) -> bool {
    attribute.iter().all(|entry| {
        let member = entry.key.as_str();
        let rows = entry.value.as_array().is_some_and(|rows| rows.iter().all(|row| row.as_array().is_some()));

        member == TYPE || (rows && (VALUE_PAIRS.contains(&member) || member.parse::<AggregationMethod>().is_ok()))
    })
}

/// Whether a member of an entity is one of the entity's own rather than an attribute.
fn is_entity_member(member: &str) -> bool {
    ENTITY_STRUCTURE.contains(&member) || SYSTEM_MEMBERS.contains(&member)
}

/// Whether a member of an attribute instance describes the instance rather than being a
/// sub-attribute of it.
fn describes_instance(member: &str) -> bool {
    member == TYPE || VALUE_MEMBERS.contains(&member) || LINKED_MEMBERS.contains(&member) || ATTRIBUTE_METADATA.contains(&member)
}

/// Keeps the attributes of `object`, an entity or an attribute instance, that hold an instance
/// inside the window, and returns how many instances were removed.
///
/// The members `exempt` names are not attributes, and stay as they are. `depth` is how far `object`
/// lies below the entity.
fn retain_attributes(object: &mut Object, exempt: fn(&str) -> bool, window: Window, depth: usize) -> Result<usize, TooDeep> {
    if depth > MAX_DEPTH {
        return Err(TooDeep);
    }

    let mut removed = 0;

    *object = mem::take(object)
        .into_iter()
        .filter_map(|mut entry| {
            if exempt(entry.key.as_str()) {
                return Some(Ok(entry));
            }

            match retain_instances(&mut entry.value, window, depth) {
                Ok(count) => {
                    removed += count;
                    has_instances(&entry.value).then_some(Ok(entry))
                }
                Err(error) => Some(Err(error)),
            }
        })
        .collect::<Result<_, _>>()?;

    Ok(removed)
}

/// Keeps the instances of one attribute that lie inside the window, and within each the
/// sub-attributes that do, and returns how many instances were removed.
///
/// An attribute is one instance object, or an array of them when it has several `datasetId`s. An
/// instance that is not an object carries no metadata to date it by. `depth` is that of the object
/// the attribute belongs to.
fn retain_instances(attribute: &mut Value, window: Window, depth: usize) -> Result<usize, TooDeep> {
    match attribute {
        Value::Array(instances) => {
            let before = instances.len();
            instances.retain(|instance| instance.as_object().is_some_and(|instance| dated_inside(instance, window)));

            let mut removed = before - instances.len();
            for instance in instances.iter_mut().filter_map(Value::as_object_mut) {
                removed += retain_attributes(instance, describes_instance, window, depth + 1)?;
            }

            Ok(removed)
        }
        Value::Object(instance) => {
            if dated_inside(instance, window) {
                retain_attributes(instance, describes_instance, window, depth + 1)
            } else {
                *attribute = Value::Null;
                Ok(1)
            }
        }
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => {
            *attribute = Value::Null;
            Ok(1)
        }
    }
}

/// Whether an attribute holds any instance after narrowing.
const fn has_instances(attribute: &Value) -> bool {
    match attribute {
        Value::Array(instances) => !instances.is_empty(),
        Value::Object(_) => true,
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => false,
    }
}

/// Whether an instance is dated, by `observedAt` or else `modifiedAt`, inside the window.
///
/// An instance whose date cannot be read is not shown to be inside it, and neither is one that
/// repeats the member it would be dated by: a caller may read either occurrence. A repeated
/// `observedAt` is not passed over for `modifiedAt`, which dates a different event.
fn dated_inside(instance: &Object, window: Window) -> bool {
    let date = instance
        .get_unique(OBSERVED_AT)
        .and_then(|observed| observed.map_or_else(|| instance.get_unique(MODIFIED_AT), |observed| Ok(Some(observed))));

    date.ok()
        .flatten()
        .and_then(Value::as_str)
        .and_then(|text| text.parse::<Timestamp>().ok())
        .is_some_and(|instant| window.contains(instant))
}

/// Removes `createdAt` and `modifiedAt` from an object and from every attribute and sub-attribute
/// nested in it.
///
/// Values are data and are not walked, and neither are linked entities: an inline join's linked
/// entities are filtered, and stripped, as entities of their own. `@context` is not walked either,
/// since a term definition may be named `createdAt`. `scope` is: in a temporal entity it is a list
/// of instances (NGSI-LD 4.5.6), which carry the system attributes too.
fn strip_system_attributes(object: &mut Object, depth: usize) -> Result<(), TooDeep> {
    if depth > MAX_DEPTH {
        return Err(TooDeep);
    }

    // Every occurrence goes: a repeated system attribute is still one the caller did not ask for.
    for name in SYSTEM_ATTRIBUTES {
        object.remove(name).for_each(drop);
    }

    for (member, value) in object.iter_mut() {
        if VALUE_MEMBERS.contains(&member.as_str()) || LINKED_MEMBERS.contains(&member.as_str()) || member.as_str() == CONTEXT {
            continue;
        }

        match value {
            Value::Object(nested) => strip_system_attributes(nested, depth + 1)?,
            Value::Array(items) => {
                for nested in items.iter_mut().filter_map(Value::as_object_mut) {
                    strip_system_attributes(nested, depth + 1)?;
                }
            }
            Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => {}
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::json;
    use pretty_assertions::assert_eq;

    /// The past twenty-four hours, ending at noon on the first of June.
    fn past_day() -> Window {
        Window::new("2026-05-31T12:00:00Z".parse().unwrap(), "2026-06-01T12:00:00Z".parse().unwrap())
    }

    fn filtered(mut entity: Value, added: AddedSystemAttributes) -> (Value, usize) {
        let removed = filter_entity(entity.as_object_mut().expect("the test entity is an object"), past_day(), added).expect("it should filter");

        (entity, removed)
    }

    #[test]
    fn an_attribute_observed_inside_the_window_stays_and_one_outside_it_goes() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1", "type": "Vehicle",
                "speed": { "type": "Property", "value": 42, "observedAt": "2026-06-01T11:00:00Z" },
                "temperature": { "type": "Property", "value": 20, "observedAt": "2026-05-30T12:00:00Z" } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "type": "Vehicle", "speed": { "type": "Property", "value": 42, "observedAt": "2026-06-01T11:00:00Z" } })
        );
    }

    #[test]
    fn a_multi_instance_attribute_keeps_only_its_instances_inside_the_window() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1", "speed": [
                { "type": "Property", "value": 1, "datasetId": "urn:d:a", "observedAt": "2026-06-01T10:00:00Z" },
                { "type": "Property", "value": 2, "datasetId": "urn:d:b", "observedAt": "2026-01-01T00:00:00Z" }
            ] }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "speed": [{ "type": "Property", "value": 1, "datasetId": "urn:d:a", "observedAt": "2026-06-01T10:00:00Z" }] })
        );
    }

    #[test]
    fn an_instance_without_observed_at_is_dated_by_modified_at_and_one_with_neither_goes() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1",
                "brand": { "type": "Property", "value": "x", "modifiedAt": "2026-06-01T09:00:00Z" },
                "colour": { "type": "Property", "value": "red", "modifiedAt": "2025-06-01T09:00:00Z" },
                "owner": { "type": "Relationship", "object": "urn:p:1" },
                "bare": 3 }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 3);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "brand": { "type": "Property", "value": "x", "modifiedAt": "2026-06-01T09:00:00Z" } })
        );
    }

    #[test]
    fn system_attributes_libra_added_are_stripped_at_every_level() {
        let (entity, _) = filtered(
            json!({ "id": "urn:v:1", "type": "Vehicle", "createdAt": "2026-01-01T00:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z",
                "speed": { "type": "Property", "value": { "modifiedAt": "data" }, "createdAt": "2026-01-01T00:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.5, "createdAt": "2026-01-01T00:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z" } } }),
            AddedSystemAttributes::Strip,
        );

        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "type": "Vehicle",
                "speed": { "type": "Property", "value": { "modifiedAt": "data" }, "accuracy": { "type": "Property", "value": 0.5 } } })
        );
    }

    #[test]
    fn system_attributes_the_caller_asked_for_are_kept() {
        let original = json!({ "id": "urn:v:1", "createdAt": "2026-01-01T00:00:00Z",
            "speed": { "type": "Property", "value": 1, "createdAt": "2026-01-01T00:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z" } });

        assert_eq!(filtered(original.clone(), AddedSystemAttributes::Keep), (original, 0));
    }

    #[test]
    fn a_linked_entity_under_a_relationship_is_left_to_be_filtered_as_an_entity() {
        let original = json!({ "id": "urn:v:1", "isParked": { "type": "Relationship", "object": "urn:p:1", "observedAt": "2026-06-01T10:00:00Z",
            "entity": { "id": "urn:p:1", "modifiedAt": "2020-01-01T00:00:00Z", "name": { "type": "Property", "value": "Old" } } } });

        let (entity, _) = filtered(original.clone(), AddedSystemAttributes::Strip);

        assert_eq!(entity, original, "the linked entity is not walked here");
    }

    #[test]
    fn every_occurrence_of_a_repeated_attribute_is_dated_on_its_own() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T10:00:00Z" },
                "speed": { "type": "Property", "value": 2, "observedAt": "2026-01-01T00:00:00Z" } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T10:00:00Z" } })
        );
    }

    #[test]
    fn an_instance_that_repeats_its_date_is_not_shown_to_be_inside_the_window() {
        // One `observedAt` is inside the window and one is not, and `modifiedAt` is no tiebreaker:
        // it dates the write, not the observation.
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T10:00:00Z", "observedAt": "2026-01-01T00:00:00Z",
                    "modifiedAt": "2026-06-01T10:00:00Z" } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(entity, json!({ "id": "urn:v:1" }));
    }

    #[test]
    fn a_repeated_system_attribute_libra_added_is_stripped_whole() {
        let (entity, _) = filtered(
            json!({ "id": "urn:v:1", "modifiedAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T10:00:00Z" }),
            AddedSystemAttributes::Strip,
        );

        assert_eq!(entity, json!({ "id": "urn:v:1" }));
    }

    #[test]
    fn a_sub_attribute_observed_before_the_window_is_removed_from_an_instance_inside_it() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1", "type": "Vehicle",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2020-01-01T00:00:00Z" } } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "type": "Vehicle", "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z" } })
        );
    }

    #[test]
    fn sub_attributes_are_dated_at_every_level() {
        // `accuracy` is inside the window and stays; the `method` it carries is not, and goes.
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2026-06-01T10:00:00Z",
                        "method": { "type": "Property", "value": "gps", "observedAt": "2020-01-01T00:00:00Z" } } } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2026-06-01T10:00:00Z" } } })
        );
    }

    #[test]
    fn a_sub_attribute_without_observed_at_is_dated_by_modified_at_and_one_with_neither_goes() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "source": { "type": "Property", "value": "camera", "modifiedAt": "2026-06-01T09:00:00Z" },
                    "calibration": { "type": "Property", "value": "factory", "modifiedAt": "2025-06-01T09:00:00Z" },
                    "providedBy": { "type": "Relationship", "object": "urn:d:1" },
                    "unit": "kmh" } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 3);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "source": { "type": "Property", "value": "camera", "modifiedAt": "2026-06-01T09:00:00Z" } } })
        );
    }

    #[test]
    fn what_describes_an_instance_is_not_dated_and_its_value_is_not_walked() {
        // The value holds something shaped like an old sub-attribute; it is data, and stays.
        let original = json!({ "id": "urn:v:1",
            "speed": { "type": "Property", "value": { "reading": { "type": "Property", "value": 1, "observedAt": "2020-01-01T00:00:00Z" } },
                "observedAt": "2026-06-01T11:00:00Z", "datasetId": "urn:d:a", "instanceId": "urn:i:1", "unitCode": "KMH",
                "createdAt": "2020-01-01T00:00:00Z", "modifiedAt": "2026-06-01T11:00:00Z" },
            "name": { "type": "LanguageProperty", "languageMap": { "en": "Van" }, "lang": "en", "observedAt": "2026-06-01T11:00:00Z" } });

        assert_eq!(filtered(original.clone(), AddedSystemAttributes::Keep), (original, 0));
    }

    #[test]
    fn every_instance_of_an_attribute_loses_its_sub_attributes_outside_the_window() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1", "speed": [
                { "type": "Property", "value": 1, "datasetId": "urn:d:a", "observedAt": "2026-06-01T10:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2020-01-01T00:00:00Z" } },
                { "type": "Property", "value": 2, "datasetId": "urn:d:b", "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": [
                        { "type": "Property", "value": 0.8, "observedAt": "2020-01-01T00:00:00Z" },
                        { "type": "Property", "value": 0.7, "observedAt": "2026-06-01T11:00:00Z" }
                    ] }
            ] }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 2);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "speed": [
                { "type": "Property", "value": 1, "datasetId": "urn:d:a", "observedAt": "2026-06-01T10:00:00Z" },
                { "type": "Property", "value": 2, "datasetId": "urn:d:b", "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": [{ "type": "Property", "value": 0.7, "observedAt": "2026-06-01T11:00:00Z" }] }
            ] })
        );
    }

    #[test]
    fn a_relationship_sub_attribute_is_dated_and_keeps_its_linked_entity_for_the_join() {
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "providedBy": { "type": "Relationship", "object": "urn:d:1", "observedAt": "2026-06-01T10:00:00Z",
                        "entity": { "id": "urn:d:1", "type": "Device", "name": { "type": "Property", "value": "Old", "observedAt": "2020-01-01T00:00:00Z" } } },
                    "calibratedBy": { "type": "Relationship", "object": "urn:p:1", "observedAt": "2020-01-01T00:00:00Z" } } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "providedBy": { "type": "Relationship", "object": "urn:d:1", "observedAt": "2026-06-01T10:00:00Z",
                        "entity": { "id": "urn:d:1", "type": "Device", "name": { "type": "Property", "value": "Old", "observedAt": "2020-01-01T00:00:00Z" } } } } })
        );
    }

    #[test]
    fn a_concise_answer_loses_its_old_sub_attributes_and_the_system_attributes_libra_added() {
        // Concise, as a broker writes it once `sysAttrs` is asked for: no `type`, every instance an
        // object with its value and its dates.
        let (entity, removed) = filtered(
            json!({ "id": "urn:v:1", "type": "Vehicle", "createdAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z",
                "speed": { "value": 1, "observedAt": "2026-06-01T11:00:00Z", "createdAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z",
                    "accuracy": { "value": 0.9, "observedAt": "2020-01-01T00:00:00Z", "createdAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z" },
                    "source": { "value": "camera", "createdAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z" } } }),
            AddedSystemAttributes::Strip,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "type": "Vehicle",
                "speed": { "value": 1, "observedAt": "2026-06-01T11:00:00Z", "source": { "value": "camera" } } })
        );
    }

    /// How a nested sub-attribute is held by the one above it.
    #[derive(Clone, Copy)]
    enum Holding {
        Object,
        Array,
    }

    /// `innermost` nested `levels` sub-attributes below the top-level object.
    fn nested(levels: usize, holding: Holding, innermost: Value) -> Value {
        (0..levels).fold(innermost, |inner, _| match holding {
            Holding::Object => json!({ "sub": inner }),
            Holding::Array => json!({ "sub": [inner] }),
        })
    }

    fn stripped(mut document: Value) -> Result<Value, TooDeep> {
        strip_system_attributes(document.as_object_mut().expect("the test document is an object"), 0)?;

        Ok(document)
    }

    #[test]
    fn system_attributes_nested_exactly_as_deep_as_the_walk_reaches_are_stripped() {
        for holding in [Holding::Object, Holding::Array] {
            assert_eq!(
                stripped(nested(MAX_DEPTH, holding, json!({ "createdAt": "2026-01-01T00:00:00Z", "value": 1 }))),
                Ok(nested(MAX_DEPTH, holding, json!({ "value": 1 })))
            );
        }
    }

    #[test]
    fn a_document_nested_one_level_past_the_walk_is_too_deep() {
        for holding in [Holding::Object, Holding::Array] {
            assert_eq!(
                stripped(nested(MAX_DEPTH + 1, holding, json!({ "createdAt": "2026-01-01T00:00:00Z" }))),
                Err(TooDeep)
            );
        }
    }

    /// An entity holding `innermost` `levels` instances below it, each a sub-attribute observed inside
    /// the window of the one above.
    fn nested_instances(levels: usize, holding: Holding, innermost: Value) -> Value {
        let chain = (1..levels).fold(innermost, |inner, _| match holding {
            Holding::Object => json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z", "sub": inner }),
            Holding::Array => json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z", "sub": [inner] }),
        });

        json!({ "id": "urn:v:1", "speed": chain })
    }

    fn dated(mut entity: Value) -> Result<usize, TooDeep> {
        filter_entity(
            entity.as_object_mut().expect("the test entity is an object"),
            past_day(),
            AddedSystemAttributes::Keep,
        )
    }

    #[test]
    fn sub_attributes_of_an_instance_nested_exactly_as_deep_as_the_walk_reaches_are_dated() {
        let innermost = json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
            "old": { "type": "Property", "value": 0, "observedAt": "2020-01-01T00:00:00Z" } });

        for holding in [Holding::Object, Holding::Array] {
            assert_eq!(dated(nested_instances(MAX_DEPTH, holding, innermost.clone())), Ok(1));
        }
    }

    #[test]
    fn an_instance_nested_one_level_past_the_walk_is_too_deep() {
        let innermost = json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z" });

        for holding in [Holding::Object, Holding::Array] {
            assert_eq!(dated(nested_instances(MAX_DEPTH + 1, holding, innermost.clone())), Err(TooDeep));
        }
    }

    fn temporal(mut entity: Value, added: AddedSystemAttributes) -> (Value, usize) {
        let removed = filter_temporal_entity(entity.as_object_mut().expect("the test entity is an object"), past_day(), added).expect("it should filter");

        (entity, removed)
    }

    #[test]
    fn a_temporal_instance_keeps_its_place_and_loses_the_sub_attributes_outside_the_window() {
        // The broker selected both instances; the one observed before the window stays, because its
        // date is the broker's to have judged. What the instances carry is dated here.
        let (entity, removed) = temporal(
            json!({ "id": "urn:v:1", "type": "Vehicle", "speed": [
                { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2020-01-01T00:00:00Z",
                        "method": { "type": "Property", "value": "gps", "observedAt": "2026-06-01T11:00:00Z" } },
                    "source": { "type": "Property", "value": "camera", "modifiedAt": "2026-06-01T10:00:00Z" } },
                { "type": "Property", "value": 2, "observedAt": "2026-05-01T00:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.8, "observedAt": "2026-06-01T10:00:00Z",
                        "method": { "type": "Property", "value": "gps", "observedAt": "2020-01-01T00:00:00Z" } } }
            ] }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 2);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "type": "Vehicle", "speed": [
                { "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "source": { "type": "Property", "value": "camera", "modifiedAt": "2026-06-01T10:00:00Z" } },
                { "type": "Property", "value": 2, "observedAt": "2026-05-01T00:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.8, "observedAt": "2026-06-01T10:00:00Z" } }
            ] })
        );
    }

    #[test]
    fn a_temporal_attribute_with_one_instance_may_be_that_instance_alone() {
        let (entity, removed) = temporal(
            json!({ "id": "urn:v:1", "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] },
                "observedAt": "2026-06-01T11:00:00Z",
                "accuracy": { "type": "Property", "value": 5, "observedAt": "2020-01-01T00:00:00Z" },
                "providedBy": { "type": "Relationship", "object": "urn:d:1" } } }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 2, "the old accuracy, and the relationship with no date");
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] },
                "observedAt": "2026-06-01T11:00:00Z" } })
        );
    }

    #[test]
    fn value_pairs_aggregates_and_bare_values_hold_no_sub_attribute_and_pass_as_they_are() {
        let original = json!({ "id": "urn:v:1", "type": "Vehicle",
            "speed": { "type": "Property", "values": [[42, "2020-01-01T00:00:00Z"], [43, "2026-06-01T11:00:00Z"]] },
            "name": { "type": "LanguageProperty", "languageMaps": [[{ "languageMap": { "en": "Van" } }, "2026-06-01T11:00:00Z"]] },
            "owner": { "type": "Relationship", "objects": [["urn:p:1", "2026-06-01T11:00:00Z"]] },
            "fuel": { "type": "Property", "avg": [[0.5, "2026-05-31T12:00:00Z", "2026-06-01T12:00:00Z"]],
                "totalCount": [[3, "2026-05-31T12:00:00Z", "2026-06-01T12:00:00Z"]] },
            "colour": ["red", "blue"],
            "status": { "type": "Property" } });

        assert_eq!(temporal(original.clone(), AddedSystemAttributes::Strip), (original, 0));
    }

    #[test]
    fn an_attribute_answered_as_instances_where_value_pairs_were_asked_for_is_still_walked() {
        // A broker may answer `temporalValues` with instances for some attributes and value pairs for
        // others. The instance is dated whatever was asked for.
        let (entity, removed) = temporal(
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "values": [[42, "2026-06-01T11:00:00Z"], [43, "2026-06-01T11:30:00Z"]] },
                "location": [{ "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] }, "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": { "type": "Property", "value": 5, "observedAt": "2020-01-01T00:00:00Z" } }] }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 1);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1",
                "speed": { "type": "Property", "values": [[42, "2026-06-01T11:00:00Z"], [43, "2026-06-01T11:30:00Z"]] },
                "location": [{ "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] }, "observedAt": "2026-06-01T11:00:00Z" }] })
        );
    }

    #[test]
    fn a_sub_attribute_named_like_a_list_of_rows_is_still_dated() {
        // `values` and `max` are rows only when they hold rows, and an instance always carries a
        // value member, so neither instance below reads as value pairs or aggregates.
        let (entity, removed) = temporal(
            json!({ "id": "urn:v:1",
                "speed": [{ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "values": { "type": "Property", "value": 0, "observedAt": "2020-01-01T00:00:00Z" } }],
                "fuel": [{ "type": "Property",
                    "max": [{ "type": "Property", "value": 0, "observedAt": "2020-01-01T00:00:00Z" }] }] }),
            AddedSystemAttributes::Keep,
        );

        assert_eq!(removed, 2);
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1",
                "speed": [{ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z" }],
                "fuel": [{ "type": "Property" }] })
        );
    }

    #[test]
    fn system_attributes_libra_added_to_a_temporal_entity_are_stripped_from_its_scope_too() {
        let (entity, removed) = temporal(
            json!({ "id": "urn:v:1", "type": "Vehicle", "createdAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z",
                "scope": [{ "type": "Property", "value": "/fleet/a", "observedAt": "2026-06-01T09:00:00Z",
                    "createdAt": "2026-06-01T09:00:00Z", "modifiedAt": "2026-06-01T09:00:00Z" }],
                "speed": [{ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "createdAt": "2026-06-01T11:00:00Z", "modifiedAt": "2026-06-01T11:00:00Z",
                    "source": { "type": "Property", "value": "camera", "createdAt": "2026-06-01T11:00:00Z", "modifiedAt": "2026-06-01T11:00:00Z" } }] }),
            AddedSystemAttributes::Strip,
        );

        assert_eq!(removed, 0, "the source is dated by its modifiedAt before that is stripped");
        assert_eq!(
            entity,
            json!({ "id": "urn:v:1", "type": "Vehicle",
                "scope": [{ "type": "Property", "value": "/fleet/a", "observedAt": "2026-06-01T09:00:00Z" }],
                "speed": [{ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z",
                    "source": { "type": "Property", "value": "camera" } }] })
        );
    }

    #[test]
    fn system_attributes_the_caller_asked_for_stay_on_a_temporal_entity() {
        let original = json!({ "id": "urn:v:1", "createdAt": "2026-06-01T09:00:00Z",
            "scope": [{ "type": "Property", "value": "/fleet/a", "createdAt": "2026-06-01T09:00:00Z" }],
            "speed": [{ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z", "modifiedAt": "2026-06-01T11:00:00Z" }] });

        assert_eq!(temporal(original.clone(), AddedSystemAttributes::Keep), (original, 0));
    }

    #[test]
    fn a_temporal_instance_nested_past_the_walk_is_too_deep() {
        let innermost = json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z" });

        for holding in [Holding::Object, Holding::Array] {
            let mut entity = nested_instances(MAX_DEPTH + 1, holding, innermost.clone());
            let filtered = filter_temporal_entity(entity.as_object_mut().expect("an object"), past_day(), AddedSystemAttributes::Keep);

            assert_eq!(filtered, Err(TooDeep));
        }
    }
}
