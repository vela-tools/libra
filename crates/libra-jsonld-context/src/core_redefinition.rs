//! Which core terms a caller's context may not give another meaning.
//!
//! Libra composes the core context last and reads a core term with its core definition. A broker
//! that resolved the caller's definition instead, with a positional rule, would store what Libra
//! judged as `location` under the caller's IRI, so a caller context that defines a core term with
//! another IRI is refused.
//!
//! The refusal guards terms Libra judges by their IRI. The members of a `geoQ` (NGSI-LD clause
//! 5.2.13) and of a `GeoJSON` answer are core terms too, but every reader of them in Libra takes them
//! by their JSON key and never expands them, so a caller's definition of one changes nothing Libra
//! decides. The Smart Data Models context defines `coordinates` and `bbox` with a `geojson` prefix it
//! never defines, and `features` with an IRI of its own; refusing that would refuse every request
//! sending the most widely used data-model context, for terms no decision reads.
//!
//! A context written against an earlier core release may also restate a core term with the IRI that
//! release gave it, as the Smart Data Models context does for `description` and `title`. That is not
//! a meaning the caller chose: the core context is protected and last (clause 4.4), so a broker
//! applying it reads the term as release 1.9 does, and so does Libra. It is accepted.

use crate::{core_context::EARLIER_MEANINGS, error::ContextError};
use libra_jsonld_term_expansion::{
    name::{ExpandedIri, Term},
    resolved::ResolvedContext,
};

/// The core terms Libra reads by key and never by IRI: the `geoQ` members of NGSI-LD clause
/// 5.2.13, and the members of a `GeoJSON` answer.
const READ_BY_KEY: [&str; 6] = ["geometry", "coordinates", "georel", "geoproperty", "bbox", "features"];

/// Refuses a caller context that defines a core term Libra judges by IRI with another IRI.
///
/// Restating a core term with its own IRI, as a context that imports the core one does, is
/// accepted, and so is restating it in the core namespace over `http`, which expansion records as
/// the core IRI, and restating it with the IRI an earlier core release gave it.
///
/// # Errors
///
/// Returns [`ContextError::RedefinesCoreTerm`] naming the first such term.
pub fn refuse_core_redefinition(core: &ResolvedContext, caller: &ResolvedContext) -> Result<(), ContextError> {
    caller
        .defined_terms()
        .find(|term| {
            let restated = caller.expand(term);
            is_judged_by_iri(term) && core.defines(term) && restated != core.expand(term) && !is_earlier_meaning(term, restated.as_ref())
        })
        .map_or(Ok(()), |term| Err(ContextError::RedefinesCoreTerm { term }))
}

/// Whether some decision in Libra reads `term` through its expansion.
fn is_judged_by_iri(term: &Term) -> bool {
    !READ_BY_KEY.contains(&term.as_str())
}

/// Whether `restated` is the IRI an earlier core release gave `term`.
fn is_earlier_meaning(term: &Term, restated: Option<&ExpandedIri>) -> bool {
    restated.is_some_and(|restated| {
        EARLIER_MEANINGS
            .iter()
            .any(|(earlier_term, earlier)| *earlier_term == term.as_str() && *restated == ExpandedIri::new(*earlier))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_context::process;
    use jstrict::{Parse, Value};

    fn context(definitions: &str) -> ResolvedContext {
        let (value, _) = Value::parse_str(definitions).expect("the test context parses");
        ResolvedContext::from_value(&value).expect("the test context processes")
    }

    fn core() -> ResolvedContext {
        process().expect("the embedded core context processes")
    }

    #[test]
    fn a_core_term_given_another_iri_is_refused() {
        let caller = context(r#"{ "location": "https://example.test/probe#location" }"#);

        let refused = refuse_core_redefinition(&core(), &caller);

        assert!(matches!(refused, Err(ContextError::RedefinesCoreTerm { term }) if term == Term::new("location")));
    }

    #[test]
    fn the_smart_data_models_definition_of_coordinates_is_accepted() {
        // The prefix is never defined, so JSON-LD reads `geojson:coordinates` as an absolute IRI.
        let caller = context(r#"{ "coordinates": { "@container": "@list", "@id": "geojson:coordinates" } }"#);

        assert!(refuse_core_redefinition(&core(), &caller).is_ok());
    }

    #[test]
    fn every_geo_query_member_may_be_given_another_iri() {
        let caller = context(
            r#"{
            "coordinates": "https://example.test/probe#coordinates",
            "geometry": "https://example.test/probe#geometry",
            "georel": "https://example.test/probe#georel",
            "geoproperty": "https://example.test/probe#geoproperty"
        }"#,
        );

        assert!(refuse_core_redefinition(&core(), &caller).is_ok());
    }

    #[test]
    fn a_geo_query_member_beside_a_redefined_core_term_does_not_hide_the_refusal() {
        let caller = context(
            r#"{
            "coordinates": "geojson:coordinates",
            "location": "https://example.test/probe#location"
        }"#,
        );

        let refused = refuse_core_redefinition(&core(), &caller);

        assert!(matches!(refused, Err(ContextError::RedefinesCoreTerm { term }) if term == Term::new("location")));
    }

    #[test]
    fn the_smart_data_models_restatements_are_accepted() {
        // As the Smart Data Models context writes them: release 1.0's IRIs, an undefined `geojson`
        // prefix, and an IRI of its own for `features`.
        let caller = context(
            r#"{
            "description": "https://uri.etsi.org/ngsi-ld/description",
            "title": "https://uri.etsi.org/ngsi-ld/title",
            "properties": "https://uri.etsi.org/ngsi-ld/properties",
            "bbox": { "@container": "@list", "@id": "geojson:bbox" },
            "features": "https://smart-data-models.github.io/data-models/terms.jsonld#/definitions/features"
        }"#,
        );

        assert!(refuse_core_redefinition(&core(), &caller).is_ok());
    }

    #[test]
    fn an_earlier_meaning_of_one_term_does_not_cover_another() {
        // `title` had this IRI in release 1.0, `description` never did.
        let caller = context(r#"{ "description": "https://uri.etsi.org/ngsi-ld/title" }"#);

        let refused = refuse_core_redefinition(&core(), &caller);

        assert!(matches!(refused, Err(ContextError::RedefinesCoreTerm { term }) if term == Term::new("description")));
    }

    #[test]
    fn a_core_term_release_1_9_added_given_another_iri_is_refused() {
        let caller = context(r#"{ "scope": "https://example.test/probe#scope" }"#);

        let refused = refuse_core_redefinition(&core(), &caller);

        assert!(matches!(refused, Err(ContextError::RedefinesCoreTerm { term }) if term == Term::new("scope")));
    }

    #[test]
    fn a_term_the_core_context_does_not_define_is_the_callers() {
        let caller = context(r#"{ "Sensor": "https://example.test/probe#Sensor" }"#);

        assert!(refuse_core_redefinition(&core(), &caller).is_ok());
    }
}
