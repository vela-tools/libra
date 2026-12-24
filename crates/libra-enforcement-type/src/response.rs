//! Filtering a successful answer to the allowed entity types.
//!
//! Three answers carry types the request side cannot narrow. A metadata index aggregates over every
//! instance (see [`crate::index`]). A join answer (NGSI-LD clause 4.5.23) holds the entities the
//! queried ones link to, of whatever type those are. And a list of entities answering a query holds
//! whatever the broker matched: an entity of two types is matched by a selection naming either
//! (clause 4.17), so `type=Vehicle` answers with an entity that is also of a forbidden type. All
//! three are filtered here on the way back, and withheld whole when they cannot be read.

use crate::{
    document::types_of,
    error::TypeError,
    holding::HolderCheck,
    index::{self, Holders, Unnarrowed},
    names,
};
use axum::response::Response;
use http::StatusCode;
use libra_enforcement_member::{location::Location, unfilterable::unfilterable_reason};
use libra_jsonld_term_expansion::resolved::ResolvedContext;
use libra_ngsi_ld_entity_document::{
    entities::{Entity, retain_entities},
    linked::{Visibility, judge_linked},
    unwalkable::Unwalkable,
};
use libra_ngsi_ld_operation::resource::Resource;
use libra_ngsi_ld_query::linked_entity::JoinMode;
use libra_ngsi_ld_representation::accept::GeoJsonAnswer;
use libra_policy_model::entity_type::CompiledTypeRestriction;
use libra_response_json::{
    results_count::withhold_count,
    rewrite::{Answer, read, rewrite},
    withheld::WithheldResults,
};
use tracing::debug;

/// Where the attributes an entity the caller may see holds are read from, for an answer of the
/// metadata index.
#[derive(Debug)]
pub enum Holding<'a> {
    /// Nowhere: the answer is the plain type list, which names no attributes.
    Unneeded,
    /// The detailed list read and checked beside a request for an attribute list, which names no
    /// types of its own.
    Read(Holders),
    /// The answer itself, a detailed attribute list or one attribute, checked against the broker
    /// before it is narrowed.
    Answer(HolderCheck<'a>),
    /// The detailed attribute list read beside a request for the detailed type list or one type,
    /// which says which attributes a forbidden type shares, and the broker, asked about each of
    /// them the answer lists under an allowed type.
    Types {
        /// The holders the detailed attribute list names.
        holders: Holders,
        /// The broker to ask.
        check: HolderCheck<'a>,
    },
}

/// Removes from a metadata-index response every entity type the restriction does not allow, and
/// every attribute no entity the restriction shows holds.
///
/// `resource` is the one the request addressed, and `holding` says where the attributes such an
/// entity holds are read from (see [`Holders`]). An answer to `/attributes/{attr}` about an
/// attribute no such entity holds is withheld, and so is the broker's 404 for one it does not
/// know: both are answered with the same 404 of Libra's own, so the two cannot be told apart.
///
/// # Errors
///
/// Returns [`TypeError::AttributeWithheld`] for a withheld answer to `/attributes/{attr}`,
/// [`TypeError::UnknownHolders`] when the broker cannot be asked who holds an attribute, and
/// [`TypeError::Unfilterable`] when the body cannot be read, is not an index document, names
/// attributes whose holders were not established, or is a single attribute withheld from any other
/// request.
pub async fn filter_index_response(
    response: Response,
    resource: &Resource,
    restriction: &CompiledTypeRestriction,
    context: &ResolvedContext,
    holding: Holding<'_>,
    max_body_bytes: usize,
) -> Result<Response, TypeError> {
    if response.status() == StatusCode::NOT_FOUND && matches!(resource, Resource::Attribute { .. }) {
        return Err(withheld_attribute(resource));
    }

    let mut parsed = match read(response, GeoJsonAnswer::Unasked, max_body_bytes)
        .await
        .map_err(|unreadable| TypeError::Unfilterable { reason: unreadable.reason() })?
    {
        Answer::Passed(response) => return Ok(response),
        Answer::Parsed(parsed) => parsed,
    };

    let holders = match holding {
        Holding::Unneeded => None,
        Holding::Read(holders) => Some(holders),
        // Read before the answer is narrowed, which removes the types that make an attribute shared.
        Holding::Answer(check) => match Holders::read(parsed.document(), restriction, context) {
            Some(mut holders) => {
                check.confirm(&mut holders, restriction).await?;
                Some(holders)
            }
            None => None,
        },
        Holding::Types { mut holders, check } => {
            let listed = holders.listed_under_types(parsed.document(), restriction, context);
            check.confirm_under_types(&mut holders, &listed, restriction).await?;
            Some(holders)
        }
    };

    let removed = index::filter(parsed.document_mut(), restriction, context, holders.as_ref()).map_err(|unnarrowed| match unnarrowed {
        Unnarrowed::NotAnIndex => TypeError::Unfilterable {
            reason: "the response is not a metadata-index document",
        },
        Unnarrowed::NoHolders => TypeError::Unfilterable {
            reason: "the response names attributes whose holders were not established",
        },
        Unnarrowed::Withheld => withheld_attribute(resource),
    })?;
    debug!(removed, "narrowed the metadata index to the allowed types");

    Ok(parsed.write())
}

/// The refusal for an attribute answer the restriction withholds whole.
///
/// Only `/attributes/{attr}` answers with one attribute, and it answers 404 with the name the
/// caller sent: a 403 here would tell the caller that a forbidden type holds the attribute.
fn withheld_attribute(resource: &Resource) -> TypeError {
    let Resource::Attribute { attribute } = resource else {
        return TypeError::Unfilterable {
            reason: "a metadata-index listing was answered with a single attribute",
        };
    };

    // Cloned because the error owns the name and the operation keeps its own.
    TypeError::AttributeWithheld { attribute: attribute.clone() }
}

/// Withholds every linked entity of a join answer that is not of an allowed type.
///
/// # Errors
///
/// Returns [`TypeError::Unfilterable`] when the body cannot be read or its linked entities cannot
/// be walked.
pub async fn filter_join_response(
    response: Response,
    asked: GeoJsonAnswer,
    restriction: &CompiledTypeRestriction,
    context: &ResolvedContext,
    mode: JoinMode,
    max_body_bytes: usize,
) -> Result<Response, TypeError> {
    rewrite(response, asked, max_body_bytes, |document, media_type| {
        let withheld = judge_linked(document, media_type, mode, |entity| judge_entity(entity, restriction, context))?;
        debug!(withheld, "withheld the linked entities outside the allowed types");

        Ok::<(), Unwalkable>(())
    })
    .await
    .map_err(|error| TypeError::Unfilterable {
        reason: unfilterable_reason(&error),
    })
}

/// Withholds every entity of a query answer that is not of an allowed type, and every linked entity
/// of it too when the query asked for a `join`.
///
/// Each entity is judged as a read of it by identifier is: shown only when every one of its types
/// is allowed. A `FeatureCollection` is judged Feature by Feature. The broker's count of the
/// results is removed, because it counts the withheld ones too, and the number withheld is recorded
/// on the answer for the paging above.
///
/// # Errors
///
/// Returns [`TypeError::Unfilterable`] when the body cannot be read, its entities cannot be walked,
/// or it is a single entity of a type outside the restriction rather than a list.
pub async fn filter_query_response(
    mut response: Response,
    asked: GeoJsonAnswer,
    restriction: &CompiledTypeRestriction,
    context: &ResolvedContext,
    join: Option<JoinMode>,
    max_body_bytes: usize,
) -> Result<Response, TypeError> {
    withhold_count(response.headers_mut());
    let mut results_withheld = 0;

    let mut response = rewrite(response, asked, max_body_bytes, |document, media_type| {
        results_withheld = retain_entities(document, media_type, |entity| judge_entity(entity, restriction, context))?;
        debug!(withheld = results_withheld, "withheld the entities outside the allowed types");

        if let Some(mode) = join {
            let withheld = judge_linked(document, media_type, mode, |entity| judge_entity(entity, restriction, context))?;
            debug!(withheld, "withheld the linked entities outside the allowed types");
        }

        Ok::<(), Unwalkable>(())
    })
    .await
    .map_err(|error| TypeError::Unfilterable {
        reason: unfilterable_reason(&error),
    })?;

    // Only the results the query matched: a linked entity nested by a join is not a result.
    WithheldResults::record(response.extensions_mut(), results_withheld);

    Ok(response)
}

/// Judges one entity of an answer by its types: shown when every one of them, expanded under the
/// request's context, is allowed, and withheld otherwise.
///
/// Every type is required for the reason a write is checked against every type: an entity of two
/// types, one of them forbidden, is an entity of the forbidden type. One whose type is missing,
/// unreadable or meaningless under the context cannot be shown to be allowed, and neither can one
/// whose members cannot be read without picking one of two occurrences.
pub(crate) fn judge_entity(mut entity: Entity<'_>, restriction: &CompiledTypeRestriction, context: &ResolvedContext) -> Visibility {
    let Ok(Some(members)) = entity.members() else {
        return Visibility::Withhold;
    };

    let Ok(types) = types_of(members, context, &Location::LinkedEntity) else {
        return Visibility::Withhold;
    };

    let allowed = !types.is_empty() && types.iter().all(|name| names::allows(restriction, name, context).unwrap_or(false));

    if allowed { Visibility::Show } else { Visibility::Withhold }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::{Value, json};
    use libra_jsonld_term_expansion::name::Term;
    use libra_ngsi_ld_representation::accept::MediaType;
    use libra_policy_model::{entity_type::TypeRestriction, member_on_write::MemberOnWrite, policy::PolicyId};
    use pretty_assertions::assert_eq;

    /// The core context's keyword aliases, which every request's context carries, and two types.
    fn context() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "id": "@id",
                "type": "@type",
                "Vehicle": "https://uri.fiware.org/ns/data-models#Vehicle",
                "Building": "https://uri.fiware.org/ns/data-models#Building"
            }"#,
        )
        .expect("the test context should process")
    }

    fn vehicles() -> CompiledTypeRestriction {
        TypeRestriction {
            allowed: vec![Term::new("Vehicle")],
            type_on_write: MemberOnWrite::Optional,
        }
        .compile(&PolicyId::new("test").unwrap(), &context())
        .expect("the test restriction should compile")
    }

    fn judge(document: &mut Value, mode: JoinMode) -> Result<usize, Unwalkable> {
        let (restriction, context) = (vehicles(), context());

        judge_linked(document, MediaType::Json, mode, |entity| judge_entity(entity, &restriction, &context))
    }

    #[test]
    fn a_linked_entity_of_a_forbidden_type_is_withheld_and_its_relationship_kept() {
        let mut document = json!([{ "id": "urn:v", "type": "Vehicle",
            "locatedIn": { "type": "Relationship", "object": "urn:b", "entity": { "id": "urn:b", "type": "Building" } } }]);

        assert_eq!(judge(&mut document, JoinMode::Inline), Ok(1));
        assert_eq!(
            document,
            json!([{ "id": "urn:v", "type": "Vehicle", "locatedIn": { "type": "Relationship", "object": "urn:b" } }])
        );
    }

    #[test]
    fn a_linked_entity_of_an_allowed_type_is_shown_by_whatever_name_it_has() {
        let mut document = json!([
            { "id": "urn:v", "type": "Vehicle" },
            { "id": "urn:w", "type": "https://uri.fiware.org/ns/data-models#Vehicle" },
            { "id": "urn:b", "type": "Building" }
        ]);

        assert_eq!(judge(&mut document, JoinMode::Flat), Ok(1));
        assert_eq!(
            document,
            json!([{ "id": "urn:v", "type": "Vehicle" }, { "id": "urn:w", "type": "https://uri.fiware.org/ns/data-models#Vehicle" }])
        );
    }

    #[test]
    fn a_linked_entity_without_a_readable_allowed_type_is_withheld() {
        let mut document = json!([
            { "id": "urn:none" },
            { "id": "urn:number", "type": 7 },
            { "id": "urn:both", "type": ["Vehicle", "Building"] }
        ]);

        assert_eq!(judge(&mut document, JoinMode::Flat), Ok(3));
        assert_eq!(document, json!([]));
    }
}
