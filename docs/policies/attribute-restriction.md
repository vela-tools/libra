# The attribute restriction

An attribute restriction says which attributes of an entity a caller may see and name. With it, "you may read vehicles" becomes "you may read vehicles, but not where they are".

```toml
[policy.access.attribute]
action = "omit"        # or "pick"
attributes = ["location", "observedAt"]
```

`pick` allows only the listed attributes. `omit` allows everything else. Both forms name attributes as terms. Like every name in a policy, they are compiled to IRIs against the file's `context` declaration.

There is **no implicit exemption list**. `location`, `createdAt`, `modifiedAt` and the rest are ordinary attributes, and a policy that names one means it. Only `id`, `type` and `@context` are exempt. They say what a document is, rather than holding data in it.

## An omitted name is hidden under every IRI it has

The releases of the NGSI-LD core context don't agree on every name. Release 1.0 has `title` at `https://uri.etsi.org/ngsi-ld/title`, and release 1.9 at `http://purl.org/dc/terms/title`. Release 1.0 defines `name`, and release 1.9 leaves it to the default vocabulary. The Smart Data Models context still gives both the IRIs of release 1.0. A broker may store an attribute, or name it in an answer, under the IRI of either release, whichever one the policy was written against. [Broker parity](../reference/jsonld-broker-parity.md) lists what each broker does.

So an `omit` of `title` hides all of them, whether the policy writes the term or one of the IRIs. The same goes for every name of the core context and of the default vocabulary: `https://uri.etsi.org/ngsi-ld/name` and `https://uri.etsi.org/ngsi-ld/default-context/name` are one attribute to an `omit`. Reads, filters, writes and the `notification.omit` of a subscription all follow.

An attribute of a data model has one IRI, and only that one is hidden. If your entities are written with a data model's context, declare that context in the policy file, or write the IRI.

A `pick` isn't widened this way. It allows the IRI each of its names stands for, so an attribute stored under another release's IRI can be missing from the answer. To allow it as well, list that IRI beside the name.

## Both halves are enforced

The request is narrowed where it can be, and the response is filtered regardless. A broker may ignore `attrs`, which is only a hint. "Everything except these" cannot be written as a request selector at all, so trusting the narrowing alone would leave the enforcement to the broker.

A read of `urn:example:Vehicle:1` under an `omit` of `location`:

- The `attrs` parameter, when the caller sent one, keeps the names the policy allows and is forwarded narrowed.
- The response body has `location` removed from every entity, at every level, whatever the broker did with the narrowing.

## A sub-attribute is an attribute

NGSI-LD lets an attribute carry Properties and Relationships of its own, and those can carry more. Each of them is an attribute, and the restriction judges it by its name, as it judges the attributes of the entity. Under an `omit` of `location`, a `location` inside `speed` is removed along with every other `location`. Under a `pick`, a sub-attribute the list does not name is removed from the attribute that carries it.

The members NGSI-LD defines for an attribute are not sub-attributes. They describe the attribute and stay with it: its value, its `type`, `datasetId`, `instanceId`, `observedAt`, `unitCode`, `valueType`, `objectType`, `lang`, `createdAt`, `modifiedAt`, `deletedAt` and `expiresAt`. In a temporal answer that gives an attribute's values as a series, the series is its values too: `values`, `objects` and the other series of the simplified temporal representation, and one per aggregation method in an aggregated answer.

A value is data, not attributes. No key inside a value is removed, even one that shares a name with a restricted attribute. The concise and simplified representations write an attribute without sub-attributes as its bare value. So an object under an attribute's name is read as the attribute's value, unless it holds a value member such as `value` or `object`, or carries an attribute type such as `Property`.

## Filtering on a forbidden attribute is refused

A request that *filters* on a forbidden attribute is refused with `403`, wherever the filter is written. Filtering by an attribute you cannot see still reveals its values, through which entities come back. Ask `q=location=="Downtown"`, and the set of entities returned is a reading of `location` for every vehicle in the fleet.

Every channel that filters counts:

- `q`, including the operator-free existence form `q=location`, which a parser that only recognises a name beside an operator would miss.
- A sub-attribute path in `q`. `q=speed.location!=null` reads the `location` inside `speed`, so it needs both `speed` and `location`. A member that describes an attribute, as in `q=speed.observedAt>2026-01-01T00:00:00Z`, needs only `speed`.
- `geoproperty`, and a geospatial query that names none. `location` is then the default that the query is about.
- `orderBy` naming a forbidden attribute. The order of the answer discloses the values it ranked by.
- The same selectors written in a `POST /entityOperations/query` body. The specification provides that body for queries too long for a URL.

A linked-entity path in `q` (NGSI-LD 4.9), such as `q=isParked{name}=="Downtown"`, is checked in full. The Relationship it follows, every Relationship it follows further, and the attribute the final path starts at must each be allowed. So `q=isParked{Garage,Building:owner{name}}=="x"` needs `isParked`, `owner` and `name`. The `Garage,Building:` prefix names entity types, not attributes, and is not checked. Clause 4.9 requires at least two types in that prefix, so `Building:owner` is a compact IRI naming one attribute.

## A projection is narrowed, not refused

A *filter* asks a question about hidden data, while a *projection* only asks to see less of it. So a projection is narrowed to what the policy allows rather than refused:

- `attrs` and `pick` keep the allowed names, in the query string and in a `Query` body alike.
- A body projection written as an array is narrowed element by element. An element left with no name is dropped.
- A projection left with nothing at all is refused with `403`.
- `omit` is left as written, since it can only remove more.

A narrowed body is re-serialised and forwarded with a `Content-Length` that matches it.

## Every representation is filtered

Under `application/geo+json`, an entity is a GeoJSON Feature. The geoproperty appears twice: inside `properties`, and projected to a top-level `geometry`. Removing it from one place and not the other would hide the name and publish the value. Both go, and the `geometry` is kept only when `location` is allowed.

A broker may label a GeoJSON answer as plain JSON, as Stellio does. So under any restriction that filters an answer, Libra weighs the label against what the request's `Accept` header asked for:

- When the header prefers `application/geo+json` to both `application/json` and `application/ld+json`, an answer with another label is read as GeoJSON if it holds exactly what NGSI-LD gives a Feature or a FeatureCollection. Any other answer is refused with `502`.
- When the header names `application/geo+json` without preferring it, as in `application/geo+json, application/json`, the broker may answer in either form. A plain answer is filtered as one. An answer that could be GeoJSON under another label is refused with `502`.
- When the header does not ask for GeoJSON, the label decides.

The answer keeps the label the broker gave it. To read GeoJSON through a broker that mislabels it, send `Accept: application/geo+json` alone.

The same holds for a linked entity in a join answer. Its attributes are filtered as any entity's are. See [linked entity retrieval](linked-entity-retrieval.md) for what a join does under a restriction.

## A subscription is narrowed, and notified in the simplified representation

A subscription's notifications go from the broker straight to the subscriber's endpoint. They never pass back through Libra, so no answer filter reaches them. The subscription is narrowed when it is created instead:

- Under an `omit`, the hidden attributes are added to `notification.omit`, each under every name the request's context has for it, and a `notification.pick` keeps only the allowed names.
- Under a `pick`, `notification.pick` is set to the allowed attributes, or to the allowed part of what the subscriber asked for.
- A subscription that filters on a hidden attribute, in `q`, `watchedAttributes` or `geoQ`, is refused with `403`, as a query is.
- A subscription that names a `jsonldContext` is refused with `403`.

A hidden attribute is omitted under several names because brokers read `notification.omit` differently. Some expand each name and compare IRIs. Stellio compares the text with the names the attributes have in the notification, and those depend on the context the entity was written with as well as on the subscriber's. So Libra lists the short name, every other term the context defines for the attribute, and the IRI, in full and shortened by a prefix.

At least one of the names has to be a short one: a letter followed by letters, digits or `_`. NGSI-LD's projection language can write nothing else, so a broker may ignore an IRI there. When the request's context gives a hidden attribute no short name, the subscription is refused with `400`. It is also refused with `400` when the context has more than 64 names for one. The subscriber can fix the first by sending a context that defines the attribute. If a policy hides an attribute of a data model, its subscribers have to send that data model's context.

`jsonldContext` tells the broker to write the notifications under another context than the request's. The broker fetches that context itself, Libra never reads it, and it can give a hidden attribute any name, even the name of an allowed one. No projection holds against that, under an `omit` or a `pick`.

A subscription keeps the projection it was created with. After a policy starts to hide another attribute, have the subscriptions of its callers deleted and created again.

That projection reaches only the entity's own attributes. NGSI-LD gives it no way to name a sub-attribute, so a normalized or concise notification would still deliver a `location` inside `speed`. The simplified representation writes each attribute as its bare value, without sub-attributes. A subscription is therefore accepted only when its `notification.format` is `simplified` or `keyValues`. Any other format is refused with `403`, and so is a subscription that names none, because its notifications would be normalized. An accepted subscription is forwarded with `"format": "keyValues"`. That is the spelling every broker reads, and a broker that doesn't know `simplified` may store it and notify in the normalized representation.

A second spelling of `format`, such as `ngsi-ld:format`, never reaches the broker beside the one Libra judged: a member written under another name than its NGSI-LD term is refused with `400` in every body, see [broker parity](../reference/jsonld-broker-parity.md#a-member-has-every-name-its-iri-has). A subscription body that is not one JSON object, such as an array holding the subscription, is refused with `400` too.

The subscriber receives values only, without `observedAt`, `unitCode` or the other members that describe an attribute. A subscription that needs them has to be created by a caller without an attribute restriction. Linked entity retrieval in a notification is refused, see [linked entity retrieval](linked-entity-retrieval.md).

## A write naming a forbidden attribute is refused

A create, update or merge whose payload names a forbidden attribute is refused with `403`.

A write that destroys whole entities is refused with `403` under either action, because each entity holds attributes the caller cannot see. That covers a delete or a replace by identifier, a delete of an entity's temporal evolution, a batch delete, a batch upsert that replaces, and a purge (`DELETE /entities`). A purge is refused whatever its `keep` or `drop` list says. `keep` deletes every attribute it does not list and `drop` the ones it lists, so under either action one of them reaches the attributes the restriction keeps from the caller.

## Worked example

```toml
[policy.access.attribute]
action = "omit"
attributes = ["location"]
```

| Request | Answer |
| --- | --- |
| `GET /entities?type=Vehicle&attrs=speed` | forwarded as asked; the answer has no `location` in it either way |
| `GET /entities?type=Vehicle&q=location=="Downtown"` | `403`: the filter reads a hidden attribute |
| `GET /entities?type=Vehicle&q=speed>50` | forwarded; entities whose `location` is anywhere come back, without their `location` |
| `GET /entities/urn:example:Vehicle:1` whose `speed` carries a `location` of its own | forwarded; `speed` comes back without its `location` |
| `GET /entities?type=Vehicle&q=speed.location!=null` | `403`: the filter reads a hidden sub-attribute |
| `POST /entityOperations/query` with a `geoQ` that names no `geoproperty` | `403`: the query is about the default, `location` |
| `POST /subscriptions` naming no `notification.format` | `403`: a normalized notification would deliver the `location` inside `speed` |
| `POST /subscriptions` with `"format": "simplified"` | forwarded with `"format": "keyValues"` and every name of `location` added to `notification.omit` |
| `POST /subscriptions` with `"format": "simplified"` and a `jsonldContext` | `403`: the notifications would be written under a context Libra has not read |
| `POST /subscriptions` with `"format": "keyValues"` and `"ngsi-ld:format": "normalized"` | `400`: a broker reading the body as JSON-LD would take both formats |
| `PATCH` with a `location` member | `403` |
| `DELETE /entities?type=Vehicle&keep=speed` | `403`: a purge deletes what the caller cannot see |
