//! Which of the broker's results a restricted page is read from, and what it answers with.
//!
//! The broker pages over every result its query matched, the ones a restriction withholds among
//! them, so its pages cannot be the caller's. Libra reads the broker from its first result and pages
//! over the results left once the layers below have withheld theirs.
//!
//! How far it reads depends on the page asked for and on nothing else: up to the end of the page,
//! `offset + limit`, then [`ALLOWANCE`] results further for the ones withheld before it, in whole
//! broker pages. Every page of the window is read, even once the broker has run out. A read that
//! stopped when it held enough results, or when the broker ran out, would take one broker request
//! more for one withheld result more, and the time an answer took would tell the caller what the
//! broker's count would have.

use crate::error::PagingError;
use libra_ngsi_ld_query::{parameter_name::ParameterName, parameters::QueryParameters};

/// How many results Libra asks the broker for at a time.
///
/// At most what any broker serves on a page by default: Stellio's largest page is 100 results.
pub const BROKER_PAGE: usize = 100;

/// How many results the window reaches past the end of the page, for the withheld ones before it.
///
/// A page is refused only when more than this many withheld results come before its end.
pub const ALLOWANCE: usize = 50;

/// The deepest result a restricted page may end at.
pub const DEEPEST: usize = 1000;

/// The page size of a request that names no `limit`.
pub const DEFAULT_LIMIT: usize = 20;

/// The results the caller asks for, counted among the ones they may see.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// How many results the page starts after.
    pub offset: usize,
    /// How many results it holds at most.
    pub limit: usize,
}

impl Page {
    /// The page `parameters` ask for, or `None` for `limit=0`, which asks for no results at all.
    ///
    /// # Errors
    ///
    /// Returns [`PagingError::NotACount`] for a `limit` or `offset` that is not a whole number of
    /// zero or more, and [`PagingError::TooDeep`] for a page that ends past [`DEEPEST`].
    pub fn requested(parameters: &QueryParameters) -> Result<Option<Page>, PagingError> {
        let offset = count(parameters, &ParameterName::OFFSET)?.unwrap_or(0);
        let limit = count(parameters, &ParameterName::LIMIT)?.unwrap_or(DEFAULT_LIMIT);

        if limit == 0 {
            return Ok(None);
        }

        match offset.checked_add(limit) {
            Some(end) if end <= DEEPEST => Ok(Some(Page { offset, limit })),
            Some(_) | None => Err(PagingError::TooDeep),
        }
    }

    /// Where the page ends: the number of visible results it takes to fill it.
    #[must_use]
    pub const fn end(self) -> usize {
        // Bounded by `DEEPEST` when the page was read.
        self.offset.saturating_add(self.limit)
    }

    /// The page before this one, none for the first.
    #[must_use]
    pub const fn previous(self) -> Option<Page> {
        if self.offset == 0 {
            return None;
        }

        Some(Page {
            offset: self.offset.saturating_sub(self.limit),
            limit: self.limit,
        })
    }

    /// The page after this one.
    #[must_use]
    pub const fn next(self) -> Page {
        Page {
            offset: self.end(),
            limit: self.limit,
        }
    }
}

/// Reads one of the paging parameters, if the request gives it.
fn count(parameters: &QueryParameters, parameter: &ParameterName) -> Result<Option<usize>, PagingError> {
    let Some(value) = parameters.get(parameter) else {
        return Ok(None);
    };

    // Digits only: `parse` also takes a sign, and a broker may read `+5` differently.
    let refused = || PagingError::NotACount {
        parameter: parameter.clone(),
        value: value.to_owned(),
    };

    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(refused());
    }

    value.parse().map(Some).map_err(|_| refused())
}

/// The broker pages one restricted page is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pages: usize,
}

impl Window {
    /// The window for `page`: its end and the allowance after it, in whole broker pages.
    #[must_use]
    pub const fn of(page: Page) -> Window {
        Window {
            pages: (page.end() + ALLOWANCE).div_ceil(BROKER_PAGE),
        }
    }

    /// How many broker pages the window is.
    #[must_use]
    pub const fn pages(self) -> usize {
        self.pages
    }

    /// How many results the window holds when the broker fills every page of it.
    #[must_use]
    pub const fn results(self) -> usize {
        self.pages * BROKER_PAGE
    }
}

/// What a restricted page answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The visible results of the window from the page's offset up to its end, as many as there are.
    Results {
        /// Whether to point the caller at a next page.
        next: bool,
    },
    /// Too many withheld results came before the end of the page.
    TooManyWithheld,
}

/// What `page` answers with, given that its window held `visible` results the caller may see and
/// `read` results in all.
///
/// Only a window the broker filled can end short of the page: one it did not fill holds every
/// result there is. Filling it short takes more than [`ALLOWANCE`] withheld results, so with fewer
/// the answer is what it would be if the broker held no withheld result at all.
#[must_use]
pub const fn answer(page: Page, window: Window, visible: usize, read: usize) -> Answer {
    let filled = read >= window.results();

    if visible < page.end() && filled {
        return Answer::TooManyWithheld;
    }

    Answer::Results {
        // A filled window may hold more past its last visible result, so a page it ends exactly on
        // has a next one too.
        next: visible > page.end() || (visible == page.end() && filled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn page(query: &str) -> Result<Option<Page>, PagingError> {
        Page::requested(&QueryParameters::parse(query).unwrap())
    }

    #[test]
    fn a_request_without_paging_parameters_asks_for_the_first_default_page() {
        assert_eq!(
            page(""),
            Ok(Some(Page {
                offset: 0,
                limit: DEFAULT_LIMIT
            }))
        );
        assert_eq!(page("offset=40&limit=10"), Ok(Some(Page { offset: 40, limit: 10 })));
    }

    #[test]
    fn a_limit_of_zero_asks_for_no_page() {
        assert_eq!(page("limit=0&count=true"), Ok(None));
    }

    #[test]
    fn a_paging_parameter_that_is_not_a_count_is_refused() {
        for (query, parameter, value) in [
            ("limit=-1", ParameterName::LIMIT, "-1"),
            ("limit=+5", ParameterName::LIMIT, "+5"),
            ("limit=", ParameterName::LIMIT, ""),
            ("offset=1.5", ParameterName::OFFSET, "1.5"),
            ("offset=99999999999999999999999", ParameterName::OFFSET, "99999999999999999999999"),
        ] {
            assert_eq!(
                page(query),
                Err(PagingError::NotACount {
                    parameter,
                    value: value.to_owned()
                }),
                "{query}"
            );
        }
    }

    #[test]
    fn a_page_past_the_deepest_result_is_refused() {
        assert_eq!(page("offset=990&limit=10"), Ok(Some(Page { offset: 990, limit: 10 })));
        assert_eq!(page("offset=991&limit=10"), Err(PagingError::TooDeep));
        assert_eq!(page("limit=1001"), Err(PagingError::TooDeep));
        assert_eq!(page(&format!("offset={}&limit=1", usize::MAX)), Err(PagingError::TooDeep));
    }

    #[test]
    fn the_window_depends_on_the_page_alone() {
        assert_eq!(Window::of(Page { offset: 0, limit: 1 }).pages(), 1);
        assert_eq!(Window::of(Page { offset: 0, limit: 50 }).pages(), 1);
        assert_eq!(Window::of(Page { offset: 0, limit: 51 }).pages(), 2);
        assert_eq!(Window::of(Page { offset: 990, limit: 10 }).pages(), 11);
    }

    #[test]
    fn the_previous_page_never_starts_before_the_first_result() {
        assert_eq!(Page { offset: 0, limit: 10 }.previous(), None);
        assert_eq!(Page { offset: 5, limit: 10 }.previous(), Some(Page { offset: 0, limit: 10 }));
        assert_eq!(Page { offset: 30, limit: 10 }.previous(), Some(Page { offset: 20, limit: 10 }));
        assert_eq!(Page { offset: 30, limit: 10 }.next(), Page { offset: 40, limit: 10 });
    }

    #[test]
    fn a_window_the_broker_did_not_fill_answers_with_every_visible_result_of_the_page() {
        let page = Page { offset: 2, limit: 3 };
        let window = Window::of(page);

        assert_eq!(answer(page, window, 4, 60), Answer::Results { next: false });
        assert_eq!(answer(page, window, 1, 1), Answer::Results { next: false });
        assert_eq!(answer(page, window, 5, 5), Answer::Results { next: false });
        assert_eq!(answer(page, window, 6, 6), Answer::Results { next: true });
    }

    #[test]
    fn a_filled_window_short_of_the_page_is_refused() {
        let page = Page { offset: 0, limit: 20 };
        let window = Window::of(page);

        assert_eq!(answer(page, window, 19, window.results()), Answer::TooManyWithheld);
        assert_eq!(answer(page, window, 20, window.results()), Answer::Results { next: true });
        assert_eq!(answer(page, window, 21, window.results()), Answer::Results { next: true });
    }

    #[test]
    fn one_withheld_result_changes_nothing_the_answer_says() {
        // The broker holds `visible` results the caller may see, and one more inside the window that
        // is withheld, or not. Whatever the page and however many results there are, the answer is
        // the same both ways. The window it is read from is the same too, by construction, and the
        // results it answers with are the visible ones of the page either way.
        for offset in 0..120 {
            for limit in 1..60 {
                let page = Page { offset, limit };
                let window = Window::of(page);

                for visible in 0..=window.results() + 2 {
                    let without = visible.min(window.results());
                    let with = (visible + 1).min(window.results());

                    assert_eq!(
                        answer(page, window, with - 1, with),
                        answer(page, window, without, without),
                        "offset {offset}, limit {limit}, {visible} visible"
                    );
                }
            }
        }
    }
}
