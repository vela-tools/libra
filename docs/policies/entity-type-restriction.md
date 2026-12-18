# The entity type restriction

An entity type restriction says which entity types a caller may see and write. Like every name in a policy, the types are compiled to IRIs against the file's `context` declaration when the policy loads. A request's types are expanded against the context the request declares, so a caller cannot reach a forbidden type by spelling it through a context of their own.

```toml
[policy.access.entity-type]
allowed = ["Vehicle", "Device"]
type-on-write = "required"    # or "optional"; the default is "required"
```

## Reads

A type selection that the restriction covers only in part is narrowed to that part. This applies to the `type` parameter, to the selectors of a batch query and to a subscription's `entities`.

A disjunction keeps the sides that are allowed. When only `Vehicle` is allowed, `?type=Vehicle,Building` is forwarded as `type=Vehicle`, and `(Vehicle;Building)|Vehicle` is forwarded as `Vehicle`. A conjunction is refused as soon as either side is forbidden. `?type=Vehicle;Building` asks for entities that are both, and an entity of a forbidden type is not readable for also having an allowed one, so with only `Vehicle` allowed that request is a `403`. A selection left with nothing is a `403` that names the first forbidden type.

In a batch body, a selector narrowed to nothing is dropped and the others are kept. The selectors are a disjunction (NGSI-LD 5.2.33). A body whose every selector is dropped is a `403`.

A read by identifier names no type, so it is judged by the entity the broker holds. Libra fetches the entity with a pre-flight request. An entity of a forbidden type gets the same `404` as an absent identifier, so a restricted caller cannot discover which identifiers exist or what they are.

Each entity of a query answer is judged as a read of it by identifier would be. A type selection matches an entity when any one of its types matches (NGSI-LD 4.17), so `type=Vehicle` also brings back an entity typed both `Vehicle` and `Building`, and that entity is withheld from the answer. This holds for collection, batch and temporal queries alike.

Such an answer carries no `NGSILD-Results-Count`, even when the request asks for one with `count=true`. The broker counts every entity it matched, on every page, so its count would tell the caller how many entities were withheld. Libra does not count them all again, so the header is removed. A `HEAD` loses it too, and `limit=0&count=true` answers an empty list with no count.

Such an answer is also paged over the entities the caller may see, rather than over every entity the broker matched. A page the broker filled with an entity Libra withholds would come back short or empty, or with a link to a next page, and which of those happened would tell the caller whether the withheld entity matched the query. So Libra reads the broker's results from the first, in pages of 100, up to 50 results past the end of the page asked for, and answers with the visible entities of that page. How much it reads depends on `offset` and `limit` alone, never on how many entities are withheld, so an answer takes the same broker requests either way. It writes the `Link` headers to the previous and next pages itself and removes the broker's. A request that names no `limit` gets pages of 20. Three requests are refused:

- A page with more than 50 withheld entities before its end is refused with `403`, because answering would mean a short page. The refusal says that many entities matching the query were withheld, which one hidden entity cannot cause.
- A page that ends past the 1000th entity is refused with `400`, because each page is read from the first result and a deeper one costs more broker requests.
- `join=flat` on a query is refused with `403`, because a flat answer lists what withheld entities link to, as [linked entity retrieval](linked-entity-retrieval.md#what-is-refused) describes. `join=inline` is paged.

The pre-flight carries the request's tenant and none of its `@context`, whether the request sent that context inline or in a `Link` header. The broker therefore answers under the core context alone, and Libra reads the stored type under that same context. The context a request carries decides what the request's own names mean. It never changes which type a stored entity is taken to have. A type outside the default vocabulary comes back as its full IRI, which reads the same under every context, so an allowed entity stays allowed whichever context the caller uses. A registration that an update or a delete addresses is fetched and read the same way.

`GET /types/{type}` naming a forbidden type is refused, and `/types` lists only the allowed types.

An attribute is listed only when an allowed type holds it. An attribute that only forbidden types have says what those types carry, so it is left out of `/attributes` and its detailed form, and `GET /attributes/{attr}` answers it with the same `404` as an attribute the broker does not know. An attribute the broker lists with no types, as it may for one known only from a registration, is treated the same way. The plain `/attributes` list names no types, so Libra first reads the detailed list in the request's tenant, under no context of the request's, and keeps each name that an allowed type holds. That costs one more request to the broker.

An attribute that an allowed type shares with a forbidden one is answered with only the allowed types in `typeNames`. Its `attributeCount` and `attributeTypes` are left out, because they count the forbidden type's instances too and the broker's answer cannot split them.

An entity can have more than one type, and the index lists its attributes under each of them. An entity typed both `Vehicle` and `Vault` is withheld from a caller allowed only `Vehicle`, yet its attributes appear under `Vehicle`, and the index cannot tell them apart from the attributes a plain `Vehicle` has. So for each attribute that an allowed type shares with a forbidden one, Libra asks the broker for entities of the allowed types that have the attribute, in the request's tenant and under no context of the request's. The attribute stays listed only when one of those entities is one the caller may read. Otherwise it is treated as an attribute only forbidden types have, in all three forms. The type index lists the same attributes under the allowed type, in the `attributeNames` of `/types?details=true` and the `attributeDetails` of `GET /types/{type}`. Libra reads the detailed attribute list beside those requests to tell which attributes a forbidden type shares, and checks each of those the same way, for the one type it is listed under. Libra reads up to 51 such entities per check. When none of them is readable, the attribute is left out even if a readable entity further on has it, so the limit can hide an attribute the caller may see and never lists one they may not. Each shared attribute costs one more request to the broker, and when the broker cannot answer one, the read fails with `502`. An attribute that only allowed types hold is listed without that request. The `entityCount` of `GET /types/{type}` is passed on as the broker gives it, so it also counts entities that are withheld for having a forbidden type as well. [Known limitations](../security/known-limitations.md) covers it.

## Writes

A create whose payload names a forbidden type is refused before the broker is reached. A batch create, upsert or update is judged entity by entity. An update, merge or delete by identifier is judged by the entity as it exists, through the same pre-flight as a read.

A type is read wherever JSON-LD reads one. `type` is the core context's name for the JSON-LD `@type` keyword. NGSI-LD clause 4.4 lets a request write `@type` itself, and a caller's context may alias the keyword under a name of its own, such as `"kind": "@type"`. The broker applies each of them as the entity's type, so Libra judges each the same way as `type`: in a create, in a batch, in a merge patch or an append, in the selectors of a batch query or a subscription, and in the `EntityInfo` of a registration. An object that names its type in two members, such as `type` beside `@type`, is refused with `400`. A JSON-LD 1.1 broker would merge the two, and a JSON-LD 1.0 broker would refuse them, so Libra cannot know which types would be applied.

`type-on-write` decides what a payload that names no `type` means. `required`, the default, refuses it. A write whose type nobody can name is a write the restriction cannot judge. `optional` forwards it and judges the payload by what it does carry. A replace (`PUT`) is judged by the entity as it exists, so it never needs `optional`.

## Purges

A purge, `DELETE /entities`, from a caller under a type restriction is refused with `403`, whatever it selects.

A purge deletes every entity its query string selects and answers with none of them, so nothing comes back that could be judged. Its `type` selection cannot hold it inside the restriction either. A type selection matches an entity when any one of the entity's types matches, so even `type=Vehicle` deletes an entity typed both `Vehicle` and `Building`, which a delete by identifier refuses. No selection can ask for only the entities whose every type is allowed.

To delete several entities, send a batch delete (`POST /entityOperations/delete`). It names each entity, and each is judged by the types the broker holds it under, as a delete by identifier is. A purge from a caller whose decision carries no restriction is forwarded unchanged.

## What is unchanged

An `entity-types` *condition* is a different thing from this restriction. It still compares the whole selection. An allow whose condition says `entity-types = ["Vehicle"]` does not cover `?type=Vehicle,Building`, while the restriction narrows it. The condition decides whether the policy matches at all. The restriction decides what an allowed request reaches.

## Worked example

```toml
[policy.access.entity-type]
allowed = ["Vehicle"]
```

| Request | Answer |
| --- | --- |
| `GET /entities?type=Vehicle` | forwarded unchanged |
| `GET /entities?type=Vehicle,Building` | forwarded as `type=Vehicle` |
| `GET /entities?type=Vehicle&count=true` | forwarded unchanged; an entity also typed `Building` is withheld, and the answer carries no `NGSILD-Results-Count` |
| `GET /entities?type=Vehicle&limit=10&offset=10` | answered with the 11th to 20th entity the caller may see, read from the broker's first 100 results, with Libra's own links to the pages before and after |
| `GET /entities?type=Vehicle;Building` | `403`: the conjunction names a forbidden type |
| `GET /entities/urn:example:Building:1` | `404`, same body as a nonexistent identifier, whether or not the broker holds it |
| `POST /entities` with `"type": "Building"` | `403` before the broker is reached |
| `PATCH /entities/urn:example:Vehicle:1` with `"@type": "Building"` | `403` before the broker is reached |
| `DELETE /entities?type=Vehicle` | `403`: a purge is refused under a type restriction |
| `GET /types/Building` | `403` |
| `GET /attributes`, where a `Building` has `floors` and a `Vehicle` has `speed` | lists `speed` and not `floors` |
| `GET /attributes/floors` | `404`, same body as an attribute the broker does not know |
| `GET /attributes/speed`, where a `Building` has `speed` too | `typeNames` of `["Vehicle"]`, without `attributeCount` or `attributeTypes` |
| `GET /attributes`, where only an entity typed both `Vehicle` and `Building` has `alarmCode` | does not list `alarmCode` |
| `GET /types/Vehicle`, where only an entity typed both `Vehicle` and `Building` has `alarmCode` | does not detail `alarmCode` |

Context source registrations are judged by the types they register rather than by the request's `type`. See [context source registrations](context-source-registrations.md).
