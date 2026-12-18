//! The results of one list answer, in whichever shape it arrived.
//!
//! A query answers with an array of entities, or under `GeoJSON` with a `FeatureCollection` whose
//! `features` hold them (NGSI-LD clause 6.3.15). A registration listing answers with an array.

use crate::error::PagingError;
use jstrict::{Array, Value};
use libra_ngsi_ld_entity_document::geojson::{FEATURES_MEMBER, GeoJson};
use libra_ngsi_ld_representation::accept::MediaType;

/// The results of a list answer, as a list that can be taken from or replaced.
///
/// `media_type` is what the answer is labelled with, and it alone decides whether an object is read
/// as `GeoJSON`.
///
/// # Errors
///
/// Returns [`PagingError::Unpageable`] when the document is not a list: a single entity, a
/// `FeatureCollection` without one `features` list, or a scalar.
pub fn results_mut(document: &mut Value, media_type: MediaType) -> Result<&mut Array, PagingError> {
    let unpageable = |reason| PagingError::Unpageable { reason };

    match document {
        Value::Array(results) => Ok(results),
        Value::Object(object) if media_type == MediaType::GeoJson => {
            if GeoJson::of(object).map_err(|_| unpageable("its GeoJSON type is repeated"))? != Some(GeoJson::FeatureCollection) {
                return Err(unpageable("it is not a list of results"));
            }

            match object.get_unique_mut(FEATURES_MEMBER) {
                Ok(Some(Value::Array(features))) => Ok(features),
                Ok(Some(_) | None) => Err(unpageable("its features are not a list")),
                Err(_) => Err(unpageable("its features are repeated")),
            }
        }
        Value::Object(_) | Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => Err(unpageable("it is not a list of results")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::json;
    use pretty_assertions::assert_eq;

    #[test]
    fn an_array_is_its_own_results() {
        let mut document = json!([{ "id": "urn:a" }, { "id": "urn:b" }]);

        assert_eq!(results_mut(&mut document, MediaType::Json).unwrap().len(), 2);
    }

    #[test]
    fn a_feature_collection_holds_its_results_in_its_features() {
        let mut document = json!({ "type": "FeatureCollection", "features": [{ "type": "Feature", "id": "urn:a", "properties": {} }] });

        results_mut(&mut document, MediaType::GeoJson).unwrap().clear();

        assert_eq!(document, json!({ "type": "FeatureCollection", "features": [] }));
    }

    #[test]
    fn a_document_that_is_not_a_list_cannot_be_paged() {
        for (mut document, media_type) in [
            (json!({ "id": "urn:a", "type": "Vehicle" }), MediaType::Json),
            (json!({ "type": "FeatureCollection", "features": [] }), MediaType::Json),
            (json!({ "type": "Feature", "id": "urn:a", "properties": {} }), MediaType::GeoJson),
            (json!("text"), MediaType::Json),
        ] {
            assert!(
                matches!(results_mut(&mut document, media_type), Err(PagingError::Unpageable { .. })),
                "{document:?}"
            );
        }
    }
}
