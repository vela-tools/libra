//! Pages a restricted query over the results its caller may see.
//!
//! A query under an entity type or scope restriction, and a registration listing under those or an
//! attribute restriction, has results withheld on the way back. The broker pages over every result
//! its query matched, so its pages hold withheld results too. Left to the broker, a page comes back
//! short, empty, or with a link to a next page, according to results the caller may not see, and a
//! `q` on their attributes steers which. That reads their values one comparison at a time, as the
//! broker's count of them did.
//!
//! The restriction cannot be written into the query instead. A type selection matches an entity
//! that has the selected types among others (NGSI-LD clause 4.17), a `scopeQ` one that has a
//! selected scope among others (clause 4.19), and neither language can say "and no other".
//!
//! So Libra pages over the visible results itself:
//!
//! - It reads the broker from the first result, in pages of its own size, through the layers that
//!   withhold results, and keeps what they leave. See [`window`] for how far it reads and why that
//!   depends on the page asked for alone.
//! - It answers with the visible results of the page asked for, and writes the links to the pages
//!   before and after it in place of the broker's.
//! - When more results were withheld before the end of the page than it reads past, it refuses
//!   rather than answering short. The refusal says that many matching results were withheld, which
//!   one hidden entity cannot make true.

pub mod error;
pub mod layer;
pub mod links;
pub mod rows;
pub mod window;
