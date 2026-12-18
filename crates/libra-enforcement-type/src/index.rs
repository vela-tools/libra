//! Narrowing the type/attribute metadata index to the entity types a policy allows.
//!
//! `/types`, `/types/{type}`, `/attributes` and `/attributes/{attr}` (NGSI-LD 5.7.5 to 5.7.10)
//! answer with an aggregate over every entity instance in the system. A type restriction that keeps a
//! caller out of a type's entities would otherwise be undone by an index that names the type, lists
//! the types an attribute belongs to, and, for a single type, reports its instance count. A
//! forbidden single type is refused in the layer at request time, by the type in the path; this
//! module edits the aggregates returned for `/types`, `/attributes` and their detailed forms.
//!
//! The type dimension is edited here: the type-name list of an `EntityTypeList` (5.2.24), the
//! `EntityType` entries (5.2.25) of a detailed type list, and the `typeNames` of an `Attribute`
//! (5.2.28), whether it stands alone, is an entry of a detailed list, or is one of an
//! `EntityTypeInfo`'s `attributeDetails` (5.2.26). So is what an attribute's types say about it. An
//! attribute that no allowed type holds is one only forbidden types have, and its name says what
//! those types carry, so it is withheld: dropped from a detailed list, from an `AttributeList`
//! (5.2.27) by its name, and, standing alone, answered as an attribute the broker does not know.
//! And an attribute that a forbidden type shares loses its `attributeCount` and `attributeTypes`,
//! which count the forbidden type's instances with the allowed ones' and cannot be split.
//!
//! An entity may have several types (NGSI-LD 4.17), and the index lists its attributes under each.
//! So an attribute an allowed type shares with a forbidden one may be held only by entities that
//! are of both, which the restriction withholds whole, and its name would say what they carry. The
//! index cannot tell that attribute from one an entity of allowed types alone holds. [`Holders`]
//! names the shared ones, the layer asks the broker for entities holding each, and an attribute no
//! entity the caller may see holds is withheld as one only forbidden types have. The type index lists
//! the same attribute under the allowed type, in an `EntityType`'s `attributeNames` and an
//! `EntityTypeInfo`'s `attributeDetails`, and there it is asked about for that type alone. The
//! attribute dimension (attribute names a policy allows or not) belongs to the attribute
//! enforcement crate and is narrowed there, so a build carrying both allows narrows both.
//!
//! Fail closed, twice over. A name whose term does not expand under the request context is
//! removed: a name Libra cannot resolve is one it cannot compare with the restriction. And a document
//! that is not one of the index's shapes is not narrowed at all but reported as unrecognised, so
//! the layer withholds it: an index must not disclose what cannot be shown to be allowed.

use jstrict::{Array, Value};
use libra_jsonld_term_expansion::{
    name::{ExpandedIri, Term},
    resolved::ResolvedContext,
};
use libra_ngsi_ld_metadata_index::{index_member::IndexMember, index_type::IndexType, name_list::retain_names};
use libra_policy_model::entity_type::CompiledTypeRestriction;
use std::{collections::HashSet, slice};

/// Why a metadata-index answer was not narrowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unnarrowed {
    /// The document is not one of the index's shapes.
    NotAnIndex,
    /// The document names attributes, and the attributes an entity the caller may see holds were
    /// not established to judge them by: an `AttributeList` without the detailed list read beside
    /// it, or attributes whose types could not be read.
    NoHolders,
    /// The document is one `Attribute`, and no entity the restriction shows holds it.
    Withheld,
}

/// An attribute that an allowed entity type shares with a type the restriction does not allow.
///
/// An entity of an allowed and a forbidden type is withheld whole, but the index lists its
/// attributes under both types, so such an attribute may be held by no entity the caller can see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shared {
    /// The attribute.
    pub attribute: ExpandedIri,
    /// The allowed types the index says hold it.
    pub types: Vec<ExpandedIri>,
}

/// The attributes an entity of allowed types alone holds, by IRI.
///
/// Read from the attribute index's detailed forms (NGSI-LD 5.7.9 and 5.7.10), whose entries name
/// the types holding each attribute. An attribute that only allowed types hold is held. One that
/// an allowed type shares with a forbidden one is held too, and named among the [`Shared`] ones,
/// until [`Holders::withhold`] removes it: the index alone cannot say whether an entity the
/// restriction shows holds it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Holders {
    held: HashSet<ExpandedIri>,
    shared: Vec<Shared>,
    /// Attributes no entity the restriction shows was found to hold under one type: the type, then
    /// the attribute.
    unheld: HashSet<(ExpandedIri, ExpandedIri)>,
}

impl Holders {
    /// The attributes an allowed type holds, by what the attribute index says.
    ///
    /// `index` is a detailed attribute list, or one `Attribute`, compacted under `context`. Returns
    /// `None` when it is neither, or an entry's types cannot be read: an attribute whose types are
    /// unknown cannot be shown to be held by an allowed one. An entry naming no type, or naming
    /// only types the restriction does not allow, holds nothing for this caller.
    #[must_use]
    pub fn read(index: &Value, restriction: &CompiledTypeRestriction, context: &ResolvedContext) -> Option<Holders> {
        let entries = match index {
            Value::Array(entries) => entries.as_slice(),
            Value::Object(_) => slice::from_ref(index),
            Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => return None,
        };
        let mut holders = Holders::default();

        for entry in entries {
            if IndexType::of(entry) != Some(IndexType::Attribute) {
                return None;
            }

            let types = type_names(entry)?;
            let allowed: Vec<ExpandedIri> = types
                .iter()
                .filter_map(|name| expand(name, context))
                .filter(|iri| restriction.allows(iri))
                .collect();

            let Some(iri) = name_of(entry, IndexMember::AttributeName, IndexMember::Id).and_then(|name| expand(name, context)) else {
                continue;
            };

            if allowed.is_empty() {
                continue;
            }

            // A name that does not expand counts as a forbidden type: it is removed from `typeNames`
            // like one, and cannot be shown to be none of the forbidden ones.
            if allowed.len() < types.len() {
                holders.shared.push(Shared {
                    attribute: iri.clone(),
                    types: allowed,
                });
            }

            holders.held.insert(iri);
        }

        Some(holders)
    }

    /// The attributes an allowed type shares with a forbidden one.
    pub fn shared(&self) -> impl Iterator<Item = &Shared> {
        self.shared.iter()
    }

    /// Withholds an attribute that no entity the restriction shows was found to hold.
    pub fn withhold(&mut self, attribute: &ExpandedIri) {
        self.held.remove(attribute);
    }

    /// The attributes a type index answer lists under an allowed type that a forbidden type
    /// shares, each with the one type it is listed under.
    ///
    /// An entity of an allowed and a forbidden type has its attributes listed under both, so such
    /// an attribute may be listed under the allowed type for that entity alone. An attribute no
    /// forbidden type holds is listed under the allowed type for an entity of allowed types alone,
    /// and is not named here. `document` is a detailed type list or one `EntityTypeInfo`,
    /// compacted under `context`; what cannot be read in it names nothing, and is left to
    /// [`filter`] to refuse.
    #[must_use]
    pub fn listed_under_types(&self, document: &Value, restriction: &CompiledTypeRestriction, context: &ResolvedContext) -> Vec<Shared> {
        let shared: HashSet<&ExpandedIri> = self.shared.iter().map(|shared| &shared.attribute).collect();
        let mut listed = Vec::new();

        let entries = match document {
            Value::Array(entries) => entries.as_slice(),
            Value::Object(_) => slice::from_ref(document),
            Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => &[],
        };

        for entry in entries {
            let names = match IndexType::of(entry) {
                Some(IndexType::EntityType) => attribute_names(entry),
                Some(IndexType::EntityTypeInfo) => detail_names(entry),
                Some(IndexType::EntityTypeList | IndexType::Attribute | IndexType::AttributeList) | None => continue,
            };

            let Some(entity_type) = type_of(entry, context).filter(|iri| restriction.allows(iri)) else {
                continue;
            };

            for attribute in names.into_iter().filter_map(|name| expand(name, context)) {
                if shared.contains(&attribute) {
                    listed.push(Shared {
                        attribute,
                        types: vec![entity_type.clone()],
                    });
                }
            }
        }

        listed
    }

    /// Withholds an attribute from what is listed under one type, when no entity of that type the
    /// restriction shows was found to hold it.
    pub fn withhold_under(&mut self, entity_type: &ExpandedIri, attribute: &ExpandedIri) {
        self.unheld.insert((entity_type.clone(), attribute.clone()));
    }

    /// Whether an allowed type holds the attribute `name` names under `context`.
    fn hold(&self, name: &str, context: &ResolvedContext) -> bool {
        expand(name, context).is_some_and(|iri| self.held.contains(&iri))
    }

    /// Whether the type index may list the attribute `name` names under `entity_type`: it does
    /// unless no entity of that type the restriction shows was found to hold it. A type or a name
    /// that cannot be read cannot be shown to hold anything.
    fn hold_under(&self, entity_type: Option<&ExpandedIri>, name: &str, context: &ResolvedContext) -> bool {
        match (entity_type, expand(name, context)) {
            (Some(entity_type), Some(attribute)) => !self.unheld.contains(&(entity_type.clone(), attribute)),
            (None, _) | (_, None) => false,
        }
    }
}

/// The names in an `EntityType`'s `attributeNames`, as far as they can be read.
fn attribute_names(entry: &Value) -> Vec<&str> {
    match IndexMember::AttributeNames.of(entry) {
        Ok(Some(Value::Array(names))) => names.iter().filter_map(Value::as_str).collect(),
        // JSON-LD compaction writes a one-element set as a bare value.
        Ok(Some(Value::String(name))) => vec![name.as_str()],
        Ok(Some(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::Object(_)) | None) | Err(_) => Vec::new(),
    }
}

/// The names of the attributes in an `EntityTypeInfo`'s `attributeDetails`, as far as they can be
/// read.
fn detail_names(entry: &Value) -> Vec<&str> {
    let details = match IndexMember::AttributeDetails.of(entry) {
        Ok(Some(Value::Array(details))) => details.as_slice(),
        Ok(Some(detail @ Value::Object(_))) => slice::from_ref(detail),
        Ok(Some(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_)) | None) | Err(_) => &[],
    };

    details
        .iter()
        .filter_map(|detail| name_of(detail, IndexMember::AttributeName, IndexMember::Id))
        .collect()
}

/// The type an `EntityType` or `EntityTypeInfo` describes, by its `id` before its `typeName`.
fn type_of(entry: &Value, context: &ResolvedContext) -> Option<ExpandedIri> {
    name_of(entry, IndexMember::Id, IndexMember::TypeName).and_then(|name| expand(name, context))
}

/// Removes from a metadata-index response every entity type the restriction does not allow, and
/// every attribute no allowed type holds.
///
/// The document is either a single index object or, for a detailed list, an array of them.
/// `holders` judges every attribute the document names: an `AttributeList`, which names no types
/// of its own, an `Attribute`, and the entries of a detailed attribute list. Returns the number of
/// names, entries and members removed.
///
/// # Errors
///
/// Returns [`Unnarrowed::NotAnIndex`] when the document is not a shape the index answers with,
/// [`Unnarrowed::NoHolders`] for attributes without `holders`, and [`Unnarrowed::Withheld`] for a
/// single `Attribute` no entity the restriction shows holds.
pub fn filter(document: &mut Value, restriction: &CompiledTypeRestriction, context: &ResolvedContext, holders: Option<&Holders>) -> Result<usize, Unnarrowed> {
    let allowed = |name: &str| allows(name, restriction, context);

    match document {
        Value::Array(entries) => filter_list(entries, allowed, context, holders),
        Value::Object(_) => filter_object(document, allowed, context, holders),
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => Err(Unnarrowed::NotAnIndex),
    }
}

/// Filters a detailed list, dropping a forbidden `EntityType` entry and an `Attribute` entry
/// `holders` does not hold.
///
/// A detailed type list is an array of `EntityType` objects; a detailed attribute list is an array
/// of `Attribute` objects. An `Attribute` that `holders` holds stays, with its `typeNames`
/// narrowed. A list holding anything else is not one the index answers with.
fn filter_list(entries: &mut Vec<Value>, allows: impl Fn(&str) -> bool, context: &ResolvedContext, holders: Option<&Holders>) -> Result<usize, Unnarrowed> {
    let mut narrowed = 0;

    for entry in entries.iter_mut() {
        narrowed += match IndexType::of(entry) {
            Some(IndexType::EntityType) => 0,
            Some(IndexType::Attribute) => {
                let narrowed = narrow_attribute(entry, &allows).ok_or(Unnarrowed::NotAnIndex)?;
                holders.ok_or(Unnarrowed::NoHolders)?;
                narrowed
            }
            Some(IndexType::EntityTypeList | IndexType::EntityTypeInfo | IndexType::AttributeList) | None => return Err(Unnarrowed::NotAnIndex),
        };
    }

    let before = entries.len();
    entries.retain(|entry| match IndexType::of(entry) {
        Some(IndexType::EntityType) => type_allowed(entry, &allows),
        _ => holders.is_some_and(|holders| held(entry, &allows, context, holders)),
    });
    narrowed += before - entries.len();

    // The attributes of an allowed type, each listed only while an entity of it the restriction
    // shows may hold it.
    for entry in entries.iter_mut().filter(|entry| IndexType::of(entry) == Some(IndexType::EntityType)) {
        let holders = holders.ok_or(Unnarrowed::NoHolders)?;
        let entity_type = type_of(entry, context);

        narrowed += retain_names(entry, IndexMember::AttributeNames, |name| {
            holders.hold_under(entity_type.as_ref(), name, context)
        })
        .ok_or(Unnarrowed::NotAnIndex)?;
    }

    Ok(narrowed)
}

/// Filters the type members of a single index object, by its `type`.
fn filter_object(document: &mut Value, allows: impl Fn(&str) -> bool, context: &ResolvedContext, holders: Option<&Holders>) -> Result<usize, Unnarrowed> {
    match IndexType::of(document).ok_or(Unnarrowed::NotAnIndex)? {
        IndexType::EntityTypeList => retain_names(document, IndexMember::TypeList, allows).ok_or(Unnarrowed::NotAnIndex),
        IndexType::Attribute => {
            let narrowed = narrow_attribute(document, &allows).ok_or(Unnarrowed::NotAnIndex)?;
            let holders = holders.ok_or(Unnarrowed::NoHolders)?;

            if held(document, &allows, context, holders) {
                Ok(narrowed)
            } else {
                Err(Unnarrowed::Withheld)
            }
        }
        IndexType::EntityTypeInfo => {
            let holders = holders.ok_or(Unnarrowed::NoHolders)?;

            filter_details(document, allows, context, holders).ok_or(Unnarrowed::NotAnIndex)
        }
        // Its names come without their types, so they are judged by the types the detailed list
        // gives them.
        IndexType::AttributeList => {
            let holders = holders.ok_or(Unnarrowed::NoHolders)?;

            retain_names(document, IndexMember::AttributeList, |name| holders.hold(name, context)).ok_or(Unnarrowed::NotAnIndex)
        }
        // The index returns an `EntityType` only as an entry of a detailed list. Alone, it is not a
        // document this module can show it has narrowed.
        IndexType::EntityType => Err(Unnarrowed::NotAnIndex),
    }
}

/// Narrows the `typeNames` of every `Attribute` in an `EntityTypeInfo`'s `attributeDetails`, and
/// drops each attribute `holders` does not hold under the type the document describes.
///
/// The type the document describes was checked against the restriction at request time, but each of its
/// attributes lists every type that carries it (NGSI-LD 5.2.26 and 5.2.28), and those include types
/// the restriction forbids. An attribute stays, whatever types are left, while an entity of the
/// type the document describes may hold it: one that only entities also of a forbidden type hold
/// is dropped once [`Holders::withhold_under`] has said so.
fn filter_details(document: &mut Value, allows: impl Fn(&str) -> bool, context: &ResolvedContext, holders: &Holders) -> Option<usize> {
    let entity_type = type_of(document, context);
    let held = |detail: &Value| {
        name_of(detail, IndexMember::AttributeName, IndexMember::Id).is_some_and(|name| holders.hold_under(entity_type.as_ref(), name, context))
    };
    let narrow = |detail: &mut Value| match IndexType::of(detail) {
        Some(IndexType::Attribute) => narrow_attribute(detail, &allows),
        Some(IndexType::EntityTypeList | IndexType::EntityType | IndexType::EntityTypeInfo | IndexType::AttributeList) | None => None,
    };

    match IndexMember::AttributeDetails.of_mut(document) {
        Ok(None) => Some(0),
        Ok(Some(Value::Array(details))) => {
            let narrowed = details.iter_mut().map(narrow).sum::<Option<usize>>()?;
            let before = details.len();
            details.retain(held);

            Some(narrowed + before - details.len())
        }
        // JSON-LD compaction writes a one-element set as the element itself.
        Ok(Some(detail @ Value::Object(_))) => {
            let narrowed = narrow(detail)?;

            if held(detail) {
                Some(narrowed)
            } else {
                *detail = Value::Array(Array::new());
                Some(narrowed + 1)
            }
        }
        // A repeated `attributeDetails` is one whose narrowing the broker's reader might not see.
        Ok(Some(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_))) | Err(_) => None,
    }
}

/// Narrows an `Attribute`'s `typeNames` to the allowed types, and removes what it counts over the
/// types removed.
///
/// `attributeCount` and `attributeTypes` (5.2.28) are aggregated over every instance with the
/// attribute's name, of every type. Once a forbidden type has left `typeNames` they still count its
/// instances, and nothing in the answer tells them apart, so both go. Both are optional (0..1), so
/// the entry stays a conformant `Attribute` without them. Returns how many names and members were
/// removed, or `None` when `typeNames` cannot be read.
fn narrow_attribute(entry: &mut Value, allows: impl Fn(&str) -> bool) -> Option<usize> {
    let removed = retain_names(entry, IndexMember::TypeNames, allows)?;

    if removed == 0 {
        return Some(0);
    }

    let aggregates = entry.as_object_mut().map_or(0, |object| {
        [IndexMember::AttributeCount, IndexMember::AttributeTypes]
            .into_iter()
            .map(|member| object.remove(member.as_str()).count())
            .sum()
    });

    Some(removed + aggregates)
}

/// Whether an `Attribute` entry is one `holders` holds, and one its own `typeNames` says an
/// allowed type holds.
///
/// Both, so an entry the holders were read from elsewhere cannot be listed under types it no
/// longer names.
fn held(entry: &Value, allows: impl Fn(&str) -> bool, context: &ResolvedContext, holders: &Holders) -> bool {
    holds_an_allowed_type(entry, allows) == Some(true)
        && name_of(entry, IndexMember::AttributeName, IndexMember::Id).is_some_and(|name| holders.hold(name, context))
}

/// Whether an `Attribute`'s `typeNames` names a type `allows` accepts, or `None` when it cannot be
/// read.
fn holds_an_allowed_type(entry: &Value, allows: impl Fn(&str) -> bool) -> Option<bool> {
    Some(type_names(entry)?.into_iter().any(allows))
}

/// The names in an `Attribute`'s `typeNames`, or `None` when it cannot be read.
///
/// An absent `typeNames` names no type: the detailed forms may leave it out, or give it empty when
/// the types are not known (5.7.11), and an attribute whose types are not known is not one an
/// allowed type can be shown to hold. A name that is not a string is one no type is known by.
fn type_names(entry: &Value) -> Option<Vec<&str>> {
    match IndexMember::TypeNames.of(entry).ok()? {
        None => Some(Vec::new()),
        Some(Value::Array(names)) => Some(names.iter().map(|name| name.as_str().unwrap_or_default()).collect()),
        // JSON-LD compaction writes a one-element set as a bare value.
        Some(Value::String(name)) => Some(vec![name.as_str()]),
        Some(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::Object(_)) => None,
    }
}

/// Whether the restriction allows the type an `EntityType` entry describes.
///
/// An entry whose name cannot be read cannot be shown allowed and is removed.
fn type_allowed(entry: &Value, allows: impl Fn(&str) -> bool) -> bool {
    name_of(entry, IndexMember::Id, IndexMember::TypeName).is_some_and(allows)
}

/// The name of what an index entry describes, from `preferred`, or from `fallback` when the entry
/// has no `preferred`.
///
/// An `EntityType` is named by its `id`, its fully qualified name (5.2.25), before its `typeName`.
/// An `Attribute` is named by its `attributeName` before its `id`, as the attribute enforcement
/// crate reads it: an attribute list names attributes, and an `id` a broker made up for the entry
/// rather than writing the attribute's IRI would match none of them. An entry naming neither has
/// no name, and neither does one naming either twice: the fallback is for an entry without the
/// preferred member, not for one whose preferred member cannot be read.
fn name_of(entry: &Value, preferred: IndexMember, fallback: IndexMember) -> Option<&str> {
    let name = match preferred.of(entry) {
        Ok(Some(name)) => Some(name),
        Ok(None) => fallback.of(entry).ok().flatten(),
        Err(_) => None,
    };

    name.and_then(Value::as_str)
}

/// Whether the restriction allows a name, by what it expands to rather than by how it is spelled.
fn allows(name: &str, restriction: &CompiledTypeRestriction, context: &ResolvedContext) -> bool {
    expand(name, context).is_some_and(|iri| restriction.allows(&iri))
}

/// What a name means under `context`.
fn expand(name: &str, context: &ResolvedContext) -> Option<ExpandedIri> {
    context.expand(&Term::new(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::{
        json,
        object::{Key, Object},
    };
    use libra_policy_model::{entity_type::TypeRestriction, member_on_write::MemberOnWrite, policy::PolicyId};
    use pretty_assertions::assert_eq;
    use std::sync::Arc;

    const CONTEXT: &str = r#"{
        "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
        "Vehicle": "https://uri.fiware.org/ns/data-models#Vehicle",
        "Building": "https://uri.fiware.org/ns/data-models#Building",
        "speed": "https://uri.fiware.org/ns/data-models#speed"
    }"#;

    fn context() -> Arc<ResolvedContext> {
        Arc::new(ResolvedContext::from_json(CONTEXT).expect("the test context should process"))
    }

    /// A member of an index object, read as the code under test reads it.
    fn member<'v>(document: &'v Value, name: &str) -> Option<&'v Value> {
        document.as_object()?.get_unique(name).ok()?
    }

    /// The first entry of a list.
    fn first(document: &Value) -> Option<&Value> {
        document.as_array()?.first()
    }

    /// A stand-in for the core context a pre-flight answer is compacted under: the default
    /// vocabulary, and the `ngsi-ld` prefix Scorpio writes an attribute's `id` with.
    fn core() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "ngsi-ld": "https://uri.etsi.org/ngsi-ld/"
            }"#,
        )
        .expect("the stand-in core context should process")
    }

    /// The document narrowed to Vehicle under the request's context, judged by the holders it
    /// names itself, as the layer judges a detailed list or one attribute, and a type document by
    /// holders that withhold nothing. No holder check is made, so an attribute a forbidden type
    /// shares stays held.
    fn narrowed(document: &mut Value) -> Result<usize, Unnarrowed> {
        let holders = Holders::read(document, &restriction(&["Vehicle"]), &context()).unwrap_or_default();

        filter(document, &restriction(&["Vehicle"]), &context(), Some(&holders))
    }

    fn restriction(allowed: &[&str]) -> CompiledTypeRestriction {
        TypeRestriction {
            allowed: allowed.iter().map(|name| Term::new(*name)).collect(),
            type_on_write: MemberOnWrite::Optional,
        }
        .compile(&PolicyId::new("test").unwrap(), &context())
        .expect("the test restriction should compile")
    }

    #[test]
    fn a_forbidden_type_leaves_the_type_list() {
        let mut document = json!({
            "id": "urn:ngsi-ld:EntityTypeList:1",
            "type": "EntityTypeList",
            "typeList": ["Vehicle", "Building"]
        });

        let removed = narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(removed, 1);
        assert_eq!(member(&document, "typeList"), Some(&json!(["Vehicle"])));
    }

    #[test]
    fn a_forbidden_type_entry_is_dropped_from_a_detailed_type_list() {
        let mut document = json!([
            { "id": "https://uri.fiware.org/ns/data-models#Vehicle", "type": "EntityType", "typeName": "Vehicle", "attributeNames": ["speed"] },
            { "id": "https://uri.fiware.org/ns/data-models#Building", "type": "EntityType", "typeName": "Building", "attributeNames": ["floors"] }
        ]);

        let removed = narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(removed, 1);
        let names: Vec<&str> = document
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| member(item, "typeName").and_then(Value::as_str))
            .collect();
        assert_eq!(names, vec!["Vehicle"]);
    }

    #[test]
    fn a_forbidden_type_leaves_an_attributes_type_names() {
        // GET /attributes with details: each Attribute names the types that have it.
        let mut document = json!([
            {
                "id": "https://uri.fiware.org/ns/data-models#speed",
                "type": "Attribute",
                "attributeName": "https://uri.fiware.org/ns/data-models#speed",
                "typeNames": ["Vehicle", "Building"]
            }
        ]);

        let removed = narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(removed, 1);
        assert_eq!(first(&document).and_then(|entry| member(entry, "typeNames")), Some(&json!(["Vehicle"])));
        assert_eq!(
            first(&document).and_then(|entry| member(entry, "attributeName")),
            Some(&json!("https://uri.fiware.org/ns/data-models#speed")),
            "the attribute dimension is left to its own crate"
        );
    }

    #[test]
    fn an_entry_named_by_fully_qualified_id_is_matched() {
        let mut document = json!([
            { "id": "https://uri.fiware.org/ns/data-models#Building", "type": "EntityType", "typeName": "Building" }
        ]);

        let removed = narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(removed, 1, "the forbidden type is dropped by its FQN id");
        assert_eq!(document.as_array().map(<[Value]>::len), Some(0));
    }

    #[test]
    fn a_name_that_does_not_expand_is_removed() {
        let mut document = json!({
            "id": "urn:ngsi-ld:EntityTypeList:1",
            "type": "EntityTypeList",
            "typeList": ["Vehicle", "@nonsense", 7]
        });

        let removed = narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(removed, 2);
        assert_eq!(member(&document, "typeList"), Some(&json!(["Vehicle"])));
    }

    #[test]
    fn a_forbidden_type_leaves_the_type_names_of_a_types_attribute_details() {
        // GET /types/Vehicle: Vehicle is allowed, but its `speed` attribute is shared with Building.
        let mut document = json!({
            "id": "https://uri.fiware.org/ns/data-models#Vehicle",
            "type": "EntityTypeInfo",
            "typeName": "Vehicle",
            "entityCount": 3,
            "attributeDetails": [
                {
                    "id": "https://uri.fiware.org/ns/data-models#speed",
                    "type": "Attribute",
                    "attributeName": "speed",
                    "typeNames": ["Vehicle", "Building"]
                }
            ]
        });

        let removed = narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(removed, 1);
        assert_eq!(
            member(&document, "attributeDetails")
                .and_then(first)
                .and_then(|detail| member(detail, "typeNames")),
            Some(&json!(["Vehicle"]))
        );
    }

    #[test]
    fn a_document_that_is_not_an_index_shape_is_not_passed_through() {
        let unrecognised = [
            json!({ "typeList": ["Vehicle", "Building"] }),
            json!({ "type": "Vehicle", "typeList": ["Building"] }),
            json!({ "type": "EntityType", "typeName": "Building" }),
            json!([{ "type": "EntityType", "typeName": "Vehicle" }, { "typeName": "Building" }]),
            json!({ "type": "Attribute", "typeNames": { "Building": 1 } }),
            json!({ "type": "EntityTypeInfo", "typeName": "Vehicle", "attributeDetails": [{ "typeNames": ["Building"] }] }),
            json!("Building"),
        ];

        for mut document in unrecognised {
            assert_eq!(narrowed(&mut document), Err(Unnarrowed::NotAnIndex), "{document}");
        }
    }

    /// The detailed attribute list a pre-flight reads, compacted under the core context as
    /// Scorpio compacts it: an attribute in the default vocabulary by a compact `id`, any other,
    /// and every type outside the core context, by its full IRI.
    fn details() -> Value {
        json!([
            {
                "id": "https://uri.fiware.org/ns/data-models#speed",
                "type": "Attribute",
                "attributeName": "https://uri.fiware.org/ns/data-models#speed",
                "typeNames": ["https://uri.fiware.org/ns/data-models#Vehicle", "https://uri.fiware.org/ns/data-models#Building"]
            },
            {
                "id": "ngsi-ld:default-context/vaultCode",
                "type": "Attribute",
                "attributeName": "vaultCode",
                "typeNames": ["https://uri.fiware.org/ns/data-models#Building"]
            },
            { "id": "ngsi-ld:default-context/plate", "type": "Attribute", "attributeName": "plate", "typeNames": [] },
            {
                "id": "urn:ngsi-ld:Attribute:odometer",
                "type": "Attribute",
                "attributeName": "odometer",
                "typeNames": ["https://uri.fiware.org/ns/data-models#Vehicle"]
            }
        ])
    }

    fn holders() -> Holders {
        Holders::read(&details(), &restriction(&["Vehicle"]), &core()).expect("a detailed attribute list")
    }

    #[test]
    fn an_attribute_list_keeps_only_the_names_an_allowed_type_holds() {
        // GET /attributes names attributes without their types. `vaultCode` is held only by
        // Building, `plate` by no type the list knows, and `location` is not in it at all.
        // `odometer` is known by its `attributeName`, whatever `id` the broker gave its entry.
        let mut document = json!({
            "id": "urn:ngsi-ld:AttributeList:1",
            "type": "AttributeList",
            "attributeList": ["speed", "vaultCode", "plate", "odometer", "location"]
        });

        let removed = filter(&mut document, &restriction(&["Vehicle"]), &context(), Some(&holders())).expect("a metadata-index document");

        assert_eq!(removed, 3);
        assert_eq!(
            member(&document, "attributeList"),
            Some(&json!(["speed", "odometer"])),
            "names are matched by IRI, whatever context each side was compacted under"
        );
    }

    #[test]
    fn an_attribute_list_without_holders_is_not_narrowed() {
        let mut document = json!({ "id": "urn:ngsi-ld:AttributeList:1", "type": "AttributeList", "attributeList": ["speed", "vaultCode"] });
        let before = document.clone();

        assert_eq!(filter(&mut document, &restriction(&["Vehicle"]), &context(), None), Err(Unnarrowed::NoHolders));
        assert_eq!(document, before);
    }

    #[test]
    fn holders_are_read_only_from_a_detailed_attribute_list() {
        let unreadable = [
            json!({ "id": "urn:ngsi-ld:AttributeList:1", "type": "AttributeList", "attributeList": ["speed"] }),
            json!([{ "id": "https://uri.fiware.org/ns/data-models#Vehicle", "type": "EntityType", "typeName": "Vehicle" }]),
            json!([{ "id": "ngsi-ld:default-context/speed", "type": "Attribute", "typeNames": { "Vehicle": 1 } }]),
            json!([{ "id": "ngsi-ld:default-context/speed", "typeNames": ["https://uri.fiware.org/ns/data-models#Vehicle"] }]),
        ];

        for details in unreadable {
            assert_eq!(Holders::read(&details, &restriction(&["Vehicle"]), &core()), None, "{details}");
        }
    }

    #[test]
    fn an_attribute_a_forbidden_type_shares_is_named_with_the_allowed_types_that_hold_it() {
        // `speed` is held by a Vehicle and a Building, `odometer` by a Vehicle alone, and
        // `vaultCode` by a Building alone: only the first can be held by entities the caller cannot
        // see while an allowed type is listed for it.
        let holders = holders();
        let shared: Vec<&Shared> = holders.shared().collect();

        assert_eq!(
            shared,
            vec![&Shared {
                attribute: ExpandedIri::new("https://uri.fiware.org/ns/data-models#speed"),
                types: vec![ExpandedIri::new("https://uri.fiware.org/ns/data-models#Vehicle")],
            }]
        );
    }

    #[test]
    fn a_type_name_that_does_not_expand_makes_an_attribute_shared() {
        let details = json!([
            { "id": "ngsi-ld:default-context/plate", "type": "Attribute", "attributeName": "plate", "typeNames": ["https://uri.fiware.org/ns/data-models#Vehicle", "@nonsense"] }
        ]);

        let holders = Holders::read(&details, &restriction(&["Vehicle"]), &core()).expect("a detailed attribute list");

        assert_eq!(holders.shared().count(), 1);
    }

    #[test]
    fn an_attribute_withheld_after_a_check_leaves_every_form() {
        let mut holders = holders();
        holders.withhold(&ExpandedIri::new("https://uri.fiware.org/ns/data-models#speed"));
        let mut list = json!({ "id": "urn:ngsi-ld:AttributeList:1", "type": "AttributeList", "attributeList": ["speed", "odometer"] });
        let mut single = json!({ "id": "urn:a", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle", "Building"] });
        let mut detailed = json!([single.clone()]);

        assert_eq!(filter(&mut list, &restriction(&["Vehicle"]), &context(), Some(&holders)), Ok(1));
        assert_eq!(member(&list, "attributeList"), Some(&json!(["odometer"])));
        assert_eq!(filter(&mut detailed, &restriction(&["Vehicle"]), &context(), Some(&holders)), Ok(2));
        assert_eq!(detailed, json!([]));
        assert_eq!(
            filter(&mut single, &restriction(&["Vehicle"]), &context(), Some(&holders)),
            Err(Unnarrowed::Withheld)
        );
    }

    #[test]
    fn holders_are_read_from_a_single_attribute_too() {
        let single = json!({ "id": "urn:a", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle", "Building"] });

        let holders = Holders::read(&single, &restriction(&["Vehicle"]), &context()).expect("an attribute");

        assert!(holders.hold("speed", &context()));
        assert_eq!(holders.shared().count(), 1);
    }

    #[test]
    fn the_type_index_names_each_shared_attribute_under_the_allowed_type_it_is_listed_under() {
        let types = json!([
            { "id": "https://uri.fiware.org/ns/data-models#Vehicle", "type": "EntityType", "typeName": "Vehicle", "attributeNames": ["speed", "odometer"] },
            { "id": "https://uri.fiware.org/ns/data-models#Building", "type": "EntityType", "typeName": "Building", "attributeNames": ["speed"] }
        ]);
        let vehicle = json!({
            "id": "https://uri.fiware.org/ns/data-models#Vehicle",
            "type": "EntityTypeInfo",
            "typeName": "Vehicle",
            "entityCount": 2,
            "attributeDetails": { "id": "urn:a", "type": "Attribute", "attributeName": "speed" }
        });
        let expected = vec![Shared {
            attribute: ExpandedIri::new("https://uri.fiware.org/ns/data-models#speed"),
            types: vec![ExpandedIri::new("https://uri.fiware.org/ns/data-models#Vehicle")],
        }];

        for document in [types, vehicle] {
            assert_eq!(
                holders().listed_under_types(&document, &restriction(&["Vehicle"]), &context()),
                expected,
                "{document}"
            );
        }
    }

    #[test]
    fn an_attribute_withheld_under_a_type_leaves_that_types_listings_alone() {
        let mut holders = holders();
        holders.withhold_under(
            &ExpandedIri::new("https://uri.fiware.org/ns/data-models#Vehicle"),
            &ExpandedIri::new("https://uri.fiware.org/ns/data-models#speed"),
        );
        let mut types = json!([
            { "id": "https://uri.fiware.org/ns/data-models#Vehicle", "type": "EntityType", "typeName": "Vehicle", "attributeNames": ["speed", "odometer"] }
        ]);
        let mut vehicle = json!({
            "id": "https://uri.fiware.org/ns/data-models#Vehicle",
            "type": "EntityTypeInfo",
            "typeName": "Vehicle",
            "entityCount": 2,
            "attributeDetails": { "id": "urn:a", "type": "Attribute", "attributeName": "speed" }
        });

        assert_eq!(filter(&mut types, &restriction(&["Vehicle"]), &context(), Some(&holders)), Ok(1));
        assert_eq!(first(&types).and_then(|entry| member(entry, "attributeNames")), Some(&json!(["odometer"])));
        assert_eq!(filter(&mut vehicle, &restriction(&["Vehicle"]), &context(), Some(&holders)), Ok(1));
        assert_eq!(member(&vehicle, "attributeDetails"), Some(&json!([])));
        assert_eq!(member(&vehicle, "entityCount"), Some(&json!(2)));
    }

    #[test]
    fn type_documents_naming_attributes_are_not_narrowed_without_holders() {
        for mut document in [
            json!([{ "id": "https://uri.fiware.org/ns/data-models#Vehicle", "type": "EntityType", "typeName": "Vehicle", "attributeNames": ["speed"] }]),
            json!({ "id": "https://uri.fiware.org/ns/data-models#Vehicle", "type": "EntityTypeInfo", "typeName": "Vehicle", "entityCount": 1 }),
        ] {
            assert_eq!(
                filter(&mut document, &restriction(&["Vehicle"]), &context(), None),
                Err(Unnarrowed::NoHolders),
                "{document}"
            );
        }
    }

    #[test]
    fn attributes_without_holders_are_not_narrowed() {
        for mut document in [
            json!([{ "id": "urn:a", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle"] }]),
            json!({ "id": "urn:a", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle"] }),
        ] {
            assert_eq!(
                filter(&mut document, &restriction(&["Vehicle"]), &context(), None),
                Err(Unnarrowed::NoHolders),
                "{document}"
            );
        }
    }

    #[test]
    fn an_attribute_only_forbidden_types_hold_leaves_a_detailed_list() {
        // GET /attributes?details=true: `vaultCode` would be listed with no types left, its name
        // still telling the caller what a Building carries.
        let mut document = json!([
            { "id": "urn:ngsi-ld:Attribute:vaultCode", "type": "Attribute", "attributeName": "vaultCode", "attributeCount": 3, "typeNames": ["Building"] },
            { "id": "https://uri.fiware.org/ns/data-models#speed", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle"] }
        ]);

        assert_eq!(narrowed(&mut document), Ok(3), "a type name, a count and an entry");
        assert_eq!(
            document,
            json!([{ "id": "https://uri.fiware.org/ns/data-models#speed", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle"] }])
        );
    }

    #[test]
    fn an_attribute_whose_types_are_not_known_leaves_a_detailed_list() {
        // NGSI-LD 5.7.11 lets a broker give `typeNames` empty when a registration does not say.
        let mut document = json!([
            { "id": "urn:ngsi-ld:Attribute:a", "type": "Attribute", "attributeName": "a", "typeNames": [] },
            { "id": "urn:ngsi-ld:Attribute:b", "type": "Attribute", "attributeName": "b" },
            { "id": "urn:ngsi-ld:Attribute:c", "type": "Attribute", "attributeName": "c", "typeNames": ["@nonsense"] },
            { "id": "urn:ngsi-ld:Attribute:d", "type": "Attribute", "attributeName": "d", "typeNames": "Vehicle" }
        ]);

        narrowed(&mut document).expect("a metadata-index document");

        assert_eq!(
            document,
            json!([{ "id": "urn:ngsi-ld:Attribute:d", "type": "Attribute", "attributeName": "d", "typeNames": "Vehicle" }]),
            "only the attribute an allowed type holds stays, its one type compacted to a bare name"
        );
    }

    #[test]
    fn a_shared_attribute_loses_the_count_and_kinds_its_forbidden_holders_add() {
        // GET /attributes/speed: Scorpio counts the Building's `speed` with the Vehicle's, and lists
        // the Relationship only a Building has.
        let mut document = json!({
            "id": "https://uri.fiware.org/ns/data-models#speed",
            "type": "Attribute",
            "attributeCount": 2,
            "attributeName": "speed",
            "attributeTypes": ["Property", "Relationship"],
            "typeNames": ["Building", "Vehicle"]
        });

        assert_eq!(narrowed(&mut document), Ok(3));
        assert_eq!(
            document,
            json!({ "id": "https://uri.fiware.org/ns/data-models#speed", "type": "Attribute", "attributeName": "speed", "typeNames": ["Vehicle"] })
        );
    }

    #[test]
    fn an_attribute_only_allowed_types_hold_keeps_its_count_and_kinds() {
        let mut document = json!({
            "id": "https://uri.fiware.org/ns/data-models#speed",
            "type": "Attribute",
            "attributeCount": 1,
            "attributeName": "speed",
            "attributeTypes": ["Property"],
            "typeNames": ["Vehicle"]
        });
        let before = document.clone();

        assert_eq!(narrowed(&mut document), Ok(0));
        assert_eq!(document, before);
    }

    #[test]
    fn a_single_attribute_no_allowed_type_holds_is_withheld() {
        for type_names in [json!(["Building"]), json!([]), json!("Building")] {
            let mut document = json!({
                "id": "ngsi-ld:default-context/vaultCode",
                "type": "Attribute",
                "attributeName": "vaultCode",
                "typeNames": type_names
            });

            assert_eq!(narrowed(&mut document), Err(Unnarrowed::Withheld), "{document}");
        }

        let mut without_types = json!({ "id": "ngsi-ld:default-context/vaultCode", "type": "Attribute", "attributeName": "vaultCode" });
        assert_eq!(narrowed(&mut without_types), Err(Unnarrowed::Withheld));
    }

    #[test]
    fn an_attribute_of_an_allowed_type_stays_in_its_details_whatever_its_types_say() {
        // GET /types/Vehicle: the path's type was allowed at request time and holds every attribute
        // it details, so none is withheld for what its `typeNames` lists.
        let mut document = json!({
            "id": "https://uri.fiware.org/ns/data-models#Vehicle",
            "type": "EntityTypeInfo",
            "typeName": "Vehicle",
            "entityCount": 1,
            "attributeDetails": {
                "id": "https://uri.fiware.org/ns/data-models#speed",
                "type": "Attribute",
                "attributeName": "speed",
                "attributeTypes": ["Property", "Relationship"],
                "typeNames": ["Building"]
            }
        });

        assert_eq!(narrowed(&mut document), Ok(2));
        assert_eq!(
            member(&document, "attributeDetails"),
            Some(&json!({ "id": "https://uri.fiware.org/ns/data-models#speed", "type": "Attribute", "attributeName": "speed", "typeNames": [] }))
        );
    }

    #[test]
    fn an_entry_naming_its_id_twice_is_removed_rather_than_judged_by_its_type_name() {
        let mut entry = Object::new();
        entry.push(Key::from("id"), json!("https://uri.fiware.org/ns/data-models#Vehicle"));
        entry.push(Key::from("id"), json!("https://uri.fiware.org/ns/data-models#Building"));
        entry.push(Key::from("type"), json!("EntityType"));
        entry.push(Key::from("typeName"), json!("Vehicle"));
        let mut document = Value::Array(vec![Value::Object(entry)].into());

        assert_eq!(narrowed(&mut document), Ok(1));
        assert_eq!(document.as_array().map(<[Value]>::len), Some(0));
    }
}
