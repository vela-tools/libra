//! The broker's count of what a query matched, which an answer with rows withheld cannot carry.
//!
//! Asked with `count=true`, the broker sets `NGSILD-Results-Count` to the number of results the
//! query matched, on this page and every other (NGSI-LD 6.3.13). Once a layer withholds results
//! from the answer, that number counts results the caller never receives, and what it says beyond
//! the rows that arrive is what the restriction hid. A filter such as `q` steers it, so it reads
//! the withheld entities' values one comparison at a time. The layer sees one page and cannot count
//! the others again, so the header is removed rather than restated.

use axum::http::{HeaderMap, HeaderName};

/// The header a query answer counts its matching results in (NGSI-LD 6.3.13).
pub const RESULTS_COUNT: HeaderName = HeaderName::from_static("ngsild-results-count");

/// Removes the broker's count of matching results from an answer whose results are judged on the
/// way back, every occurrence of it.
///
/// It goes whatever the answer is: whether or not this page withheld anything, because a result
/// the restriction hides may be on another page; whatever the status; and with or without a body,
/// because the answer to a `HEAD` carries the count too.
pub fn withhold_count(headers: &mut HeaderMap) {
    headers.remove(RESULTS_COUNT);
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderValue, header::CONTENT_TYPE};
    use pretty_assertions::assert_eq;

    #[test]
    fn every_count_goes_and_nothing_else_does() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.append("NGSILD-Results-Count", HeaderValue::from_static("2"));
        headers.append("ngsild-results-count", HeaderValue::from_static("7"));

        withhold_count(&mut headers);

        assert!(!headers.contains_key(RESULTS_COUNT));
        assert_eq!(headers.len(), 1);
        assert_eq!(headers.get(CONTENT_TYPE).unwrap(), "application/json");
    }

    #[test]
    fn an_answer_without_a_count_is_left_as_it_is() {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

        withhold_count(&mut headers);

        assert_eq!(headers.len(), 1);
    }
}
