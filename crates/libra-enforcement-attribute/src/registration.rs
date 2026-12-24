//! Context source registrations under an attribute restriction.
//!
//! A registration (NGSI-LD 5.2.9) is not an entity, and its members are not attributes: its
//! `endpoint`, `information` and `scope` are what the registration is, and filtering them as if
//! they were attributes stripped every registration bare under a `pick` and refused every
//! registration write. What a registration says about attributes is in the `propertyNames` and
//! `relationshipNames` of its `RegistrationInfo` objects (5.2.10), and that is what this restriction
//! narrows: forbidden names are removed from an answer, and a write may register only allowed
//! ones. A `RegistrationInfo` that names no attribute registers every attribute, so a write holding
//! one is refused.

use crate::{
    document,
    error::FilterError,
    request::{allows, terms_in},
};
use axum::{extract::Request, response::Response};
use http::{StatusCode, header::ACCEPT_ENCODING};
use jstrict::{Value, object::Object};
use libra_json_body::request_body::RequestBody;
use libra_jsonld_term_expansion::resolved::ResolvedContext;
use libra_ngsi_ld_operation::{operation::Mode, resource::Resource};
use libra_ngsi_ld_query::{parameter_name::ParameterName, parameters::QueryParameters};
use libra_ngsi_ld_query_layer::parsed::parameters;
use libra_ngsi_ld_registration::{
    attribute_names::{Attributes, attribute_names, retain_names},
    registration::{Visibility, for_each_registration},
};
use libra_ngsi_ld_representation::accept::GeoJsonAnswer;
use libra_policy_model::attribute::CompiledAttributeRestriction;
use libra_response_json::{error::RewriteError, results_count::withhold_count, rewrite::rewrite, withheld::WithheldResults};
use tracing::debug;

/// A registration the answer to a retrieval withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Withheld;

/// Checks a registration request before it is forwarded.
///
/// A read is sent without `Accept-Encoding`, because its answer is filtered and a compressed body
/// cannot be, and an `attrs` filter (NGSI-LD 5.10.2) naming a forbidden attribute is refused: which
/// registrations come back says which sources provide it. A write must register only allowed
/// attributes.
///
/// # Errors
///
/// Returns [`FilterError::AttributeDenied`] for a forbidden attribute,
/// [`FilterError::UnreadableRegistration`] and [`FilterError::MalformedBody`] for a body that
/// cannot be read as a registration, [`FilterError::Body`] for a write whose body no layer
/// above read or that is not JSON, [`FilterError::MalformedFilter`] for an unreadable `attrs`, and
/// [`FilterError::Unparsed`] for a read whose query no layer above parsed.
pub fn check_request(request: Request, mode: Mode, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<Request, FilterError> {
    let (mut parts, body) = request.into_parts();

    match mode {
        Mode::Read => {
            check_attribute_filter(parameters(&parts.extensions)?, restriction, context)?;
            parts.headers.remove(ACCEPT_ENCODING);
        }
        Mode::Write => match RequestBody::document_in(&parts)? {
            None => {}
            Some(Value::Object(registration)) => check_write(registration, restriction, context)?,
            Some(Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) | Value::Array(_)) => return Err(FilterError::MalformedBody),
        },
    }

    Ok(Request::from_parts(parts, body))
}

/// Refuses an `attrs` filter that names a forbidden attribute.
fn check_attribute_filter(parameters: &QueryParameters, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    let Some(named) = parameters.get(&ParameterName::ATTRS) else {
        return Ok(());
    };

    for term in terms_in(&Value::String(named.into()))? {
        if !allows(restriction, &term, context)? {
            return Err(FilterError::AttributeDenied { attribute: term });
        }
    }

    Ok(())
}

/// Refuses a registration, or an update fragment of one, that registers a forbidden attribute.
///
/// A `RegistrationInfo` that names no attribute registers every attribute, the forbidden ones
/// among them.
///
/// # Errors
///
/// Returns [`FilterError::AttributeDenied`] for the first forbidden name,
/// [`FilterError::RegistrationDenied`] for a registration of every attribute,
/// [`FilterError::Unresolvable`] for a name the request's context cannot expand, and
/// [`FilterError::UnreadableRegistration`] for `information` that cannot be read.
pub fn check_write(registration: &Object, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<(), FilterError> {
    let Attributes::Named(names) = attribute_names(registration)? else {
        return Err(FilterError::RegistrationDenied);
    };

    for name in names {
        if !allows(restriction, &name, context)? {
            return Err(FilterError::AttributeDenied { attribute: name });
        }
    }

    Ok(())
}

/// Removes the forbidden attribute names from every registration of an answer.
///
/// A registration left registering nothing is withheld. A retrieval (NGSI-LD 5.10.1) whose
/// registration is withheld is answered with a 404 of Libra's own, and so is the broker's 404 for
/// one it does not hold: the broker's body and headers differ from Libra's, so passing them on
/// would tell a hidden registration from an absent one. The broker's count of a listing is removed,
/// because it counts the withheld registrations too, and the number withheld is recorded on the
/// answer for the paging above.
///
/// # Errors
///
/// Returns [`FilterError::Withheld`] when a retrieval's registration is withheld or the broker
/// does not hold it, and [`FilterError::Unfilterable`] when the body cannot be read or a listing is
/// answered with one registration the restriction withholds.
pub async fn filter_response(
    mut response: Response,
    resource: &Resource,
    restriction: &CompiledAttributeRestriction,
    context: &ResolvedContext,
    max_body_bytes: usize,
) -> Result<Response, FilterError> {
    if response.status() == StatusCode::NOT_FOUND && matches!(resource, Resource::ContextSourceRegistration { .. }) {
        return Err(withheld(resource));
    }

    withhold_count(response.headers_mut());
    let mut results_withheld = 0;

    let mut response = rewrite(response, GeoJsonAnswer::Unasked, max_body_bytes, |document, _media_type| {
        results_withheld = filter_document(document, restriction, context)?;
        Ok(())
    })
    .await
    .map_err(|error| match error {
        RewriteError::Unreadable(unreadable) => FilterError::Unfilterable { reason: unreadable.reason() },
        RewriteError::Edit(Withheld) => withheld(resource),
    })?;

    WithheldResults::record(response.extensions_mut(), results_withheld);

    Ok(response)
}

/// The refusal for a registration answer the restriction withholds whole.
///
/// Only a retrieval answers with one registration, and it answers 404 with the identifier the caller
/// sent: a 403 here would tell the caller that a registration they may not see exists.
fn withheld(resource: &Resource) -> FilterError {
    let Resource::ContextSourceRegistration { id } = resource else {
        return FilterError::Unfilterable {
            reason: "a registration listing was answered with a single registration",
        };
    };

    // Cloned because the error owns the identifier and the operation keeps its own.
    FilterError::Withheld { id: id.clone() }
}

/// Narrows the registrations of one answer document, and returns how many it withheld, or says the
/// one it holds is withheld.
///
/// A registration whose `information` cannot be read cannot be shown to name only allowed
/// attributes, and is withheld. A name that does not expand under the request's context is removed.
fn filter_document(document: &mut Value, restriction: &CompiledAttributeRestriction, context: &ResolvedContext) -> Result<usize, Withheld> {
    let mut removed = 0;
    let mut withheld = 0;
    let visibility = for_each_registration(document, |registration| {
        let visibility = match retain_names(registration, |name| document::allows(restriction, name.as_str(), context)) {
            Ok(retained) => {
                removed += retained.removed;
                retained.visibility
            }
            Err(_) => Visibility::Withhold,
        };
        if visibility == Visibility::Withhold {
            withheld += 1;
        }

        Ok::<_, Withheld>(visibility)
    })?;

    debug!(removed, withheld, "filtered attribute names out of the registrations");

    match visibility {
        Visibility::Show => Ok(withheld),
        Visibility::Withhold => Err(Withheld),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http::header::CONTENT_TYPE;
    use jstrict::json;
    use libra_jsonld_term_expansion::name::Term;
    use libra_ngsi_ld_operation::resource::ResourceId;
    use libra_policy_model::attribute::AttributeAction;
    use pretty_assertions::assert_eq;

    fn context() -> ResolvedContext {
        ResolvedContext::from_json(r#"{ "@vocab": "https://uri.etsi.org/ngsi-ld/default-context/" }"#).expect("the test context should process")
    }

    fn restricted(action: AttributeAction, terms: &[&str]) -> CompiledAttributeRestriction {
        let context = context();

        CompiledAttributeRestriction::new(
            action,
            terms
                .iter()
                .map(|term| context.expand(&Term::new(*term)).expect("the term should expand"))
                .collect(),
        )
    }

    fn registration(property_names: &[&str]) -> Value {
        let property_names: Value = property_names.iter().map(|name| Value::String((*name).into())).collect::<Vec<_>>().into();

        json!({ "id": "urn:r:1", "type": "ContextSourceRegistration", "endpoint": "http://source.test",
            "information": [{ "entities": [{ "type": "Vehicle" }], "propertyNames": property_names }] })
    }

    #[test]
    fn a_listing_keeps_the_registration_structure_and_narrows_its_names() {
        let mut document = json!([registration(&["speed", "location"])]);

        assert_eq!(
            filter_document(&mut document, &restricted(AttributeAction::Pick, &["speed"]), &context()),
            Ok(0)
        );
        assert_eq!(document, json!([registration(&["speed"])]));
    }

    #[test]
    fn a_listing_counts_the_registrations_it_withholds() {
        let mut document = json!([registration(&["location"]), registration(&["speed", "location"]), registration(&["location"])]);

        assert_eq!(
            filter_document(&mut document, &restricted(AttributeAction::Omit, &["location"]), &context()),
            Ok(2)
        );
        assert_eq!(document, json!([registration(&["speed"])]));
    }

    #[test]
    fn a_retrieval_left_registering_nothing_is_withheld() {
        let mut document = registration(&["location"]);

        assert_eq!(
            filter_document(&mut document, &restricted(AttributeAction::Omit, &["location"]), &context()),
            Err(Withheld)
        );
    }

    #[test]
    fn a_withheld_retrieval_is_answered_as_an_absent_registration() {
        let id = ResourceId::new("urn:r:1");

        assert_eq!(withheld(&Resource::ContextSourceRegistration { id: id.clone() }), FilterError::Withheld { id });
        assert!(matches!(withheld(&Resource::ContextSourceRegistrations), FilterError::Unfilterable { .. }));
    }

    /// The 404 a broker answers for a registration it does not hold, in its own words.
    fn broker_not_found() -> Response {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"type":"https://uri.etsi.org/ngsi-ld/errors/ResourceNotFound","title":"Not found"}"#,
            ))
            .unwrap()
    }

    #[tokio::test]
    async fn the_brokers_404_for_a_retrieval_is_answered_as_a_withheld_registration() {
        let id = ResourceId::new("urn:r:absent");
        let omit_location = restricted(AttributeAction::Omit, &["location"]);

        let answer = filter_response(
            broker_not_found(),
            &Resource::ContextSourceRegistration { id: id.clone() },
            &omit_location,
            &context(),
            1024,
        )
        .await;

        assert_eq!(answer.err(), Some(FilterError::Withheld { id }));
    }

    #[tokio::test]
    async fn the_brokers_404_for_a_listing_is_passed_on() {
        let omit_location = restricted(AttributeAction::Omit, &["location"]);

        let answer = filter_response(broker_not_found(), &Resource::ContextSourceRegistrations, &omit_location, &context(), 1024).await;

        assert_eq!(answer.map(|response| response.status()).ok(), Some(StatusCode::NOT_FOUND));
    }

    #[test]
    fn a_write_naming_a_forbidden_attribute_is_refused() {
        let omit_location = restricted(AttributeAction::Omit, &["location"]);
        let check = |document: &Value| check_write(document.as_object().expect("an object"), &omit_location, &context());

        assert_eq!(
            check(&registration(&["location"])),
            Err(FilterError::AttributeDenied {
                attribute: Term::new("location")
            })
        );
        assert_eq!(check(&registration(&["speed"])), Ok(()));
        assert_eq!(check(&json!({ "endpoint": "http://elsewhere.test" })), Ok(()), "a fragment naming no attribute");
    }

    #[test]
    fn a_write_registering_every_attribute_is_refused() {
        let names_none = json!({ "id": "urn:r:1", "type": "ContextSourceRegistration", "endpoint": "http://source.test",
            "information": [{ "entities": [{ "type": "Vehicle" }] }] });

        for restriction in [restricted(AttributeAction::Omit, &["location"]), restricted(AttributeAction::Pick, &["speed"])] {
            assert_eq!(
                check_write(names_none.as_object().expect("an object"), &restriction, &context()),
                Err(FilterError::RegistrationDenied)
            );
        }
    }

    #[test]
    fn an_attribute_filter_naming_a_forbidden_attribute_is_refused() {
        let omit_location = restricted(AttributeAction::Omit, &["location"]);
        let check = |query: &str| check_attribute_filter(&QueryParameters::parse(query).unwrap(), &omit_location, &context());

        assert_eq!(
            check("attrs=speed,location"),
            Err(FilterError::AttributeDenied {
                attribute: Term::new("location")
            })
        );
        assert_eq!(check("attrs=speed&type=Vehicle"), Ok(()));
    }
}
