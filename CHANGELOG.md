# Changelog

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

<details>
<summary>Internal changes (27)</summary>

#### 🔧 Refactor

- fold name validation into config section name

#### 📚 Documentation

- name the beta.2 image
- describe SBOMs, VEX and licences

#### 📦 Dependencies

- use rust 1.100.1

#### 🏗️ Build

- drop the git-cliff version check
- release in two steps with release.sh
- adopt the new changelog format
- auditable image with licence texts
- generate the image's OpenVEX document
- generate third-party licences
- use distroless base

#### 👷 CI

- run taplo on every pull request
- attest SBOMs and VEX to the image
- update workflows
- stop dependabot from labelling pull requests
- make newest pre-release latest until first stable release
- add cargo machete workflow
- drop dependabot docker-compose updates
- re-enable fuzz workflow

#### 🧪 Tests

- cover caller kind admission result in policy model ([#5](https://github.com/vela-tools/libra/issues/5))

#### 🧹 Chores

- **deny:** check unsound crates everywhere
- **deny:** check unmaintained crates everywhere
- update dependencies
- label issue forms by kind and add conformance, performance, docs and note forms
- sync cliff configuration with cassiopeia
- sync fuzz lockfile after dependency cleanup
- remove unused dependencies

</details>

## [1.0.0-beta.1](https://github.com/vela-tools/libra/releases/tag/v1.0.0-beta.1) 🌿 - 2026-11-02

> [!WARNING]
> This is a pre-release for testing. Anything it adds or changes can still be revised before the stable release.

Initial release.

<!-- generated by git-cliff -->
