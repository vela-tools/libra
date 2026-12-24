//! Attribute restrictions: which attributes of an entity a caller may see or write.
//!
//! Attribute names are terms, exactly as entity types are, and are compared as IRIs for the same
//! reason. There is no implicit allow list here: exempting a handful of names, `location` among
//! them, from every restriction would let a policy written to hide a device's position be accepted,
//! reported as loaded, and do nothing. Structural members of the document
//! (`id`, `type`, `@context`) are not attributes and are handled by the filter as document shape,
//! not by silently allowing them here.

use crate::{
    error::{CompileError, ValueError},
    policy::PolicyId,
};
use libra_jsonld_term_expansion::{
    core_releases::other_iris,
    name::{ExpandedIri, Term},
    resolved::ResolvedContext,
};
use serde::{Deserialize, Deserializer, Serialize, de::Error as DeError};
use std::collections::BTreeMap;

/// Whether the listed attributes are the only ones allowed, or the only ones forbidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttributeAction {
    /// Only the listed attributes are allowed.
    Pick,
    /// Every attribute except the listed ones is allowed.
    Omit,
}

/// Which attributes a policy allows access to, as authored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct AttributeRestriction {
    /// Whether the list allows or forbids.
    pub action: AttributeAction,

    /// The attributes the action applies to. Must name at least one.
    #[serde(deserialize_with = "non_empty_terms")]
    pub attributes: Vec<Term>,
}

impl AttributeRestriction {
    /// Expands every attribute name against the policy's declared context.
    ///
    /// `core` is the core context alone. An omitted attribute stays hidden under every IRI a release
    /// of it gives the attribute's name, because a broker may store or return the attribute under
    /// another one than the policy's name expands to (see [`libra_jsonld_term_expansion::core_releases`]).
    /// A picked attribute is the one IRI it names: the others are for hiding, never for allowing.
    ///
    /// # Errors
    ///
    /// Returns [`CompileError::UnexpandableTerm`] if an attribute has no meaning in that context.
    pub fn compile(&self, policy: &PolicyId, context: &ResolvedContext, core: &ResolvedContext) -> Result<CompiledAttributeRestriction, CompileError> {
        // As in [`crate::entity_type::TypeRestriction::compile`]: the deserializer is not the only
        // way one of these is built, and an empty list means something different from what it
        // looks like.
        if self.attributes.is_empty() {
            return Err(CompileError::EmptyRestriction {
                policy: policy.clone(), // the error owns the id, the caller keeps its own
                field: "the attribute restriction",
            });
        }

        let mut attributes = Vec::with_capacity(self.attributes.len());

        for term in &self.attributes {
            attributes.push(context.expand(term).ok_or_else(|| CompileError::UnexpandableTerm {
                policy: policy.clone(), // the error owns the id, the caller keeps its own
                field: "the attribute restriction",
                term: term.clone(), // the error owns the offending term, the policy keeps its own
            })?);
        }

        let mut restriction = CompiledAttributeRestriction::new(self.action, attributes);
        if self.action == AttributeAction::Omit {
            restriction.other_iris = restriction
                .attributes
                .iter()
                // Cloned because the map owns its keys and the list keeps the attributes.
                .map(|attribute| (attribute.clone(), other_iris(attribute, core)))
                .collect();
        }

        Ok(restriction)
    }
}

/// An attribute restriction whose names are IRIs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledAttributeRestriction {
    action: AttributeAction,
    attributes: Vec<ExpandedIri>,
    /// The IRIs each omitted attribute has under other releases of the core context. Empty for a
    /// pick.
    other_iris: BTreeMap<ExpandedIri, Vec<ExpandedIri>>,
}

impl CompiledAttributeRestriction {
    /// Builds a restriction directly.
    ///
    /// The engine needs this: the effective restriction for a request is derived from every
    /// matching policy rather than taken from one of them. The list is taken as it stands: an omit
    /// built this way hides the IRIs it names and no other, unlike one that is compiled.
    #[must_use]
    pub fn new(action: AttributeAction, mut attributes: Vec<ExpandedIri>) -> Self {
        attributes.sort();
        attributes.dedup();

        Self {
            action,
            attributes,
            other_iris: BTreeMap::new(),
        }
    }

    /// Whether the list allows or forbids.
    #[must_use]
    pub const fn action(&self) -> AttributeAction {
        self.action
    }

    /// The attributes the action applies to.
    #[must_use]
    pub fn attributes(&self) -> &[ExpandedIri] {
        &self.attributes
    }

    /// The other IRIs `attribute`, one this restriction omits, is hidden under. It is for a
    /// restriction a broker is asked to apply: [`CompiledAttributeRestriction::allows`] reads them
    /// already.
    #[must_use]
    pub fn other_iris(&self, attribute: &ExpandedIri) -> &[ExpandedIri] {
        self.other_iris.get(attribute).map_or(&[], Vec::as_slice)
    }

    /// Whether this restriction allows `attribute`.
    #[must_use]
    pub fn allows(&self, attribute: &ExpandedIri) -> bool {
        let listed = self.attributes.contains(attribute);

        match self.action {
            AttributeAction::Pick => listed,
            AttributeAction::Omit => !listed && !self.other_iris.values().flatten().any(|other| other == attribute),
        }
    }
}

/// Rejects an empty attribute list.
fn non_empty_terms<'de, D>(deserializer: D) -> Result<Vec<Term>, D::Error>
where
    D: Deserializer<'de>,
{
    let terms = Vec::<Term>::deserialize(deserializer)?;

    if terms.is_empty() {
        // An empty pick list allows nothing but enforces as an empty `attrs` parameter, which a
        // broker reads as "every attribute". An empty omit list forbids nothing and is a no-op.
        return Err(DeError::custom(ValueError::EmptyAllowList {
            restriction: "an attribute restriction",
        }));
    }

    Ok(terms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn context() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "location": "https://uri.etsi.org/ngsi-ld/location",
                "speed": "https://uri.fiware.org/ns/data-models#speed"
            }"#,
        )
        .unwrap()
    }

    fn iri(term: &str) -> ExpandedIri {
        context().expand(&Term::new(term)).unwrap()
    }

    fn restriction(source: &str) -> CompiledAttributeRestriction {
        toml::from_str::<AttributeRestriction>(source)
            .unwrap()
            .compile(&PolicyId::new("p").unwrap(), &context(), &context())
            .unwrap()
    }

    #[test]
    fn a_pick_allows_only_what_it_lists() {
        let compiled = restriction("action = \"pick\"\nattributes = [\"speed\"]");

        assert!(compiled.allows(&iri("speed")));
        assert!(!compiled.allows(&iri("location")));
    }

    #[test]
    fn an_omit_forbids_only_what_it_lists() {
        let compiled = restriction("action = \"omit\"\nattributes = [\"location\"]");

        assert!(compiled.allows(&iri("speed")));
        assert!(!compiled.allows(&iri("location")));
    }

    #[test]
    fn location_is_an_ordinary_attribute_and_can_be_omitted() {
        // There is no implicit allow list of "core" names (location, createdAt, observationSpace and
        // others) consulted before the policy, so a geo-privacy policy omitting `location` takes effect.
        let compiled = restriction("action = \"omit\"\nattributes = [\"location\"]");

        assert!(!compiled.allows(&iri("location")), "a policy that omits location must omit location");
    }

    #[test]
    fn an_attribute_sent_as_its_iri_reaches_the_same_comparison() {
        let compiled = restriction("action = \"omit\"\nattributes = [\"location\"]");

        assert!(!compiled.allows(&iri("https://uri.etsi.org/ngsi-ld/location")));
    }

    #[test]
    fn an_empty_attribute_list_is_refused_when_it_is_read_and_again_when_it_is_compiled() {
        for empty in ["action = \"pick\"\nattributes = []", "action = \"omit\"\nattributes = []"] {
            assert!(toml::from_str::<AttributeRestriction>(empty).is_err(), "{empty}");
        }

        let built = AttributeRestriction {
            action: AttributeAction::Pick,
            attributes: Vec::new(),
        };

        assert!(built.compile(&PolicyId::new("built-in-code").unwrap(), &context(), &context()).is_err());
    }

    #[test]
    fn an_attribute_the_context_does_not_define_is_a_load_error() {
        let bare = ResolvedContext::from_json(r#"{"speed": "https://example.test/speed"}"#).unwrap();
        let authored: AttributeRestriction = toml::from_str("action = \"pick\"\nattributes = [\"mystery\"]").unwrap();

        assert!(authored.compile(&PolicyId::new("p").unwrap(), &bare, &bare).is_err());
    }

    /// The core context's shape, for what an omitted attribute is called under other releases of it.
    fn core() -> ResolvedContext {
        ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "title": "http://purl.org/dc/terms/title",
                "location": "https://uri.etsi.org/ngsi-ld/location"
            }"#,
        )
        .unwrap()
    }

    /// `attribute` restricted by `action`, authored under a data-model context that restates `title`
    /// and `name` as release 1.0 of the core context gave them. The core context is applied last.
    fn authored(action: AttributeAction, attribute: &str) -> CompiledAttributeRestriction {
        let context = ResolvedContext::from_json(
            r#"{
                "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
                "speed": "https://uri.fiware.org/ns/data-models#speed",
                "name": "https://uri.etsi.org/ngsi-ld/name",
                "title": "http://purl.org/dc/terms/title"
            }"#,
        )
        .unwrap();

        AttributeRestriction {
            action,
            attributes: vec![Term::new(attribute)],
        }
        .compile(&PolicyId::new("p").unwrap(), &context, &core())
        .unwrap()
    }

    const TITLE: [&str; 3] = [
        "http://purl.org/dc/terms/title",
        "https://uri.etsi.org/ngsi-ld/title",
        "https://uri.etsi.org/ngsi-ld/default-context/title",
    ];
    const NAME: [&str; 2] = ["https://uri.etsi.org/ngsi-ld/name", "https://uri.etsi.org/ngsi-ld/default-context/name"];

    #[test]
    fn an_omitted_attribute_is_hidden_under_every_iri_a_core_release_gives_its_name() {
        // By its term, and by each of its IRIs.
        for (name, iris) in [("title", TITLE.as_slice()), ("name", NAME.as_slice())] {
            for spelling in iris.iter().copied().chain([name]) {
                let omit = authored(AttributeAction::Omit, spelling);

                for iri in iris {
                    assert!(!omit.allows(&ExpandedIri::new(*iri)), "omitting {spelling} left {iri}");
                }
                let [named] = omit.attributes() else {
                    panic!("the policy names one attribute");
                };
                assert_eq!(omit.other_iris(named).len(), iris.len() - 1);
                assert!(omit.allows(&ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/brand")));
            }
        }
    }

    #[test]
    fn a_data_model_attribute_is_hidden_under_its_own_iri_alone() {
        let omit = authored(AttributeAction::Omit, "speed");

        assert_eq!(omit.other_iris(&omit.attributes()[0]), []);
        assert!(!omit.allows(&ExpandedIri::new("https://uri.fiware.org/ns/data-models#speed")));
        assert!(omit.allows(&ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/speed")));
    }

    #[test]
    fn a_picked_attribute_is_the_one_iri_it_names() {
        let pick = authored(AttributeAction::Pick, "title");

        assert_eq!(pick.other_iris(&pick.attributes()[0]), []);
        assert!(pick.allows(&ExpandedIri::new(TITLE[0])));
        for other in &TITLE[1..] {
            assert!(!pick.allows(&ExpandedIri::new(*other)), "{other}");
        }
    }

    #[test]
    fn an_omit_naming_two_iris_of_one_attribute_keeps_the_others_of_each() {
        // A policy may list the IRIs beside the term, though it no longer has to.

        let omit = AttributeRestriction {
            action: AttributeAction::Omit,
            attributes: vec![Term::new(TITLE[0]), Term::new(TITLE[1])],
        }
        .compile(&PolicyId::new("p").unwrap(), &core(), &core())
        .unwrap();

        assert_eq!(omit.attributes(), [ExpandedIri::new(TITLE[0]), ExpandedIri::new(TITLE[1])]);
        assert_eq!(omit.other_iris(&ExpandedIri::new(TITLE[0])), [TITLE[2], TITLE[1]].map(ExpandedIri::new));
        assert_eq!(omit.other_iris(&ExpandedIri::new(TITLE[1])), [TITLE[0], TITLE[2]].map(ExpandedIri::new));
    }

    #[test]
    fn the_engine_can_build_an_effective_restriction_directly() {
        let combined = CompiledAttributeRestriction::new(AttributeAction::Pick, vec![iri("speed"), iri("location"), iri("speed")]);

        assert_eq!(combined.attributes().len(), 2, "duplicates collapse");
        assert!(combined.allows(&iri("speed")));
    }
}
