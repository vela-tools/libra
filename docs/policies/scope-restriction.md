# The scope restriction

A scope restriction says which NGSI-LD hierarchical scopes a caller may see and write. Scope patterns use MQTT-style wildcards. `#` covers the remaining levels and may only be last. `+` covers exactly one level. Patterns are compared as patterns. They are never resolved through a JSON-LD context, because a scope is a label the deployment agrees on, not a term with an IRI.

```toml
[policy.access.scope]
allowed = ["/Madrid/Gardens/#", "/Madrid/Parks/#"]
scope-on-write = "required"   # or "optional"; the default is "required"
```

`/Madrid/#` matches `/Madrid/A` and `/Madrid/A/B`. It does not match `/Berlin/A`. `/Madrid/+` matches `/Madrid/A` and not `/Madrid/A/B`.

## Scope syntax

A scope is an absolute path of levels, such as `/Madrid/Gardens/ParqueNorte`. A level is written in characters that Unicode classes as alphabetic or numeric, and in `_` and `-`. Some combining marks are neither, such as the accent of a decomposed `á` or the Devanagari virama, so a level that needs one is refused. Write an accented letter precomposed. A level may also be `+`, or `#` as the last level. The same rule holds for a pattern in a policy, for a scope in a `scopeQ` filter, and for a scope that an entity or a registration carries. NGSI-LD (ETSI GS CIM 009 v1.9.1, clauses 4.18 and 4.19) starts a level with a letter and has no `-`. Libra accepts both because deployments use them. Any other character in a level is refused. A policy that holds one does not load, and a request that carries one is a `400`. Some of these characters are `scopeQ` operators, and the others are outside the syntax NGSI-LD defines for a scope.

A scope must start with `/`. NGSI-LD lets the scope of an entity leave it out, and Libra does not, so that a scope reads the same in a payload, in a policy and in a filter. A write payload that names a scope without it is a `400`. So is the value `urn:ngsi-ld:null`, which NGSI-LD uses to delete an entity's scopes. A scope the broker already holds is judged by the same syntax, and one outside it is covered by no pattern. An entity or registration whose only scopes are of that kind is answered as an absent identifier is. Such a scope is removed from every answer. A write needs every scope the entity carries to be allowed, so an entity that carries such a scope can be read through its allowed scopes but not written.

A `scopeQ` filter combines scopes. `|` and `,` are both or, as the specification defines them. `;` is and, and a conjunction is always written in parentheses, such as `(/Madrid/A;/Madrid/B)`. A filter is a list of alternatives joined by or, and each alternative is one scope or one conjunction. Parentheses do not nest, and a conjunction holds scopes only, so `/Madrid/A;/Madrid/B`, `(/Madrid/A|/Madrid/B)` and `((/Madrid/A))` are each a `400`. NGSI-LD (clause 4.19) puts a trailing `#` only on a scope that stands alone. Libra also accepts one inside a conjunction. A filter names at most 128 scopes. Libra judges every scope of a filter on its own, so it reads `/Madrid/A,/Berlin/#` as two scopes, just as the broker does. A disjunction that Libra forwards is always written with `|`, and its conjunctions come after its single scopes, so `(/Madrid/A;/Madrid/B)|/Madrid/C` is forwarded as `/Madrid/C|(/Madrid/A;/Madrid/B)`. A filter must not contain whitespace.

Scorpio 6.0.1 answers `500` to a filter with more than one conjunction, such as `(/Madrid/A;/Madrid/B)|(/Madrid/A;/Madrid/C)`, with or without Libra in front of it. It reads them only without parentheses, which NGSI-LD does not allow and Libra refuses. Behind Scorpio, send one query for each conjunction. A conjunction can also become several when Libra narrows it, as [Reads](#reads) describes. Name scopes the restriction covers whole to avoid that.

## One entity, several scopes

An entity can carry several scopes, so the relation between an entity and a caller is many-to-many. Reads and writes take opposite sides of it:

- **A read matches if any one of the entity's scopes is allowed.** This holds for a collection query narrowed with `scopeQ`, for a batch query and for a read by id alike, so a caller cannot list an entity they cannot fetch, or fetch one they cannot list.
- **A write requires every scope the entity carries to be allowed.** A caller who can see an entity through one scope must not be able to alter or delete it for the holders of another. A write payload may name only allowed scopes.

Reads are the lenient side. Writes are the strict side. [Multi-scope semantics](../reference/multi-scope-semantics.md) records why reads use the any rule, what the all rule would cost, and what changes if scopes mean classification labels rather than sharing tags.

## Reads

- **Collection and batch query.** A `scopeQ` that the restriction covers only in part is narrowed to that part. This applies in the query string, in a batch query body and in a subscription alike. A disjunction keeps the sides the restriction reaches. Under `/Madrid/#`, the filter `/Madrid/#|/Berlin/#` is forwarded as `/Madrid/#`. A conjunction is refused as soon as one of its scopes lies outside the restriction. An entity in a disallowed scope is not readable for also being in an allowed one. So `(/Madrid/#;/Berlin/#)` is a `403`. A scope of a conjunction that the restriction covers only in part is narrowed as well, and the conjunction is repeated once for each allowed scope it narrows to. Under `/Madrid/A/#` and `/Madrid/B/#`, the filter `(/Madrid/#;/Madrid/A/X)` is forwarded as `(/Madrid/A/#;/Madrid/A/X)|(/Madrid/B/#;/Madrid/A/X)`. A conjunction that would be repeated more than 64 times is a `400`. A filter left with nothing is a `403` that names the first scope the restriction does not reach.
- **Read by id.** No NGSI-LD scope filter exists for a read by id, so Libra fetches the entity and checks its scopes itself. An entity that carries no scope is not readable under a scope restriction, just as a `scopeQ`-filtered collection query would not return it. An entity that would be withheld gets the same `404` as an absent identifier.
- **Each entity of a query answer is judged** as a read of it by id would be. An entity with no allowed scope, or with no `scope` member at all, is withheld from the answer. A broker that honours `scopeQ` returns no such entity, so this withholds nothing from it. The check keeps a broker that ignored `scopeQ` from leaking. The linked entities of a join answer are judged the same way.
- **A query answer carries no `NGSILD-Results-Count`**, even when the request asks for one with `count=true`. A broker that ignored `scopeQ`, or matched more than it says, counts the entities Libra withholds as well. Libra does not count them all again, so the header is removed whatever the broker. A `HEAD` loses it too.
- **A query answer is paged over the entities the caller may see**, as under an [entity type restriction](entity-type-restriction.md#reads), whatever the broker. Such a broker would otherwise fill a page with an entity Libra withholds, and the page would come back short. A page with more than 50 withheld entities before its end, or that ends past the 1000th entity, is refused. `join=flat` on a query is refused too, as [linked entity retrieval](linked-entity-retrieval.md#what-is-refused) describes.
- **The answer's `scope` member is reduced** to the allowed scopes on every read. The bare string, array, normalized `Property` and temporal instance forms are all handled. In a GeoJSON response, the member is read from `properties`. The reduction applies to an entity's own `scope` member and no deeper.
- **A projection may not remove `scope`.** A `pick` that leaves it out, or an `omit` that lists it, is a `400`. Every entity of the answer would then arrive without the member it is judged by, and would be withheld. `attrs` selects attributes and never removes `scope`.

While a scope restriction is in force, the outbound request carries no `Accept-Encoding`. A compressed body cannot be rewritten, and returning it untouched would be the leak this prevents. A success response that is encoded, over the body limit, not JSON or not parseable is refused.

## Writes

`scope-on-write` decides what a payload that names no scope means. `required`, the default, refuses it. `optional` allows a write that leaves the scope unnamed. A payload that names scopes may name only allowed ones. An update, attribute write or delete of an existing entity requires every scope the entity carries to be allowed. That is judged through a pre-flight of the entity as it exists.

## Purges

A purge, `DELETE /entities`, from a caller under a scope restriction is refused with `403`, whatever it selects.

A purge deletes every entity its query string selects and answers with none of them, so nothing comes back that could be judged. Its `scopeQ` cannot hold it inside the restriction either. A `scopeQ` matches an entity when any one of the entity's scopes matches, so even `scopeQ=/Madrid/A` deletes an entity scoped `[/Madrid/A, /Secret/X]`, which a delete by identifier refuses. No `scopeQ` can ask for only the entities whose every scope is allowed.

To delete several entities, send a batch delete (`POST /entityOperations/delete`). It names each entity, and each is judged by every scope the broker holds it in, as a delete by identifier is. A purge from a caller whose decision carries no restriction is forwarded unchanged.

## Worked example

Under a restriction allowing `/Madrid/#`:

| Request | Answer |
| --- | --- |
| `GET /entities?scopeQ=/Madrid/Gardens/%23` | forwarded unchanged: the filter is inside the restriction |
| `GET /entities?scopeQ=/Madrid/Gardens/%23\|/Berlin/%23` | forwarded as `scopeQ=/Madrid/Gardens/%23` |
| `GET /entities?scopeQ=/Madrid/Gardens/%23,/Berlin/%23` | forwarded as `scopeQ=/Madrid/Gardens/%23`: `,` is or, as `\|` is |
| `POST /subscriptions` with `"scopeQ": "/Madrid/A,/#"` | forwarded with `"scopeQ": "/Madrid/A\|/Madrid/#"` |
| `GET /entities?scopeQ=/Madrid/A.B` | `400`: `.` is not a scope character |
| `GET /entities?scopeQ=(/Madrid/%23;/Berlin/%23)` | `403`: the conjunction names a disallowed scope |
| `GET /entities?scopeQ=/Madrid/A;/Madrid/B` | `400`: a conjunction is written in parentheses |
| `GET /entities/urn:example:Entity:1` where the entity is scoped `/Madrid/A` | answered unchanged |
| the same entity scoped `[/Madrid/A, /Secret/X]` | answered, with `scope` reduced to `/Madrid/A` |
| the same entity scoped `/Secret/X` | `404`, same body as a nonexistent identifier |
| `PATCH` of an entity scoped `[/Madrid/A, /Secret/X]` | `403`: a write needs every scope |
| `DELETE /entities?type=Vehicle&scopeQ=/Madrid/A` | `403`: a purge is refused under a scope restriction |

Context source registrations are judged by the scopes they register. See [context source registrations](context-source-registrations.md).
