//! Why a restricted query could not be paged.

use crate::window::{ALLOWANCE, DEEPEST};
use libra_ngsi_ld_query::parameter_name::ParameterName;
use libra_problem_details::problem::Problem;
use thiserror::Error;

/// Why a restricted query could not be paged over the results its caller may see.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PagingError {
    /// `limit` or `offset` is not a whole number of zero or more (NGSI-LD clause 6.3.10).
    #[error("'{parameter}' must be a whole number of zero or more, not '{value}'")]
    NotACount {
        /// The parameter.
        parameter: ParameterName,
        /// What the request gave it.
        value: String,
    },

    /// The page ends past the deepest result Libra pages to under a restriction.
    ///
    /// Libra reads the broker from its first result for every page, so a deeper page costs more
    /// broker requests, and this bounds what one request can cost.
    #[error("under this restriction a query is paged up to result {DEEPEST}, so offset + limit may not exceed it")]
    TooDeep,

    /// More results the caller may not see came before the end of the page than Libra reads past.
    ///
    /// Answering with what was found would be a short page, and whether a page is short is what the
    /// results it withheld would tell the caller. It takes more than [`ALLOWANCE`] of them, which
    /// one hidden entity alone never is.
    #[error("more than {ALLOWANCE} results this caller may not see come before this page; narrow the query")]
    TooManyWithheld,

    /// A page the broker answered could not be read as a list of results.
    #[error("the broker answered a page of the query that could not be paged: {reason}")]
    Unpageable {
        /// What was wrong with it.
        reason: &'static str,
    },

    /// The request reached the paging layer without what the layers above resolve.
    #[error("the operation, decision or query of the request was not resolved before paging")]
    Unresolved,
}

impl PagingError {
    /// The problem response the caller receives.
    #[must_use]
    pub fn to_problem(&self) -> Problem {
        match self {
            Self::NotACount { .. } | Self::TooDeep => Problem::BadRequest(self.to_string()),
            Self::TooManyWithheld => Problem::Forbidden(self.to_string()),
            // Not the caller's fault, and not something they may proceed past.
            Self::Unpageable { .. } => Problem::BadGateway(self.to_string()),
            // An invariant failure rather than anything about this request.
            Self::Unresolved => Problem::Internal(self.to_string()),
        }
    }
}
