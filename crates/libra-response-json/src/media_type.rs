//! What an answer is read as, settled once for every layer that reads it.
//!
//! The label alone does not say: a broker may label `GeoJSON` as plain JSON, and the attributes of a
//! Feature read as an entity are never found. The first layer to read an answer settles it from the
//! broker's own document and records it on the answer, because an edit can take away what the shape
//! was told by, such as a Feature's `geometry`.

use crate::error::UnreadableResponse;
use axum::http::{
    HeaderMap,
    HeaderValue,
    header::{ACCEPT, CONTENT_TYPE},
    response::Parts,
};
use jstrict::Value;
use libra_ngsi_ld_entity_document::geojson::read_as;
use libra_ngsi_ld_representation::accept::{GeoJsonAnswer, MediaType};

/// What an answer was settled to be read as, kept in its extensions.
#[derive(Debug, Clone, Copy)]
struct ReadAs(MediaType);

/// Whether a request's answer may be `GeoJSON`, from every `Accept` line it carries.
///
/// Taken from the request before it is forwarded. A line that is not text is read by brokers in ways
/// Libra cannot know, so the answer may be anything.
#[must_use]
pub fn geojson_answer(request: &HeaderMap) -> GeoJsonAnswer {
    let lines: Result<Vec<&str>, _> = request.get_all(ACCEPT).iter().map(HeaderValue::to_str).collect();

    match lines {
        Ok(lines) => GeoJsonAnswer::of(Some(&lines.join(", "))),
        Err(_) => GeoJsonAnswer::Possible,
    }
}

/// The media type the broker labelled an answer with.
///
/// # Errors
///
/// Returns [`UnreadableResponse::NotJson`] when it is none of the three NGSI-LD answers in.
pub fn labelled(answer: &Parts) -> Result<MediaType, UnreadableResponse> {
    MediaType::from_content_type(answer.headers.get(CONTENT_TYPE).and_then(|value| value.to_str().ok())).ok_or(UnreadableResponse::NotJson)
}

/// The media type an answer's document is read as: what a layer below settled, or what its label
/// and `asked` say, recorded for the layers above.
///
/// # Errors
///
/// Returns [`UnreadableResponse::Mislabelled`] when the document may be `GeoJSON` under another
/// label and cannot be shown to be, and as [`labelled`].
pub fn settle(answer: &mut Parts, document: &Value, asked: GeoJsonAnswer) -> Result<MediaType, UnreadableResponse> {
    if let Some(ReadAs(settled)) = answer.extensions.get() {
        return Ok(*settled);
    }

    let media_type = read_as(document, labelled(answer)?, asked).map_err(|_| UnreadableResponse::Mislabelled)?;
    answer.extensions.insert(ReadAs(media_type));

    Ok(media_type)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::Response;
    use jstrict::json;
    use pretty_assertions::assert_eq;

    fn answer(content_type: &'static str) -> Parts {
        let mut parts = Response::new(()).into_parts().0;
        parts.headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));

        parts
    }

    fn accepting(lines: &[&'static [u8]]) -> GeoJsonAnswer {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(ACCEPT, HeaderValue::from_bytes(line).unwrap());
        }

        geojson_answer(&headers)
    }

    #[test]
    fn every_accept_line_is_read() {
        assert_eq!(accepting(&[]), GeoJsonAnswer::Unasked);
        assert_eq!(accepting(&[b"application/json"]), GeoJsonAnswer::Unasked);
        assert_eq!(accepting(&[b"application/geo+json"]), GeoJsonAnswer::Expected);
        assert_eq!(accepting(&[b"application/json", b"application/geo+json"]), GeoJsonAnswer::Possible);
        assert_eq!(accepting(&[b"application/json", b"application/\xff+json"]), GeoJsonAnswer::Possible);
    }

    #[test]
    fn what_was_settled_holds_after_an_edit_took_the_shape_away() {
        let mut parts = answer("application/json");
        let feature = json!({ "id": "urn:a", "type": "Feature", "geometry": null, "properties": {} });
        assert_eq!(settle(&mut parts, &feature, GeoJsonAnswer::Expected), Ok(MediaType::GeoJson));

        let edited = json!({ "id": "urn:a", "type": "Feature", "properties": {} });
        assert_eq!(settle(&mut parts, &edited, GeoJsonAnswer::Expected), Ok(MediaType::GeoJson));
        assert_eq!(
            settle(&mut answer("application/json"), &edited, GeoJsonAnswer::Expected),
            Err(UnreadableResponse::Mislabelled)
        );
    }

    #[test]
    fn an_answer_that_is_not_json_is_not_settled() {
        assert_eq!(
            settle(&mut answer("text/html"), &json!({}), GeoJsonAnswer::Unasked),
            Err(UnreadableResponse::NotJson)
        );
    }
}
