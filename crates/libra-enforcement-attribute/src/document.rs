//! Removing from a response what the policy does not allow.
//!
//! Filtering is applied to an entity's own members and, at every level below the attributes it
//! keeps, to their sub-attributes. NGSI-LD lets a Property or a Relationship carry Properties and
//! Relationships of its own (clauses 4.5.2 and 4.5.3), and each of those is an attribute that a
//! policy naming it means. Filtering only the entity's own members would remove `location` and
//! return the `location` inside `speed`.
//!
//! What is walked is attributes, never values. Recursing into a value would delete any nested key
//! that happens to share a name with a restricted attribute, and corrupt an inline `@context` by
//! removing the very terms the rest of the document still uses. So a member that holds an
//! attribute's value is left whole, and an object under an attribute's name is walked only when its
//! shape says it is an attribute rather than the attribute's value (see [`Shape`]). An entity nested
//! in another by a join (NGSI-LD clause 4.5.23) is not a sub-attribute but an entity of its own, and
//! is filtered as one by [`filter_entity`] when the layer walks the answer's linked entities.
//!
//! An entity's own members are not always where an entity keeps them. Under `application/geo+json`
//! the same entity is a `GeoJSON` Feature: its attributes sit inside `properties`, and the attribute
//! a geospatial query was about is *also* projected to a top-level `geometry`. Filtering such a
//! document as though it were an ordinary entity finds two members called `geometry` and
//! `properties`, decides that neither is the restricted attribute, and returns the whole thing,
//! including the attribute the policy hid, twice over.
//!
//! Which of the two a document is comes from the response's media type, not from the document.
//! `type` and `properties` are perfectly ordinary things for an NGSI-LD entity to carry: an entity
//! whose type is literally `Feature`, with an attribute named `properties`, is indistinguishable
//! from a `GeoJSON` Feature by shape alone, and reading it as one hides the wrong members and
//! leaves the right ones in place.

use crate::names::{describes_attribute, is_structural};
use jstrict::{Value, object::Object};
use libra_jsonld_term_expansion::{name::Term, resolved::ResolvedContext};
use libra_ngsi_ld_entity_document::{
    entities::{Entity, for_each_entity},
    geojson::{GEOMETRY_MEMBER, PROPERTIES_MEMBER},
    linked::VALUE_MEMBERS,
    unwalkable::Unwalkable,
};
use libra_ngsi_ld_representation::accept::MediaType;
use libra_policy_model::attribute::CompiledAttributeRestriction;
use std::mem;

/// The types an attribute is labelled with (NGSI-LD clauses 4.5.2, 4.5.3, 4.5.18 and 4.5.20 to
/// 4.5.24).
const ATTRIBUTE_TYPES: [&str; 8] = [
    "Property",
    "Relationship",
    "GeoProperty",
    "LanguageProperty",
    "VocabProperty",
    "ListProperty",
    "ListRelationship",
    "JsonProperty",
];

/// The members a temporal answer holds an attribute's values in when it gives them as a series:
/// one per kind of value in the simplified temporal representation (NGSI-LD clause 4.5.9), and one
/// per aggregation method in the aggregated one (clause 4.5.19).
const SERIES_MEMBERS: [&str; 15] = [
    "values",
    "objects",
    "languageMaps",
    "vocabs",
    "valueLists",
    "objectLists",
    "jsons",
    "avg",
    "distinctCount",
    "max",
    "min",
    "stddev",
    "sum",
    "sumsq",
    "totalCount",
];

/// What the object an attribute's name holds is, which decides whether its members are names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// An attribute instance, normalized or concise (NGSI-LD clauses 4.5.2 and 4.5.3). Its value is
    /// in a value member, and every member NGSI-LD does not define for an attribute is a
    /// sub-attribute.
    Instance,
    /// An attribute of a temporal answer that gives its values as a series (clauses 4.5.9 and
    /// 4.5.19): labelled with an attribute type, holding its values in a series member, with no
    /// value member of its own.
    Series,
    /// The attribute's value itself. The concise and simplified representations write an
    /// attribute that has no sub-attributes as its bare value (clauses 4.5.2.3 and 4.5.4), and a
    /// value is data, whatever its keys are called.
    Value,
}

impl Shape {
    /// Tells the three apart by the members NGSI-LD reserves for each: a value member makes an
    /// instance, and an attribute type without one makes a series.
    ///
    /// A value written as an object can carry a `type` of its own, as a `GeoJSON` geometry does, so
    /// only an attribute type counts. An object that carries a value member is read as an instance
    /// even when the simplified representation was asked for, because a broker that ignored the
    /// request sends instances, and reading one as a value would publish its sub-attributes.
    ///
    /// # Errors
    ///
    /// Returns [`Unwalkable::RepeatedMember`] when `type` occurs more than once: whether the object
    /// is a value or a series would depend on which occurrence was read.
    fn of(object: &Object) -> Result<Self, Unwalkable> {
        if VALUE_MEMBERS.iter().any(|member| object.contains_key(*member)) {
            return Ok(Self::Instance);
        }

        let labelled = object
            .get_unique("type")
            .map_err(|_| Unwalkable::RepeatedMember)?
            .and_then(Value::as_str)
            .is_some_and(|label| ATTRIBUTE_TYPES.contains(&label));

        Ok(if labelled { Self::Series } else { Self::Value })
    }
}

/// Removes every member of every entity in `document` that `restriction` does not allow, and every
/// sub-attribute it does not allow at every level below them.
///
/// `geoproperty` is the attribute a `GeoJSON` `geometry` was projected from: the one the request
/// named, or `location` when it named none. It is passed in rather than guessed because the
/// document does not record which attribute its geometry came from.
///
/// `media_type` is the type the broker actually answered with, which is what decides whether the
/// document is an entity or a `GeoJSON` Feature. It is not guessed from the body: the two shapes
/// are not distinguishable by shape.
///
/// Returns how many members were removed, which is what the caller logs: a filter that silently
/// removed nothing and a filter that was never applied look identical otherwise.
///
/// # Errors
///
/// Returns [`Unwalkable::RepeatedMember`] when a member that says where an entity's attributes
/// are, or what an attribute is, occurs more than once. Entities filtered before it may already
/// have been edited, so the caller withholds the whole document.
pub fn filter(
    document: &mut Value,
    restriction: &CompiledAttributeRestriction,
    context: &ResolvedContext,
    geoproperty: &Term,
    media_type: MediaType,
) -> Result<usize, Unwalkable> {
    let mut removed = 0;
    let mut failure = Ok(());

    for_each_entity(document, media_type, |entity| {
        if failure.is_ok() {
            match filter_entity(entity, restriction, context, geoproperty) {
                Ok(count) => removed += count,
                Err(unwalkable) => failure = Err(unwalkable),
            }
        }
    })?;

    failure.map(|()| removed)
}

/// Removes the members of one entity that are not allowed, whichever shape it arrived in, and the
/// sub-attributes that are not allowed at every level below them.
///
/// The same for a top-level entity and a linked one: a linked entity's attributes are attributes,
/// and a restriction that hides `location` hides it on every entity of the answer.
///
/// # Errors
///
/// Returns [`Unwalkable::RepeatedMember`] for a Feature that repeats its `geometry` or its
/// `properties`, or an attribute that repeats its `type`: which of them the caller reads is not
/// something this filter can know.
pub fn filter_entity(
    entity: Entity<'_>,
    restriction: &CompiledAttributeRestriction,
    context: &ResolvedContext,
    geoproperty: &Term,
) -> Result<usize, Unwalkable> {
    match entity {
        Entity::Plain(members) => filter_members(members, restriction, context),
        Entity::Feature(feature) => filter_feature(feature, restriction, context, geoproperty),
    }
}

/// Removes the disallowed members of one entity, treating its keys as attribute names, and the
/// disallowed sub-attributes of every attribute it keeps.
fn filter_members(members: &mut Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<usize, Unwalkable> {
    filter_names(members, is_structural, restriction, context)
}

/// Removes every member of `object` whose name the restriction does not allow, then walks the
/// attributes that stay.
///
/// `describes` picks out the members that are not names: the entity's structure at the top, and
/// below it the members NGSI-LD defines for an attribute. Every occurrence of a name is judged by
/// that name, so a repeated member is removed or kept as a whole and no occurrence survives a
/// judgement another one failed.
///
/// The walk recurses once per level of the document, which the strict parse every answer goes
/// through has already bounded.
fn filter_names(
    object: &mut Object,
    describes: fn(&str) -> bool,
    restriction: &CompiledAttributeRestriction,
    context: &ResolvedContext,
) -> Result<usize, Unwalkable> {
    let before = object.len();

    *object = mem::take(object)
        .into_iter()
        .filter(|entry| describes(&entry.key) || allows(restriction, &entry.key, context))
        .collect();

    let mut removed = before - object.len();

    for (name, attribute) in object.iter_mut() {
        if !describes(name.as_str()) {
            removed += filter_attribute(attribute, restriction, context)?;
        }
    }

    Ok(removed)
}

/// Removes the disallowed sub-attributes of one attribute: one object, or an array of them (one
/// per `datasetId`, or one per point in time in a temporal answer).
fn filter_attribute(attribute: &mut Value, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<usize, Unwalkable> {
    match attribute {
        Value::Object(instance) => filter_instance(instance, restriction, context),
        Value::Array(instances) => instances
            .iter_mut()
            .filter_map(Value::as_object_mut)
            .map(|instance| filter_instance(instance, restriction, context))
            .sum(),
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => Ok(0),
    }
}

/// Removes the disallowed sub-attributes of one object an attribute's name holds, as its shape
/// says to read it.
fn filter_instance(instance: &mut Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<usize, Unwalkable> {
    match Shape::of(instance)? {
        Shape::Instance => filter_names(instance, describes_attribute, restriction, context),
        Shape::Series => filter_names(instance, describes_series, restriction, context),
        Shape::Value => Ok(0),
    }
}

/// Whether `member` of a series describes the attribute or holds its values, rather than naming a
/// sub-attribute.
fn describes_series(member: &str) -> bool {
    describes_attribute(member) || SERIES_MEMBERS.contains(&member)
}

/// Filters one `GeoJSON` Feature.
///
/// Two places carry attribute values. `properties` holds the entity's own members, and `geometry`
/// holds a copy of one of them (the geoproperty) lifted to the top level so an ordinary `GeoJSON`
/// client can read it. Removing the attribute from `properties` and leaving `geometry` behind
/// would hide the name and publish the value.
fn filter_feature(
    feature: &mut Object,
    restriction: &CompiledAttributeRestriction,
    context: &ResolvedContext,
    geoproperty: &Term,
) -> Result<usize, Unwalkable> {
    let mut removed = 0;

    if !context.expand(geoproperty).is_some_and(|iri| restriction.allows(&iri))
        && feature.remove_unique(GEOMETRY_MEMBER).map_err(|_| Unwalkable::RepeatedMember)?.is_some()
    {
        removed += 1;
    }

    if let Some(Value::Object(properties)) = feature.get_unique_mut(PROPERTIES_MEMBER).map_err(|_| Unwalkable::RepeatedMember)? {
        removed += filter_members(properties, restriction, context)?;
    }

    Ok(removed)
}

/// Whether the restriction allows a member, by what it means rather than by what it is called.
///
/// A member whose name cannot be expanded is removed. That is the fail-closed reading: the
/// alternative is keeping a value whose meaning is unknown, which is the same as not having applied
/// the policy to it.
pub(crate) fn allows(restriction: &CompiledAttributeRestriction, member: &str, context: &ResolvedContext) -> bool {
    context.expand(&Term::new(member)).is_some_and(|iri| restriction.allows(&iri))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pointer::at;
    use jstrict::{json, object::Key};
    use libra_jsonld_term_expansion::name::ExpandedIri;
    use libra_policy_model::attribute::AttributeAction;
    use pretty_assertions::assert_eq;

    fn context() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "speed": "https://uri.fiware.org/ns/data-models#speed",
                "location": "https://uri.etsi.org/ngsi-ld/location"
            }"#,
        )
        .expect("the test context should process")
    }

    fn iri(term: &str) -> ExpandedIri {
        context().expand(&Term::new(term)).expect("the term should expand")
    }

    fn omitting(terms: &[&str]) -> CompiledAttributeRestriction {
        CompiledAttributeRestriction::new(AttributeAction::Omit, terms.iter().map(|term| iri(term)).collect())
    }

    fn picking(terms: &[&str]) -> CompiledAttributeRestriction {
        CompiledAttributeRestriction::new(AttributeAction::Pick, terms.iter().map(|term| iri(term)).collect())
    }

    /// [`filter`] over a document every test here can walk.
    fn filtered(
        document: &mut Value,
        restriction: &CompiledAttributeRestriction,
        context: &ResolvedContext,
        geoproperty: &Term,
        media_type: MediaType,
    ) -> usize {
        filter(document, restriction, context, geoproperty, media_type).expect("the test document is walkable")
    }

    #[test]
    fn an_omitted_attribute_is_removed_from_an_entity() {
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 42 },
            "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [0, 0] } }
        });

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            1
        );
        assert!(at(&document, "/speed").is_some());
        assert!(at(&document, "/location").is_none(), "a policy that omits location must omit location");
    }

    #[test]
    fn an_omitted_core_attribute_spelled_over_http_is_removed() {
        // A broker answering a caller that sent no context names the attribute by its IRI, and a
        // context such as Smart Data Models' writes the core namespace over `http`.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 42 },
            "http://uri.etsi.org/ngsi-ld/location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [0, 0] } }
        });

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            1
        );
        assert!(at(&document, "/speed").is_some());
        assert!(at(&document, "/http:~1~1uri.etsi.org~1ngsi-ld~1location").is_none());
    }

    #[test]
    fn structural_members_survive_every_restriction() {
        // Removing `id` or `type` produces a document no NGSI-LD client can read, and `@context`
        // is what the rest of the document means.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "@context": ["https://example.test/ctx.jsonld"],
            "speed": { "type": "Property", "value": 42 }
        });

        filtered(&mut document, &picking(&[]), &context(), &Term::new("location"), MediaType::JsonLd);

        assert!(at(&document, "/id").is_some());
        assert!(at(&document, "/type").is_some());
        assert!(at(&document, "/@context").is_some());
        assert!(at(&document, "/speed").is_none());
    }

    #[test]
    fn an_inline_context_is_left_intact_rather_than_edited() {
        // Recursing into `@context` would delete the term whose name matches an omitted attribute,
        // leaving a document that still uses that term.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "@context": { "location": "https://example.test/location", "speed": "https://example.test/speed" },
            "speed": { "type": "Property", "value": 42 }
        });

        filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::JsonLd);

        assert_eq!(
            at(&document, "/@context"),
            Some(&json!({ "location": "https://example.test/location", "speed": "https://example.test/speed" }))
        );
    }

    #[test]
    fn a_nested_value_that_shares_a_name_with_a_restricted_attribute_is_left_alone() {
        // Over-masking: a data key called `location` inside another attribute's value stays in the
        // payload, because filtering does not recurse into values.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": { "type": "Property", "value": { "location": "inside a value", "reading": 42 } }
        });

        filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json);

        assert_eq!(at(&document, "/speed/value/location"), Some(&json!("inside a value")));
    }

    #[test]
    fn an_omitted_attribute_is_removed_where_it_is_a_sub_attribute() {
        // `location` is a Property of `speed` here (NGSI-LD 4.5.2.2), and the policy that hides
        // `location` hides it wherever it is an attribute.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": { "type": "Property", "value": 1, "location": { "type": "Property", "value": "leak" } }
        });

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            1
        );
        assert_eq!(
            document,
            json!({ "id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": { "type": "Property", "value": 1 } })
        );
    }

    #[test]
    fn an_omitted_attribute_is_removed_at_every_level() {
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "isParked": { "type": "Relationship", "object": "urn:ngsi-ld:OffStreetParking:1",
                "providedBy": { "type": "Relationship", "object": "urn:ngsi-ld:Device:1",
                    "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] } } } }
        });

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            1
        );
        assert!(at(&document, "/isParked/providedBy/object").is_some());
        assert!(at(&document, "/isParked/providedBy/location").is_none());
    }

    #[test]
    fn a_concise_sub_attribute_is_judged_by_its_name_whatever_it_holds() {
        // Concise (NGSI-LD 4.5.2.3): an attribute with sub-attributes keeps its value in `value`,
        // and a sub-attribute with none of its own is written as its bare value.
        let mut document = json!({ "id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": { "value": 1, "location": "leak" } });

        filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json);

        assert_eq!(document, json!({ "id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": { "value": 1 } }));
    }

    #[test]
    fn every_instance_of_an_attribute_loses_its_omitted_sub_attributes() {
        // One instance per `datasetId`, or one per point in time in a temporal answer.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [
                { "type": "Property", "value": 40, "datasetId": "urn:ngsi-ld:Dataset:a", "location": { "type": "Property", "value": "a" } },
                { "type": "Property", "value": 42, "instanceId": "urn:ngsi-ld:Instance:b", "location": { "type": "Property", "value": "b" } }
            ]
        });

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            2
        );
        assert!(at(&document, "/speed/0/location").is_none());
        assert!(at(&document, "/speed/1/location").is_none());
        assert_eq!(at(&document, "/speed/0/datasetId"), Some(&json!("urn:ngsi-ld:Dataset:a")));
    }

    #[test]
    fn a_pick_keeps_what_describes_an_attribute_and_removes_the_sub_attributes_it_does_not_name() {
        // A sub-attribute is an attribute, so a pick that does not name it does not allow it. The
        // value, type and metadata NGSI-LD defines for the attribute are the attribute, and stay.
        let mut document = json!({ "id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle",
            "speed": { "type": "Property", "value": 42, "unitCode": "KMH", "observedAt": "2026-01-01T00:00:00Z",
                "datasetId": "urn:ngsi-ld:Dataset:a", "createdAt": "2026-01-01T00:00:00Z", "modifiedAt": "2026-01-01T00:00:00Z",
                "accuracy": { "type": "Property", "value": 0.9 },
                "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] } } } });
        let speed = json!({ "type": "Property", "value": 42, "unitCode": "KMH", "observedAt": "2026-01-01T00:00:00Z",
            "datasetId": "urn:ngsi-ld:Dataset:a", "createdAt": "2026-01-01T00:00:00Z", "modifiedAt": "2026-01-01T00:00:00Z" });

        assert_eq!(
            filtered(&mut document, &picking(&["speed"]), &context(), &Term::new("location"), MediaType::Json),
            2
        );
        assert_eq!(document, json!({ "id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": speed }));
    }

    #[test]
    fn a_pick_that_names_a_sub_attribute_keeps_it_where_the_attribute_is_kept() {
        let mut document = json!({ "id": "x", "type": "Vehicle",
            "speed": { "type": "Property", "value": 42, "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2026-01-01T00:00:00Z" } } });
        let original = document.clone();

        assert_eq!(
            filtered(
                &mut document,
                &picking(&["speed", "accuracy"]),
                &context(),
                &Term::new("location"),
                MediaType::Json
            ),
            0
        );
        assert_eq!(document, original);
    }

    #[test]
    fn a_relationship_keeps_its_linked_entity_for_the_join_to_judge() {
        // `entity` holds the linked entity of an inline join (NGSI-LD 4.5.23.2), which is filtered
        // as an entity of its own, not judged as a sub-attribute name.
        let mut document = json!({ "id": "x", "type": "Vehicle",
            "isParked": { "type": "Relationship", "object": "urn:ngsi-ld:OffStreetParking:1",
                "entity": { "id": "urn:ngsi-ld:OffStreetParking:1", "type": "OffStreetParking", "location": { "type": "GeoProperty" } } } });
        let original = document.clone();

        assert_eq!(
            filtered(&mut document, &picking(&["isParked"]), &context(), &Term::new("location"), MediaType::Json),
            0
        );
        assert_eq!(document, original);
    }

    #[test]
    fn a_value_written_as_an_object_is_data_and_not_walked() {
        // A concise or simplified answer writes an attribute without sub-attributes as its bare
        // value, and a value may be an object, a `GeoJSON` geometry with a `type` of its own
        // included. Reading its keys as names would strip the value under any pick.
        let mut document = json!({ "id": "x", "type": "Building",
            "address": { "streetAddress": "Main Street 1", "location": "the corner" },
            "location": { "type": "Point", "coordinates": [1, 2] } });
        let original = document.clone();

        filtered(
            &mut document,
            &picking(&["address", "location"]),
            &context(),
            &Term::new("location"),
            MediaType::Json,
        );
        assert_eq!(document, original);

        filtered(&mut document, &omitting(&["coordinates"]), &context(), &Term::new("location"), MediaType::Json);
        assert_eq!(document, original);
    }

    #[test]
    fn a_temporal_series_keeps_its_values_and_loses_its_omitted_sub_attributes() {
        // The simplified temporal (NGSI-LD 4.5.9) and aggregated (4.5.19) representations hold an
        // attribute's values in series members, which are its values and not names.
        let mut document = json!({ "id": "x", "type": "Vehicle",
            "speed": { "type": "Property", "values": [[40, "2026-01-01T00:00:00Z"]] },
            "temperature": { "type": "Property", "avg": [[20, "2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z"]], "max": [[25, "2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z"]] },
            "isParked": { "type": "Relationship", "objects": [["urn:ngsi-ld:OffStreetParking:1", "2026-01-01T00:00:00Z"]], "location": [] } });

        assert_eq!(
            filtered(
                &mut document,
                &picking(&["speed", "temperature", "isParked"]),
                &context(),
                &Term::new("location"),
                MediaType::Json
            ),
            1
        );
        assert!(at(&document, "/speed/values").is_some());
        assert!(at(&document, "/temperature/avg").is_some());
        assert!(at(&document, "/temperature/max").is_some());
        assert!(at(&document, "/isParked/objects").is_some());
        assert!(at(&document, "/isParked/location").is_none(), "only the series members are values");
    }

    #[test]
    fn a_sub_attribute_named_like_a_series_is_judged_on_an_instance() {
        // `max` holds values only in an aggregated answer. On an instance, which has a value of its
        // own, it is a sub-attribute like any other.
        let mut document = json!({ "id": "x", "type": "Room",
            "temperature": { "type": "Property", "value": 20, "max": { "type": "Property", "value": 35 } } });

        assert_eq!(
            filtered(&mut document, &omitting(&["max"]), &context(), &Term::new("location"), MediaType::Json),
            1
        );
        assert_eq!(
            document,
            json!({ "id": "x", "type": "Room", "temperature": { "type": "Property", "value": 20 } })
        );
    }

    #[test]
    fn a_geojson_feature_loses_an_omitted_sub_attribute_inside_properties() {
        let mut document = json!({
            "type": "Feature",
            "id": "urn:ngsi-ld:Vehicle:1",
            "geometry": null,
            "properties": { "type": "Vehicle", "speed": { "type": "Property", "value": 1, "location": { "type": "Property", "value": "leak" } } }
        });

        filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::GeoJson);

        assert!(at(&document, "/properties/speed/value").is_some());
        assert!(at(&document, "/properties/speed/location").is_none());
    }

    #[test]
    fn an_attribute_that_repeats_its_type_is_not_filtered() {
        // Whether it is a series, whose members are judged, or a value, whose members are not,
        // would depend on which `type` the caller reads.
        let mut speed = Object::new();
        speed.push(Key::from("type"), json!("Point"));
        speed.push(Key::from("type"), json!("Property"));
        speed.push(Key::from("location"), json!("leak"));
        let mut document = json!({ "id": "x", "type": "Vehicle", "speed": Value::Object(speed) });

        assert_eq!(
            filter(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            Err(Unwalkable::RepeatedMember)
        );
    }

    #[test]
    fn an_array_of_entities_is_filtered_entity_by_entity() {
        let mut document = json!([
            { "id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "location": { "type": "GeoProperty" } },
            { "id": "urn:ngsi-ld:Vehicle:2", "type": "Vehicle", "location": { "type": "GeoProperty" } }
        ]);

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            2
        );
        assert!(at(&document, "/0/location").is_none());
        assert!(at(&document, "/1/location").is_none());
    }

    #[test]
    fn a_temporal_entity_keeps_its_instance_arrays() {
        // Temporal representation puts an array of instances under the attribute name. Filtering
        // is still at the entity's own members, so an allowed attribute keeps every instance.
        let mut document = json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": [{ "type": "Property", "value": 40 }, { "type": "Property", "value": 42 }],
            "location": [{ "type": "GeoProperty" }]
        });

        filtered(&mut document, &picking(&["speed"]), &context(), &Term::new("location"), MediaType::Json);

        assert_eq!(at(&document, "/speed").and_then(Value::as_array).map(<[Value]>::len), Some(2));
        assert!(at(&document, "/location").is_none());
    }

    #[test]
    fn an_entity_whose_type_is_feature_is_not_mistaken_for_geojson() {
        // `Feature` is a type an ordinary NGSI-LD entity may have, and `properties` is a name an
        // ordinary attribute may carry. Recognising the pair as `GeoJSON` (which is what a filter
        // that reads the body rather than the media type does) sends this document down the
        // Feature branch, where `properties` is the container rather than an attribute and the
        // policy that named it does nothing.
        let mut document = json!({
            "id": "urn:ngsi-ld:Sighting:1",
            "type": "Feature",
            "properties": { "type": "Property", "value": "hidden" },
            "speed": { "type": "Property", "value": 42 }
        });

        let removed = filtered(&mut document, &omitting(&["properties"]), &context(), &Term::new("location"), MediaType::JsonLd);

        assert_eq!(removed, 1);
        assert!(at(&document, "/properties").is_none(), "the restricted attribute must go");
        assert!(at(&document, "/speed").is_some(), "everything else survives");
        assert_eq!(at(&document, "/type"), Some(&json!("Feature")), "the entity's type is not the document's shape");
    }

    #[test]
    fn a_geojson_feature_is_filtered_in_both_places_it_carries_values() {
        // Under `application/geo+json` the hidden attribute is in `properties` *and* projected to
        // `geometry`, and a filter that walks the top-level members sees only `geometry` and
        // `properties`, decides neither is `location`, and returns both.
        let mut document = json!({
            "type": "Feature",
            "id": "urn:ngsi-ld:Vehicle:1",
            "geometry": { "type": "Point", "coordinates": [1, 2] },
            "properties": {
                "type": "Vehicle",
                "speed": { "type": "Property", "value": 42 },
                "location": { "type": "GeoProperty", "value": { "type": "Point", "coordinates": [1, 2] } }
            }
        });

        let removed = filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::GeoJson);

        assert_eq!(removed, 2, "the geometry and the property it was projected from");
        assert!(at(&document, "/geometry").is_none(), "the projected copy must go too");
        assert!(at(&document, "/properties/location").is_none());
        assert!(at(&document, "/properties/speed").is_some(), "everything else survives");
    }

    #[test]
    fn a_geojson_feature_keeps_its_geometry_when_the_geoproperty_is_allowed() {
        let mut document = json!({
            "type": "Feature",
            "id": "urn:ngsi-ld:Vehicle:1",
            "geometry": { "type": "Point", "coordinates": [1, 2] },
            "properties": { "type": "Vehicle", "location": { "type": "GeoProperty", "value": {} } }
        });

        let removed = filtered(&mut document, &omitting(&["speed"]), &context(), &Term::new("location"), MediaType::GeoJson);

        assert_eq!(removed, 0);
        assert!(at(&document, "/geometry").is_some());
    }

    #[test]
    fn a_feature_collection_is_filtered_feature_by_feature() {
        let mut document = json!({
            "type": "FeatureCollection",
            "features": [
                { "type": "Feature", "id": "a", "geometry": { "type": "Point", "coordinates": [1, 2] },
                  "properties": { "type": "Vehicle", "location": { "type": "GeoProperty", "value": {} } } },
                { "type": "Feature", "id": "b", "geometry": { "type": "Point", "coordinates": [3, 4] },
                  "properties": { "type": "Vehicle", "speed": { "type": "Property", "value": 1 } } }
            ]
        });

        let removed = filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::GeoJson);

        assert_eq!(removed, 3, "two geometries and one location property");
        assert!(at(&document, "/features/0/geometry").is_none());
        assert!(at(&document, "/features/1/geometry").is_none());
        assert!(at(&document, "/features/1/properties/speed").is_some());
    }

    #[test]
    fn a_geometry_projected_from_another_geoproperty_is_judged_by_that_one() {
        // A request naming `observationSpace` gets a geometry projected from it, not from
        // `location`, so that is the attribute whose permission decides.
        let mut document = json!({
            "type": "Feature",
            "id": "a",
            "geometry": { "type": "Point", "coordinates": [1, 2] },
            "properties": { "type": "Vehicle", "speed": { "type": "Property", "value": 1 } }
        });

        let removed = filtered(
            &mut document,
            &omitting(&["observationSpace"]),
            &context(),
            &Term::new("observationSpace"),
            MediaType::GeoJson,
        );

        assert_eq!(removed, 1);
        assert!(at(&document, "/geometry").is_none());
    }

    #[test]
    fn a_member_whose_name_cannot_be_resolved_is_removed() {
        // Keeping a value whose meaning is unknown is the same as not having applied the policy to
        // it. `@` prefixes are keywords, which expand to nothing.
        let bare = ResolvedContext::from_json(r#"{"speed": "https://uri.fiware.org/ns/data-models#speed"}"#).expect("the context should process");
        let mut document = json!({ "id": "x", "type": "Vehicle", "speed": 1, "mystery": 2 });

        filtered(
            &mut document,
            &CompiledAttributeRestriction::new(AttributeAction::Omit, vec![ExpandedIri::new("https://example.test/nothing")]),
            &bare,
            &Term::new("location"),
            MediaType::Json,
        );

        assert!(at(&document, "/speed").is_some());
        assert!(at(&document, "/mystery").is_none(), "an unresolvable name is not allowed");
    }

    #[test]
    fn a_pick_that_allows_nothing_removes_every_attribute() {
        // The engine can produce this: every attribute a policy picked was omitted by another. It
        // is a restriction that allows nothing, not an absent restriction.
        let mut document = json!({ "id": "x", "type": "Vehicle", "speed": 1, "location": 2 });

        assert_eq!(filtered(&mut document, &picking(&[]), &context(), &Term::new("location"), MediaType::Json), 2);
        assert_eq!(document, json!({ "id": "x", "type": "Vehicle" }));
    }

    #[test]
    fn every_occurrence_of_a_repeated_restricted_member_is_removed() {
        // Removing one occurrence and keeping the other would publish exactly what the policy hid
        // to a caller whose parser keeps the last member.
        let mut document = json!({ "id": "x", "type": "Vehicle", "location": 1, "speed": 2, "location": 3 });

        assert_eq!(
            filtered(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::Json),
            2
        );
        assert_eq!(document, json!({ "id": "x", "type": "Vehicle", "speed": 2 }));
    }

    #[test]
    fn a_feature_that_repeats_its_geometry_is_not_filtered() {
        let mut document = json!({
            "type": "Feature",
            "id": "a",
            "geometry": { "type": "Point", "coordinates": [1, 2] },
            "geometry": { "type": "Point", "coordinates": [3, 4] },
            "properties": { "type": "Vehicle" }
        });

        assert_eq!(
            filter(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::GeoJson),
            Err(Unwalkable::RepeatedMember)
        );
    }

    #[test]
    fn a_feature_that_repeats_its_properties_is_not_filtered() {
        let mut document = json!({
            "type": "Feature",
            "id": "a",
            "properties": { "type": "Vehicle", "location": 1 },
            "properties": { "type": "Vehicle", "speed": 2 }
        });

        assert_eq!(
            filter(&mut document, &omitting(&["location"]), &context(), &Term::new("location"), MediaType::GeoJson),
            Err(Unwalkable::RepeatedMember)
        );
    }
}
