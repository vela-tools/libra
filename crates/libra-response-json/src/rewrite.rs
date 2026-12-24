//! The one read-edit-write of a JSON answer.

use crate::{
    error::{RewriteError, UnreadableResponse},
    media_type::{labelled, settle},
};
use axum::{
    body::{Body, to_bytes},
    http::{
        HeaderMap,
        HeaderValue,
        StatusCode,
        header::{CONTENT_ENCODING, CONTENT_LENGTH},
        response::Parts,
    },
    response::Response,
};
use jstrict::Value;
use libra_json_body::strict::{parse, print};
use libra_ngsi_ld_representation::accept::{GeoJsonAnswer, MediaType};

/// Applies `edit` to the JSON document a successful response carries.
///
/// A non-success response carries a problem description and an empty or `204` body carries
/// nothing, so both pass through untouched. Otherwise the body is read up to `max_body_bytes`,
/// parsed, edited, written back, and given a `Content-Length` that matches.
///
/// `edit` is given the media type the document is read as. That is the broker's label, except where
/// `asked` says the answer may be `GeoJSON` and the label says otherwise: a broker may label
/// `GeoJSON` as plain JSON, and [`settle`] then decides from the document. The label itself is
/// passed on as the broker wrote it. An answer whose operation has no `GeoJSON` form is read with
/// [`GeoJsonAnswer::Unasked`], whatever its request accepts.
///
/// The parse is the strict one every body Libra reads goes through, and the print keeps member
/// order and the lexical form of every number, so what the edit leaves alone reaches the caller as
/// the broker wrote it.
///
/// # Errors
///
/// Returns [`RewriteError::Unreadable`] when the body is content-encoded, larger than
/// `max_body_bytes`, not a JSON media type, refused by the strict parse (not JSON, nested past its
/// limit, or repeating a member), or possibly mislabelled `GeoJSON`, and [`RewriteError::Edit`] when
/// `edit` refuses the document.
pub async fn rewrite<F, E>(response: Response, asked: GeoJsonAnswer, max_body_bytes: usize, edit: F) -> Result<Response, RewriteError<E>>
where
    F: FnOnce(&mut Value, MediaType) -> Result<(), E> + Send,
    E: Send,
{
    match read(response, asked, max_body_bytes).await.map_err(RewriteError::Unreadable)? {
        Answer::Passed(response) => Ok(response),
        Answer::Parsed(mut parsed) => {
            edit(&mut parsed.document, parsed.media_type).map_err(RewriteError::Edit)?;

            Ok(parsed.write())
        }
    }
}

/// A response as [`read`] leaves it.
#[derive(Debug)]
pub enum Answer {
    /// A non-success, empty or `204` response, which carries no document and passes through as
    /// it is.
    Passed(Response),
    /// A successful response's document, waiting to be written back.
    Parsed(Parsed),
}

/// The JSON document of a successful response, read and parsed, and the rest of the response it
/// goes back into.
#[derive(Debug)]
pub struct Parsed {
    parts: Parts,
    document: Value,
    media_type: MediaType,
}

impl Parsed {
    /// The document.
    #[must_use]
    pub const fn document(&self) -> &Value {
        &self.document
    }

    /// The document, to edit.
    pub const fn document_mut(&mut self) -> &mut Value {
        &mut self.document
    }

    /// The media type the document is read as.
    #[must_use]
    pub const fn media_type(&self) -> MediaType {
        self.media_type
    }

    /// The response with the document written back into it and its length restated.
    #[must_use]
    pub fn write(self) -> Response {
        let Parsed { mut parts, document, .. } = self;
        let rewritten = print(&document);

        restate_length(&mut parts.headers, rewritten.len());

        Response::from_parts(parts, Body::from(rewritten))
    }
}

/// Reads the JSON document a successful response carries, for an edit that cannot be made inside
/// [`rewrite`]: one that has to wait on something else before it knows what to remove.
///
/// The response is read, refused or passed through exactly as [`rewrite`] does, and
/// [`Parsed::write`] writes it back as [`rewrite`] does.
///
/// # Errors
///
/// As [`rewrite`], for a body that cannot be read.
pub async fn read(response: Response, asked: GeoJsonAnswer, max_body_bytes: usize) -> Result<Answer, UnreadableResponse> {
    if !response.status().is_success() {
        return Ok(Answer::Passed(response));
    }

    let (mut parts, body) = response.into_parts();

    if parts.headers.contains_key(CONTENT_ENCODING) {
        return Err(UnreadableResponse::ContentEncoded);
    }

    let bytes = to_bytes(body, max_body_bytes).await.map_err(|_| UnreadableResponse::TooLarge)?;

    if bytes.is_empty() || parts.status == StatusCode::NO_CONTENT {
        return Ok(Answer::Passed(Response::from_parts(parts, Body::from(bytes))));
    }

    labelled(&parts)?;

    // A repeated member is refused rather than edited: the occurrence an edit removes may not be
    // the one the caller's parser keeps.
    let document = parse(&bytes).map_err(|_| UnreadableResponse::Unparsable)?;
    let media_type = settle(&mut parts, &document, asked)?;

    Ok(Answer::Parsed(Parsed { parts, document, media_type }))
}

/// Replaces `Content-Length` with the length of the body that is actually sent.
///
/// The broker's `Content-Length` describes the body the broker sent, and forwarding a different one under it is how
/// a proxied response ends up truncated or hanging.
fn restate_length(headers: &mut HeaderMap, length: usize) {
    headers.remove(CONTENT_LENGTH);

    if let Ok(value) = HeaderValue::from_str(&length.to_string()) {
        headers.insert(CONTENT_LENGTH, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use jstrict::json;
    use libra_json_body::nesting::MAX_DEPTH;
    use pretty_assertions::assert_eq;
    use std::convert::Infallible;

    fn response(status: StatusCode, headers: &[(&'static str, &'static str)], body: impl Into<Body>) -> Response {
        let mut builder = Response::builder().status(status);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }

        builder.body(body.into()).unwrap()
    }

    async fn body_of(response: Response) -> String {
        let bytes = response.into_body().collect().await.map(http_body_util::Collected::to_bytes).unwrap();

        String::from_utf8(bytes.to_vec()).unwrap()
    }

    /// An edit that removes the `secret` member of an object, and refuses an object naming it twice.
    fn remove_secret() -> impl FnOnce(&mut Value, MediaType) -> Result<(), &'static str> + Send {
        |document, _media_type| {
            if let Some(entity) = document.as_object_mut() {
                entity.remove_unique("secret").map_err(|_| "secret is named twice")?;
            }

            Ok(())
        }
    }

    /// An edit that leaves the document as it is.
    fn leave_alone() -> impl FnOnce(&mut Value, MediaType) -> Result<(), Infallible> + Send {
        |_document, _media_type| Ok(())
    }

    #[tokio::test]
    async fn a_json_answer_is_edited_and_its_length_restated() {
        let original = response(
            StatusCode::OK,
            &[("content-type", "application/json"), ("content-length", "33")],
            r#"{"id":"urn:a","secret":"hidden"}"#,
        );

        let rewritten = rewrite(original, GeoJsonAnswer::Unasked, 1024, remove_secret()).await.unwrap();

        assert_eq!(rewritten.headers().get(CONTENT_LENGTH).unwrap(), "14");
        assert_eq!(body_of(rewritten).await, r#"{"id":"urn:a"}"#);
    }

    #[tokio::test]
    async fn the_edit_is_given_the_media_type_the_broker_answered_with() {
        let original = response(StatusCode::OK, &[("content-type", "application/geo+json; charset=utf-8")], "{}");

        let seen = rewrite(original, GeoJsonAnswer::Unasked, 1024, |_document: &mut Value, media_type| match media_type {
            MediaType::GeoJson => Ok(()),
            MediaType::Json | MediaType::JsonLd => Err(media_type),
        })
        .await;

        assert!(seen.is_ok());
    }

    #[tokio::test]
    async fn geojson_labelled_as_plain_json_is_edited_as_geojson_and_keeps_its_label() {
        let body = r#"{"id":"urn:a","type":"Feature","geometry":null,"properties":{}}"#;
        let original = response(StatusCode::OK, &[("content-type", "application/json")], body);

        let rewritten = rewrite(original, GeoJsonAnswer::Expected, 1024, |_document: &mut Value, media_type| match media_type {
            MediaType::GeoJson => Ok(()),
            MediaType::Json | MediaType::JsonLd => Err(media_type),
        })
        .await
        .unwrap();

        assert_eq!(rewritten.headers().get("content-type").unwrap(), "application/json");
        assert_eq!(body_of(rewritten).await, body);
    }

    #[tokio::test]
    async fn an_answer_that_may_be_mislabelled_geojson_is_unreadable() {
        for (asked, body) in [
            (GeoJsonAnswer::Expected, r#"{"id":"urn:a","type":"Vehicle"}"#),
            (GeoJsonAnswer::Possible, r#"{"id":"urn:a","type":"Feature","geometry":null,"properties":{}}"#),
        ] {
            let original = response(StatusCode::OK, &[("content-type", "application/json")], body);

            assert_eq!(
                rewrite(original, asked, 1024, leave_alone()).await.err(),
                Some(RewriteError::Unreadable(UnreadableResponse::Mislabelled)),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn a_read_answer_is_written_back_as_the_edit_left_it() {
        let original = response(
            StatusCode::OK,
            &[("content-type", "application/ld+json"), ("content-length", "33")],
            r#"{"id":"urn:a","secret":"hidden"}"#,
        );

        let Ok(Answer::Parsed(mut parsed)) = read(original, GeoJsonAnswer::Unasked, 1024).await else {
            panic!("a JSON answer should be read");
        };
        assert_eq!(parsed.media_type(), MediaType::JsonLd);
        assert_eq!(parsed.document(), &json!({ "id": "urn:a", "secret": "hidden" }));
        let entity = parsed.document_mut().as_object_mut().expect("an object");
        assert!(entity.remove_unique("secret").is_ok());
        let written = parsed.write();

        assert_eq!(written.headers().get(CONTENT_LENGTH).unwrap(), "14");
        assert_eq!(body_of(written).await, r#"{"id":"urn:a"}"#);
    }

    #[tokio::test]
    async fn a_read_passes_an_error_answer_through_and_refuses_what_it_cannot_read() {
        let problem = response(StatusCode::NOT_FOUND, &[("content-type", "text/plain")], "not found");
        let Ok(Answer::Passed(passed)) = read(problem, GeoJsonAnswer::Unasked, 1024).await else {
            panic!("an error answer should pass through");
        };
        assert_eq!(body_of(passed).await, "not found");

        let html = response(StatusCode::OK, &[("content-type", "text/html")], "<html></html>");
        assert_eq!(read(html, GeoJsonAnswer::Unasked, 1024).await.err(), Some(UnreadableResponse::NotJson));
    }

    #[tokio::test]
    async fn an_error_answer_and_an_empty_answer_pass_through_untouched() {
        let problem = response(StatusCode::NOT_FOUND, &[("content-type", "text/plain")], "not found");
        assert_eq!(
            body_of(rewrite(problem, GeoJsonAnswer::Unasked, 1024, remove_secret()).await.unwrap()).await,
            "not found"
        );

        let empty = response(StatusCode::NO_CONTENT, &[], "");
        assert_eq!(body_of(rewrite(empty, GeoJsonAnswer::Unasked, 1024, remove_secret()).await.unwrap()).await, "");
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_read_is_refused_rather_than_forwarded() {
        let cases = [
            (
                response(StatusCode::OK, &[("content-type", "application/json"), ("content-encoding", "gzip")], "{}"),
                UnreadableResponse::ContentEncoded,
            ),
            (
                response(StatusCode::OK, &[("content-type", "application/json")], r#"{"padding":"................"}"#),
                UnreadableResponse::TooLarge,
            ),
            (
                response(StatusCode::OK, &[("content-type", "text/html")], "<html></html>"),
                UnreadableResponse::NotJson,
            ),
            (response(StatusCode::OK, &[], "{}"), UnreadableResponse::NotJson),
            (
                response(StatusCode::OK, &[("content-type", "application/ld+json")], "{not json"),
                UnreadableResponse::Unparsable,
            ),
        ];

        for (original, expected) in cases {
            assert_eq!(
                rewrite(original, GeoJsonAnswer::Unasked, 16, remove_secret()).await.err(),
                Some(RewriteError::Unreadable(expected)),
                "{expected}"
            );
        }
    }

    #[tokio::test]
    async fn an_edit_that_refuses_the_document_is_reported_as_such() {
        let original = response(StatusCode::OK, &[("content-type", "application/json")], r#"{"id":"urn:a"}"#);

        let refused = rewrite(original, GeoJsonAnswer::Unasked, 1024, |document: &mut Value, _media_type| {
            if document == &json!({ "id": "urn:a" }) { Err("not an index") } else { Ok(()) }
        })
        .await;

        assert_eq!(refused.err(), Some(RewriteError::Edit("not an index")));
    }

    #[tokio::test]
    async fn an_answer_nested_past_the_limit_is_unreadable() {
        let nested = format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
        let original = response(StatusCode::OK, &[("content-type", "application/json")], nested);

        assert_eq!(
            rewrite(original, GeoJsonAnswer::Unasked, 1024, leave_alone()).await.err(),
            Some(RewriteError::Unreadable(UnreadableResponse::Unparsable))
        );
    }

    #[tokio::test]
    async fn an_answer_repeating_a_member_is_unreadable() {
        let original = response(
            StatusCode::OK,
            &[("content-type", "application/ld+json")],
            r#"{"id":"urn:a","secret":"hidden","secret":"also hidden"}"#,
        );

        assert_eq!(
            rewrite(original, GeoJsonAnswer::Unasked, 1024, remove_secret()).await.err(),
            Some(RewriteError::Unreadable(UnreadableResponse::Unparsable))
        );
    }

    #[tokio::test]
    async fn an_unedited_answer_keeps_member_order_and_number_lexical_forms() {
        let text = r#"{"z":1.0,"a":1e400,"m":12345678901234567890123}"#;
        let original = response(StatusCode::OK, &[("content-type", "application/json")], text);

        assert_eq!(
            body_of(rewrite(original, GeoJsonAnswer::Unasked, 1024, leave_alone()).await.unwrap()).await,
            text
        );
    }
}
