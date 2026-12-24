//! The IRIs one NGSI-LD name has across the releases of the core context.
//!
//! The core context is implicit, protected and last (NGSI-LD clause 4.4), so a name it covers has
//! one meaning in every request. A broker can still read the name under another release than the one
//! Libra embeds. Stellio 2.40.0 appends no core context to a request naming a context that defines
//! `datasetId`, which every release does and the Smart Data Models context does too. Orion-LD 1.14.0
//! applies what release 1.0 defines and later releases dropped. The attribute is then stored, or an
//! answer written, under the IRI that release gives the name.
//!
//! A release does one of three things with a name:
//! - it defines it in the core namespace, as release 1.0 does `title` and `name`;
//! - it leaves it to the vocabulary, which puts it in the default context, as release 1.9 does
//!   `name` and release 1.0 every term added since;
//! - it defines it elsewhere, as release 1.9 does `title`, in Dublin Core, and the `GeoJSON` members.
//!
//! The first two follow from the name alone, whatever release a broker applies. The third is read
//! from the core context, except for the one name the Smart Data Models context gives an IRI no
//! release does ([`SMART_DATA_MODELS_FEATURES`]).

use crate::{
    name::{CORE_NAMESPACE, ExpandedIri, Term},
    resolved::ResolvedContext,
};

/// The default context, below [`CORE_NAMESPACE`]: where a name no context defines expands.
const DEFAULT_CONTEXT: &str = "default-context/";

/// The core term the Smart Data Models context gives an IRI of its own, and that IRI.
///
/// Its other restatements of a core term are release 1.0's, and its `geojson:bbox` and
/// `geojson:coordinates` read as the core IRIs once the core context defines the prefix.
const SMART_DATA_MODELS_FEATURES: (&str, &str) = ("features", "https://smart-data-models.github.io/data-models/terms.jsonld#/definitions/features");

/// The other IRIs that the name `iri` stands for has under some release of the core context.
///
/// `core` is the core context alone. An IRI that stands for no name of the core context or
/// of the default one, such as a data model's, has no other.
///
/// The answer is for hiding an attribute wherever a broker filed it. It is no ground for allowing
/// one: a policy that allows an IRI says nothing about the others.
#[must_use]
pub fn other_iris(iri: &ExpandedIri, core: &ResolvedContext) -> Vec<ExpandedIri> {
    let Some(name) = name_of(iri, core) else {
        return Vec::new();
    };

    let in_core_namespace = format!("{}{name}", CORE_NAMESPACE.as_str());
    let in_default_context = format!("{}{DEFAULT_CONTEXT}{name}", CORE_NAMESPACE.as_str());
    let (term, smart_data_models) = SMART_DATA_MODELS_FEATURES;

    let mut others: Vec<ExpandedIri> = [in_core_namespace, in_default_context]
        .into_iter()
        .chain((name.as_str() == term).then(|| smart_data_models.to_owned()))
        .map(ExpandedIri::new)
        .chain(core.expand(&name))
        .filter(|other| other != iri)
        .collect();
    others.sort();
    others.dedup();

    others
}

/// The name a release of the core context gives `iri`, if one does.
///
/// The term the core context defines comes first: `ngsi-ld:hasDataset` is `dataset`, and what is
/// left of it after the namespace is a name nobody writes.
fn name_of(iri: &ExpandedIri, core: &ResolvedContext) -> Option<Term> {
    let (term, smart_data_models) = SMART_DATA_MODELS_FEATURES;
    if iri.as_str() == smart_data_models {
        return Some(Term::new(term));
    }

    core.defined_terms().find(|term| core.expand(term).as_ref() == Some(iri)).or_else(|| {
        let below = iri.as_str().strip_prefix(CORE_NAMESPACE.as_str())?;
        let name = below.strip_prefix(DEFAULT_CONTEXT).unwrap_or(below);

        (!name.is_empty()).then(|| Term::new(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// The core context's shape: a term outside the core namespace, one named otherwise than its
    /// IRI ends, one that is plain, and the vocabulary. The embedded document itself is held to the
    /// same rule where it lives, in `libra-jsonld-context`.
    fn core() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "title": "http://purl.org/dc/terms/title",
                "features": "https://purl.org/geojson/vocab#features",
                "dataset": "https://uri.etsi.org/ngsi-ld/hasDataset",
                "location": "https://uri.etsi.org/ngsi-ld/location"
            }"#,
        )
        .unwrap()
    }

    fn others(iri: &str) -> Vec<String> {
        other_iris(&ExpandedIri::new(iri), &core())
            .iter()
            .map(|other| other.as_str().to_owned())
            .collect()
    }

    /// Every IRI of a group has the rest of the group as its others.
    fn assert_one_name(iris: &[&str]) {
        for iri in iris {
            let mut rest: Vec<&str> = iris.iter().copied().filter(|other| other != iri).collect();
            rest.sort_unstable();
            assert_eq!(others(iri), rest, "{iri}");
        }
    }

    #[test]
    fn a_term_moved_out_of_the_core_namespace_is_found_from_each_of_its_iris() {
        assert_one_name(&[
            "http://purl.org/dc/terms/title",
            "https://uri.etsi.org/ngsi-ld/title",
            "https://uri.etsi.org/ngsi-ld/default-context/title",
        ]);
    }

    #[test]
    fn a_term_only_some_releases_define_is_found_from_each_of_its_iris() {
        // `name` is release 1.0's. The core context here does not define it, as release 1.9 does not.
        assert_one_name(&["https://uri.etsi.org/ngsi-ld/name", "https://uri.etsi.org/ngsi-ld/default-context/name"]);
        assert_one_name(&["https://uri.etsi.org/ngsi-ld/location", "https://uri.etsi.org/ngsi-ld/default-context/location"]);
    }

    #[test]
    fn a_term_named_otherwise_than_its_iri_ends_is_found_by_its_name() {
        assert_eq!(
            others("https://uri.etsi.org/ngsi-ld/hasDataset"),
            ["https://uri.etsi.org/ngsi-ld/dataset", "https://uri.etsi.org/ngsi-ld/default-context/dataset"]
        );
        assert_eq!(
            others("https://uri.etsi.org/ngsi-ld/default-context/dataset"),
            ["https://uri.etsi.org/ngsi-ld/dataset", "https://uri.etsi.org/ngsi-ld/hasDataset"]
        );
    }

    #[test]
    fn the_iri_the_smart_data_models_give_features_is_one_of_its_iris() {
        assert_one_name(&[
            "https://purl.org/geojson/vocab#features",
            "https://smart-data-models.github.io/data-models/terms.jsonld#/definitions/features",
            "https://uri.etsi.org/ngsi-ld/default-context/features",
            "https://uri.etsi.org/ngsi-ld/features",
        ]);
    }

    #[test]
    fn the_core_namespace_over_http_names_the_same_attribute() {
        assert_eq!(others("http://uri.etsi.org/ngsi-ld/title"), others("https://uri.etsi.org/ngsi-ld/title"));
    }

    #[test]
    fn an_iri_no_release_gives_a_name_has_no_other() {
        for iri in [
            "https://uri.fiware.org/ns/data-models#speed",
            "https://smartdatamodels.org/name",
            "http://purl.org/dc/terms/creator",
            "https://uri.etsi.org/ngsi-ld-extension/title",
            "https://uri.etsi.org/ngsi-ld/",
            "https://uri.etsi.org/ngsi-ld/default-context/",
            "urn:example:secret",
        ] {
            assert_eq!(others(iri), Vec::<String>::new(), "{iri}");
        }
    }
}
