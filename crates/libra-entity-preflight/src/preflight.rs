//! The client that reads from the broker what a layer judges a request against.

use crate::error::PreflightError;
use http::{HeaderMap, header::ACCEPT};
use jstrict::Value;
use libra_fetched_body::{FetchedBodyError, read};
use libra_json_body::strict::parse;
use libra_jsonld_term_expansion::{name::ExpandedIri, resolved::ResolvedContext};
use libra_ngsi_ld_operation::{
    path::API_PREFIX,
    resource::{Resource, ResourceId},
};
use libra_ngsi_ld_representation::accept::MediaType;
use libra_tenant::TENANT_HEADER;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Client, redirect::Policy};
use std::{sync::Arc, time::Duration};
use url::Url;

/// How long a pre-flight may take before the request it guards is refused.
///
/// Short on purpose: the caller is waiting on it, and a pre-flight that hangs must become a
/// refusal quickly rather than holding a connection open for as long as the broker likes.
const PREFLIGHT_TIMEOUT: Duration = Duration::from_secs(5);

/// Characters that must not survive into a path segment.
///
/// An entity identifier reaches this crate already decoded, by `libra-ngsi-ld-operation`, so it
/// has to be encoded again before it goes back into a URL. A `/` or a `?` left raw would move the
/// pre-flight to a different resource than the one the request addressed, and it is that
/// resource's type or scope the request would then be judged by. `url`'s own segment encoder is
/// not used because it drops a `.` or `..` segment rather than encoding it, which addresses the
/// collection instead of the entity.
const PATH_SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b'%')
    .add(b'\\')
    .add(b'^')
    .add(b'|');

/// Characters that must not survive into a query value: all but the unreserved ones (RFC 3986).
///
/// An IRI carries `:`, `/`, `#` and often `&` or `=`, and each would end the value, start a
/// fragment or start another parameter if it went raw.
const QUERY_VALUE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// The characters a selector of entity types reads as its own syntax (NGSI-LD clause 4.17).
///
/// A type whose IRI holds one cannot be named in a selector without being read as two names or
/// a group of them.
const SELECTOR_SYNTAX: [char; 5] = [',', ';', '|', '(', ')'];

/// Which representation of an entity the pre-flight reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityEndpoint {
    /// `GET /entities/{id}` (NGSI-LD clause 5.7.1).
    Current,
    /// `GET /temporal/entities/{id}` (NGSI-LD clause 5.7.3).
    ///
    /// A temporal request is pre-flighted against the resource it addresses, so an entity whose
    /// history outlives its current representation is still found.
    Temporal,
}

impl EntityEndpoint {
    /// The endpoint that answers for the entity a request addresses.
    #[must_use]
    pub const fn for_resource(resource: &Resource) -> Self {
        if resource.is_temporal() { Self::Temporal } else { Self::Current }
    }

    /// The collection the entity is read from, and the query that bounds the answer.
    ///
    /// The read carries no `local=true` (NGSI-LD clause 6.3.18), because the request it vouches for
    /// carries none: a distributing broker forwards a write to every registered source whose
    /// registration matches (clause 4.3.6), so a pre-flight answered from the broker's own store
    /// alone would call an entity absent, or of an allowed type, that a source holds under a
    /// forbidden one, and the write would reach it. Asking as widely as the write reaches costs a
    /// fan-out per pre-flight, and is the only answer that describes what the write will change. It
    /// also ties the pre-flight to every registered source: Scorpio forwards a retrieval by
    /// identifier to each source registered in the tenant that can retrieve, whatever type it
    /// registers, so one unreachable source fails the pre-flight, and the request is refused rather
    /// than judged on a partial answer.
    /// `lastN=1` bounds a temporal answer to one instance per attribute, since only the entity's
    /// system members are being read.
    const fn address(self) -> ResourceAddress {
        match self {
            Self::Current => ResourceAddress {
                collection: "/entities",
                query: None,
            },
            Self::Temporal => ResourceAddress {
                collection: "/temporal/entities",
                query: Some("lastN=1"),
            },
        }
    }
}

/// Where under the API root a pre-flighted resource is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResourceAddress {
    /// The collection path the identifier is appended to.
    collection: &'static str,
    /// The query string the read carries, if any.
    query: Option<&'static str>,
}

/// `GET /csourceRegistrations/{id}` (NGSI-LD clause 5.9.3).
const REGISTRATION_ADDRESS: ResourceAddress = ResourceAddress {
    collection: "/csourceRegistrations",
    query: None,
};

/// `GET /attributes?details=true` (NGSI-LD clause 5.7.9), under the API root.
const ATTRIBUTE_DETAILS: &str = "/attributes?details=true";

/// `GET /entities` (NGSI-LD clause 5.7.2), under the API root.
const ENTITIES: &str = "/entities";

/// Fetches from the broker what a layer judges a request against: the entity or registration a
/// by-id request addresses, or the entity types that hold each attribute.
#[derive(Debug, Clone)]
pub struct Preflight {
    /// One client, held for the life of the layer, rather than one per request.
    client: Client,
    broker_url: Url,
    max_body_bytes: usize,
    /// The context every answer is compacted under, and so the only one it may be read under.
    core: Arc<ResolvedContext>,
}

impl Preflight {
    /// Builds the pre-flight client.
    ///
    /// `core` is the core context alone, as a request carrying no context of its own is resolved.
    /// A pre-flight carries no context of the request it vouches for, so the broker compacts every
    /// answer under the core context alone (NGSI-LD clause 6.3.5), and [`Preflight::answer_context`]
    /// hands `core` back for reading it.
    ///
    /// # Errors
    ///
    /// Returns [`PreflightError::Client`] if the HTTP client cannot be built. Reported at
    /// construction rather than on the first request, so a deployment that cannot pre-flight finds
    /// out at startup.
    pub fn new(broker_url: Url, max_body_bytes: usize, core: Arc<ResolvedContext>) -> Result<Preflight, PreflightError> {
        // No redirect is followed: the pre-flight reads the entity at the address the request
        // names, and a broker answer that points elsewhere is a refusal, not a second address to
        // judge the request by.
        let client = Client::builder()
            .timeout(PREFLIGHT_TIMEOUT)
            .redirect(Policy::none())
            .build()
            .map_err(|error| PreflightError::Client { reason: error.to_string() })?;

        Ok(Preflight {
            client,
            broker_url,
            max_body_bytes,
            core,
        })
    }

    /// The context the names in every answer of this pre-flight are read under.
    ///
    /// It is the context the broker compacted the answer with, which is the core context alone,
    /// whatever context the request itself carried. A stored entity's `type` is the broker's data,
    /// spelled the way the broker chose to compact it: read under the request's own context
    /// instead, a name the broker wrote for one IRI would be taken for whichever IRI the caller's
    /// context gave that name.
    #[must_use]
    pub fn answer_context(&self) -> &ResolvedContext {
        &self.core
    }

    /// Fetches one entity, whole.
    ///
    /// The pre-flight states its own `Accept` rather than inheriting the broker's default, because
    /// the answer is read as a normalized entity: `type` and `scope` members of the document, not
    /// of a `GeoJSON` `properties` container. A broker configured to default to
    /// `application/geo+json` would send something else, and the reading would be wrong rather
    /// than absent.
    ///
    /// `headers` are the ones the request arrived with. One of them is carried across:
    /// `NGSILD-Tenant`, which decides which data set the entity is looked up in. Without it the
    /// pre-flight would read the default tenant and judge the request against another entity.
    ///
    /// The request's `@context` is not carried, in any channel. A retrieval takes its context from a
    /// `Link` header alone (NGSI-LD clause 6.3.5), so an inline `@context` cannot travel on it, and
    /// a context named in one of several `Link` headers reaches the broker only if both read the
    /// same header. Asked with none, the broker compacts the answer under the core context alone,
    /// which Libra holds as well, so the answer is read under exactly the context it was written in;
    /// see [`Preflight::answer_context`]. The comparison does not need the two spelled alike: the
    /// request's names are expanded under the request's context, the answer's under the core
    /// context, and the IRIs are compared.
    ///
    /// Nothing else is forwarded. `Authorization` is not: the caller's credential stops at Libra,
    /// and the authentication layer has removed it before any pre-flight runs; it is left out here
    /// as well, so no wiring order can put it back. The identity headers Libra adds are not either, because
    /// they are added below the enforcement layers and are the proxy's statement about the caller
    /// rather than part of the question being asked.
    ///
    /// # Errors
    ///
    /// Returns a [`PreflightError`] if the URL cannot be built, the broker cannot be reached,
    /// answers with anything but success, sends more than the configured limit, or sends something
    /// that is not a JSON document, is nested past the strict parse's limit or repeats a member.
    pub async fn entity(&self, id: &ResourceId, endpoint: EntityEndpoint, headers: &HeaderMap) -> Result<Value, PreflightError> {
        self.fetch(self.url_for(endpoint.address(), id)?, headers).await
    }

    /// Fetches one context source registration, whole (NGSI-LD clause 5.9.3).
    ///
    /// An update or a delete of a registration names it by identifier alone, so what it registers
    /// and in which scope is read from the broker first, exactly as it is for an entity. The tenant
    /// is carried across and the request's context is not, for the same reasons as
    /// [`Preflight::entity`], so the answer is read under [`Preflight::answer_context`] too.
    ///
    /// # Errors
    ///
    /// As [`Preflight::entity`].
    pub async fn registration(&self, id: &ResourceId, headers: &HeaderMap) -> Result<Value, PreflightError> {
        self.fetch(self.url_for(REGISTRATION_ADDRESS, id)?, headers).await
    }

    /// Fetches the detailed attribute list (NGSI-LD clause 5.7.9): every attribute, with the entity
    /// types whose instances have it.
    ///
    /// The attribute list (clause 5.7.8) names attributes and not the types that hold them, so a
    /// layer that lists an attribute only when a type it allows holds it reads those types here.
    /// The tenant is carried across and the request's context is not, for the same reasons as
    /// [`Preflight::entity`], so the answer is read under [`Preflight::answer_context`] too.
    ///
    /// # Errors
    ///
    /// As [`Preflight::entity`].
    pub async fn attribute_details(&self, headers: &HeaderMap) -> Result<Value, PreflightError> {
        let broker = self.broker_url.as_str().trim_end_matches('/');

        self.fetch(Url::parse(&format!("{broker}{API_PREFIX}{ATTRIBUTE_DETAILS}"))?, headers).await
    }

    /// Fetches up to `limit` entities of the given types that have `attribute` (NGSI-LD clause
    /// 5.7.2), with that attribute alone.
    ///
    /// The attribute index (clauses 5.7.8 to 5.7.10) names the types whose instances have an
    /// attribute, and an entity of an allowed and a forbidden type counts for both, so an
    /// attribute listed under an allowed type may be held only by entities the restriction
    /// withholds. A layer that lists such an attribute only when an entity it shows holds it reads
    /// the holders here.
    ///
    /// The query names the attribute in `attrs`, which matches only entities that have it (clause
    /// 6.4.3.2), and not in `q`, whose attribute names are terms (clause 4.9): the pre-flight carries
    /// no context to define one, and an IRI is not one. Each type is named by its IRI, as clause
    /// 4.17 allows. When one of them cannot be written in a selector, the query names no type and
    /// matches every entity that has the attribute. The tenant is carried across and the request's
    /// context is not, for the same reasons as [`Preflight::entity`], so the answer is read under
    /// [`Preflight::answer_context`] too.
    ///
    /// # Errors
    ///
    /// As [`Preflight::entity`].
    pub async fn entities_holding(&self, attribute: &ExpandedIri, types: &[ExpandedIri], limit: usize, headers: &HeaderMap) -> Result<Value, PreflightError> {
        let broker = self.broker_url.as_str().trim_end_matches('/');
        let mut parameters = Vec::with_capacity(3);

        if !types.is_empty() && !types.iter().any(|name| name.as_str().contains(SELECTOR_SYNTAX)) {
            let selector: Vec<String> = types.iter().map(|name| utf8_percent_encode(name.as_str(), QUERY_VALUE).to_string()).collect();
            parameters.push(format!("type={}", selector.join(",")));
        }

        parameters.push(format!("attrs={}", utf8_percent_encode(attribute.as_str(), QUERY_VALUE)));
        parameters.push(format!("limit={limit}"));

        let query = parameters.join("&");

        self.fetch(Url::parse(&format!("{broker}{API_PREFIX}{ENTITIES}?{query}"))?, headers).await
    }

    /// Reads one JSON document from the broker.
    async fn fetch(&self, url: Url, headers: &HeaderMap) -> Result<Value, PreflightError> {
        let mut pending = self.client.get(url).header(ACCEPT, MediaType::JsonLd.as_str());

        if let Some(tenant) = headers.get(&TENANT_HEADER) {
            pending = pending.header(TENANT_HEADER, tenant);
        }

        let response = pending
            .send()
            .await
            .map_err(|error| PreflightError::Unreachable { reason: error.to_string() })?;

        let status = response.status();
        if !status.is_success() {
            return Err(PreflightError::Status { status });
        }

        let limit = u64::try_from(self.max_body_bytes).unwrap_or(u64::MAX);
        if response.content_length().is_some_and(|length| length > limit) {
            return Err(PreflightError::TooLarge);
        }

        // Read under the cap, chunk by chunk: a broker that understates `Content-Length`, or sends
        // none at all, must not be able to choose how much memory Libra allocates.
        let bytes = read(response, self.max_body_bytes).await.map_err(|error| match error {
            FetchedBodyError::TooLarge { .. } => PreflightError::TooLarge,
            FetchedBodyError::Unreadable(error) => PreflightError::Unreadable { reason: error.to_string() },
        })?;

        // The strict parse, because a document repeating `type` or `scope` would be judged by one
        // occurrence while the broker acts on whichever it resolves to.
        Ok(parse(&bytes)?)
    }

    /// The URL the resource `id` names under `address` is fetched from.
    fn url_for(&self, address: ResourceAddress, id: &ResourceId) -> Result<Url, PreflightError> {
        let encoded = utf8_percent_encode(id.as_str(), PATH_SEGMENT);
        let broker = self.broker_url.as_str().trim_end_matches('/');
        let collection = address.collection;

        let url = match address.query {
            None => format!("{broker}{API_PREFIX}{collection}/{encoded}"),
            Some(query) => format!("{broker}{API_PREFIX}{collection}/{encoded}?{query}"),
        };

        Ok(Url::parse(&url)?)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        error::PreflightError,
        preflight::{EntityEndpoint, Preflight, REGISTRATION_ADDRESS},
    };
    use http::{
        HeaderMap,
        HeaderValue,
        StatusCode,
        header::{ACCEPT, AUTHORIZATION, LINK},
    };
    use jstrict::{Value, json};
    use libra_json_body::{error::BodyError, nesting::MAX_DEPTH};
    use libra_jsonld_term_expansion::{
        name::{ExpandedIri, Term},
        resolved::ResolvedContext,
    };
    use libra_ngsi_ld_operation::resource::{Resource, ResourceId};
    use libra_tenant::TENANT_HEADER;
    use pretty_assertions::assert_eq;
    use std::sync::Arc;
    use url::Url;
    use wiremock::{
        Mock,
        MockServer,
        ResponseTemplate,
        matchers::{header, method, path, query_param, query_param_is_missing},
    };

    /// A stand-in for the core context, reduced to the vocabulary it expands undefined names into.
    fn core() -> Arc<ResolvedContext> {
        Arc::new(ResolvedContext::from_json(r#"{"@vocab": "https://uri.etsi.org/ngsi-ld/default-context/"}"#).expect("the stand-in should process"))
    }

    fn preflight() -> Preflight {
        Preflight::new(Url::parse("http://broker.test:1026/").expect("a URL"), 1024, core()).expect("the client should build")
    }

    fn url_for(id: &str, endpoint: EntityEndpoint) -> String {
        preflight()
            .url_for(endpoint.address(), &ResourceId::new(id))
            .expect("the URL should build")
            .into()
    }

    #[test]
    fn an_entity_is_fetched_whole_rather_than_through_an_attribute_selector() {
        // `?attrs=scope` asks for an attribute named `scope`. A scope is a system member, so a
        // broker that honours the selector answers with an entity that has none, which would
        // be read as "this entity has no scope".
        assert_eq!(
            url_for("urn:ngsi-ld:Vehicle:1", EntityEndpoint::Current),
            "http://broker.test:1026/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1"
        );
    }

    #[test]
    fn a_temporal_request_is_pre_flighted_against_the_temporal_endpoint() {
        assert_eq!(
            url_for("urn:ngsi-ld:Vehicle:1", EntityEndpoint::Temporal),
            "http://broker.test:1026/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1?lastN=1"
        );
    }

    #[test]
    fn an_identifier_cannot_move_the_pre_flight_to_another_resource() {
        // The identifier arrives decoded, so a raw separator in it would address something else
        // entirely, and the answer from that something else is what the request would then be
        // judged against.
        assert_eq!(
            url_for("urn:x/../../subscriptions", EntityEndpoint::Current),
            "http://broker.test:1026/ngsi-ld/v1/entities/urn:x%2F..%2F..%2Fsubscriptions"
        );
        assert_eq!(
            url_for("urn:x?attrs=none", EntityEndpoint::Current),
            "http://broker.test:1026/ngsi-ld/v1/entities/urn:x%3Fattrs=none"
        );
    }

    #[test]
    fn a_trailing_slash_on_the_broker_url_does_not_double_up() {
        let trimmed = Preflight::new(Url::parse("http://broker.test:1026").expect("a URL"), 1024, core()).expect("the client should build");
        let id = ResourceId::new("urn:e:1");

        assert_eq!(
            trimmed.url_for(EntityEndpoint::Current.address(), &id).expect("the URL should build"),
            preflight().url_for(EntityEndpoint::Current.address(), &id).expect("the URL should build")
        );
    }

    #[test]
    fn a_registration_is_read_from_the_registrations_collection_with_its_identifier_encoded() {
        assert_eq!(
            String::from(
                preflight()
                    .url_for(REGISTRATION_ADDRESS, &ResourceId::new("urn:ngsi-ld:ContextSourceRegistration:1/x"))
                    .expect("the URL should build")
            ),
            "http://broker.test:1026/ngsi-ld/v1/csourceRegistrations/urn:ngsi-ld:ContextSourceRegistration:1%2Fx"
        );
    }

    #[tokio::test]
    async fn a_registration_is_fetched_without_the_callers_credential() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ngsi-ld/v1/csourceRegistrations/urn:r:1"))
            .and(header(ACCEPT, "application/ld+json"))
            .respond_with(json_ld(r#"{"id":"urn:r:1","type":"ContextSourceRegistration"}"#))
            .mount(&server)
            .await;

        let preflight = Preflight::new(Url::parse(&server.uri()).expect("a URL"), 1024, core()).expect("the client should build");
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer abc"));

        assert_eq!(
            preflight.registration(&ResourceId::new("urn:r:1"), &headers).await.ok(),
            Some(json!({ "id": "urn:r:1", "type": "ContextSourceRegistration" }))
        );
        assert!(!carried_a_credential(&server).await);
    }

    #[tokio::test]
    async fn the_detailed_attribute_list_is_read_in_the_callers_tenant_and_under_no_context_of_theirs() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ngsi-ld/v1/attributes"))
            .and(query_param("details", "true"))
            .and(header(ACCEPT, "application/ld+json"))
            .and(header(TENANT_HEADER, "acme"))
            .respond_with(json_ld(
                r#"[{"id":"ngsi-ld:default-context/speed","type":"Attribute","typeNames":["Vehicle"]}]"#,
            ))
            .mount(&server)
            .await;

        let preflight = Preflight::new(Url::parse(&server.uri()).expect("a URL"), 1024, core()).expect("the client should build");
        let mut headers = HeaderMap::new();
        headers.insert(TENANT_HEADER, HeaderValue::from_static("acme"));
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer abc"));
        headers.insert(
            LINK,
            HeaderValue::from_static("<https://example.test/context.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\""),
        );

        assert_eq!(
            preflight.attribute_details(&headers).await.ok(),
            Some(json!([{ "id": "ngsi-ld:default-context/speed", "type": "Attribute", "typeNames": ["Vehicle"] }]))
        );
        let received = server.received_requests().await.unwrap_or_default();
        assert!(received.iter().all(|request| !request.headers.contains_key(LINK)));
        assert!(!carried_a_credential(&server).await);
    }

    /// The query string the broker received, as it was written on the wire.
    async fn raw_queries(server: &MockServer) -> Vec<String> {
        let received = server.received_requests().await.unwrap_or_default();

        received.iter().map(|request| request.url.query().unwrap_or_default().to_owned()).collect()
    }

    #[tokio::test]
    async fn the_holders_of_an_attribute_are_read_by_iri_in_the_callers_tenant_and_under_no_context_of_theirs() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ngsi-ld/v1/entities"))
            .and(header(ACCEPT, "application/ld+json"))
            .and(header(TENANT_HEADER, "acme"))
            .respond_with(json_ld(r#"[{"id":"urn:e:1","type":"Vehicle"}]"#))
            .mount(&server)
            .await;

        let preflight = Preflight::new(Url::parse(&server.uri()).expect("a URL"), 1024, core()).expect("the client should build");
        let mut headers = HeaderMap::new();
        headers.insert(TENANT_HEADER, HeaderValue::from_static("acme"));
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer abc"));
        headers.insert(
            LINK,
            HeaderValue::from_static("<https://example.test/context.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\""),
        );
        let types = [
            ExpandedIri::new("https://uri.fiware.org/ns/data-models#Vehicle"),
            ExpandedIri::new("https://example.test/a&b=c#Car"),
        ];

        let answer = preflight
            .entities_holding(&ExpandedIri::new("https://uri.fiware.org/ns/data-models#alarmCode"), &types, 51, &headers)
            .await;

        assert_eq!(answer.ok(), Some(json!([{ "id": "urn:e:1", "type": "Vehicle" }])));
        assert_eq!(
            raw_queries(&server).await,
            vec![
                "type=https%3A%2F%2Furi.fiware.org%2Fns%2Fdata-models%23Vehicle,https%3A%2F%2Fexample.test%2Fa%26b%3Dc%23Car\
                 &attrs=https%3A%2F%2Furi.fiware.org%2Fns%2Fdata-models%23alarmCode&limit=51"
                    .replace(char::is_whitespace, "")
            ],
            "each IRI is one value, and the selector's commas separate them"
        );
        let received = server.received_requests().await.unwrap_or_default();
        assert!(received.iter().all(|request| !request.headers.contains_key(LINK)));
        assert!(!carried_a_credential(&server).await);
    }

    #[tokio::test]
    async fn a_type_the_selector_cannot_name_leaves_the_selection_out() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ngsi-ld/v1/entities"))
            .respond_with(json_ld("[]"))
            .mount(&server)
            .await;
        let preflight = Preflight::new(Url::parse(&server.uri()).expect("a URL"), 1024, core()).expect("the client should build");
        let types = [
            ExpandedIri::new("https://uri.fiware.org/ns/data-models#Vehicle"),
            ExpandedIri::new("urn:type:(a|b)"),
        ];

        let answer = preflight.entities_holding(&ExpandedIri::new("urn:attr:x"), &types, 51, &HeaderMap::new()).await;

        assert_eq!(answer.ok(), Some(json!([])));
        assert_eq!(raw_queries(&server).await, vec!["attrs=urn%3Aattr%3Ax&limit=51".to_owned()]);
    }

    #[tokio::test]
    async fn the_pre_flight_carries_the_tenant_and_none_of_the_requests_context() {
        // However the request named its context, the answer comes back compacted under the core
        // context alone, which is the context it is then read under.
        let server = broker_answering(json_ld(r#"{"id":"urn:e:1","type":"Building"}"#)).await;
        let preflight = Preflight::new(Url::parse(&server.uri()).expect("a URL"), 1024, core()).expect("the client should build");
        let mut headers = HeaderMap::new();
        headers.insert(TENANT_HEADER, HeaderValue::from_static("acme"));
        headers.append(LINK, HeaderValue::from_static("<https://example.test/next>; rel=\"next\""));
        headers.append(
            LINK,
            HeaderValue::from_static("<https://example.test/context.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\""),
        );

        assert!(preflight.entity(&ResourceId::new("urn:e:1"), EntityEndpoint::Current, &headers).await.is_ok());
        assert!(
            preflight.registration(&ResourceId::new("urn:e:1"), &headers).await.is_err(),
            "nothing is mounted there"
        );

        let received = server.received_requests().await.unwrap_or_default();
        assert_eq!(received.len(), 2);
        for request in &received {
            assert_eq!(
                request.headers.get(TENANT_HEADER).map(HeaderValue::as_bytes),
                Some(&b"acme"[..]),
                "{}",
                request.url
            );
            assert!(!request.headers.contains_key(LINK), "{} carried a Link header", request.url);
        }
    }

    #[test]
    fn the_answer_is_read_under_the_context_the_pre_flight_was_given() {
        assert_eq!(
            preflight().answer_context().expand(&Term::new("Building")),
            Some(ExpandedIri::new("https://uri.etsi.org/ngsi-ld/default-context/Building"))
        );
    }

    /// Whether any request the broker received carried an `Authorization` header.
    async fn carried_a_credential(server: &MockServer) -> bool {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .any(|request| request.headers.contains_key(AUTHORIZATION))
    }

    #[test]
    fn a_temporal_resource_is_read_from_the_temporal_endpoint() {
        let id = ResourceId::new("urn:e:1");

        assert_eq!(
            EntityEndpoint::for_resource(&Resource::TemporalEntity {
                id: ResourceId::new("urn:e:1")
            }),
            EntityEndpoint::Temporal
        );
        assert_eq!(EntityEndpoint::for_resource(&Resource::Entity { id }), EntityEndpoint::Current);
    }

    async fn broker_answering(template: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/ngsi-ld/v1/entities/urn:e:1"))
            .and(query_param_is_missing("local"))
            .and(header(ACCEPT, "application/ld+json"))
            .respond_with(template)
            .mount(&server)
            .await;

        server
    }

    fn json_ld(body: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_raw(body.to_owned(), "application/ld+json")
    }

    async fn fetch(server: &MockServer, limit: usize) -> Result<Value, PreflightError> {
        let preflight = Preflight::new(Url::parse(&server.uri()).expect("a URL"), limit, core()).expect("the client should build");
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer abc"));

        preflight.entity(&ResourceId::new("urn:e:1"), EntityEndpoint::Current, &headers).await
    }

    #[tokio::test]
    async fn the_entity_is_asked_for_as_widely_as_the_write_reaches_as_json_ld_and_without_the_callers_credential() {
        let server = broker_answering(json_ld(r#"{"id":"urn:e:1","type":"T"}"#)).await;

        assert_eq!(fetch(&server, 1024).await.ok(), Some(json!({ "id": "urn:e:1", "type": "T" })));
        assert!(!carried_a_credential(&server).await);
    }

    #[tokio::test]
    async fn a_non_success_answer_is_an_error_rather_than_an_empty_entity() {
        let server = broker_answering(ResponseTemplate::new(404)).await;

        assert!(matches!(fetch(&server, 1024).await, Err(PreflightError::Status { status }) if status == StatusCode::NOT_FOUND));
    }

    #[tokio::test]
    async fn an_answer_over_the_limit_is_an_error() {
        let server = broker_answering(json_ld(&format!(r#"{{"id":"urn:e:1","padding":"{}"}}"#, "x".repeat(64)))).await;

        assert!(matches!(fetch(&server, 16).await, Err(PreflightError::TooLarge)));
    }

    #[tokio::test]
    async fn a_redirecting_broker_is_an_error_and_the_redirect_is_not_followed() {
        let elsewhere = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(json_ld(r#"{"id":"urn:e:1","type":"Allowed"}"#))
            .mount(&elsewhere)
            .await;
        let server = broker_answering(ResponseTemplate::new(307).insert_header("location", format!("{}/entity", elsewhere.uri()))).await;

        assert!(matches!(fetch(&server, 1024).await, Err(PreflightError::Status { status }) if status == StatusCode::TEMPORARY_REDIRECT));
        assert_eq!(elsewhere.received_requests().await.map(|requests| requests.len()), Some(0));
    }

    #[tokio::test]
    async fn an_answer_that_is_not_json_is_an_error() {
        let server = broker_answering(ResponseTemplate::new(200).set_body_string("<html>")).await;

        assert!(matches!(fetch(&server, 1024).await, Err(PreflightError::NotJson { .. })));
    }

    #[tokio::test]
    async fn an_answer_nested_past_the_limit_is_an_error() {
        let server = broker_answering(json_ld(&format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1)))).await;

        assert_eq!(
            fetch(&server, 1024).await,
            Err(PreflightError::NotJson {
                source: BodyError::TooDeep { limit: MAX_DEPTH }
            })
        );
    }

    #[tokio::test]
    async fn an_answer_repeating_a_member_is_an_error_rather_than_one_reading_of_it() {
        let server = broker_answering(json_ld(r#"{"id":"urn:e:1","type":"Allowed","type":"Forbidden"}"#)).await;

        assert_eq!(
            fetch(&server, 1024).await,
            Err(PreflightError::NotJson {
                source: BodyError::RepeatedMember { member: "type".to_owned() }
            })
        );
    }
}
