//! The `Link` header of a restricted page (NGSI-LD clause 6.3.10, RFC 8288).
//!
//! The broker's links to other pages count the results Libra withholds: a broker that sends a next
//! link only when more results follow tells the caller that one does, withheld or not. So those
//! links are removed, and Libra writes its own from the results the caller may see. Every other link,
//! such as the JSON-LD context of a plain JSON answer, is kept as the broker wrote it.

use crate::window::Page;
use axum::http::{HeaderMap, HeaderValue, Uri, header::LINK};
use libra_jsonld_context::link_header::{Link, ParamName, link_values};
use libra_ngsi_ld_query::{parameter_name::ParameterName, parameters::QueryParameters};
use tracing::warn;

/// The relation types that point at another page of the same results.
///
/// `previous` is the older spelling of `prev`, and `first` and `last` count the results too.
const PAGING_RELATIONS: [&str; 5] = ["next", "prev", "previous", "first", "last"];

/// Removes every link to another page from `headers`, and keeps every other link.
///
/// A `Link` value that cannot be read is removed whole: what it points at cannot be told.
pub fn remove_paging_links(headers: &mut HeaderMap) {
    let kept: Vec<HeaderValue> = headers.get_all(LINK).iter().filter_map(without_paging_links).collect();

    headers.remove(LINK);
    for value in kept {
        headers.append(LINK, value);
    }
}

/// One `Link` value without its links to other pages, or `None` when none of it is left.
fn without_paging_links(value: &HeaderValue) -> Option<HeaderValue> {
    let Some(links) = value.to_str().ok().and_then(|text| link_values(text).ok()) else {
        warn!("removed a Link header from a restricted page that could not be read");
        return None;
    };

    let kept: Vec<&str> = links.into_iter().filter(|(_, link)| !points_at_a_page(link)).map(|(text, _)| text).collect();

    if kept.is_empty() {
        return None;
    }

    HeaderValue::from_str(&kept.join(", ")).ok()
}

/// Whether a link's relation types name another page.
fn points_at_a_page(link: &Link) -> bool {
    link.param(&ParamName::Rel).is_some_and(|relations| {
        relations
            .split_whitespace()
            .any(|relation| PAGING_RELATIONS.iter().any(|paging| relation.eq_ignore_ascii_case(paging)))
    })
}

/// Where the caller's request was sent, which Libra's links point at other pages of.
#[derive(Debug, Clone)]
pub struct PageLinks {
    /// The path the caller requested.
    path: String,
    /// The query the caller sent, before any layer narrowed it.
    parameters: QueryParameters,
    /// The media type of the answer, which each link names (NGSI-LD clause 6.3.10).
    media_type: Option<String>,
}

impl PageLinks {
    /// Links for the request the caller sent to `uri`, answered as `content_type`.
    ///
    /// `None` when the caller's query does not parse, which a request the layers above let through
    /// never fails to.
    #[must_use]
    pub fn new(uri: &Uri, content_type: Option<&HeaderValue>) -> Option<PageLinks> {
        let parameters = QueryParameters::parse(uri.query().unwrap_or_default()).ok()?;
        let media_type = content_type
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(|essence| essence.trim().to_owned())
            .filter(|essence| !essence.is_empty());

        Some(PageLinks {
            path: uri.path().to_owned(),
            parameters,
            media_type,
        })
    }

    /// Adds the links to the pages before and after `page` to `headers`.
    pub fn append(&self, headers: &mut HeaderMap, page: Page, next: bool) {
        let links = [(page.previous(), "prev"), (next.then(|| page.next()), "next")];

        for (other, relation) in links {
            if let Some(value) = other.and_then(|other| self.link(other, relation)) {
                headers.append(LINK, value);
            }
        }
    }

    /// The link to `page` with relation type `relation`.
    fn link(&self, page: Page, relation: &str) -> Option<HeaderValue> {
        let mut parameters = self.parameters.clone();
        parameters.set(ParameterName::OFFSET, page.offset.to_string());
        parameters.set(ParameterName::LIMIT, page.limit.to_string());

        let target = parameters.uri_at(&self.path).ok()?;
        let link = match &self.media_type {
            Some(media_type) => format!("<{target}>; rel=\"{relation}\"; type=\"{media_type}\""),
            None => format!("<{target}>; rel=\"{relation}\""),
        };

        HeaderValue::from_str(&link).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn links(headers: &HeaderMap) -> Vec<&str> {
        headers.get_all(LINK).iter().map(|value| value.to_str().unwrap()).collect()
    }

    #[test]
    fn the_brokers_links_to_other_pages_go_and_its_context_stays() {
        let mut headers = HeaderMap::new();
        headers.append(
            LINK,
            HeaderValue::from_static(
                r#"</ngsi-ld/v1/entities?type=A,B&offset=1&limit=1>; rel="next", <https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json""#,
            ),
        );
        headers.append(LINK, HeaderValue::from_static(r#"</ngsi-ld/v1/entities?offset=0>; rel="PREV FIRST""#));
        headers.append(LINK, HeaderValue::from_static("</ngsi-ld/v1/entities?offset=90>; rel=last"));

        remove_paging_links(&mut headers);

        assert_eq!(
            links(&headers),
            [r#"<https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context.jsonld>; rel="http://www.w3.org/ns/json-ld#context"; type="application/ld+json""#]
        );
    }

    #[test]
    fn a_link_value_that_cannot_be_read_goes_whole() {
        let mut headers = HeaderMap::new();
        headers.append(
            LINK,
            HeaderValue::from_static(r#"next page at /entities?offset=1, <https://a.test/c.jsonld>; rel="ctx""#),
        );

        remove_paging_links(&mut headers);

        assert!(headers.get(LINK).is_none());
    }

    #[test]
    fn libras_links_keep_the_callers_query_and_name_the_answers_media_type() {
        let uri: Uri = "/ngsi-ld/v1/entities?type=Vehicle&q=speed%3E2&limit=10&offset=10&count=true".parse().unwrap();
        let links_to = PageLinks::new(&uri, Some(&HeaderValue::from_static("application/ld+json; charset=utf-8"))).unwrap();
        let mut headers = HeaderMap::new();

        links_to.append(&mut headers, Page { offset: 10, limit: 10 }, true);

        assert_eq!(
            links(&headers),
            [
                r#"</ngsi-ld/v1/entities?count=true&limit=10&offset=0&q=speed%3E2&type=Vehicle>; rel="prev"; type="application/ld+json""#,
                r#"</ngsi-ld/v1/entities?count=true&limit=10&offset=20&q=speed%3E2&type=Vehicle>; rel="next"; type="application/ld+json""#,
            ]
        );
    }

    #[test]
    fn the_first_page_has_no_previous_and_the_last_no_next() {
        let uri: Uri = "/ngsi-ld/v1/csourceRegistrations".parse().unwrap();
        let links_to = PageLinks::new(&uri, None).unwrap();
        let mut headers = HeaderMap::new();

        links_to.append(&mut headers, Page { offset: 0, limit: 20 }, false);

        assert!(headers.get(LINK).is_none());
    }
}
