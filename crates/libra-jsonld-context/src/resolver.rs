//! Resolves the one context that applies to a request.
//!
//! The composition order is the security-relevant part. A caller-supplied context is applied
//! first and the core context last, so core definitions win. That is not a preference: Scorpio
//! stores `location` under the core IRI even when the request's own context redefines it, while
//! accepting the caller's definition for a term the core context does not know.
//!
//! If the order were reversed, a caller could redefine `location`, `observedAt` or any other
//! structural term, and every policy written about those names would be evaluated against a
//! meaning the caller chose.

use crate::{
    channel::{ContextChannel, channel_for},
    core_context::{self, CoreContextLoader},
    core_redefinition::refuse_core_redefinition,
    error::ContextError,
    link_header::{self, ParamName},
    loader::AllowListLoader,
    member_names::CoreMembers,
    scoped::refuse_scoped,
};
use iri_rs::{Iri, IriBuf, IriRefBuf, iri};
use jsonld::{
    Context,
    ContextLoadError,
    context_processing::{Error as ProcessingFailure, Options as ProcessingOptions, Process},
    syntax::{TryFromJson, context::Context as SyntaxContext},
};
use jstrict::Value;
use libra_config::jsonld::JsonLd;
use libra_jsonld_term_expansion::resolved::ResolvedContext;
use std::{error::Error, fs, iter::successors};
use url::Url;

/// The link relation that marks a context link (JSON-LD 1.1 section 6.1, NGSI-LD clause 6.3.5).
pub static CONTEXT_RELATION: Iri<&str> = iri!("http://www.w3.org/ns/json-ld#context");

/// What a request says about its context.
#[derive(Debug, Default, Clone, Copy)]
pub struct RequestContext<'a> {
    /// The `Content-Type` header, which decides which channel is legal.
    pub content_type: Option<&'a str>,
    /// The `@context` entry of the request body, if it has one.
    pub body_context: Option<&'a Value>,
    /// Every `Link` header on the request, in order.
    ///
    /// All of them, not the first: RFC 8288 allows several link-values in one header, and a
    /// request may repeat the header, so a context link can arrive beside `next` and `prev`.
    /// Reading only the first is how an implementation resolves against the wrong context on a
    /// perfectly legal request.
    pub link_headers: &'a [&'a str],
}

/// Resolves request contexts, fetching only what the configuration allows.
pub struct ContextResolver {
    loader: AllowListLoader,
    /// What the core context is processed with: the one document it names, and nothing a caller can
    /// reach.
    core_loader: CoreContextLoader,
    /// The core context, parsed once and processed last in every resolution.
    core: SyntaxContext,
    /// The core context on its own, to tell a caller's term apart from a redefinition of a core one,
    /// and to read an answer the broker compacted under it.
    core_terms: ResolvedContext,
    /// The core context's terms by the IRI each means, to tell a body member written under its
    /// term from one written under another name for it.
    core_members: CoreMembers,
}

impl ContextResolver {
    /// Builds a resolver from the `[jsonld]` configuration.
    ///
    /// The core context is processed here rather than on the request path: a failure at startup
    /// stops the process, where a failure mid-request would have nowhere to go.
    ///
    /// # Errors
    ///
    /// Returns [`ContextError`] if the HTTP client cannot be built, if the embedded core context
    /// is not usable, or if a context named in `preloaded-contexts` cannot be read or processed.
    pub fn new(config: &JsonLd) -> Result<Self, ContextError> {
        // Cloned because the loader keeps its settings for its lifetime and the configuration is
        // borrowed. The loader reads every address naming the core context, any release of it, as a
        // context that adds nothing, so naming it needs no network and the core context is the
        // embedded one, applied last, whatever a request names.
        let mut loader = AllowListLoader::new(config.clone())?;

        // Read before the first request rather than on it: a preloaded context exists because the
        // deployment cannot fetch one, so an unreadable file has no fallback.
        for (url, path) in &config.preloaded_contexts {
            // The error and the loader each own their url; the configuration is only borrowed.
            let document = fs::read_to_string(path).map_err(|source| ContextError::PreloadUnreadable {
                url: Box::new(url.clone()),
                path: path.clone(),
                source,
            })?;
            loader.preload(url.clone(), &document)?;
        }

        let malformed = |reason: String| ContextError::Malformed {
            url: Box::new(core_context::url()),
            reason,
        };
        let core_value = core_context::value().map_err(|error| malformed(error.to_string()))?;
        let core = SyntaxContext::try_from_json(&core_value).map_err(|error| malformed(error.to_string()))?;
        let core_terms = core_context::process().map_err(|error| malformed(error.to_string()))?;
        let core_loader = CoreContextLoader::new()?;
        let core_members = CoreMembers::of(&core_terms);

        Ok(Self {
            loader,
            core_loader,
            core,
            core_terms,
            core_members,
        })
    }

    /// Resolves the context for one request.
    ///
    /// # Errors
    ///
    /// Returns [`ContextError`] if the request mixes context channels, names a context that may
    /// not be fetched, or supplies one that cannot be processed. Every one of those fails the
    /// request: a name that cannot be resolved is a name no authorization decision can be made
    /// about.
    pub async fn resolve(&self, request: &RequestContext<'_>) -> Result<ResolvedContext, ContextError> {
        let context_links = context_links(request.link_headers)?;
        let channel = channel_for(request.content_type, request.body_context, &context_links)?;

        if let (ContextChannel::Body, Some(body_context)) = (channel, request.body_context) {
            refuse_scoped(body_context).map_err(|reason| ContextError::MalformedBodyContext { reason: reason.to_owned() })?;
        }

        let caller = match (channel, request.body_context) {
            (ContextChannel::Body, Some(body_context)) => Some(self.process(body_context).await?),
            (ContextChannel::LinkHeader, _) => {
                let links = context_links.iter().map(|url| Value::String(url.as_str().into())).collect();
                Some(self.process(&Value::Array(links)).await?)
            }
            // No context means the core context alone (NGSI-LD clause 6.3.5), for Libra and the
            // broker alike. A deployment default applied here only would expand the request
            // differently from the broker, which cannot be told of it: a `Link` header beside an
            // `application/ld+json` body is refused by clause 6.3.5.
            (ContextChannel::Body, None) | (ContextChannel::None, _) => None,
        };

        if let Some(caller) = &caller {
            refuse_core_redefinition(&self.core_terms, caller)?;
        }

        // The caller's context first, the core context last. Later definitions win in JSON-LD, so
        // this is what makes the core context authoritative over anything the caller sends.
        self.with_core_last(caller.as_ref()).await
    }

    /// The core context alone, which is what a request carrying no context of its own is read under.
    ///
    /// It is also the context a broker compacts its answer under when it is asked with no context
    /// (NGSI-LD clause 6.3.5), so an answer Libra asked for that way is read under this one and no
    /// other.
    #[must_use]
    pub const fn core(&self) -> &ResolvedContext {
        &self.core_terms
    }

    /// The members the core context defines, by the IRI each means: what a request body's members
    /// are held to (see [`crate::member_names`]).
    #[must_use]
    pub const fn core_members(&self) -> &CoreMembers {
        &self.core_members
    }

    /// Makes a context available without fetching it.
    ///
    /// The deployment case is an air-gapped or offline install, where the contexts a policy and its
    /// clients share are shipped as files rather than reachable over the network. Preloading is
    /// also what the core context itself uses, so a preloaded document is resolved through exactly
    /// the same path as a fetched one.
    ///
    /// # Errors
    ///
    /// Returns [`ContextError`] if the document is not a valid context.
    pub fn preload(&mut self, url: Url, document: &str) -> Result<(), ContextError> {
        self.loader.preload(url, document)
    }

    /// Resolves a context declared up front rather than by a request.
    ///
    /// A policy file names the contexts its terms are written against, and those terms have to
    /// resolve the way a request's terms resolve or the two could never be compared. Composition
    /// is therefore identical to [`ContextResolver::resolve`]: the declared contexts first, the
    /// core context last. It is one function calling the same processing rather than two that
    /// happen to agree.
    ///
    /// An empty list is the core context alone, which is what the specification prescribes for a
    /// request that supplies nothing.
    ///
    /// # Errors
    ///
    /// Returns [`ContextError`] if a declared context may not be fetched or cannot be processed.
    pub async fn resolve_declared(&self, contexts: &[IriBuf]) -> Result<ResolvedContext, ContextError> {
        let declared = if contexts.is_empty() {
            None
        } else {
            let urls = contexts.iter().map(|url| Value::String(url.as_str().into())).collect();
            Some(self.process(&Value::Array(urls)).await?)
        };

        self.with_core_last(declared.as_ref()).await
    }

    /// The core context, processed over `before`, or alone when there is nothing before it.
    ///
    /// JSON-LD 1.1 context processing takes an array one entry at a time, each over the result of
    /// the last, so this is the composition `[before, core]` without the core document copied into
    /// an array on every request.
    async fn with_core_last(&self, before: Option<&ResolvedContext>) -> Result<ResolvedContext, ContextError> {
        let initial = Context::default();
        let active = before.map_or(&initial, ResolvedContext::as_json_ld);

        let processed = self
            .core
            .process_with(&mut (), active, &self.core_loader, None::<IriBuf>, ProcessingOptions::default())
            .await
            .map_err(context_error_from)?;

        Ok(ResolvedContext::from_processed(processed.into_processed()))
    }

    /// A caller's or a policy file's context, processed on its own.
    async fn process(&self, value: &Value) -> Result<ResolvedContext, ContextError> {
        let syntax = SyntaxContext::try_from_json(value).map_err(|error| ContextError::MalformedBodyContext { reason: error.to_string() })?;

        let processed = syntax
            .process_with(&mut (), &Context::default(), &self.loader, None::<IriBuf>, ProcessingOptions::default())
            .await
            .map_err(context_error_from)?;

        Ok(ResolvedContext::from_processed(processed.into_processed()))
    }
}

/// The targets of a request's context links, refusing every shape two readers could take apart
/// differently.
///
/// JSON-LD 1.1 API section 9.4.1 makes a second context link an error (`multiple context link
/// headers`), and NGSI-LD clause 6.3.5 writes the link with `type="application/ld+json"`. Orion-LD
/// ignores a context link without the type and Stellio reads only the first one, so honouring either
/// shape here would resolve a request against a context the broker does not use. An `anchor` makes
/// the link about another resource than the request.
fn context_links(headers: &[&str]) -> Result<Vec<IriRefBuf>, ContextError> {
    let mut targets = Vec::new();

    for header in headers {
        let links = link_header::parse(header).map_err(|error| ContextError::MalformedLinkHeader { reason: error.reason })?;

        for link in links.into_iter().filter(|link| link.has_relation(&CONTEXT_RELATION)) {
            if link.param(&ParamName::Anchor).is_some() {
                return Err(ContextError::UnusableContextLink {
                    reason: "a context link may not carry an anchor",
                });
            }
            if !link
                .param(&ParamName::Type)
                .is_some_and(|media_type| media_type.eq_ignore_ascii_case("application/ld+json"))
            {
                return Err(ContextError::UnusableContextLink {
                    reason: "a context link must declare type=\"application/ld+json\"",
                });
            }
            targets.push(link.target);
        }
    }

    if targets.len() > 1 {
        return Err(ContextError::UnusableContextLink {
            reason: "a request may carry only one context link",
        });
    }

    Ok(targets)
}

/// Recovers the reason a context failed to process.
///
/// The loader's own error type travels inside the processing error, so a refusal keeps its
/// identity (not on the allow list, timed out, too large) instead of being flattened into
/// "processing failed". The operator needs to know which of those happened.
///
/// Every variant the processor had when this was last read is named, so each one was classified
/// on purpose. The processor marks its error `#[non_exhaustive]`, so a release that adds a way to
/// fail no longer stops this from compiling: it lands in the last arm and fails the request as a
/// malformed context. Read the processor's changes on every upgrade and name what it adds.
fn context_error_from(error: ProcessingFailure<ContextError>) -> ContextError {
    match error {
        ProcessingFailure::ContextLoadingFailed(ContextLoadError::LoadingDocumentFailed(failure)) => failure.source,
        // An error met while defining a term arrives wrapped with the term's name. Classify it by
        // the error itself, so a context that failed to load is still reported as one.
        ProcessingFailure::TermDefinition { error: cause, .. } => context_error_from(*cause),
        // A context loading failure that is not a failure to load: the document was read, but holds
        // no usable `@context`.
        ProcessingFailure::ContextLoadingFailed(_)
        | ProcessingFailure::InvalidScopedContext(_)
        | ProcessingFailure::InvalidContextNullification
        | ProcessingFailure::LoadingDocumentFailed
        | ProcessingFailure::ProcessingModeConflict
        | ProcessingFailure::InvalidContextEntry
        | ProcessingFailure::InvalidImportValue
        | ProcessingFailure::InvalidRemoteContext
        | ProcessingFailure::InvalidBaseIri
        | ProcessingFailure::InvalidVocabMapping
        | ProcessingFailure::CyclicIriMapping
        | ProcessingFailure::InvalidTermDefinition
        | ProcessingFailure::KeywordRedefinition
        | ProcessingFailure::InvalidProtectedValue
        | ProcessingFailure::InvalidTypeMapping
        | ProcessingFailure::InvalidReverseProperty
        | ProcessingFailure::InvalidIriMapping
        | ProcessingFailure::InvalidKeywordAlias
        | ProcessingFailure::InvalidContainerMapping
        | ProcessingFailure::ProtectedTermRedefinition
        | ProcessingFailure::RecursiveContextInclusion
        | ProcessingFailure::ContextOverflow
        | ProcessingFailure::ForbiddenVocab
        | _ => ContextError::MalformedBodyContext { reason: with_causes(&error) },
    }
}

/// `error` and every cause under it, outermost first.
///
/// The processor reports why a context failed in the error's source chain rather than in its own
/// message: a context document that holds no usable `@context` says only which document it was.
fn with_causes(error: &(dyn Error + 'static)) -> String {
    successors(Some(error), |&cause| cause.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::Parse;
    use libra_jsonld_term_expansion::name::{ExpandedIri, Term};
    use pretty_assertions::assert_eq;
    use std::{collections::BTreeMap, path::PathBuf};
    use wiremock::{
        Mock,
        MockServer,
        ResponseTemplate,
        matchers::{method, path},
    };

    const LD_JSON: Option<&str> = Some("application/ld+json");
    const JSON: Option<&str> = Some("application/json");

    fn url(text: &str) -> Url {
        Url::parse(text).expect("the test address is a URL")
    }

    fn resolver(config: &JsonLd) -> ContextResolver {
        ContextResolver::new(config).expect("the resolver should build")
    }

    fn body_context(source: &str) -> Value {
        let (value, _) = Value::parse_str(source).expect("test context should parse");
        value
    }

    fn context_link(url: &str) -> String {
        format!("<{url}>; rel=\"{CONTEXT_RELATION}\"; type=\"application/ld+json\"")
    }

    #[tokio::test]
    async fn a_request_with_no_context_gets_the_core_context() {
        let resolved = resolver(&JsonLd::default()).resolve(&RequestContext::default()).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("Property")).unwrap(),
            ExpandedIri::new("https://uri.etsi.org/ngsi-ld/Property")
        );
        assert_eq!(
            resolved.expand(&Term::new("Widget")).unwrap(),
            ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/Widget"),
            "an undefined term must fall back to the default context, as the broker does"
        );
    }

    #[tokio::test]
    async fn the_core_context_alone_reads_every_name_as_a_request_with_no_context_does() {
        let resolver = resolver(&JsonLd::default());
        let unannounced = resolver.resolve(&RequestContext::default()).await.unwrap();

        for name in [
            "Property",
            "location",
            "scope",
            "Widget",
            "https://uri.fiware.org/ns/data-models#Vehicle",
            "ngsi-ld:Vehicle",
        ] {
            assert_eq!(resolver.core().expand(&Term::new(name)), unannounced.expand(&Term::new(name)), "{name}");
        }
    }

    /// Reads one name under the context a request names by `Link`, with fetching switched off, so a
    /// name that needed the network would fail instead.
    async fn read_under_link(address: &str, name: &str) -> Result<Option<ExpandedIri>, ContextError> {
        let offline = JsonLd {
            allow_remote: false,
            ..JsonLd::default()
        };
        let link = context_link(address);
        let request = RequestContext {
            content_type: JSON,
            body_context: None,
            link_headers: &[link.as_str()],
        };

        Ok(resolver(&offline).resolve(&request).await?.expand(&Term::new(name)))
    }

    #[tokio::test]
    async fn naming_any_core_release_reads_every_name_as_a_request_with_no_context_does() {
        let unannounced = resolver(&JsonLd::default()).resolve(&RequestContext::default()).await.unwrap();

        for release in core_context::EARLIER_RELEASES.into_iter().chain([core_context::url().as_str()]) {
            for name in ["description", "title", "name", "scope", "location", "Widget"] {
                assert_eq!(
                    read_under_link(release, name).await.unwrap(),
                    unannounced.expand(&Term::new(name)),
                    "{name} under {release}"
                );
            }
        }
    }

    #[tokio::test]
    async fn the_core_context_is_read_as_release_1_9_whatever_release_a_request_names() {
        let unversioned = "https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld";

        assert_eq!(
            read_under_link(unversioned, "description").await.unwrap(),
            Some(ExpandedIri::new("http://purl.org/dc/terms/description"))
        );
        assert_eq!(
            read_under_link(unversioned, "name").await.unwrap(),
            Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/name"))
        );
    }

    #[tokio::test]
    async fn the_data_integrity_context_is_not_a_context_a_request_can_name() {
        // It ships only for the core context to scope `ngsildproof` to. Named by a caller, it is a
        // context like any other, and it is not on the allow list.
        assert!(read_under_link("https://w3id.org/security/data-integrity/v2", "proof").await.is_err());
    }

    #[tokio::test]
    async fn a_context_restating_core_terms_as_release_1_0_did_is_read_with_the_core_meaning() {
        let context = body_context(
            r#"{"description": "https://uri.etsi.org/ngsi-ld/description", "Building": "https://smartdatamodels.org/dataModel.Building/Building"}"#,
        );
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        let resolved = resolver(&JsonLd::default()).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("description")),
            Some(ExpandedIri::new("http://purl.org/dc/terms/description"))
        );
        assert_eq!(
            resolved.expand(&Term::new("Building")),
            Some(ExpandedIri::new("https://smartdatamodels.org/dataModel.Building/Building"))
        );
    }

    #[tokio::test]
    async fn a_body_context_changes_what_a_term_means() {
        // The caller aliases `Vehicle` to an IRI no policy names, which a string comparison misses.
        let context = body_context(r#"{"Vehicle": "https://example.test/probe#Vehicle"}"#);
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        let resolved = resolver(&JsonLd::default()).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("Vehicle")).unwrap(),
            ExpandedIri::new("https://example.test/probe#Vehicle")
        );
    }

    #[tokio::test]
    async fn redefining_a_core_term_is_refused() {
        // Libra composes the core context last and would read `location` as the core term; a broker
        // with a positional rule would store it under the caller's IRI.
        let context = body_context(r#"{"location": "https://example.test/probe#location", "Sensor": "https://example.test/probe#Sensor"}"#);
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        let refused = resolver(&JsonLd::default()).resolve(&request).await;

        assert!(matches!(refused, Err(ContextError::RedefinesCoreTerm { term }) if term == Term::new("location")));
    }

    #[tokio::test]
    async fn restating_a_core_term_with_its_own_iri_is_accepted_and_new_terms_are_the_callers() {
        let context = body_context(r#"{"location": "https://uri.etsi.org/ngsi-ld/location", "Sensor": "https://example.test/probe#Sensor"}"#);
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        let resolved = resolver(&JsonLd::default()).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("location")).unwrap(),
            ExpandedIri::new("https://uri.etsi.org/ngsi-ld/location")
        );
        assert_eq!(
            resolved.expand(&Term::new("Sensor")).unwrap(),
            ExpandedIri::new("https://example.test/probe#Sensor")
        );
    }

    #[tokio::test]
    async fn restating_a_core_term_in_the_core_namespace_over_http_is_accepted() {
        // The Smart Data Models context maps `location` this way.
        let context = body_context(r#"{"location": "http://uri.etsi.org/ngsi-ld/location"}"#);
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        let resolved = resolver(&JsonLd::default()).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("location")).unwrap().as_str(),
            "https://uri.etsi.org/ngsi-ld/location"
        );
    }

    #[tokio::test]
    async fn the_smart_data_models_definition_of_coordinates_is_accepted_and_the_core_one_applies() {
        // The Smart Data Models context writes `coordinates` this way and never defines `geojson`.
        let context = body_context(r#"{"coordinates": {"@container": "@list", "@id": "geojson:coordinates"}}"#);
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        let resolved = resolver(&JsonLd::default()).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("coordinates")).unwrap().as_str(),
            "https://purl.org/geojson/vocab#coordinates"
        );
    }

    #[tokio::test]
    async fn a_type_scoped_context_in_a_body_is_refused() {
        let context = body_context(r#"{"Vehicle": {"@id": "https://example.test/Vehicle", "@context": {"speed": "https://example.test/secret"}}}"#);
        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[],
        };

        assert!(matches!(
            resolver(&JsonLd::default()).resolve(&request).await,
            Err(ContextError::MalformedBodyContext { .. })
        ));
    }

    #[tokio::test]
    async fn a_preloaded_context_with_a_scoped_definition_is_refused_at_startup() {
        let mut resolver = resolver(&JsonLd::default());

        let refused = resolver.preload(
            url("https://example.test/scoped.jsonld"),
            r#"{"@context": {"Vehicle": {"@id": "https://example.test/Vehicle", "@context": {}}}}"#,
        );

        assert!(matches!(refused, Err(ContextError::Malformed { .. })));
    }

    async fn with_links(links: &[&str]) -> Result<ResolvedContext, ContextError> {
        let mut resolver = resolver(&JsonLd {
            allow_remote: false,
            ..JsonLd::default()
        });
        resolver
            .preload(
                url("https://example.test/a.jsonld"),
                r#"{"@context": {"Vehicle": "https://example.test/Vehicle"}}"#,
            )
            .unwrap();

        resolver
            .resolve(&RequestContext {
                content_type: None,
                link_headers: links,
                body_context: None,
            })
            .await
    }

    #[tokio::test]
    async fn a_single_typed_context_link_is_used() {
        let resolved = with_links(&["<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\""])
            .await
            .unwrap();

        assert_eq!(
            resolved.expand(&Term::new("Vehicle")).unwrap(),
            ExpandedIri::new("https://example.test/Vehicle")
        );
    }

    #[tokio::test]
    async fn two_context_links_are_refused_in_one_header_or_two() {
        let link = "<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\"";
        let folded = format!("{link}, {link}");

        assert!(matches!(with_links(&[&folded]).await, Err(ContextError::UnusableContextLink { .. })));
        assert!(matches!(with_links(&[link, link]).await, Err(ContextError::UnusableContextLink { .. })));
    }

    #[tokio::test]
    async fn a_context_link_without_the_json_ld_type_is_refused() {
        let untyped = "<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"";
        let other = "<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/json\"";

        assert!(matches!(with_links(&[untyped]).await, Err(ContextError::UnusableContextLink { .. })));
        assert!(matches!(with_links(&[other]).await, Err(ContextError::UnusableContextLink { .. })));
    }

    #[tokio::test]
    async fn a_context_link_with_an_anchor_is_refused() {
        let anchored =
            "<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\"; anchor=\"https://elsewhere.test/\"";

        assert!(matches!(with_links(&[anchored]).await, Err(ContextError::UnusableContextLink { .. })));
    }

    #[tokio::test]
    async fn a_context_link_with_a_repeated_rel_is_refused_whichever_comes_first() {
        // Read by RFC 8288, the first is no context link and the request would resolve against the
        // core context alone, while a broker reading every `rel` applies the context unchecked.
        let hidden = "<https://example.test/a.jsonld>; rel=\"alternate\"; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\"";
        let shown = "<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; rel=\"alternate\"; type=\"application/ld+json\"";
        // The other way round: Libra read the second `rel` as the only one, a broker the empty first.
        let bare = "<https://example.test/a.jsonld>; rel; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\"";

        assert!(matches!(with_links(&[hidden]).await, Err(ContextError::MalformedLinkHeader { .. })));
        assert!(matches!(with_links(&[shown]).await, Err(ContextError::MalformedLinkHeader { .. })));
        assert!(matches!(with_links(&[bare]).await, Err(ContextError::MalformedLinkHeader { .. })));
    }

    #[tokio::test]
    async fn a_context_link_with_a_repeated_type_is_refused() {
        // A broker reading the last `type` would ignore the link that Libra applies.
        let retyped = "<https://example.test/a.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\"; type=\"text/html\"";

        assert!(matches!(with_links(&[retyped]).await, Err(ContextError::MalformedLinkHeader { .. })));
    }

    #[tokio::test]
    async fn a_link_header_context_is_fetched_and_applied() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ctx.jsonld"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(r#"{"@context": {"WeatherObserved": "https://smartdatamodels.org/dataModel.Weather/WeatherObserved"}}"#),
            )
            .mount(&server)
            .await;

        let context_url = format!("{}/ctx.jsonld", server.uri());
        let link = context_link(&context_url);
        let config = JsonLd {
            allowed_contexts: vec![url(&server.uri())],
            ..JsonLd::default()
        };
        let request = RequestContext {
            content_type: JSON,
            body_context: None,
            link_headers: &[&link],
        };

        let resolved = resolver(&config).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("WeatherObserved")).unwrap(),
            ExpandedIri::new("https://smartdatamodels.org/dataModel.Weather/WeatherObserved")
        );
    }

    #[tokio::test]
    async fn a_context_that_may_not_be_fetched_fails_the_request() {
        // The failure that must not degrade into "match nothing": if this returned the core
        // context instead of an error, a caller could disable every policy about their own terms
        // by naming a context Libra will not fetch.
        let link = context_link("https://not-allowed.test/ctx.jsonld");
        let request = RequestContext {
            content_type: JSON,
            body_context: None,
            link_headers: &[&link],
        };

        let error = resolver(&JsonLd::default()).resolve(&request).await.expect_err("must fail closed");

        // The loader's own refusal reaches the caller intact, rather than being flattened into a
        // generic processing failure: the operator needs to see that it was the allow list.
        assert!(matches!(error, ContextError::NotAllowed { .. }), "got {error:?}");
        assert!(error.to_string().contains("not-allowed.test"));
    }

    #[tokio::test]
    async fn a_context_document_without_a_context_fails_the_request_and_says_why() {
        // The processor names only the document in its own message and keeps the reason as its
        // cause, so the reason has to come from the cause.
        let mut resolver = resolver(&JsonLd::default());
        resolver
            .preload(url("https://example.test/empty.jsonld"), r#"{"Vehicle": "https://example.test/Vehicle"}"#)
            .unwrap();
        let link = context_link("https://example.test/empty.jsonld");
        let request = RequestContext {
            content_type: JSON,
            body_context: None,
            link_headers: &[&link],
        };

        let error = resolver.resolve(&request).await.expect_err("must fail closed");

        let ContextError::MalformedBodyContext { reason } = &error else {
            panic!("got {error:?}");
        };
        assert!(reason.contains("example.test/empty.jsonld"), "{reason}");
        assert!(reason.contains("missing `@context` entry"), "{reason}");
    }

    #[tokio::test]
    async fn mixing_the_two_channels_is_refused() {
        let context = body_context(r#"{"Thing": "https://example.test/Thing"}"#);
        let link = context_link("https://example.test/ctx.jsonld");

        let request = RequestContext {
            content_type: LD_JSON,
            body_context: Some(&context),
            link_headers: &[&link],
        };
        assert!(matches!(
            resolver(&JsonLd::default()).resolve(&request).await,
            Err(ContextError::LinkHeaderNotAllowed)
        ));

        let request = RequestContext {
            content_type: JSON,
            body_context: Some(&context),
            link_headers: &[],
        };
        assert!(matches!(
            resolver(&JsonLd::default()).resolve(&request).await,
            Err(ContextError::BodyContextNotAllowed)
        ));
    }

    #[tokio::test]
    async fn a_link_without_the_context_relation_is_not_a_context() {
        // A `Link` header is used for other things too. Treating an unrelated link as a context
        // would fetch whatever it points at.
        let link = "<https://example.test/other>; rel=\"describedby\"".to_owned();
        let request = RequestContext {
            content_type: JSON,
            body_context: None,
            link_headers: &[&link],
        };

        let resolved = resolver(&JsonLd::default()).resolve(&request).await.unwrap();

        assert_eq!(
            resolved.expand(&Term::new("Property")).unwrap(),
            ExpandedIri::new("https://uri.etsi.org/ngsi-ld/Property")
        );
    }

    #[tokio::test]
    async fn a_context_preloaded_from_disk_resolves_with_fetching_switched_off() {
        // What makes an air-gapped deployment possible. A preloaded document is consulted before
        // the allow list and before the network, so it needs neither.
        let directory = tempfile::tempdir().expect("a temporary directory");
        let path = directory.path().join("fleet.jsonld");
        fs::write(&path, r#"{"@context":{"Vehicle":"https://uri.fiware.org/ns/data-models#Vehicle"}}"#).expect("writable");

        let config = JsonLd {
            allow_remote: false,
            preloaded_contexts: BTreeMap::from([(url("https://example.test/fleet.jsonld"), path)]),
            ..JsonLd::default()
        };
        let resolver = ContextResolver::new(&config).expect("the resolver should build");

        let context = resolver
            .resolve(&RequestContext {
                content_type: None,
                link_headers: &["<https://example.test/fleet.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\""],
                body_context: None,
            })
            .await
            .expect("a preloaded context should resolve without fetching");

        assert_eq!(
            context.expand(&Term::new("Vehicle")).map(|iri| iri.as_str().to_owned()),
            Some("https://uri.fiware.org/ns/data-models#Vehicle".to_owned())
        );
    }

    #[tokio::test]
    async fn a_preloaded_context_that_is_not_there_stops_the_process() {
        // Fatal at startup rather than deferred: the deployment that preloads is the one that
        // cannot fetch, so there is no fallback to discover this on a request.
        let config = JsonLd {
            allow_remote: false,
            preloaded_contexts: BTreeMap::from([(url("https://example.test/fleet.jsonld"), PathBuf::from("/nonexistent/fleet.jsonld"))]),
            ..JsonLd::default()
        };

        assert!(matches!(ContextResolver::new(&config), Err(ContextError::PreloadUnreadable { .. })));
    }
}
