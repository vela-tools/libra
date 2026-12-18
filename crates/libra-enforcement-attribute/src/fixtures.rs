//! The context and restrictions the request-side unit tests judge against.

use jstrict::{Parse, Value};
use libra_jsonld_context::core_context;
use libra_jsonld_term_expansion::{
    name::{ExpandedIri, Term},
    resolved::ResolvedContext,
};

use libra_ngsi_ld_query::parameters::QueryParameters;
use libra_policy_model::attribute::{AttributeAction, CompiledAttributeRestriction};

/// `caller`, the JSON of a context, followed by the core context, as the context layer composes
/// every request's context: the core definitions come last and win.
///
/// The core context scopes `ngsildproof` to the W3C Data Integrity context, which only the core
/// context's own loader serves. Libra never expands a name inside a value, so no expansion reads that
/// scoped context, and it is left out here so that the composition processes without a loader.
pub(crate) fn with_core(caller: &str) -> ResolvedContext {
    let mut core = core_context::value().expect("the core context should have one @context");
    let proof = core
        .as_object_mut()
        .and_then(|definitions| definitions.get_unique_mut("ngsildproof").ok().flatten())
        .and_then(Value::as_object_mut)
        .expect("the core context should define `ngsildproof`");
    assert!(
        matches!(proof.remove_unique("@context"), Ok(Some(_))),
        "`ngsildproof` should carry one scoped context"
    );
    let (caller, _) = Value::parse_str(caller).expect("the test context should parse");

    ResolvedContext::from_value(&Value::Array([caller, core].into_iter().collect())).expect("the composed context should process")
}

/// A context defining `speed`, `brand` and `location`, with every other term under `@vocab`.
pub(crate) fn context() -> ResolvedContext {
    ResolvedContext::from_json(
        r#"{
            "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/",
            "speed": "https://uri.fiware.org/ns/data-models#speed",
            "brand": "https://uri.fiware.org/ns/data-models#brand",
            "location": "https://uri.etsi.org/ngsi-ld/location"
        }"#,
    )
    .expect("the test context should process")
}

/// What `term` means under [`context`].
fn iri(term: &str) -> ExpandedIri {
    context().expand(&Term::new(term)).expect("the term should expand")
}

/// A restriction hiding `terms`.
pub(crate) fn omitting(terms: &[&str]) -> CompiledAttributeRestriction {
    CompiledAttributeRestriction::new(AttributeAction::Omit, terms.iter().map(|term| iri(term)).collect())
}

/// A restriction allowing only `terms`.
pub(crate) fn picking(terms: &[&str]) -> CompiledAttributeRestriction {
    CompiledAttributeRestriction::new(AttributeAction::Pick, terms.iter().map(|term| iri(term)).collect())
}

/// A query string, parsed.
pub(crate) fn query(source: &str) -> QueryParameters {
    QueryParameters::parse(source).expect("the query should parse")
}
