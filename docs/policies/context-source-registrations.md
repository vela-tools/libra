# Context source registrations under a restriction

A context source registration (NGSI-LD 5.2.9, operations 5.9 and 5.10) tells the broker where else context lives: which source, which endpoint, and which entities it holds. It is a document about the tenant's topology, so a restriction judges it by the part of the registration that the restriction is about, and leaves the rest alone. A registration's `endpoint`, `information` and `scope` describe what it is. They are not attributes of an entity.

The `registrations` resource family is reached only by an allow that names it. A `write` on it decides where the broker sends other callers' requests, and which of their headers it copies there. Treat it as an administrative allow. A reader who may not also write it is shown registrations without `contextSourceInfo`, the member that carries the credentials a source expects.

Registrations also show up in answers to other requests. A broker adds an `NGSILD-Warning` header to a distributed retrieval when a registered source fails or its cached answer is used, and the header names the registration, sometimes with the source's address too (NGSI-LD clause 6.3.17). So a read of an entity the caller may see can name a registration the caller may not read. Libra passes the header on only to a caller who could read any registration of the tenant whole, that is, whose read of a registration by its id would be allowed under no type, scope or attribute restriction. Every other caller gets every answer without it, whatever the request. Libra does not read each warning to judge the registration it names.

## What each restriction does to a registration

| Restriction | A registration read shows | A registration write must |
| --- | --- | --- |
| [Entity type](entity-type-restriction.md) | only registrations whose registered types are all allowed. A registration with a `RegistrationInfo` that names no `entities` registers its attributes for every type, and is hidden. | register only allowed types; a create naming no `entities` is refused. An update or delete is judged by the registration as it exists, pre-flighted. An update's own `information` is judged too. |
| [Scope](scope-restriction.md) | only registrations with at least one allowed scope, their `scope` reduced to the allowed ones. A registration without `scope` is hidden. | follow `scope-on-write` and name only allowed scopes. An update or delete needs every scope of the existing registration allowed. |
| [Attribute](attribute-restriction.md) | every registration, with forbidden names removed from `propertyNames` and `relationshipNames`. A list left empty is removed. A `RegistrationInfo` left naming no attribute is removed. A registration left with no `RegistrationInfo` is hidden. An `attrs` filter naming a forbidden attribute is refused. | name only allowed properties and relationships. A `RegistrationInfo` that names none registers every attribute, and is refused. |

A registration read by id that would be hidden gets the same `404` as a registration the broker does not hold. Libra writes both answers itself, so the body and headers match as well as the status. A different answer would tell the caller which registration ids exist outside what they may see.

A registration listing under any of the three restrictions carries no `NGSILD-Results-Count`, even when the request asks for one with `count=true`. The broker counts the hidden registrations too, so its count would tell the caller how many were hidden.

Such a listing is also paged over the registrations the caller may see, as a query under an [entity type restriction](entity-type-restriction.md#reads) is paged over its visible entities. A page the broker filled with a hidden registration would otherwise come back short. A page with more than 50 hidden registrations before its end, or that ends past the 1000th registration, is refused.

## What is refused outright

- **Context source subscriptions** (`/csourceSubscriptions`) are refused to type- and scope-restricted callers, because their notifications reach an endpoint Libra never sees.
- **Entity maps** (`/entityMaps`, `/temporal/entityMaps`) are refused under a type or scope restriction for the same reason.
- **An unrestricted holder** of the `registrations` family sees and changes every registration of the tenant, as with subscriptions. No record shows who created a registration, so ownership cannot be enforced. Allow the family with the same care as any administrative allow.

Subscriptions are a separate family. Their rules are in [writing policies](index.md#restrictions).
