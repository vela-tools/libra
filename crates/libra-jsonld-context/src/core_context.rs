//! The NGSI-LD core context, compiled into the binary.
//!
//! The core context underlies every NGSI-LD request. Fetching it at runtime would make the proxy's
//! ability to make any authorization decision depend on a third-party host being reachable and
//! willing, and it is not reliably willing: `uri.etsi.org` answers `403` to some user agents.
//! Since Libra fails closed, an unavailable core context would mean refusing every request.
//!
//! So it ships in the binary: the core context of NGSI-LD v1.9.1, the version Libra implements,
//! byte for byte as ETSI publishes it at [`url()`]. A test holds it to the digest of that document.
//!
//! Clause 4.4 makes the core context implicit, protected and last in every request, so a request
//! that names it, or an earlier release of it ([`EARLIER_RELEASES`]), is still read under this one:
//! the name adds nothing, and the core context is applied after everything the request names, as
//! Scorpio and Andromeda do. A term only an earlier release defines, such as `name`, then expands
//! under the default vocabulary, which is where those brokers store it.
//!
//! The core context scopes its `ngsildproof` term to the W3C Data Integrity context, and a JSON-LD
//! 1.1 processor loads a scoped context to check it. That document ships in the binary too, and only
//! the processing of the core context can load it ([`CoreContextLoader`]): Libra refuses a scoped
//! context from anyone else, and naming the Data Integrity context does not get one past that.
//! Libra expands names one at a time and never inside a value, so a name inside an `ngsildproof` is
//! read under the core context alone.
//!
//! It is processed once, at startup, by whoever builds the resolver. Processing it lazily on the
//! request path would mean a failure there had nowhere to go but a panic, and a proxy that panics
//! mid-request is a proxy that fails open for everything already in flight.

use crate::error::ContextError;
use futures::executor::block_on;
use iri_rs::{Iri, IriBuf, iri};
use jsonld::{
    Context,
    Loader,
    RemoteDocument,
    context_processing::{Options as ProcessingOptions, Process},
    loader::LoadError,
    syntax::{TryFromJson, context::Context as SyntaxContext},
};
use jstrict::{Parse, Value, json};
use libra_json_body::strict;
use libra_jsonld_term_expansion::resolved::{ProcessingError, ResolvedContext};
use mediatype::MediaTypeBuf;
use std::future::{Future, ready};
use url::{ParseError, Url};
use url_macro::url as static_url;

/// Where ETSI publishes the embedded core context: the address NGSI-LD v1.9.1 gives it (clause 4.4).
///
/// A function rather than a constant because a [`Url`] cannot be built in a constant context. The
/// address is checked when this crate is compiled.
#[must_use]
pub fn url() -> Url {
    static_url!("https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld")
}

/// The addresses of the earlier core context releases, each read as the embedded release.
///
/// The unversioned address serves release 1.0, which clients still name more often than any other.
/// A release later than 1.9 is not here: Libra cannot know its terms, so a request naming one reads
/// it as an ordinary context, which is refused where it gives a core term another meaning.
pub const EARLIER_RELEASES: [&str; 7] = [
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld",
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.3.jsonld",
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.4.jsonld",
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.5.jsonld",
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.6.jsonld",
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.7.jsonld",
    "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.8.jsonld",
];

/// Every core term an earlier release gave another IRI than release 1.9 does, with that IRI.
///
/// All five come from release 1.0, which kept them in the core vocabulary. Release 1.9 moved
/// `description` and `title` to Dublin Core and the `GeoJSON` members to the `GeoJSON` vocabulary. A
/// context written against release 1.0, as the Smart Data Models context is, still restates them
/// that way; a broker applies the protected core context over the restatement.
pub const EARLIER_MEANINGS: [(&str, &str); 5] = [
    ("coordinates", "https://uri.etsi.org/ngsi-ld/coordinates"),
    ("description", "https://uri.etsi.org/ngsi-ld/description"),
    ("geometry", "https://uri.etsi.org/ngsi-ld/geometry"),
    ("properties", "https://uri.etsi.org/ngsi-ld/properties"),
    ("title", "https://uri.etsi.org/ngsi-ld/title"),
];

/// Every address that names the core context: the embedded release's, every earlier release's, and
/// the one a deployment configures for it, if any.
///
/// # Errors
///
/// Returns the [`ParseError`] of an earlier release's address, which a test rules out.
pub fn releases(configured: Option<&Url>) -> Result<Vec<Url>, ParseError> {
    let mut releases = EARLIER_RELEASES.into_iter().map(Url::parse).collect::<Result<Vec<_>, _>>()?;
    releases.push(url());
    releases.extend(configured.cloned()); // the list owns its addresses, the configuration is borrowed

    Ok(releases)
}

/// What an address naming the core context loads as: a context that defines nothing.
#[must_use]
pub fn named_release() -> Value {
    json!({ "@context": {} })
}

/// The vocabulary the core context sets, and therefore what an otherwise undefined term expands
/// against. Scorpio stores an undefined term under this vocabulary as well.
pub static DEFAULT_CONTEXT_VOCABULARY: Iri<&str> = iri!("https://uri.etsi.org/ngsi-ld/default-context/");

/// The embedded document, verbatim. ETSI's notice is in `contexts/LICENSE-ETSI-NGSI-LD.md`.
///
/// Its one scoped term, `ngsildproof`, carries the W3C Data Integrity context. Libra expands names
/// one at a time and never inside a value, so a name inside an `ngsildproof` is read under the core
/// context alone; the scoped context is never loaded.
pub const DOCUMENT: &str = include_str!("../contexts/ngsi-ld-core-context-v1.9.jsonld");

/// Where the W3C publishes the Data Integrity context the core context scopes `ngsildproof` to.
#[must_use]
pub fn data_integrity_url() -> Url {
    static_url!("https://w3id.org/security/data-integrity/v2")
}

/// The embedded Data Integrity context, verbatim. The W3C's notice is in `contexts/LICENSE-W3C.md`.
pub const DATA_INTEGRITY_DOCUMENT: &str = include_str!("../contexts/data-integrity-v2.jsonld");

/// The `@context` member of the embedded core context document.
///
/// # Errors
///
/// Returns [`ProcessingError`] if the embedded document is not a JSON object with one `@context`.
pub fn value() -> Result<Value, ProcessingError> {
    let (json, _) = Parse::parse_str(DOCUMENT).map_err(|error| ProcessingError::Json { reason: error.to_string() })?;

    let Value::Object(object) = json else {
        return Err(ProcessingError::Syntax {
            reason: "the core context document is not a JSON object".to_owned(),
        });
    };

    object.get_unique("@context").ok().flatten().cloned().ok_or_else(|| ProcessingError::Syntax {
        reason: "the core context document has no unique @context entry".to_owned(),
    })
}

/// Processes the embedded core context.
///
/// # Errors
///
/// Returns [`ProcessingError`] if the embedded document is not a valid context.
pub fn process() -> Result<ResolvedContext, ProcessingError> {
    let value = value()?;
    let syntax = SyntaxContext::try_from_json(&value).map_err(|error| ProcessingError::Syntax { reason: error.to_string() })?;
    let loader = CoreContextLoader::new().map_err(|error| ProcessingError::Processing { reason: error.to_string() })?;

    // The loader holds its one document in memory, so every future is already complete and this
    // blocks on nothing.
    let processed = block_on(syntax.process_with(&mut (), &Context::default(), &loader, None::<IriBuf>, ProcessingOptions::default()))
        .map_err(|error| ProcessingError::Processing { reason: error.to_string() })?;

    Ok(ResolvedContext::from_processed(processed.into_processed()))
}

/// The loader the core context is processed with: it serves the embedded Data Integrity context and
/// refuses every other address.
pub struct CoreContextLoader {
    data_integrity: Value,
}

impl CoreContextLoader {
    /// Reads the embedded Data Integrity context.
    ///
    /// # Errors
    ///
    /// Returns [`ContextError::Malformed`] if the embedded document is not JSON the strict parse
    /// accepts, which a test rules out.
    pub fn new() -> Result<Self, ContextError> {
        let data_integrity = strict::parse(DATA_INTEGRITY_DOCUMENT.as_bytes()).map_err(|error| ContextError::Malformed {
            url: Box::new(data_integrity_url()),
            reason: error.to_string(),
        })?;

        Ok(Self { data_integrity })
    }
}

impl Loader for CoreContextLoader {
    type Error = ContextError;

    // Not an `async fn`: the one document is in memory, so the answer is ready when it is asked for.
    fn load(&self, url: Iri<&str>) -> impl Future<Output = Result<RemoteDocument<IriBuf>, LoadError<Self::Error>>> + Send {
        ready(self.serve(url))
    }
}

impl CoreContextLoader {
    fn serve(&self, url: Iri<&str>) -> Result<RemoteDocument<IriBuf>, LoadError<ContextError>> {
        if url.as_str() != data_integrity_url().as_str() {
            return Err(LoadError::new(
                IriBuf::from(url),
                ContextError::Malformed {
                    url: Box::new(self::url()),
                    reason: format!("the core context names {url}, which Libra does not embed"),
                },
            ));
        }

        let media_type: Option<MediaTypeBuf> = "application/ld+json".parse().ok();
        Ok(RemoteDocument::new(Some(IriBuf::from(url)), media_type, self.data_integrity.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libra_jsonld_term_expansion::{
        core_releases::other_iris,
        name::{CORE_NAMESPACE, ExpandedIri, Term},
    };
    use pretty_assertions::assert_eq;
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    /// A digest as the lowercase hexadecimal its publisher lists.
    fn hex(digest: &[u8]) -> String {
        digest.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
    }

    #[test]
    fn the_embedded_document_is_the_one_etsi_publishes() {
        let digest = hex(&Sha256::digest(DOCUMENT.as_bytes()));

        assert_eq!(digest, "b076a0ea02a6824acc763bb03c50d854a0820df9ecba6bc37ee5548c79dd34c4");
    }

    #[test]
    fn the_embedded_data_integrity_context_is_the_one_the_w3c_publishes() {
        let digest = hex(&Sha256::digest(DATA_INTEGRITY_DOCUMENT.as_bytes()));

        assert_eq!(digest, "67f21e6e33a6c14e5ccfd2fc7865f7474fb71a04af7e94136cb399dfac8ae8f4");
    }

    #[test]
    fn every_release_address_parses() {
        let releases = releases(None).expect("every release has an address");

        assert_eq!(releases.len(), EARLIER_RELEASES.len() + 1);
        assert!(releases.contains(&url()));
    }

    #[test]
    fn the_embedded_core_context_processes() {
        assert!(process().is_ok(), "the compiled-in core context must be processable, or the proxy cannot start");
    }

    fn core() -> ResolvedContext {
        process().expect("the embedded core context must process")
    }

    fn expanded(term: &str) -> Option<ExpandedIri> {
        core().expand(&Term::new(term))
    }

    #[test]
    fn it_defines_the_ngsi_ld_structural_terms() {
        assert_eq!(expanded("Property"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/Property")));
        assert_eq!(expanded("Relationship"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/Relationship")));
        assert_eq!(expanded("observedAt"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/observedAt")));
        assert_eq!(expanded("location"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/location")));
    }

    #[test]
    fn it_defines_what_release_1_9_added() {
        assert_eq!(expanded("scope"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/scope")));
        assert_eq!(expanded("pick"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/pick")));
    }

    #[test]
    fn description_and_title_are_dublin_core_terms() {
        // Every broker under test stores a `description` written with no context under Dublin Core.
        assert_eq!(expanded("description"), Some(ExpandedIri::new("http://purl.org/dc/terms/description")));
        assert_eq!(expanded("title"), Some(ExpandedIri::new("http://purl.org/dc/terms/title")));
    }

    #[test]
    fn a_term_only_release_1_0_defines_expands_against_the_default_context() {
        assert_eq!(expanded("name"), Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/name")));
    }

    #[test]
    fn an_undefined_term_expands_against_the_default_context() {
        // The broker agrees: an entity created as type `Widget` with no context is retrievable at
        // https://uri.etsi.org/ngsi-ld/default-context/Widget.
        assert_eq!(
            expanded("Widget"),
            Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/Widget"))
        );
    }

    #[test]
    fn id_and_type_stay_keywords() {
        // The core context aliases `id` to `@id` and `type` to `@type`. Neither is a name a policy
        // may be written about, so neither may expand to a comparable IRI.
        assert!(expanded("id").is_none());
        assert!(expanded("type").is_none());
    }

    #[test]
    fn every_earlier_meaning_is_of_a_term_the_core_context_gives_another() {
        for (term, earlier) in EARLIER_MEANINGS {
            let now = expanded(term).expect("the core context defines the term");
            assert!(now != ExpandedIri::new(earlier), "{term} means the same in release 1.9");
        }
    }

    #[test]
    fn every_core_term_is_found_from_the_iris_another_release_gives_its_name() {
        // A release that defines the term does so in the core namespace, and one that does not
        // leaves it to the vocabulary.
        let core = core();

        for term in core.defined_terms() {
            let Some(now) = core.expand(&term) else { continue };

            for elsewhere in [CORE_NAMESPACE.as_str(), DEFAULT_CONTEXT_VOCABULARY.as_str()] {
                let iri = ExpandedIri::new(format!("{elsewhere}{term}"));
                assert!(iri == now || other_iris(&iri, &core).contains(&now), "{iri} does not lead to {now}");
                assert!(iri == now || other_iris(&now, &core).contains(&iri), "{now} does not lead to {iri}");
            }
        }
    }

    #[test]
    fn an_earlier_meaning_is_one_of_the_iris_of_its_term() {
        for (term, earlier) in EARLIER_MEANINGS {
            let now = expanded(term).expect("the core context defines the term");
            assert!(other_iris(&now, &core()).contains(&ExpandedIri::new(earlier)), "{term}");
        }
    }

    #[test]
    fn every_earlier_release_is_an_etsi_address_other_than_the_embedded_one() {
        for release in EARLIER_RELEASES {
            let address = Url::parse(release).expect("an earlier release has an address");
            assert_eq!(address.host_str(), Some("uri.etsi.org"));
            assert_ne!(address, url());
        }
    }

    #[test]
    fn the_vocabulary_constant_matches_the_document() {
        assert!(
            DOCUMENT.contains(DEFAULT_CONTEXT_VOCABULARY.as_str()),
            "the declared default-context vocabulary must be the one the document sets"
        );
    }
}
