//! Holding the answer to a temporal read to the window its policy allows.
//!
//! The window a temporal read names is narrowed before the broker sees it, so the broker answers
//! with the instances observed inside it. What an instance carries is not narrowed with it: a
//! sub-attribute (NGSI-LD 4.5.2.2 and 4.5.3.2) is dated on its own, and a current observation can
//! hold one observed years earlier. So every temporal answer is walked on its way back, and each
//! sub-attribute outside the window is removed, as [`filter_temporal_entity`] describes.
//!
//! `options=sysAttrs` is added when the caller asks for instances without it, so a sub-attribute
//! with no `observedAt` can be dated by its `modifiedAt`, and the system attributes are stripped
//! from the answer again. It is not added to a request for value pairs or aggregates, which hold no
//! sub-attribute: a broker may answer such a request with instances once it names `sysAttrs`.

use crate::{
    current_state::{AddedSystemAttributes, TooDeep, filter_temporal_entity},
    date_names::refuse_renamed_dates,
    error::TimeError,
    values_in_window::adding_system_attributes,
    window::Window,
};
use axum::{
    http::{header::ACCEPT_ENCODING, request::Parts},
    response::Response,
};
use jstrict::Value;
use libra_ngsi_ld_entity_document::{entities::for_each_entity, unwalkable::Unwalkable};
use libra_ngsi_ld_query::parameter_name::ParameterName;
use libra_ngsi_ld_query_layer::parsed::{parameters, replace_query};
use libra_ngsi_ld_representation::{
    accept::{GeoJsonAnswer, MediaType},
    representation::TemporalRepresentation,
    selection::ResponseRepresentation,
};
use libra_ngsi_ld_representation_layer::RequestRepresentation;
use libra_response_json::rewrite::rewrite;
use tracing::debug;

/// How the answer to a temporal read is to be held to the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TemporalAnswer {
    window: Window,
    added: AddedSystemAttributes,
}

/// Prepares a narrowed temporal read for its answer to be held to `window`, the window the policy
/// allows.
///
/// # Errors
///
/// Returns [`TimeError::RenamedDate`] when the request context names a date otherwise,
/// [`TimeError::ContextUnresolved`] when it was not resolved above,
/// [`TimeError::Unresolved`] when the representation was not resolved above, and
/// [`TimeError::Unrewritable`] when the query cannot be rewritten to ask for the system attributes.
pub(crate) fn prepare(parts: &mut Parts, window: Window) -> Result<TemporalAnswer, TimeError> {
    refuse_renamed_dates(&parts.extensions)?;

    let asks_for_instances_without_dates = match parts.extensions.get::<RequestRepresentation>() {
        None => return Err(TimeError::Unresolved),
        // A representation the request did not settle is answered in a shape nobody can predict.
        // Nothing is added to it, and its answer is walked all the same.
        Some(RequestRepresentation::Unresolvable(_)) => false,
        Some(RequestRepresentation::Resolved(representation)) => lists_instances(*representation) && !representation.system_attributes().is_included(),
    };

    let added = if asks_for_instances_without_dates {
        let mut parameters = parameters(&parts.extensions)?.clone();
        let options = adding_system_attributes(parameters.get(&ParameterName::OPTIONS));
        parameters.set(ParameterName::OPTIONS, options);
        replace_query(parts, parameters).map_err(|_| TimeError::Unrewritable)?;

        AddedSystemAttributes::Strip
    } else {
        AddedSystemAttributes::Keep
    };

    // A compressed body cannot be walked.
    parts.headers.remove(ACCEPT_ENCODING);

    Ok(TemporalAnswer { window, added })
}

/// Whether the request asks for attribute instances, normalized or concise, rather than value
/// pairs, aggregates or bare values.
fn lists_instances(representation: ResponseRepresentation) -> bool {
    representation.temporal() == TemporalRepresentation::Instances && representation.representation().keeps_attribute_structure()
}

/// Removes from a temporal answer every sub-attribute outside the window.
///
/// # Errors
///
/// Returns [`TimeError::Unfilterable`] when the body cannot be read or nests too deeply.
pub(crate) async fn filter_response(response: Response, asked: GeoJsonAnswer, plan: TemporalAnswer, max_body_bytes: usize) -> Result<Response, TimeError> {
    rewrite(response, asked, max_body_bytes, |document, media_type| {
        filter_document(document, media_type, plan)
    })
    .await
    .map_err(TimeError::from)
}

/// Filters one temporal answer, or says why it cannot be.
///
/// The entities are found as in any other answer: one, a list, or the Features of a `GeoJSON`
/// answer, whose members are under `properties`.
fn filter_document(document: &mut Value, media_type: MediaType, plan: TemporalAnswer) -> Result<(), &'static str> {
    let mut removed = 0;
    let mut refusal = None;

    for_each_entity(document, media_type, |mut entity| {
        let filtered = match entity.members() {
            Ok(Some(members)) => filter_temporal_entity(members, plan.window, plan.added).map_err(|TooDeep| "the answer nests deeper than it can be walked"),
            Ok(None) => Ok(0),
            Err(error) => Err(error.reason()),
        };

        match filtered {
            Ok(count) => removed += count,
            Err(reason) => refusal = Some(reason),
        }
    })
    .map_err(Unwalkable::reason)?;

    if let Some(reason) = refusal {
        return Err(reason);
    }

    debug!(removed, "removed the sub-attributes of temporal instances outside the allowed window");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::json;
    use libra_log_capture::captured;
    use pretty_assertions::assert_eq;

    fn plan(added: AddedSystemAttributes) -> TemporalAnswer {
        TemporalAnswer {
            window: Window::new("2026-05-31T12:00:00Z".parse().unwrap(), "2026-06-01T12:00:00Z".parse().unwrap()),
            added,
        }
    }

    /// A temporal entity whose `speed` instance, observed inside the window, holds an `accuracy`
    /// observed long before it.
    fn vehicle(id: &str) -> Value {
        json!({ "id": id, "type": "Vehicle", "speed": [
            { "type": "Property", "value": 42, "observedAt": "2026-06-01T11:00:00Z",
                "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2020-01-01T00:00:00Z" } }
        ] })
    }

    fn without_accuracy(id: &str) -> Value {
        json!({ "id": id, "type": "Vehicle", "speed": [{ "type": "Property", "value": 42, "observedAt": "2026-06-01T11:00:00Z" }] })
    }

    #[test]
    fn every_entity_of_a_query_answer_is_walked() {
        let mut document = json!([vehicle("urn:v:1"), vehicle("urn:v:2")]);

        assert_eq!(filter_document(&mut document, MediaType::Json, plan(AddedSystemAttributes::Keep)), Ok(()));
        assert_eq!(document, json!([without_accuracy("urn:v:1"), without_accuracy("urn:v:2")]));
    }

    #[test]
    fn a_geojson_feature_is_walked_under_its_properties() {
        let mut document = json!({ "type": "Feature", "id": "urn:v:1",
            "properties": { "type": "Vehicle", "speed": [
                { "type": "Property", "value": 42, "observedAt": "2026-06-01T11:00:00Z",
                    "accuracy": { "type": "Property", "value": 0.9, "observedAt": "2020-01-01T00:00:00Z" } }
            ] } });

        assert_eq!(filter_document(&mut document, MediaType::GeoJson, plan(AddedSystemAttributes::Keep)), Ok(()));
        assert_eq!(
            document,
            json!({ "type": "Feature", "id": "urn:v:1",
                "properties": { "type": "Vehicle", "speed": [{ "type": "Property", "value": 42, "observedAt": "2026-06-01T11:00:00Z" }] } })
        );
    }

    #[test]
    fn an_answer_nested_past_the_walk_is_refused() {
        let mut chain = json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z" });
        for _ in 0..40 {
            chain = json!({ "type": "Property", "value": 1, "observedAt": "2026-06-01T11:00:00Z", "sub": chain });
        }
        let mut document = json!({ "id": "urn:v:1", "speed": [chain] });

        assert_eq!(
            filter_document(&mut document, MediaType::Json, plan(AddedSystemAttributes::Keep)),
            Err("the answer nests deeper than it can be walked")
        );
    }

    #[tokio::test]
    async fn the_debug_log_counts_the_sub_attributes_removed() {
        let mut document = json!([vehicle("urn:v:1"), vehicle("urn:v:2")]);

        let (filtered, records) = captured(async { filter_document(&mut document, MediaType::Json, plan(AddedSystemAttributes::Keep)) }).await;

        assert_eq!(filtered, Ok(()));
        let removed = records
            .iter()
            .find(|record| record.message() == "removed the sub-attributes of temporal instances outside the allowed window")
            .and_then(|record| record.field("removed"));
        assert_eq!(removed, Some("2"));
    }
}
