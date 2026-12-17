//! The groups of the broker support matrix: what a test exercises, as someone reading the matrix
//! would look for it. Every test that runs against a broker names one, through `require_stack!`.
//!
//! A group is a feature, not a file: the subscription tests of two files are one group. The names
//! are kept here, once, so that a misspelling cannot split a group in two.

pub const AGGREGATION_RESTRICTION: &str = "Aggregation restriction";
pub const API_KEYS: &str = "API keys";
pub const ATTRIBUTE_RESTRICTION: &str = "Attribute restriction";
pub const AUTHENTICATION: &str = "Authentication";
pub const AUTHORIZATION: &str = "Authorization";
pub const BATCH_OPERATIONS: &str = "Batch operations";
pub const BROKER_FAULTS: &str = "Broker faults";
pub const CONFIGURATION: &str = "Configuration";
pub const CONTEXT_SOURCE_REGISTRATIONS: &str = "Context source registrations";
pub const CONTEXT_SOURCE_SUBSCRIPTIONS: &str = "Context source subscriptions";
pub const ENTITY_MAPS: &str = "Entity maps";
pub const ENTITY_TYPE_RESTRICTION: &str = "Entity type restriction";
pub const HEALTH_AND_METRICS: &str = "Health and metrics";
pub const HOSTED_CONTEXTS: &str = "Hosted contexts";
pub const IDENTITY_PROPAGATION: &str = "Identity propagation";
pub const JSON_LD_CONTEXTS: &str = "JSON-LD contexts";
pub const LINKED_ENTITY_RETRIEVAL: &str = "Linked entity retrieval";
pub const PASS_THROUGH: &str = "Pass-through";
pub const PURGE: &str = "Purge";
pub const QUERY_NARROWING: &str = "Query narrowing";
pub const REPRESENTATIONS: &str = "Representations";
pub const REQUEST_SHAPE: &str = "Request shape";
pub const RESTRICTION_BYPASSES: &str = "Restriction bypasses";
pub const SCOPE_RESTRICTION: &str = "Scope restriction";
pub const SUBSCRIPTIONS: &str = "Subscriptions";
pub const TEMPORAL_API: &str = "Temporal API";
pub const TENANTS: &str = "Tenants";
pub const TIME_RESTRICTION: &str = "Time restriction";
pub const TYPE_AND_ATTRIBUTE_LISTINGS: &str = "Type and attribute listings";
pub const WRITES: &str = "Writes";
