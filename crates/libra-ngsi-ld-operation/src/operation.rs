//! Turning a method and a path into the one description everything else reads.

use crate::{
    error::OperationError,
    path::{PathSegment, Segments},
    resource::{BatchAction, Resource, ResourceId},
};
use http::Method;
use libra_jsonld_term_expansion::name::Term;

/// Whether a request observes state or changes it.
///
/// The coarse distinction policies are written in. It is derived from the method *and* the
/// resource, because NGSI-LD has reads that arrive as `POST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The request only observes.
    Read,
    /// The request may change state.
    Write,
}

/// The HTTP method a classified request arrived with.
///
/// Kept beside the mode because the mode alone does not say which operation a path names. A create
/// (clause 5.6.1) and a purge (clause 5.6.21) are both writes to `/entities`: the first carries its
/// entity in the body, the second selects the entities it deletes with its query string, and a
/// layer that judged one by the other's rules would be judging a request nobody sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verb {
    /// `GET`.
    Get,
    /// `HEAD`: a `GET` answered without its body.
    Head,
    /// `OPTIONS`.
    Options,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
}

impl Verb {
    /// Every verb, in the order an `Allow` header lists them.
    pub const ALL: [Self; 7] = [Self::Get, Self::Head, Self::Options, Self::Post, Self::Put, Self::Patch, Self::Delete];

    /// The HTTP method of this verb.
    #[must_use]
    pub const fn method(self) -> Method {
        match self {
            Self::Get => Method::GET,
            Self::Head => Method::HEAD,
            Self::Options => Method::OPTIONS,
            Self::Post => Method::POST,
            Self::Put => Method::PUT,
            Self::Patch => Method::PATCH,
            Self::Delete => Method::DELETE,
        }
    }

    /// The verb of an HTTP method.
    ///
    /// # Errors
    ///
    /// Returns [`OperationError::MethodNotAllowed`] for a method with no NGSI-LD meaning.
    pub fn of(method: &Method) -> Result<Self, OperationError> {
        // Refused rather than classified. `TRACE` echoes the request back with its headers, and by the
        // time a request reaches the broker Libra has added identity headers of its own; a reflected
        // response hands those to whoever asked. `CONNECT` asks the proxy to open a tunnel, which
        // would carry traffic past every layer below this one.
        let verb = if method == Method::GET {
            Self::Get
        } else if method == Method::HEAD {
            Self::Head
        } else if method == Method::OPTIONS {
            Self::Options
        } else if method == Method::POST {
            Self::Post
        } else if method == Method::PUT {
            Self::Put
        } else if method == Method::PATCH {
            Self::Patch
        } else if method == Method::DELETE {
            Self::Delete
        } else {
            // Cloned because the error owns its method and the caller keeps the request's.
            return Err(OperationError::MethodNotAllowed { method: method.clone() });
        };

        Ok(verb)
    }
}

/// A classified NGSI-LD request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    /// What the request addresses.
    pub resource: Resource,
    /// Whether it reads or writes.
    pub mode: Mode,
    /// The method it arrived with, which is what tells apart the operations that share a path.
    pub verb: Verb,
}

impl Operation {
    /// Classifies a request by method and path.
    ///
    /// Returns `Ok(None)` when the path is not under the NGSI-LD API root: a health probe, the
    /// management API, anything the router handles itself.
    ///
    /// # Errors
    ///
    /// Returns [`OperationError`] when the method has no NGSI-LD meaning, or none on the collection
    /// it is sent to, or when the path could be segmented differently by another hop. See
    /// [`crate::path`] for why those are refusals rather than best-effort readings.
    pub fn classify(method: &Method, path: &str) -> Result<Option<Self>, OperationError> {
        let Some(segments) = Segments::parse(path)? else {
            return Ok(None);
        };

        let resource = classify_resource(&segments);
        let verb = Verb::of(method)?;

        if !collection_defines(verb, &resource) {
            // Cloned because the error owns its method and the caller keeps the request's.
            return Err(OperationError::UndefinedMethod {
                method: method.clone(),
                allow: allowed_on(&resource),
            });
        }

        let mode = classify_mode(verb, &resource);

        Ok(Some(Self { resource, mode, verb }))
    }

    /// Whether this request only observes state.
    #[must_use]
    pub const fn is_read(&self) -> bool {
        matches!(self.mode, Mode::Read)
    }
}

/// The methods [`collection_defines`] lets through on `resource`, in [`Verb::ALL`] order.
fn allowed_on(resource: &Resource) -> Vec<Method> {
    Verb::ALL
        .into_iter()
        .filter(|verb| collection_defines(*verb, resource))
        .map(Verb::method)
        .collect()
}

/// Whether NGSI-LD defines an operation for `verb` on the collection `resource` names.
///
/// On these collections the method is what says which operation a request is, and the operations
/// name their entities in different places: `POST /entities` in its body, `DELETE /entities` in its
/// query string, `GET /entities` in its query string with a list of entities in the answer. A
/// method the specification defines no operation for there has no rules of its own to be judged
/// by, and judging it by the rules of an operation that shares its path judges it by a body or a
/// filter that says nothing about what the broker would do with it. So it is refused here, before
/// any layer reads it. `HEAD` and `OPTIONS` go where `GET` goes.
///
/// Every other path is `true`. Most name their operation by the path rather than by the method, or
/// address one entity or one resource, which is judged by what is stored whatever the method. The
/// collections of entity maps, snapshots and JSON-LD contexts are chosen by the method too, but no
/// restriction judges them by a body: a type, scope or attribute restriction refuses entity maps,
/// a policy that carries a restriction may not include snapshots, and a context carries no entity.
/// The broker answers a method it does not define on any of them.
const fn collection_defines(verb: Verb, resource: &Resource) -> bool {
    match resource {
        // Clauses 6.4.3.1 to 6.4.3.3: a create, a query and a purge.
        Resource::Entities => !matches!(verb, Verb::Put | Verb::Patch),
        // Clauses 6.8.3, 6.10.3, 6.12.3 and 6.18.3: a create and a query, nothing else.
        Resource::TemporalEntities | Resource::Subscriptions | Resource::ContextSourceRegistrations | Resource::ContextSourceSubscriptions => {
            !matches!(verb, Verb::Put | Verb::Patch | Verb::Delete)
        }
        // Clauses 6.14 to 6.17, 6.23, 6.24 and 6.31: a `POST` and nothing else.
        Resource::EntityBatch { .. } | Resource::TemporalBatchQuery => matches!(verb, Verb::Post),
        Resource::Entity { .. }
        | Resource::EntityAttributes { .. }
        | Resource::EntityAttribute { .. }
        | Resource::TemporalEntity { .. }
        | Resource::TemporalEntityAttributes { .. }
        | Resource::TemporalEntityAttribute { .. }
        | Resource::TemporalEntityAttributeInstance { .. }
        | Resource::Subscription { .. }
        | Resource::ContextSourceRegistration { .. }
        | Resource::ContextSourceSubscription { .. }
        | Resource::EntityTypes
        | Resource::EntityType { .. }
        | Resource::Attributes
        | Resource::Attribute { .. }
        | Resource::EntityMaps
        | Resource::EntityMap { .. }
        | Resource::JsonLdContexts
        | Resource::JsonLdContext { .. }
        | Resource::TemporalEntityMaps
        | Resource::Snapshots
        | Resource::Snapshot { .. }
        | Resource::SnapshotClone { .. }
        | Resource::SourceIdentity
        | Resource::Unrecognised => true,
    }
}

/// Derives the mode from the method, given what the request addresses.
const fn classify_mode(verb: Verb, resource: &Resource) -> Mode {
    match verb {
        Verb::Get | Verb::Head | Verb::Options => Mode::Read,
        Verb::Put | Verb::Patch | Verb::Delete => Mode::Write,
        Verb::Post => post_mode(resource),
    }
}

/// The mode of a `POST`, which depends on what it addresses.
const fn post_mode(resource: &Resource) -> Mode {
    // The two operations that are reads wearing a write's method. Their filter does not fit in
    // a URL, which is the only reason they are not `GET`.
    let reads = match resource {
        Resource::EntityBatch { action } => action.is_read(),
        Resource::TemporalBatchQuery => true,
        // Everything else that arrives as a POST changes state. Listed rather than defaulted:
        // a read-shaped endpoint added later must be named here, or a policy restricting
        // writes will catch it and one restricting reads will not.
        Resource::Entities
        | Resource::Entity { .. }
        | Resource::EntityAttributes { .. }
        | Resource::EntityAttribute { .. }
        | Resource::TemporalEntities
        | Resource::TemporalEntity { .. }
        | Resource::TemporalEntityAttributes { .. }
        | Resource::TemporalEntityAttribute { .. }
        | Resource::TemporalEntityAttributeInstance { .. }
        | Resource::Subscriptions
        | Resource::Subscription { .. }
        | Resource::ContextSourceRegistrations
        | Resource::ContextSourceRegistration { .. }
        | Resource::ContextSourceSubscriptions
        | Resource::ContextSourceSubscription { .. }
        | Resource::EntityTypes
        | Resource::EntityType { .. }
        | Resource::Attributes
        | Resource::Attribute { .. }
        | Resource::EntityMaps
        | Resource::EntityMap { .. }
        | Resource::JsonLdContexts
        | Resource::JsonLdContext { .. }
        | Resource::TemporalEntityMaps
        | Resource::Snapshots
        | Resource::Snapshot { .. }
        | Resource::SnapshotClone { .. }
        | Resource::SourceIdentity
        | Resource::Unrecognised => false,
    };

    if reads { Mode::Read } else { Mode::Write }
}

/// Names the resource a path addresses.
fn classify_resource(segments: &Segments) -> Resource {
    match segments.as_slice() {
        [] => Resource::Unrecognised,
        [head, tail @ ..] => match head.as_str() {
            "entities" => classify_entities(tail),
            "entityOperations" => classify_entity_operations(tail),
            "temporal" => classify_temporal(tail),
            "subscriptions" => match tail {
                [] => Resource::Subscriptions,
                [id] => Resource::Subscription {
                    id: ResourceId::new(id.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "csourceRegistrations" => match tail {
                [] => Resource::ContextSourceRegistrations,
                [id] => Resource::ContextSourceRegistration {
                    id: ResourceId::new(id.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "csourceSubscriptions" => match tail {
                [] => Resource::ContextSourceSubscriptions,
                [id] => Resource::ContextSourceSubscription {
                    id: ResourceId::new(id.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "types" => match tail {
                [] => Resource::EntityTypes,
                [entity_type] => Resource::EntityType {
                    entity_type: Term::new(entity_type.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "attributes" => match tail {
                [] => Resource::Attributes,
                [attribute] => Resource::Attribute {
                    attribute: Term::new(attribute.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "entityMaps" => match tail {
                [] => Resource::EntityMaps,
                [id] => Resource::EntityMap {
                    id: ResourceId::new(id.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "jsonldContexts" => match tail {
                [] => Resource::JsonLdContexts,
                [id] => Resource::JsonLdContext {
                    id: ResourceId::new(id.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "snapshots" => match tail {
                [] => Resource::Snapshots,
                [id] => Resource::Snapshot {
                    id: ResourceId::new(id.as_str()),
                },
                [id, clone] if clone.as_str() == "clone" => Resource::SnapshotClone {
                    id: ResourceId::new(id.as_str()),
                },
                _ => Resource::Unrecognised,
            },
            "info" => match tail {
                [identity] if identity.as_str() == "sourceIdentity" => Resource::SourceIdentity,
                _ => Resource::Unrecognised,
            },
            _ => Resource::Unrecognised,
        },
    }
}

/// `/entities/...`
fn classify_entities(tail: &[PathSegment]) -> Resource {
    match tail {
        [] => Resource::Entities,
        [id] => Resource::Entity {
            id: ResourceId::new(id.as_str()),
        },
        [id, attrs] if attrs.as_str() == "attrs" => Resource::EntityAttributes {
            id: ResourceId::new(id.as_str()),
        },
        [id, attrs, attribute] if attrs.as_str() == "attrs" => Resource::EntityAttribute {
            id: ResourceId::new(id.as_str()),
            attribute: Term::new(attribute.as_str()),
        },
        _ => Resource::Unrecognised,
    }
}

/// `/entityOperations/...`
fn classify_entity_operations(tail: &[PathSegment]) -> Resource {
    let [action] = tail else {
        return Resource::Unrecognised;
    };

    let action = match action.as_str() {
        "create" => BatchAction::Create,
        "update" => BatchAction::Update,
        "upsert" => BatchAction::Upsert,
        "delete" => BatchAction::Delete,
        "merge" => BatchAction::Merge,
        "query" => BatchAction::Query,
        _ => return Resource::Unrecognised,
    };

    Resource::EntityBatch { action }
}

/// `/temporal/...`
fn classify_temporal(tail: &[PathSegment]) -> Resource {
    match tail {
        [head, rest @ ..] if head.as_str() == "entities" => match rest {
            [] => Resource::TemporalEntities,
            [id] => Resource::TemporalEntity {
                id: ResourceId::new(id.as_str()),
            },
            [id, attrs] if attrs.as_str() == "attrs" => Resource::TemporalEntityAttributes {
                id: ResourceId::new(id.as_str()),
            },
            [id, attrs, attribute] if attrs.as_str() == "attrs" => Resource::TemporalEntityAttribute {
                id: ResourceId::new(id.as_str()),
                attribute: Term::new(attribute.as_str()),
            },
            [id, attrs, attribute, instance] if attrs.as_str() == "attrs" => Resource::TemporalEntityAttributeInstance {
                id: ResourceId::new(id.as_str()),
                attribute: Term::new(attribute.as_str()),
                instance: ResourceId::new(instance.as_str()),
            },
            _ => Resource::Unrecognised,
        },
        [head, rest @ ..] if head.as_str() == "entityOperations" => match rest {
            [action] if action.as_str() == "query" => Resource::TemporalBatchQuery,
            _ => Resource::Unrecognised,
        },
        [head] if head.as_str() == "entityMaps" => Resource::TemporalEntityMaps,
        _ => Resource::Unrecognised,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn classify(method: &Method, path: &str) -> Operation {
        Operation::classify(method, path)
            .expect("the request should classify")
            .expect("the path should be under the API root")
    }

    #[test]
    fn an_entity_collection_read_is_named() {
        assert_eq!(
            classify(&Method::GET, "/ngsi-ld/v1/entities?type=Vehicle"),
            Operation {
                resource: Resource::Entities,
                mode: Mode::Read,
                verb: Verb::Get,
            },
            "the query string is not part of the path and must not change the resource"
        );
    }

    #[test]
    fn an_entity_attribute_carries_both_names() {
        let operation = classify(&Method::PATCH, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1/attrs/speed");

        assert_eq!(operation.mode, Mode::Write);
        assert_eq!(
            operation.resource,
            Resource::EntityAttribute {
                id: ResourceId::new("urn:ngsi-ld:Vehicle:1"),
                attribute: Term::new("speed"),
            }
        );
    }

    #[test]
    fn a_batch_query_is_a_read_despite_being_a_post() {
        // The single most consequential classification in this file: a policy that restricts
        // writes must not catch `entityOperations/query`, and one that restricts reads must.
        let operation = classify(&Method::POST, "/ngsi-ld/v1/entityOperations/query");

        assert_eq!(operation.mode, Mode::Read);
        assert_eq!(operation.resource, Resource::EntityBatch { action: BatchAction::Query });
    }

    #[test]
    fn the_other_batch_operations_are_writes() {
        for action in ["create", "update", "upsert", "delete", "merge"] {
            let path = format!("/ngsi-ld/v1/entityOperations/{action}");

            assert_eq!(classify(&Method::POST, &path).mode, Mode::Write, "{action} changes state");
        }
    }

    #[test]
    fn a_temporal_batch_query_is_also_a_read() {
        assert_eq!(
            classify(&Method::POST, "/ngsi-ld/v1/temporal/entityOperations/query"),
            Operation {
                resource: Resource::TemporalBatchQuery,
                mode: Mode::Read,
                verb: Verb::Post,
            }
        );
    }

    #[test]
    fn temporal_resources_are_recognised_as_temporal() {
        assert!(
            classify(&Method::GET, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1")
                .resource
                .is_temporal()
        );
        assert!(!classify(&Method::GET, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1").resource.is_temporal());
    }

    #[test]
    fn registrations_and_context_source_subscriptions_are_told_apart() {
        for path in ["/ngsi-ld/v1/csourceRegistrations", "/ngsi-ld/v1/csourceRegistrations/urn:r:1"] {
            let resource = classify(&Method::GET, path).resource;
            assert!(resource.is_context_source_registration(), "{path}");
            assert!(!resource.is_context_source_subscription(), "{path}");
        }

        for path in ["/ngsi-ld/v1/csourceSubscriptions", "/ngsi-ld/v1/csourceSubscriptions/urn:s:1"] {
            let resource = classify(&Method::GET, path).resource;
            assert!(resource.is_context_source_subscription(), "{path}");
            assert!(!resource.is_context_source_registration(), "{path}");
        }
    }

    #[test]
    fn a_temporal_attribute_instance_keeps_all_three_names() {
        assert_eq!(
            classify(&Method::DELETE, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1/attrs/speed/instance-7").resource,
            Resource::TemporalEntityAttributeInstance {
                id: ResourceId::new("urn:ngsi-ld:Vehicle:1"),
                attribute: Term::new("speed"),
                instance: ResourceId::new("instance-7"),
            }
        );
    }

    #[test]
    fn trace_and_connect_are_refused() {
        // `TRACE` would reflect the identity headers this proxy adds; `CONNECT` would tunnel past
        // every layer below.
        for method in [Method::TRACE, Method::CONNECT] {
            let refused = Operation::classify(&method, "/ngsi-ld/v1/entities");

            assert!(
                matches!(refused, Err(OperationError::MethodNotAllowed { .. })),
                "{method} must be refused, got {refused:?}"
            );
        }
    }

    #[test]
    fn the_method_is_kept_so_operations_sharing_a_path_stay_apart() {
        // A create and a purge are both writes to `/entities`; the mode alone cannot tell them apart.
        let create = classify(&Method::POST, "/ngsi-ld/v1/entities");
        let purge = classify(&Method::DELETE, "/ngsi-ld/v1/entities?type=Vehicle");

        assert_eq!((create.mode, create.verb), (Mode::Write, Verb::Post));
        assert_eq!((purge.mode, purge.verb), (Mode::Write, Verb::Delete));
        assert_ne!(create, purge);
    }

    #[test]
    fn a_method_ngsi_ld_defines_no_operation_for_on_a_collection_is_refused() {
        let mut undefined = vec![
            (Method::PUT, "/ngsi-ld/v1/entities"),
            (Method::PATCH, "/ngsi-ld/v1/entities"),
            (Method::PUT, "/ngsi-ld/v1/temporal/entities"),
            (Method::PATCH, "/ngsi-ld/v1/temporal/entities"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities?type=Vehicle"),
        ];
        for path in [
            "/ngsi-ld/v1/subscriptions",
            "/ngsi-ld/v1/csourceRegistrations",
            "/ngsi-ld/v1/csourceSubscriptions",
        ] {
            undefined.extend([(Method::PUT, path), (Method::PATCH, path), (Method::DELETE, path)]);
        }
        for path in [
            "/ngsi-ld/v1/entityOperations/create",
            "/ngsi-ld/v1/entityOperations/update",
            "/ngsi-ld/v1/entityOperations/upsert",
            "/ngsi-ld/v1/entityOperations/delete",
            "/ngsi-ld/v1/entityOperations/merge",
            "/ngsi-ld/v1/entityOperations/query",
            "/ngsi-ld/v1/temporal/entityOperations/query",
        ] {
            undefined.extend([
                (Method::GET, path),
                (Method::HEAD, path),
                (Method::OPTIONS, path),
                (Method::PUT, path),
                (Method::PATCH, path),
                (Method::DELETE, path),
            ]);
        }

        for (method, path) in undefined {
            let refused = Operation::classify(&method, path);

            assert!(
                matches!(refused, Err(OperationError::UndefinedMethod { .. })),
                "{method} {path} must be refused, got {refused:?}"
            );
        }
    }

    #[test]
    fn every_method_ngsi_ld_defines_on_a_collection_is_classified() {
        for (method, path) in [
            (Method::GET, "/ngsi-ld/v1/entities"),
            (Method::HEAD, "/ngsi-ld/v1/entities"),
            (Method::OPTIONS, "/ngsi-ld/v1/entities"),
            (Method::POST, "/ngsi-ld/v1/entities"),
            (Method::DELETE, "/ngsi-ld/v1/entities"),
            (Method::GET, "/ngsi-ld/v1/temporal/entities"),
            (Method::POST, "/ngsi-ld/v1/temporal/entities"),
            (Method::GET, "/ngsi-ld/v1/subscriptions"),
            (Method::POST, "/ngsi-ld/v1/subscriptions"),
            (Method::GET, "/ngsi-ld/v1/csourceRegistrations"),
            (Method::POST, "/ngsi-ld/v1/csourceRegistrations"),
            (Method::GET, "/ngsi-ld/v1/csourceSubscriptions"),
            (Method::POST, "/ngsi-ld/v1/csourceSubscriptions"),
            (Method::POST, "/ngsi-ld/v1/entityOperations/delete"),
            (Method::POST, "/ngsi-ld/v1/temporal/entityOperations/query"),
            // A path that names one resource is judged by what it names, whatever the method.
            (Method::PUT, "/ngsi-ld/v1/entities/urn:ngsi-ld:Vehicle:1"),
            (Method::DELETE, "/ngsi-ld/v1/temporal/entities/urn:ngsi-ld:Vehicle:1"),
            (Method::DELETE, "/ngsi-ld/v1/snapshots"),
        ] {
            assert!(Operation::classify(&method, path).is_ok_and(|operation| operation.is_some()), "{method} {path}");
        }
    }

    #[test]
    fn an_unknown_path_under_the_root_is_named_unrecognised_not_guessed() {
        assert_eq!(classify(&Method::GET, "/ngsi-ld/v1/somethingNew").resource, Resource::Unrecognised);
        assert_eq!(
            classify(&Method::GET, "/ngsi-ld/v1/entities/one/two/three/four").resource,
            Resource::Unrecognised
        );
    }

    #[test]
    fn a_type_name_arrives_as_a_term_not_a_resource_id() {
        // `/types/{type}` names a type, and a type is a term: `Vehicle` here means whatever the
        // request context says it means, exactly as it would in a `?type=` filter.
        assert_eq!(
            classify(&Method::GET, "/ngsi-ld/v1/types/Vehicle").resource,
            Resource::EntityType {
                entity_type: Term::new("Vehicle")
            }
        );
    }

    #[test]
    fn the_source_identity_is_a_read_of_info() {
        assert_eq!(
            classify(&Method::GET, "/ngsi-ld/v1/info/sourceIdentity"),
            Operation {
                resource: Resource::SourceIdentity,
                mode: Mode::Read,
                verb: Verb::Get,
            }
        );
    }

    #[test]
    fn another_info_path_is_unrecognised() {
        assert_eq!(classify(&Method::GET, "/ngsi-ld/v1/info/other").resource, Resource::Unrecognised);
    }

    #[test]
    fn snapshots_are_named_by_collection_by_id_and_by_clone() {
        assert_eq!(classify(&Method::POST, "/ngsi-ld/v1/snapshots").resource, Resource::Snapshots);
        assert_eq!(classify(&Method::DELETE, "/ngsi-ld/v1/snapshots").mode, Mode::Write);
        assert_eq!(
            classify(&Method::GET, "/ngsi-ld/v1/snapshots/urn:s:1"),
            Operation {
                resource: Resource::Snapshot {
                    id: ResourceId::new("urn:s:1")
                },
                mode: Mode::Read,
                verb: Verb::Get,
            }
        );
        assert_eq!(classify(&Method::PATCH, "/ngsi-ld/v1/snapshots/urn:s:1").mode, Mode::Write);
        assert_eq!(classify(&Method::DELETE, "/ngsi-ld/v1/snapshots/urn:s:1").mode, Mode::Write);
        assert_eq!(
            classify(&Method::POST, "/ngsi-ld/v1/snapshots/urn:s:1/clone"),
            Operation {
                resource: Resource::SnapshotClone {
                    id: ResourceId::new("urn:s:1")
                },
                mode: Mode::Write,
                verb: Verb::Post,
            }
        );
    }

    #[test]
    fn temporal_entity_maps_are_entity_maps() {
        let operation = classify(&Method::GET, "/ngsi-ld/v1/temporal/entityMaps");

        assert_eq!(operation.resource, Resource::TemporalEntityMaps);
        assert!(operation.resource.is_entity_map());
        assert_eq!(classify(&Method::POST, "/ngsi-ld/v1/temporal/entityMaps").mode, Mode::Write);
    }
}
