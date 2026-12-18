//! How many results of a list answer the layers below withheld from it.
//!
//! A layer that withholds whole results leaves a page shorter than the broker filled it, and a page
//! the broker filled cannot then be told from its last one. The paging layer above reads the broker
//! in pages of its own size and needs that size back, so each layer that withholds results records
//! how many it took, on the answer. The records of two such layers add up.

use axum::http::Extensions;

/// The number of results withheld from an answer on its way back, kept in its extensions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WithheldResults(usize);

impl WithheldResults {
    /// Adds `withheld` to what the answer already records.
    pub fn record(extensions: &mut Extensions, withheld: usize) {
        let recorded = Self::of(extensions);

        extensions.insert(Self(recorded.saturating_add(withheld)));
    }

    /// How many results the layers below withheld from the answer, none if no layer recorded any.
    #[must_use]
    pub fn of(extensions: &Extensions) -> usize {
        extensions.get::<Self>().map_or(0, |recorded| recorded.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn an_answer_nothing_was_withheld_from_records_none() {
        assert_eq!(WithheldResults::of(&Extensions::new()), 0);
    }

    #[test]
    fn the_records_of_two_layers_add_up() {
        let mut extensions = Extensions::new();

        WithheldResults::record(&mut extensions, 2);
        WithheldResults::record(&mut extensions, 0);
        WithheldResults::record(&mut extensions, 3);

        assert_eq!(WithheldResults::of(&extensions), 5);
    }
}
