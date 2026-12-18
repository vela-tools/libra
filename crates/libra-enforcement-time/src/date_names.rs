//! Refusing a request whose context gives a date of the answer another name.
//!
//! An answer is held to the window by the dates its instances carry, read under their NGSI-LD
//! names: `observedAt`, else `modifiedAt` (NGSI-LD 4.8). When Libra asked for the system attributes,
//! `createdAt` and `modifiedAt` are taken out again under those names too. A caller's context can
//! define a second term for one of these IRIs, and a broker may then write the date under that term
//! in its answer. Libra would not find the `observedAt` of an old sub-attribute, and would date it
//! by a `modifiedAt` from the last write, so a read whose answer is dated is refused when its
//! context names one of these dates otherwise.

use crate::error::TimeError;
use http::Extensions;
use libra_jsonld_context_layer::RequestContextExtension;
use libra_jsonld_term_expansion::{
    name::{CORE_NAMESPACE, ExpandedIri},
    resolved::ResolvedContext,
};

/// The dates an answer is read or stripped by, under their NGSI-LD names.
const DATES: [&str; 3] = ["observedAt", "modifiedAt", "createdAt"];

/// Refuses the request when its context defines a term other than a date's own name for that
/// date's IRI.
///
/// # Errors
///
/// Returns [`TimeError::RenamedDate`] naming the first such term, and
/// [`TimeError::ContextUnresolved`] when the request context was not resolved above.
pub(crate) fn refuse_renamed_dates(extensions: &Extensions) -> Result<(), TimeError> {
    let context = extensions.get::<RequestContextExtension>().ok_or(TimeError::ContextUnresolved)?;

    match renamed_date(context.context()) {
        Some((term, date)) => Err(TimeError::RenamedDate { term, date }),
        None => Ok(()),
    }
}

/// The first term of `context` that names a date under another name, with the date it names.
fn renamed_date(context: &ResolvedContext) -> Option<(String, &'static str)> {
    let dates = DATES.map(|date| (date, ExpandedIri::new(format!("{}{date}", CORE_NAMESPACE.as_str()))));

    context.defined_terms().find_map(|term| {
        let expanded = context.expand(&term)?;
        let (date, _) = dates.iter().find(|(date, iri)| *iri == expanded && term.as_str() != *date)?;

        Some((term.as_str().to_owned(), *date))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use libra_jsonld_context::core_context;
    use pretty_assertions::assert_eq;

    /// The core definitions of the dates, after `caller`'s, as the context layer composes them.
    fn composed(caller: &str) -> ResolvedContext {
        ResolvedContext::from_json(&format!(
            r#"[ {caller}, {{
                "ngsi-ld": "https://uri.etsi.org/ngsi-ld/",
                "observedAt": {{ "@id": "ngsi-ld:observedAt", "@type": "ngsi-ld:DateTime" }},
                "modifiedAt": {{ "@id": "ngsi-ld:modifiedAt", "@type": "ngsi-ld:DateTime" }},
                "createdAt": {{ "@id": "ngsi-ld:createdAt", "@type": "ngsi-ld:DateTime" }} }} ]"#
        ))
        .expect("the test context processes")
    }

    #[test]
    fn the_core_context_names_each_date_once() {
        let core = core_context::process().expect("the core context processes");

        assert_eq!(renamed_date(&core), None);
    }

    #[test]
    fn the_core_names_alone_rename_nothing() {
        assert_eq!(renamed_date(&composed("{}")), None);
        assert_eq!(renamed_date(&composed(r#"{ "speed": "https://example.org/speed" }"#)), None);
    }

    #[test]
    fn a_second_term_for_a_date_is_found_however_its_iri_is_written() {
        assert_eq!(
            renamed_date(&composed(
                r#"{ "seen": { "@id": "https://uri.etsi.org/ngsi-ld/observedAt", "@type": "https://uri.etsi.org/ngsi-ld/DateTime" } }"#
            )),
            Some(("seen".to_owned(), "observedAt"))
        );
        assert_eq!(
            renamed_date(&composed(r#"{ "mod": "http://uri.etsi.org/ngsi-ld/modifiedAt" }"#)),
            Some(("mod".to_owned(), "modifiedAt"))
        );
        assert_eq!(
            renamed_date(&composed(r#"{ "etsi": "https://uri.etsi.org/ngsi-ld/", "born": "etsi:createdAt" }"#)),
            Some(("born".to_owned(), "createdAt"))
        );
    }
}
