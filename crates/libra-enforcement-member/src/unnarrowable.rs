//! The routes a restriction on one entity member cannot narrow at all.

use libra_ngsi_ld_operation::{operation::Operation, target::EntityTarget};
use thiserror::Error;

/// Why a route is refused whole under a member restriction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Unnarrowable {
    /// A context source subscription notifies registrations to an endpoint Libra never sees, so
    /// they could not be narrowed to the restriction.
    #[error("a context source subscription cannot be narrowed")]
    ContextSourceSubscription,

    /// An entity map lists the entities an earlier query matched, whatever their members, and a
    /// request naming one is answered from that list rather than from its own filter.
    #[error("an entity map cannot be narrowed")]
    EntityMap,

    /// Subscriptions are shared by every caller of a tenant and record nothing of who created
    /// them, so reading, changing or deleting one reaches subscriptions the restriction never
    /// narrowed.
    #[error("an existing subscription cannot be narrowed")]
    ExistingSubscriptions,

    /// A purge (`DELETE /entities`, NGSI-LD clause 5.6.21) deletes every entity its query string
    /// selects and answers with none of them, so nothing on the way back could take back an entity
    /// it should not have reached.
    ///
    /// No selection keeps it inside the restriction either. A type selection matches an entity when
    /// any one of its types matches, and a `scopeQ` when any one of its scopes does (clauses 4.17
    /// and 4.19), and neither language can say "every". So even a purge naming only allowed types
    /// and scopes deletes an entity that also carries a forbidden one, which a delete by identifier
    /// refuses. A batch delete is judged against each entity the broker holds, and stays open.
    #[error("a purge cannot be narrowed: it could reach entities only partly inside the restriction")]
    Purge,
}

/// Refuses the routes a member restriction cannot narrow at all.
///
/// # Errors
///
/// Returns the [`Unnarrowable`] of a context source subscription, an entity map, an existing
/// subscription, or a purge.
pub const fn refuse_unnarrowable(operation: &Operation) -> Result<(), Unnarrowable> {
    if operation.resource.is_context_source_subscription() {
        return Err(Unnarrowable::ContextSourceSubscription);
    }

    if operation.resource.is_entity_map() {
        return Err(Unnarrowable::EntityMap);
    }

    match EntityTarget::of(operation) {
        EntityTarget::ExistingSubscriptions => return Err(Unnarrowable::ExistingSubscriptions),
        EntityTarget::CollectionPurge => return Err(Unnarrowable::Purge),
        EntityTarget::SingleEntity
        | EntityTarget::CollectionQuery
        | EntityTarget::CollectionWrite
        | EntityTarget::TemporalCollectionWrite
        | EntityTarget::BatchQuery
        | EntityTarget::BatchCreate
        | EntityTarget::BatchOverwrite
        | EntityTarget::BatchDelete
        | EntityTarget::SubscriptionCreate
        | EntityTarget::Untouched => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::Method;
    use pretty_assertions::assert_eq;

    fn classify(method: &Method, path: &str) -> Operation {
        Operation::classify(method, path)
            .expect("the request should classify")
            .expect("the path should be under the API root")
    }

    #[test]
    fn a_context_source_subscription_is_refused() {
        assert_eq!(
            refuse_unnarrowable(&classify(&Method::GET, "/ngsi-ld/v1/csourceSubscriptions")),
            Err(Unnarrowable::ContextSourceSubscription)
        );
    }

    #[test]
    fn an_entity_map_is_refused() {
        assert_eq!(
            refuse_unnarrowable(&classify(&Method::GET, "/ngsi-ld/v1/entityMaps/urn:map:1")),
            Err(Unnarrowable::EntityMap)
        );
    }

    #[test]
    fn an_existing_subscription_is_refused_and_a_new_one_is_not() {
        assert_eq!(
            refuse_unnarrowable(&classify(&Method::DELETE, "/ngsi-ld/v1/subscriptions/urn:s:1")),
            Err(Unnarrowable::ExistingSubscriptions)
        );
        assert_eq!(refuse_unnarrowable(&classify(&Method::POST, "/ngsi-ld/v1/subscriptions")), Ok(()));
    }

    #[test]
    fn a_purge_is_refused_and_a_create_and_a_batch_delete_are_not() {
        for uri in [
            "/ngsi-ld/v1/entities",
            "/ngsi-ld/v1/entities?type=Vehicle",
            "/ngsi-ld/v1/entities?type=Vehicle&scopeQ=/Madrid/A",
        ] {
            assert_eq!(refuse_unnarrowable(&classify(&Method::DELETE, uri)), Err(Unnarrowable::Purge), "{uri}");
        }
        assert_eq!(refuse_unnarrowable(&classify(&Method::POST, "/ngsi-ld/v1/entities")), Ok(()));
        assert_eq!(refuse_unnarrowable(&classify(&Method::POST, "/ngsi-ld/v1/entityOperations/delete")), Ok(()));
    }

    #[test]
    fn an_entity_read_is_not_refused() {
        assert_eq!(refuse_unnarrowable(&classify(&Method::GET, "/ngsi-ld/v1/entities")), Ok(()));
    }
}
