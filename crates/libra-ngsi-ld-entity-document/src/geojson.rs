//! Telling the two `GeoJSON` documents NGSI-LD answers with apart (clause 6.3.15).
//!
//! `type` and `properties` are ordinary things for an NGSI-LD entity to carry: an entity whose type
//! is literally `Feature`, with an attribute named `properties`, is indistinguishable from a
//! `GeoJSON` Feature by shape alone. So the walks ask only of a document read as
//! [`MediaType::GeoJson`], and [`read_as`] settles what a document is read as.

use crate::unwalkable::{Unwalkable, repeated};
use jstrict::{Value, object::Object};
use libra_ngsi_ld_representation::accept::{GeoJsonAnswer, MediaType};
use thiserror::Error;

/// The member of a `GeoJSON` Feature that holds the entity's members.
pub const PROPERTIES_MEMBER: &str = "properties";

/// The member of a `GeoJSON` `FeatureCollection` that holds its Features.
pub const FEATURES_MEMBER: &str = "features";

/// The member of a `GeoJSON` Feature that holds the geometry projected from the entity.
pub const GEOMETRY_MEMBER: &str = "geometry";

/// Which `GeoJSON` shape a document is, if it is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoJson {
    /// One entity, its members under `properties`.
    Feature,
    /// Several entities, each a Feature under `features`.
    FeatureCollection,
}

impl GeoJson {
    /// The shape of an object from a body read as `GeoJSON`.
    ///
    /// # Errors
    ///
    /// Returns [`Unwalkable::RepeatedMember`] when `type` occurs more than once: which shape the
    /// object is would depend on which occurrence was read.
    pub fn of(object: &Object) -> Result<Option<Self>, Unwalkable> {
        Ok(match object.get_unique("type").map_err(repeated)?.and_then(Value::as_str) {
            Some("Feature") if object.contains_key(PROPERTIES_MEMBER) => Some(Self::Feature),
            Some("FeatureCollection") if object.contains_key(FEATURES_MEMBER) => Some(Self::FeatureCollection),
            Some(_) | None => None,
        })
    }
}

/// The members NGSI-LD gives a Feature (clause 5.2.29).
const FEATURE_MEMBERS: [&str; 5] = ["id", "type", GEOMETRY_MEMBER, PROPERTIES_MEMBER, "@context"];

/// The members NGSI-LD gives a `FeatureCollection` (clause 5.2.30).
const FEATURE_COLLECTION_MEMBERS: [&str; 3] = ["type", FEATURES_MEMBER, "@context"];

/// The geometry types of RFC 7946 section 1.4.
const GEOMETRY_TYPES: [&str; 7] = [
    "Point",
    "MultiPoint",
    "LineString",
    "MultiLineString",
    "Polygon",
    "MultiPolygon",
    "GeometryCollection",
];

/// A document that may be `GeoJSON` under another label, and cannot be shown to be either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("the document may be GeoJSON labelled as something else")]
pub struct Mislabelled;

/// The media type a document is read as, from the label the broker gave it and what the request
/// asked for.
///
/// A label of `application/geo+json` is taken at its word, and so is any other label when `GeoJSON`
/// was not asked for. A broker can also label `GeoJSON` as plain JSON. Read as an entity, a Feature
/// shows none of its attributes, and a restriction finds nothing to remove. So where `GeoJSON` is
/// expected, the document is read as `GeoJSON` when it holds nothing but what NGSI-LD gives a
/// Feature or a `FeatureCollection`. Where it is only possible, a document of neither shape is
/// plain, because the broker was free to answer so.
///
/// # Errors
///
/// Returns [`Mislabelled`] when `GeoJSON` is expected and the document is not of its shape, or when
/// it is only possible and the document could be `GeoJSON`: the caller withholds the document.
pub fn read_as(document: &Value, labelled: MediaType, asked: GeoJsonAnswer) -> Result<MediaType, Mislabelled> {
    match (labelled, asked) {
        (MediaType::GeoJson, _) | (_, GeoJsonAnswer::Unasked) => Ok(labelled),
        (MediaType::Json | MediaType::JsonLd, GeoJsonAnswer::Expected) if is_geojson(document) => Ok(MediaType::GeoJson),
        (MediaType::Json | MediaType::JsonLd, GeoJsonAnswer::Possible) if !resembles_geojson(document) => Ok(labelled),
        (MediaType::Json | MediaType::JsonLd, GeoJsonAnswer::Expected | GeoJsonAnswer::Possible) => Err(Mislabelled),
    }
}

/// Whether a document is `GeoJSON` as NGSI-LD writes it, and nothing more: a Feature, a
/// `FeatureCollection` of them, or a list of them.
///
/// A member NGSI-LD does not give a Feature could be an attribute of a plain entity, which no filter
/// of a Feature would judge.
fn is_geojson(document: &Value) -> bool {
    match document {
        Value::Array(items) => items.iter().all(|item| item.as_object().is_some_and(is_feature)),
        Value::Object(object) => match GeoJson::of(object) {
            Ok(Some(GeoJson::Feature)) => is_feature(object),
            Ok(Some(GeoJson::FeatureCollection)) => {
                holds_only(object, &FEATURE_COLLECTION_MEMBERS)
                    && matches!(object.get_unique(FEATURES_MEMBER), Ok(Some(Value::Array(features)))
                        if features.iter().all(|feature| feature.as_object().is_some_and(is_feature)))
            }
            Ok(None) | Err(_) => false,
        },
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => false,
    }
}

/// Whether an object is a Feature as clause 5.2.29 defines it.
fn is_feature(object: &Object) -> bool {
    let geometry = match object.get_unique(GEOMETRY_MEMBER) {
        Ok(Some(Value::Null)) => true,
        // An attribute named `geometry` carries an NGSI-LD type here, such as `GeoProperty`.
        Ok(Some(Value::Object(geometry))) => {
            matches!(geometry.get_unique("type"), Ok(Some(Value::String(name))) if GEOMETRY_TYPES.contains(&name.as_str()))
        }
        Ok(_) | Err(_) => false,
    };

    geometry
        && GeoJson::of(object) == Ok(Some(GeoJson::Feature))
        && matches!(object.get_unique(PROPERTIES_MEMBER), Ok(Some(Value::Object(_))))
        && holds_only(object, &FEATURE_MEMBERS)
}

/// Whether every member of an object is one of `members`.
fn holds_only(object: &Object, members: &[&str]) -> bool {
    object.iter().all(|entry| members.contains(&entry.key.as_str()))
}

/// Whether a document, or any item of a list, could be `GeoJSON`.
fn resembles_geojson(document: &Value) -> bool {
    match document {
        Value::Array(items) => items.iter().any(resembles_geojson),
        Value::Object(object) => GeoJson::of(object) != Ok(None),
        Value::Null | Value::Boolean(_) | Value::Number(_) | Value::String(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstrict::{json, object::Key};
    use pretty_assertions::assert_eq;

    fn shape(document: &Value) -> Option<GeoJson> {
        GeoJson::of(document.as_object().unwrap()).unwrap()
    }

    #[test]
    fn a_feature_and_a_feature_collection_are_told_apart_by_type_and_member() {
        assert_eq!(shape(&json!({ "type": "Feature", "properties": {} })), Some(GeoJson::Feature));
        assert_eq!(shape(&json!({ "type": "FeatureCollection", "features": [] })), Some(GeoJson::FeatureCollection));
    }

    #[test]
    fn a_type_without_its_member_is_not_geojson() {
        assert_eq!(shape(&json!({ "type": "Feature" })), None);
        assert_eq!(shape(&json!({ "type": "FeatureCollection", "properties": {} })), None);
        assert_eq!(shape(&json!({ "type": "Vehicle", "properties": {} })), None);
    }

    #[test]
    fn a_repeated_type_is_refused_rather_than_one_occurrence_read() {
        let mut object = Object::new();
        object.push(Key::from("type"), json!("Vehicle"));
        object.push(Key::from("type"), json!("FeatureCollection"));
        object.push(Key::from(FEATURES_MEMBER), json!([]));

        assert_eq!(GeoJson::of(&object), Err(Unwalkable::RepeatedMember));
    }

    fn feature() -> Value {
        json!({
            "id": "urn:a",
            "type": "Feature",
            "geometry": { "type": "Point", "coordinates": [1, 2] },
            "properties": { "type": "Vehicle", "speed": 75 },
            "@context": "https://example.org/context.jsonld"
        })
    }

    /// `feature()` with `member` set to `value`.
    fn feature_with(member: &str, value: Value) -> Value {
        let mut feature = feature();
        feature.as_object_mut().unwrap().insert(member.into(), value);

        feature
    }

    #[test]
    fn a_label_is_taken_at_its_word_unless_geojson_was_asked_for_under_another() {
        for asked in [GeoJsonAnswer::Unasked, GeoJsonAnswer::Possible, GeoJsonAnswer::Expected] {
            assert_eq!(read_as(&json!({ "type": "Vehicle" }), MediaType::GeoJson, asked), Ok(MediaType::GeoJson));
        }

        for label in [MediaType::Json, MediaType::JsonLd] {
            assert_eq!(read_as(&feature(), label, GeoJsonAnswer::Unasked), Ok(label));
        }
    }

    #[test]
    fn expected_geojson_is_read_as_geojson_whatever_its_label() {
        for document in [
            feature(),
            feature_with(GEOMETRY_MEMBER, Value::Null),
            json!({ "type": "FeatureCollection", "features": [] }),
            json!({ "type": "FeatureCollection", "features": [feature(), feature()], "@context": [] }),
            json!([]),
            json!([feature()]),
        ] {
            for label in [MediaType::Json, MediaType::JsonLd] {
                assert_eq!(read_as(&document, label, GeoJsonAnswer::Expected), Ok(MediaType::GeoJson), "{document:?}");
            }
        }
    }

    #[test]
    fn a_document_that_is_not_the_expected_geojson_is_refused() {
        for document in [
            json!({ "id": "urn:a", "type": "Vehicle", "location": {} }),
            json!({ "id": "urn:a", "type": "Feature", "properties": {} }),
            // Plain entities of a type named `Feature`: the member no Feature has is an attribute.
            feature_with("location", json!({ "type": "GeoProperty" })),
            feature_with(GEOMETRY_MEMBER, json!({ "type": "GeoProperty", "value": { "type": "Point" } })),
            feature_with(GEOMETRY_MEMBER, json!("Point")),
            feature_with(PROPERTIES_MEMBER, json!("text")),
            json!({ "type": "FeatureCollection", "features": {} }),
            json!({ "type": "FeatureCollection", "features": [], "location": {} }),
            json!({ "type": "FeatureCollection", "features": [feature(), { "type": "Vehicle" }] }),
            json!([feature(), { "type": "Vehicle" }]),
            json!("text"),
        ] {
            assert_eq!(read_as(&document, MediaType::Json, GeoJsonAnswer::Expected), Err(Mislabelled), "{document:?}");
        }
    }

    #[test]
    fn a_possible_geojson_answer_is_plain_unless_it_could_be_geojson() {
        for document in [
            json!({ "id": "urn:a", "type": "Vehicle" }),
            json!([{ "type": "Vehicle" }]),
            json!([]),
            json!("text"),
        ] {
            assert_eq!(
                read_as(&document, MediaType::Json, GeoJsonAnswer::Possible),
                Ok(MediaType::Json),
                "{document:?}"
            );
        }

        for document in [
            feature(),
            feature_with("location", json!({})),
            json!({ "type": "FeatureCollection", "features": [] }),
            json!([{ "type": "Vehicle" }, feature()]),
        ] {
            assert_eq!(read_as(&document, MediaType::Json, GeoJsonAnswer::Possible), Err(Mislabelled), "{document:?}");
        }
    }
}
