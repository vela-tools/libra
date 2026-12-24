# Changelog

## [1.0.0-beta.4](https://github.com/vela-tools/libra/compare/v1.0.0-beta.3...v1.0.0-beta.4) 🌿 - 2026-12-24

> [!WARNING]
> This is a pre-release for testing. Anything it adds or changes can still be revised before the stable release.

### Highlights

**This release closes three ways around a restriction, so upgrade if your policies restrict attributes or scopes.** A caller with a valid credential could read attributes you hide from them, and in one case change or delete them too. Whether you're affected depends on your broker and on the JSON-LD contexts your clients and entities use. Two of the fixes refuse requests that used to go through, so check the breaking changes against what your clients send.

**The leaks behind our Stellio warning are closed.** In beta.3 we told you not to rely on an attribute restriction in front of Stellio 2.40.0. A hidden attribute could still get out in a GeoJSON answer, in a notification, or on some entities because it was called `title` or `description`. This release fixes all of that, and the full integration suite now passes on Stellio as well as on Scorpio 6.0.1, Orion-LD 1.14.0 and Andromeda 1.1.1. You'll find the results in the attached `libra-broker-support-v1.0.0-beta.4.pdf`. See [Compatibility](https://github.com/vela-tools/libra/blob/v1.0.0-beta.4/docs/deployment.md#compatibility).

### Security

This release fixes three vulnerabilities. They affect 1.0.0-beta.1 to 1.0.0-beta.3, and each one needs a valid credential.

**An attribute stored under another core context release's IRI gets past an `omit` ([GHSA-3g7v-f7v2-9489](https://github.com/vela-tools/libra/security/advisories/GHSA-3g7v-f7v2-9489)). High.** Some names have a different IRI in different releases of the NGSI-LD core context. `name`, `title` and `description` are among them, and the Smart Data Models context still uses the oldest IRIs. Libra knew only one IRI for each name. So if you hid `title` and your broker held it under another one, a caller could read it and filter on it, and with write access they could set it to any value or delete it. 1.0.0-beta.1 and 1.0.0-beta.2 have this problem in front of all four tested brokers, for any entity written without a context. 1.0.0-beta.3 has it in front of Stellio and Orion-LD, and in front of Scorpio and Andromeda if your policy doesn't declare the context your entities are written with. An `omit` now hides a name under every IRI a release gives it, and you don't have to change your policies. A `pick` was never affected. See [The attribute restriction](https://github.com/vela-tools/libra/blob/v1.0.0-beta.4/docs/policies/attribute-restriction.md#an-omitted-name-is-hidden-under-every-iri-it-has).

**Notifications deliver a restricted attribute under another name ([GHSA-r3cc-gqrq-3w82](https://github.com/vela-tools/libra/security/advisories/GHSA-r3cc-gqrq-3w82)). Moderate.** Notifications go straight from the broker to the subscriber, so Libra can't filter them. It writes the attributes you hide into the subscription's `notification.omit`, and the broker leaves them out. Stellio does that by comparing the list as text with the names in the notification, and Libra often wrote a name that never appears there. If you hid `brand`, for example, a caller who could create subscriptions still got its value every time. `location` and `description` leaked too when the entity or the subscription used the Smart Data Models context. In front of Stellio and Scorpio, a caller could also give the subscription a `jsonldContext` of their own, which got past a `pick` as well as an `omit`. Libra now writes every name the attribute can have, and it refuses a `jsonldContext` under an attribute restriction. Andromeda 1.1.1 and Orion-LD 1.14.0 aren't affected. See [A subscription is narrowed](https://github.com/vela-tools/libra/blob/v1.0.0-beta.4/docs/policies/attribute-restriction.md#a-subscription-is-narrowed-and-notified-in-the-simplified-representation).

**A GeoJSON answer labelled as plain JSON discloses what a restriction hides ([GHSA-66mw-85rm-hqmp](https://github.com/vela-tools/libra/security/advisories/GHSA-66mw-85rm-hqmp)). Moderate.** Stellio labels its GeoJSON answers `application/json`, and Libra believed the label. It looked for hidden attributes where a plain entity keeps them, found none and passed the answer on. A caller under an `omit` could read every hidden attribute in full. They got a hidden `location` twice, because GeoJSON repeats it as the Feature's geometry. Under a scope restriction, reading one entity as GeoJSON also named its scopes outside the allowed ones. Libra now looks at what the request asked for and at the answer itself, as well as at the label. Scorpio, Orion-LD and Andromeda label GeoJSON correctly, so they were never affected. See [Every representation is filtered](https://github.com/vela-tools/libra/blob/v1.0.0-beta.4/docs/policies/attribute-restriction.md#every-representation-is-filtered).

**Upgrading doesn't undo what was created before it.** The subscriptions on your broker keep the projection they were created with, so they can still deliver a hidden attribute. Delete the ones that callers under an attribute restriction created before you upgraded. Their owners can create them again through Libra. If callers under an `omit` can write entities, check the values of hidden attributes such as `name`, `title` and `description` too, because someone may have changed them.

### Breaking changes

- **Under an attribute restriction, a subscription can't name a `jsonldContext`.** It gets `403`. The broker fetches that context itself, so Libra never sees it, and it could give a hidden attribute any name. Send the context with the request instead, and the broker uses that one for the notifications.
- **Under an `omit`, a subscription has to come with a context that has a short name for every hidden attribute.** Without one, it gets `400`. Attributes in the core context or the default vocabulary already have a short name, unless the subscriber's context gives that name another meaning. If your policy hides an attribute of a data model, its subscribers need to send that data model's context. A context with more than 64 names for one hidden attribute gets `400` too. See [The attribute restriction](https://github.com/vela-tools/libra/blob/v1.0.0-beta.4/docs/policies/attribute-restriction.md#a-subscription-is-narrowed-and-notified-in-the-simplified-representation).
- **In front of a broker that mislabels GeoJSON, a restricted caller can get `502` for a mixed `Accept` header.** Asked for `application/geo+json, application/json`, Stellio answers in GeoJSON and labels it plain JSON, so Libra can't be sure which of the two it got. To get GeoJSON, send `Accept: application/geo+json` alone.
- **An `omit` of one IRI hides the attribute's other core IRIs as well.** A policy that names `https://uri.etsi.org/ngsi-ld/title`, to hide the title only on entities written under release 1.0 of the core context, now hides it on every entity. If you listed several IRIs as a workaround, you can leave them in.

### Changes

#### 🔒 Security

- omit by every core context IRI
- omit by every name in notifications
- read mislabelled GeoJSON as GeoJSON

<details>
<summary>Internal changes (2)</summary>

#### 📚 Documentation

- name the beta.4 image

#### 🧹 Chores

- update dependencies

</details>

## [1.0.0-beta.3](https://github.com/vela-tools/libra/compare/v1.0.0-beta.2...v1.0.0-beta.3) 🌿 - 2026-12-22

> [!WARNING]
> This is a pre-release for testing. Anything it adds or changes can still be revised before the stable release.

### Highlights

**This release closes twelve security gaps, so upgrade before you read the rest.** In ten of them, a caller with a valid credential could get past a policy. In another, one request could take Libra down. The last fix hardens Libra in front of brokers that read a `Link` header differently. Several of the fixes refuse requests that used to go through, so check the breaking changes against what your clients send.

**Libra is now tested against four brokers.** Until now the integration suite ran against Scorpio alone. It now runs against Scorpio 6.0.1, Stellio 2.40.0, Orion-LD 1.14.0 and Andromeda 1.1.1 on every change, and each release attaches the results as a PDF, `libra-broker-support-v1.0.0-beta.3.pdf`. The report says what works through each broker, what Libra makes up for and what the broker lacks. Read it before you choose restrictions for your broker. Orion-LD keeps no scopes, for example, so a scope restriction in front of it lets nothing through. Stellio 2.40.0 can still disclose an omitted attribute, so don't rely on an attribute restriction in front of it yet. See [Compatibility](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/deployment.md#compatibility).

**Libra now reads the core context of NGSI-LD v1.9.1.** Earlier releases carried release 1.0 of the core context, which gives `description` and `title` other IRIs than the ones today's brokers store them under. Libra now embeds the version it implements. A request that names an earlier release, or the unversioned address most clients use, is read under v1.9.1 as well, which is what Scorpio and Andromeda do. Contexts that repeat the old definitions, such as the Smart Data Models context, still work.

**HTTP/2 clients can reach an HTTP/1.1 broker.** Libra passed the client's protocol version on to the broker connection, so every request that arrived over HTTP/2 failed with `502` when the broker spoke only HTTP/1.1. Libra now uses the version of its own connection to the broker.

**You can verify every file attached to a release.** The SBOMs, the VEX document and the broker support report each have a build provenance attestation, as the image already did. [The image](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/deployment.md#the-image) has the command that checks one.

### Security

This release fixes eleven vulnerabilities and hardens Libra against a twelfth problem. Every one needs a valid credential. @marek-mraz reported all of them except GHSA-5jr2-qv95-h354, which we found while working on the others. Thank you.

**A query string allowed by a `queries` condition also admits other requests ([GHSA-wj34-fgrm-g8fp](https://github.com/vela-tools/libra/security/advisories/GHSA-wj34-fgrm-g8fp)). High.** A `queries` condition lets you allow one exact query, such as `?type=Vehicle`. Libra compared it with the query string of every request, even one that selects nothing by its query string. So a caller could add `?type=Vehicle` to a read of any entity by id, or to a batch request, and the allow applied. Where the allow covered writes, they could change and delete those entities too. You're affected if an allow names `queries` without a restriction that checks the entities themselves, and your broker ignores the extra parameter. Scorpio 6.0.1 does everywhere we tried, and Stellio 2.40.0 does on a read and a delete by id. The condition now applies only to a read of `/entities` or `/temporal/entities`.

**A deeply nested `scopeQ` takes Libra down ([GHSA-mxpw-g3j9-h94q](https://github.com/vela-tools/libra/security/advisories/GHSA-mxpw-g3j9-h94q)). High.** One request with thousands of nested brackets, or a very long list of scopes, overflowed the stack and aborted the process. Every tenant lost service, and a new process couldn't start for about half a minute, until the old one's lease on the key store ran out. Any caller under a scope restriction could send it, whatever the broker. Libra now reads the filter without recursion and limits it to 128 scopes.

**The results count and the pages of an answer disclose values of entities a restriction withholds ([GHSA-j9qf-82cg-3x8q](https://github.com/vela-tools/libra/security/advisories/GHSA-j9qf-82cg-3x8q)). High.** When a type or scope restriction withheld entities from a query answer, the broker had still matched and counted them. The count reached the caller, and a page came back short, empty or with a link to a next page because of entities they weren't allowed to see. With a `q` on those entities' attributes, a caller allowed only `Vehicle` could work out the `pin` of an entity typed both `Vehicle` and `Vault`, one comparison at a time. A flat join gave the same answer another way, and registration listings leaked like this under a type, scope or attribute restriction. Libra now removes the count, builds these pages itself from the results the caller may see, and refuses a flat join on a query under a type or scope restriction.

**Sub-attributes disclose values an attribute restriction hides ([GHSA-27fv-vrvp-r2rg](https://github.com/vela-tools/libra/security/advisories/GHSA-27fv-vrvp-r2rg)). High.** NGSI-LD lets an attribute carry attributes of its own, such as the `location` a `speed` reading was taken at. Libra removed a hidden attribute only from an entity's own attributes, so an omit of `location` still returned the `location` inside `speed`, and a pick returned every sub-attribute of the attributes it named. A filter such as `q=speed.location` wasn't refused either, and the notifications of a subscription created under the restriction carried the same sub-attributes. You're affected if you use an attribute restriction and your entities have sub-attributes. Libra now filters sub-attributes at every level, refuses a `q` path into a hidden one, and accepts a subscription under an attribute restriction only for simplified notifications.

**Sub-attributes disclose values dated outside a time restriction's window ([GHSA-f7xj-mhpx-m52j](https://github.com/vela-tools/libra/security/advisories/GHSA-f7xj-mhpx-m52j)). High.** A sub-attribute has its own `observedAt`, and Libra never looked at it. So a `speed` observed an hour ago brought along an `accuracy` observed in 2020 to a caller held to the last 24 hours. You're affected if you use a time restriction that allows temporal reads, or one with `current-state = "values-in-window"`, and your entities have sub-attributes. Libra now dates every sub-attribute at every level and removes the ones outside the window. See [The time restriction](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/time-restriction.md#temporal-reads).

**A field written under another JSON-LD name gets past a restriction ([GHSA-5jr2-qv95-h354](https://github.com/vela-tools/libra/security/advisories/GHSA-5jr2-qv95-h354)). High.** To a broker, `scope`, `ngsi-ld:scope`, the full IRI and a term your own context maps onto it are all one field, and it keeps the values of all of them. Libra read only the plain name. A body with an allowed scope under `scope` and a forbidden one under `ngsi-ld:scope` passed a scope restriction, and Scorpio stored both. The same worked for the entity types of a subscription, a `q` on a hidden attribute and the scope of a registration. Libra now refuses a body that writes a field NGSI-LD defines under any name but its own.

**An `@type` keyword or a context alias gives an entity a type a restriction forbids ([GHSA-p5jg-w7r6-928p](https://github.com/vela-tools/libra/security/advisories/GHSA-p5jg-w7r6-928p)). High.** NGSI-LD lets a request write `@type` in place of `type`, and a context can give it any other name. Libra looked only at `type`. A caller allowed to write only Vehicles could create a `Vault`, or add the type `Vault` to a Vehicle they were allowed to write. Any deployment with an entity type restriction on writes is affected, whatever the broker. Libra now reads the type from whichever member the request's context makes `@type`, in entity writes, subscriptions, batch queries and registrations.

**A temporal batch query returns readings an aggregation restriction hides ([GHSA-x89h-vm5h-65f6](https://github.com/vela-tools/libra/security/advisories/GHSA-x89h-vm5h-65f6)). Moderate.** Under `unaggregated = "disallowed"`, a caller should see trends and never the readings behind them. Libra decided from the query string whether a batch query asked for aggregates, while Scorpio 6.0.1 decides from the body. A caller could ask for aggregates in the query string and get every raw reading the broker held. You're affected if you use that setting in front of Scorpio, or another broker that ignores `options` on a batch query. Libra now refuses temporal batch queries under it.

**HEAD requests, 404 bodies and broker warnings disclose what a restriction hides ([GHSA-fcfv-364j-95j3](https://github.com/vela-tools/libra/security/advisories/GHSA-fcfv-364j-95j3)). Moderate.** A registration your restriction hides is answered `404`, as if it didn't exist, but a caller could still tell it apart from one that really doesn't. A `HEAD` on it got `200`, and the body of its `404` differed from the broker's own. When a registered source failed, the `NGSILD-Warning` header on an ordinary read could name the registration too. Under an attribute restriction that omits attributes, a `HEAD` on an entity gave away the length of what was omitted. Libra now answers a `HEAD` as the `GET` it stands for, gives a missing registration and a hidden one the same `404`, and passes the warning on only to callers who may read every registration.

**The attribute index discloses attributes of types an entity type restriction forbids ([GHSA-5pmw-9cp6-q6g2](https://github.com/vela-tools/libra/security/advisories/GHSA-5pmw-9cp6-q6g2)). Moderate.** Libra kept a restricted caller out of a forbidden type's entities, but `/attributes` still named the attributes only that type has, such as a `vaultCode` only your `Vault` entities carry. Attributes that an allowed type shares with a forbidden one kept the counts the forbidden type adds. You're affected if a policy with an entity type restriction covers `discovery`, which every policy that names no `resources` does. Libra now lists an attribute only when the caller may read an entity that can hold it. The `entityCount` of `GET /types/{type}` can still count withheld entities that also have a forbidden type, as [Known limitations](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/security/known-limitations.md) explains.

**A registration that names no attribute registers all of them ([GHSA-hxh9-g34c-97rj](https://github.com/vela-tools/libra/security/advisories/GHSA-hxh9-g34c-97rj)). Moderate.** Under an attribute restriction, Libra checked the attributes a context source registration named. One that names none covers every attribute, the hidden ones included, and it went through. The caller could point it at their own endpoint, see what others ask for and plant values of a hidden attribute in the answers they get. You're affected if callers under an attribute restriction may write registrations and your broker forwards queries to registered sources. Libra now refuses such a registration.

**A `Link` header that repeats `rel` is refused ([GHSA-3889-crmc-59fh](https://github.com/vela-tools/libra/security/advisories/GHSA-3889-crmc-59fh)). Low.** RFC 8288 says only the first `rel` of a link counts, and Libra reads it that way. Antares 0.2.0 reads every one, so a context link hidden behind another `rel` reached it unchecked and could turn an allowed type name into a forbidden type. Libra was right about the header, but two readers shouldn't disagree about it. Scorpio 6.0.1, Stellio 2.39.1, Orion-LD 1.14.0 and Andromeda 1.1.1 aren't affected.

**Upgrading doesn't undo what was created before it.** Subscriptions and registrations stay on your broker as they are, so look through both.

- Delete subscriptions whose `notification.omit` or `notification.pick` follows one of your attribute restrictions and whose `format` isn't `keyValues`. Their notifications still carry sub-attributes. Their owners can create them again through Libra.
- Delete subscriptions whose entity types, `scopeQ` or `q` reach outside what their creator is allowed.
- If callers under an attribute restriction can write registrations, delete the ones with a `RegistrationInfo` that names no property and no relationship, unless you know who made them.

### Breaking changes

- **Fields in a request body have to use their NGSI-LD names.** Every caller now gets `400` for a body that writes a field NGSI-LD defines under a prefixed name, a full IRI or a term of their own context, or that names one field twice under two names. So does a body that uses `@nest`, `@graph`, `@included` or `@reverse`, or wraps a value in `@value`, `@list` or `@set` outside an attribute's value. `@id` and `@type` still work in place of `id` and `type`, but an object that names its type twice, such as with `type` beside `@type`, gets `400`. Your own attribute names aren't affected. See [Broker parity](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/reference/jsonld-broker-parity.md#a-member-has-every-name-its-iri-has).
- **A `queries` condition covers only reads of `/entities` and `/temporal/entities`.** An allow that names `queries` no longer covers a read by id, a batch query, a write, a purge, or a listing of subscriptions or registrations. Those requests get `403` unless another policy allows them, so give them an allow of their own without `queries`. See [Queries as a condition](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/index.md#queries-as-a-condition).
- **Under a type or scope restriction, Libra pages query answers itself and refuses some pages.** A page that ends past the 1000th result gets `400`, and a page with more than 50 withheld results before its end gets `403`. A request without `limit` gets 20 results. A deep page costs more broker requests than before, 11 at most. Batch and temporal queries are paged the same way, and so are registration listings under a type, scope or attribute restriction. See [The entity type restriction](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/entity-type-restriction.md#reads).
- **Those answers have no `NGSILD-Results-Count`, and a query can't use `join=flat`.** The count is gone even when the request asks for it with `count=true`, so a client that shows "page 2 of 7" loses the 7. A flat join on a query under a type or scope restriction gets `403`. Use `join=inline` instead, which nests each linked entity in the one that links to it. A flat join on `/entities/{id}` still works. See [Linked entity retrieval](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/linked-entity-retrieval.md#what-is-refused).
- **Under an attribute restriction, a subscription has to ask for simplified notifications.** A new subscription gets `403` unless its `notification.format` is `keyValues` or `simplified`, and one that names no format is refused too. Notifications go from the broker straight to the subscriber, so Libra can't filter them, and the simplified form is the only one without sub-attributes. The subscriber gets plain values without `observedAt`, `unitCode` or other metadata. See [The attribute restriction](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/attribute-restriction.md#a-subscription-is-narrowed-and-notified-in-the-simplified-representation).
- **A pick has to name the sub-attributes it keeps.** Under an attribute restriction with a pick, a sub-attribute that isn't on the list is removed. If a policy picks `speed` and your clients read the `accuracy` inside it, add `accuracy` to the list.
- **A sub-attribute without `observedAt` can drop out of a time-restricted answer.** Libra dates a sub-attribute by its `observedAt`, or by `modifiedAt` when it has none, and removes one it can't date. Stellio 2.40.0 gives sub-attributes no `modifiedAt`, and Andromeda 1.1.1 and Orion-LD 1.14.0 give them none in temporal answers. Behind those brokers, write `observedAt` on the sub-attributes a time-restricted caller should see.
- **Time-restricted temporal answers have a size limit.** Libra now reads the whole answer to check its dates, up to `[payload] max-body-size-bytes` (2 MiB by default), and answers `502` when it's larger. Ask for less with a narrower window, `lastN` or `limit`, or raise the limit. A time-restricted read also gets `403` when its context gives `observedAt`, `modifiedAt` or `createdAt` a second name.
- **Under a scope restriction, `scopeQ` has to follow the NGSI-LD grammar.** Scopes joined with `;` need parentheses, as in `(/Madrid/A;/Madrid/B)`. A `;` without them, an "or" inside them, nested parentheses and more than 128 scopes all get `400`. Scorpio 6.0.1 accepts only one such group in a filter and answers `500` to two, so send one query for each group there. See [Scope syntax](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/scope-restriction.md#scope-syntax).
- **Temporal batch queries are refused under `unaggregated = "disallowed"`.** `POST /temporal/entityOperations/query` gets `403`, because brokers don't agree on where such a query asks for aggregates. `GET /temporal/entities` asks the same query and still works. Where raw readings are allowed but `min-period-duration` is set, an aggregated batch query needs its time window in the `temporalQ` of the body. See [Temporal batch queries](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/policies/aggregation-restriction.md#temporal-batch-queries).
- **Under an attribute restriction, a registration has to name its attributes.** Each `RegistrationInfo` needs at least one allowed property or relationship. One that names none gets `403`.
- **The type and attribute index costs more broker requests under an entity type restriction.** Each attribute that an allowed type shares with a forbidden one takes a query of its own. If you have 20 such attributes, a `GET /attributes` takes 22 broker requests instead of one. When the broker can't answer one of them, the caller gets `502`. An attribute held by more than 50 withheld entities before the first readable one is left out.
- **Fewer callers get `NGSILD-Warning`.** Only a caller who may read registrations by id with no type, scope or attribute restriction still gets the header. If a client relies on it to spot partial answers, let it read registrations or watch the broker's logs instead.
- **The broker sees a `GET` where your client sent a `HEAD`.** It does the full work of the read, and Libra drops the body. Libra's audit record still says `HEAD`.
- **A `Link` header that repeats a parameter gets `400`.** That covers `rel`, `type`, `media`, `title` and `title*` within one link, for every caller.
- **`limit`, `offset`, `count` and `details` have to be lower case.** `Limit=5` or `Details=true` gets `400` for every caller, as `Type=` and `Q=` already did.
- **`[jsonld] core-context` no longer replaces the core context.** It now gives the built-in one another address, such as a mirror your clients name. If you used it to pin an older revision, remove it. See [the configuration reference](https://github.com/vela-tools/libra/blob/v1.0.0-beta.3/docs/reference/configuration.md).

### Changes

#### 🔒 Security

- drop counts, page visible results
- filter attributes at every level
- read body members as brokers do
- parse scopeQ without recursion
- close HEAD, 404 and warning leaks
- enforce type restriction on `@type` aliases
- narrow the type and attribute index
- refuse registering every attribute
- refuse a Link that repeats rel
- limit queries to collection queries
- date sub-attributes at every level
- refuse temporal batch queries

#### 🐛 Bug Fixes

- write scopeQ conjunctions last
- lift Stellio test broker connection ceiling
- forward an HTTP/2 request as HTTP/1.1
- read the core context as NGSI-LD v1.9.1

This list leaves out 21 internal changes. The [commit history](https://github.com/vela-tools/libra/compare/v1.0.0-beta.2...v1.0.0-beta.3) has them.

## [1.0.0-beta.2](https://github.com/vela-tools/libra/compare/v1.0.0-beta.1...v1.0.0-beta.2) 🌿 - 2026-12-03

> [!WARNING]
> This is a pre-release for testing. Anything it adds or changes can still be revised before the stable release.

### Highlights

**This is the first release with SBOMs, a VEX document and full licence texts.** The `libra` binary now has the list of crates it was built from compiled into it, so Trivy, Grype and SBOM generators can read the crates straight from the binary. The image build checks that list against the RustSec advisory database and won't produce an image if a linked crate has a known vulnerability. The checks that every pull request and release runs also fail on any advisory against any crate in the dependency graph, even one that only says a crate is unmaintained or unsound.

**Scanners can now see which advisories don't apply.** Some advisories against Libra's dependencies don't affect the image, and the OpenVEX document says which ones and why. It's attested to the image, on the multi-platform manifest list and on each platform image, and attached to the release as `libra.openvex.json`. This release covers four of them. Two report that chrono and proc-macro-error are unmaintained ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543) and [RUSTSEC-2024-0370](https://rustsec.org/advisories/RUSTSEC-2024-0370)), and two that git2 is unsound ([RUSTSEC-2026-0183](https://rustsec.org/advisories/RUSTSEC-2026-0183) and [RUSTSEC-2026-0184](https://rustsec.org/advisories/RUSTSEC-2026-0184)). [Advisory rulings](https://github.com/vela-tools/libra/blob/v1.0.0-beta.2/docs/security/advisory-rulings.md) has the reasoning behind each, and the commands that hand the document to Trivy and Grype. An advisory that turns up after a release can still be ruled on for it. The newer document is attested to that release's image and replaces its `libra.openvex.json`.

**Every platform image has an SPDX and a CycloneDX SBOM.** Syft generates both, SPDX 2.3 and CycloneDX 1.6, from each platform image. They're attested to that image, and the release attaches them for `amd64` and `arm64`. As before, the image is signed with cosign and has a build provenance attestation. [The image](https://github.com/vela-tools/libra/blob/v1.0.0-beta.2/docs/deployment.md#the-image) shows how to verify all of it.

**Licence texts are in the image.** `/usr/share/doc/libra` has Libra's own licence and notice, the licence text of every crate the binary links, and the notice of every crate that ships one.

**The base image is now distroless Debian.** The beta.1 image was built on Debian slim and carried 80 Debian packages, most of which Libra never touches. The new base has 14. Fewer packages means less to patch and less for scanners to flag. At the time of this release, Trivy finds 120 known CVEs in the packages of the beta.1 image, 16 of them high, and 36 in the new base, 2 of them high. With no shell and no package manager, someone who managed to run code inside the container would find no shell to open and no apt to install tools with. The base is pinned by digest, so every build starts from the same bytes. The image also has the standard OCI labels, so tools can read its source, documentation and licence from it.

**Policies can tell anonymous callers from authenticated ones** (#5). `callers = "anonymous"` matches requests that came without a credential, and `callers = "authenticated"` matches those with a valid JWT or API key. Under `[multitenancy] policy = "allow-public"`, anonymous callers reach the policy set, so a policy that names no `users`, `principals`, `groups` or `roles` applies to them as well. Add `callers = "authenticated"` to keep them out of it. See [Policies](https://github.com/vela-tools/libra/blob/v1.0.0-beta.2/docs/policies/index.md).

### Security

This release fixes four vulnerabilities. In each one, a caller with nothing more than a valid credential could get past a restriction in their policy. @marek-mraz reported all four, each with a reproduction that made it easy to confirm. Thank you.

**A caller-supplied JSON-LD `@context` bypasses an entity type restriction ([GHSA-fjfq-6g9v-p36x](https://github.com/vela-tools/libra/security/advisories/GHSA-fjfq-6g9v-p36x)). High.** Before Libra lets a request touch an existing entity, it fetches the entity from the broker and checks its type. The broker answered in the core context, but Libra read the type in the caller's context. A caller allowed only `Vehicle` could send a context that maps `Building` to the `Vehicle` IRI, and then read, change and delete Buildings. The context could sit inline in an `application/ld+json` body or in a `Link` header after the first. The `Link` form needs a context Libra can resolve, either fetched from an address on `[jsonld] allowed-contexts` or preloaded with `[jsonld] preloaded-contexts`. Any deployment with an entity type restriction is affected. Libra now reads the fetched type in the core context, the one the broker actually used.

**A purge with a decoy body deletes entities outside a type or scope restriction ([GHSA-vq2x-vmvf-vm7x](https://github.com/vela-tools/libra/security/advisories/GHSA-vq2x-vmvf-vm7x)). High.** Libra worked out which operation a request was from its path and from whether it read or wrote, and ignored the method. A purge (`DELETE /entities`) and a create (`POST /entities`) share a path and both write, so Libra checked a purge the way it checks a create, by the entity in the body. The query string, which tells the broker what to delete, went through unchecked. A caller allowed to write only Vehicles could purge `type=Vault` with a Vehicle in the body, and the broker deleted every Vault. You're affected if your broker implements purge. It was reproduced with Andromeda 1.0.0 and 1.1.0, Antares 0.2.0 and Stellio 2.39.1, and Scorpio 6.0.1 answers a purge with `405`. Libra now looks at the method, and refuses purges from callers under a type or scope restriction, as described under breaking changes below.

**An inline join with `options=simplified` discloses linked entities a restriction forbids ([GHSA-g8vw-gr45-4hcg](https://github.com/vela-tools/libra/security/advisories/GHSA-g8vw-gr45-4hcg)). Moderate.** In the simplified representation, an inline join (`join=inline`) puts the linked entity in place of the Relationship's value. If Libra withheld that entity, what was left couldn't be told apart from ordinary data, so Libra refuses the combination to restricted callers. It knew the representation as `keyValues`, though, and not by its NGSI-LD name, `simplified`. It treated `options=simplified` as normalized and let the join through, and the broker inlined the forbidden entity with all its attributes. The same spelling got past a `values-in-window` time restriction, which refuses simplified answers because they carry no timestamps to check. You're affected if your broker implements Linked Entity Retrieval and you have callers who read under a restriction, a `values-in-window` time restriction included. Libra now recognises every `options` and `format` token NGSI-LD defines, and stops assuming normalized for any token it doesn't recognise.

**A comma in `scopeQ` lets a subscription receive entities outside a scope restriction ([GHSA-4fph-v5w9-qvh3](https://github.com/vela-tools/libra/security/advisories/GHSA-4fph-v5w9-qvh3)). Moderate.** NGSI-LD lets a `scopeQ` say "or" with either `|` or `,`, and Libra only knew `|`. Under a restriction to `/Madrid/#`, it took `/Madrid/A,/Secret/#` for one oddly named scope inside Madrid and passed it on, while the broker read it as `/Madrid/A` or `/Secret/#`. Subscriptions leaked whole entities. The broker sends notifications straight to the subscriber's endpoint, never through Libra, so the subscriber got the entities in `/Secret` as well. A query returned only allowed entities, because Libra checks every entity in a query answer, but with `count=true` its count included the forbidden ones, and a caller could use that count to probe them. Any deployment with a scope restriction is affected. `,` is now read as "or", and each side is checked on its own.

**Upgrading doesn't fix subscriptions created before it.** Go through the subscriptions on your broker and delete any whose `scopeQ` reaches outside what its creator is allowed.

### Breaking changes

- **Scopes now have to follow a strict syntax, and a policy that breaks it keeps Libra from starting.** A scope level can only use letters, numbers, `_` and `-`, or be `+`, or `#` as the last level. The rule applies to policy patterns, to scopes in a `scopeQ` and to the scopes a write sets, so nothing Libra checks as a scope can hide a `scopeQ` operator. Libra loads policies all or nothing, so one pattern that breaks the rule stops it at startup. Check your policies before you upgrade. Under a scope restriction, a request with such a scope gets `400`. Scopes already on the broker that break the rule, such as `/Madrid/A.B`, match no pattern. An entity with only such scopes looks as if it doesn't exist, and one that also has an allowed scope can be read through it but not written. See [Scope syntax](https://github.com/vela-tools/libra/blob/v1.0.0-beta.2/docs/policies/scope-restriction.md#scope-syntax).
- **Purges are refused under a type or scope restriction.** A caller under a type or scope restriction gets `403` for `DELETE /entities`, whatever it selects. Checking the query string wouldn't be safe either. A `type` or `scopeQ` filter matches an entity when any one of its types or scopes matches, so a purge that names only allowed ones still deletes an entity that also has a forbidden one. Use a batch delete (`POST /entityOperations/delete`) instead, which Libra checks entity by entity against what's on the broker. Callers with no restriction can purge as before. See [Purges](https://github.com/vela-tools/libra/blob/v1.0.0-beta.2/docs/policies/scope-restriction.md#purges).
- **Methods NGSI-LD doesn't define on a collection now get `405`.** That covers `PUT` and `PATCH` on `/entities`, anything other than a read or a `POST` on `/temporal/entities`, `/subscriptions`, `/csourceRegistrations` and `/csourceSubscriptions`, and anything other than a `POST` on a batch endpoint. Every caller gets `405 Method Not Allowed` with an `Allow` header, as clause 6.3.2 asks. Before, these requests went through to the broker.
- **Unknown `options` and `format` tokens are refused where the response shape matters.** Libra now only recognises the tokens NGSI-LD defines. `simplified` and `keyValues` mean the same thing, and `noOverwrite`, `update` and `replace` still work as write modes. With any other token, a broker's own included, Libra can't tell what shape the answer will have. It used to assume normalized. Now it refuses a restricted caller's inline join, aggregation read, or read under a `values-in-window` time restriction. With `[representation] contradictory-options = "refuse"`, such a token gets `400` for every caller, and so does a request whose `format` and `options` ask for different temporal formats. See [`[representation]`](https://github.com/vela-tools/libra/blob/v1.0.0-beta.2/docs/reference/configuration.md#representation).
- **The image has no shell, and its user no longer has a name.** `docker exec <container> sh` and `CMD-SHELL` health checks don't work in the Libra container any more. `docker exec <container> libra key create ...` still does, because it runs the binary directly. Libra still runs as UID and GID 999, the IDs the `libra` user had in earlier images, so a key store volume those images created stays writable. The user just has no passwd entry now, so `--user libra` no longer works. Use `--user 999:999` instead. A host directory bind-mounted at `/var/lib/libra` must be writable by UID 999.

### Changes

#### 🚀 Features

- add callers policy condition for anonymous or authenticated callers ([#5](https://github.com/vela-tools/libra/issues/5))

#### 🐛 Bug Fixes

- **build-info:** keep git2 out of the binary
- read a comma in scopeQ as a disjunction
- tell collection operations apart by method
- fail closed on unrecognised options tokens
- read pre-flight answers under core context
- render absolute iri relationship names without escaping dots
- render absolute iri paths without escaping dots

This list leaves out 27 internal changes. The [commit history](https://github.com/vela-tools/libra/compare/v1.0.0-beta.1...v1.0.0-beta.2) has them.

## [1.0.0-beta.1](https://github.com/vela-tools/libra/releases/tag/v1.0.0-beta.1) 🌿 - 2026-11-02

> [!WARNING]
> This is a pre-release for testing. Anything it adds or changes can still be revised before the stable release.

Initial release.

<!-- generated by git-cliff -->
