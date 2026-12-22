# Testing

The workspace tests run with `cargo test --workspace`. Unit tests and property tests need nothing outside the repository. The end-to-end suite and the broker parity harness need a context broker, and both skip when none is named.

## End-to-end suite

The suite in `tests/integration` runs the real Libra binary against a real NGSI-LD context broker. It signs its own tokens with an issuer it starts itself, so no identity provider is needed. The proxy is not run in a container. It is spawned from the binary that cargo built, so no image sits between the binary and its tests, where the two could drift apart.

It runs against four brokers. Each has a stack in `tests/brokers`, pinned by image digest because the suite is sensitive to the broker's version, under a project name and on a host port of its own, so all four can run at once:

| Broker | Stack | Address |
|---|---|---|
| Scorpio 6.0.1 | `tests/brokers/scorpio.yaml` | `http://localhost:9090` |
| Stellio 2.40.0 | `tests/brokers/stellio.yaml` | `http://localhost:8080` |
| Orion-LD 1.14.0 | `tests/brokers/orion-ld.yaml` | `http://localhost:1026` |
| Andromeda 1.1.1 | `tests/brokers/andromeda.yaml` | `http://localhost:1056` |

One run of the suite is against one broker. Bring its stack up, name it with `LIBRA_INTEGRATION_BROKER`, and say which broker it is with `LIBRA_INTEGRATION_BROKER_KIND`, which takes the stack's name: `scorpio`, `stellio`, `orion-ld` or `andromeda`. Say which version of that broker it is with `LIBRA_INTEGRATION_BROKER_VERSION`, so the support matrix names the version each status was observed on; a run that leaves it unset still runs, with the version left blank in the matrix.

```sh
docker compose --file tests/brokers/scorpio.yaml up --detach --wait
LIBRA_INTEGRATION_BROKER=http://localhost:9090 LIBRA_INTEGRATION_BROKER_KIND=scorpio LIBRA_INTEGRATION_BROKER_VERSION=6.0.1 cargo test --test integration
```

To test several brokers in parallel, bring up each stack and start one run per broker, each with its own two variables. A named broker whose kind is missing or unknown is a failure, because a test whose expectation depends on the broker would otherwise hold one broker to another's answers.

Its `parity` module sends the same read through Libra and straight to the broker. It requires the two answers to differ only by what the policy removes. The rest of the suite works the same way where it can, comparing Libra's answer with the broker's own. Where a test relies on a fixed answer that brokers give differently, it names each broker's answer, so a difference between brokers is written down in the test rather than skipped.

Stellio creates no tenant when one is first written into. It serves only the tenants its stack declares. A test that needs a tenant of its own asks for one by name. Against the other brokers it gets a new tenant on every run. Against Stellio it gets the declared tenant of that name, so a test that asks for a new name has to declare it in Stellio's stack too. Entities stay between runs there, so a run against Stellio starts from a fresh stack: `docker compose --file tests/brokers/stellio.yaml down --volumes`, then bring it up again.

An entity a test writes straight into the broker names the core context by the address NGSI-LD v1.9.1 gives it, `https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld`. The unversioned address serves release 1.0 of the core context, which the brokers read in different ways, so the same entity would mean different things on different brokers. A request a test sends through Libra may keep the unversioned address: Libra reads every release's address as the core context of v1.9.1, and a test that relies on a broker reading it the same way says which brokers do.

Without the variables the suite skips, so that a developer without Docker can still run the rest of the workspace. A broker that is named but unreachable is a failure. It is never a skip, because a skip must never produce a green run for a service that is broken.

CI runs one job per broker, all at once, and each job sets the variables. Scorpio's job refuses a change that fails it. The other brokers' jobs run on every change. A test that fails against one of them is failing in the support matrix and in the job's log, and the job still passes, so a broker known to fail does not mark every change red. A broker whose stack does not come up fails its job without refusing the change. Once a broker passes, its job is made to refuse a change that fails it too. Adding a broker takes a stack in `tests/brokers`, the broker's kind in the test harness, and an entry in the CI matrix.

### Broker support matrix

A run against one broker says more than which tests passed. Each test that runs against a broker belongs to a group, the feature it exercises, such as entity maps or scope restriction. It records one of six statuses against the broker:

| Status | Meaning |
|---|---|
| ✅ supported | The broker does what the test exercises, as the specification says, and Libra was verified end to end. |
| 🔧 worked around | The broker departs from the specification here and Libra makes up for it, so a caller gets what the specification says. |
| ⚠️ deviates | The broker departs from the specification here and a caller sees the departure. Libra was verified end to end. |
| ➖ unsupported | The broker lacks the feature. Libra was verified to pass the broker's refusal on, or to refuse the request itself. |
| ❔ untested | The test could not check Libra against this broker, for the reason it records. |
| ❌ failing | The test failed. |

A test that passes without recording anything is supported, and a test that fails is failing, whatever it recorded before. Every other status is recorded by the test, together with the reason, where it names that broker's answer. Only a failing test fails the run.

A test records its status when it lets go of the broker, so a test that never reached the broker records nothing: one that was skipped or filtered out, one that panicked before it reached the broker, and every test after the point where a run died. Where one broker's run records a test and another's does not, the test is failing against the other, with the reason that its run has no record of it, since nothing says it passed there. Every test therefore has a status against every broker. A broker whose run left no report at all is missing from the matrix.

Each run writes its tests' statuses, and the broker's version, to the file `LIBRA_SUPPORT_REPORT` names, which a run replaces rather than adds to. The `support-matrix` tool sets the reports of several runs side by side. It writes a table of groups to read at a glance, with each group's tests and the reasons they recorded below it, and names each broker's version in its column heading. With `--records`, it also writes the records of all the runs, every test against every broker, to a file as JSON Lines:

```sh
LIBRA_SUPPORT_REPORT=support/scorpio.jsonl LIBRA_INTEGRATION_BROKER=http://localhost:9090 LIBRA_INTEGRATION_BROKER_KIND=scorpio LIBRA_INTEGRATION_BROKER_VERSION=6.0.1 cargo test --test integration
cargo run -p libra-test-harness --bin support-matrix -- --records support-records.jsonl support/*.jsonl > support-matrix.md
```

A test records its status where it binds to the broker, so a helper that two tests share does not bind to the broker itself: the two would be recorded as one. The tool refuses a report that records a test twice against one broker. CI writes every broker job's report and puts the matrix on the summary page of the workflow run, which is public, and attaches it as an artifact.

CI also builds the matrix as a PDF report from those records, with Typst 0.15.1, and attaches it to the run as `broker-support-report`. A release attaches it as `libra-broker-support-<tag>.pdf`. The report opens with each broker's result, then counts each group's departures from supported against each broker, lists every departure with what the test recorded, and ends with every test against every broker. It names a test by its function name, so no two tests share one, and the build refuses records where two do. A run on a release tag names the report after the tag; any other run builds it as unreleased. It is dated by its commit, so two builds of one commit from the same records give the same file. To build it from a set of records, download its fonts, which are pinned and checked against their digests, then compile:

```sh
.github/support-report/fonts.sh fonts
SOURCE_DATE_EPOCH="$(git log -1 --format=%ct)" typst compile --root . --font-path fonts --ignore-system-fonts --pdf-standard ua-1,a-2a --input reports=/support-records.jsonl .github/support-report/report.typ support-report.pdf
```

## Authorization matrix

`tests/authorization_matrix` sends every operation that clause 6 of ETSI GS CIM 009 v1.9.1 binds, plus one path it does not, through the real Libra binary. It runs under each of seven policy sets: a deny over every resource family, an unrestricted allow, and an allow carrying each restriction kind (scope, entity type, time, attribute, aggregation). An origin stands in for the broker and answers with a document of the shape the operation returns. So no broker is needed, and the matrix runs with the rest of `cargo test --workspace`. Each cell has one of three outcomes. It is forwarded (the broker was asked and its answer returned), refused (a client error, and the broker never saw the request), or withheld (the broker was asked, and its answer replaced by a client error). A server error is never an expected outcome.

A test checks the table for completeness, so nobody has to keep it complete by hand. Every resource Libra classifies, with each batch action counted separately, has to be reached by a row. A resource added to the classification fails the matrix until it has a row. The restriction kinds are read from the policy model's access block by a destructuring pattern, and each row names its outcome under every kind. So a restriction added to the model does not compile here until every row says what it expects under it. The request bodies are chosen to be allowed under every restriction at once, so a refusal in a cell is about the operation, never about a body that broke one restriction.

## Repository checks

Three tests at the root of the repository check the workspace, not a single crate, and run with `cargo test --workspace`. `foss_stack` assembles the request path in process and checks that a decision and its attribute restriction reach both the request and the response. `lint_policy` refuses `#[allow]` anywhere and `#[expect]` outside test code, and checks that every crate inherits the workspace lint levels. `terminology` refuses the retired words for the policy vocabulary (`permit`, `grant`, `verdict`, `clamp`, `redact`) in identifiers and comments.

## Broker parity harness

`crates/libra-jsonld-context/tests/broker_parity.rs` checks Libra's JSON-LD context rules (what a caller-supplied context does to a term, what an undefined term expands to, which context channels a request may use) against a live broker. Those rules were established by probing a broker and are only worth anything while they stay true, so a broker upgrade that changes one of them must fail this harness. It runs against the same broker the integration suite names, reports each check to the broker support matrix, and skips unless that broker is configured:

```sh
LIBRA_INTEGRATION_BROKER=http://localhost:9090 LIBRA_INTEGRATION_BROKER_KIND=scorpio cargo test -p libra-jsonld-context --test broker_parity
```

CI sets the variables, and runs the harness in each broker's job. Its expectations were observed on Scorpio; where a broker departs in a way a caller still sees, the harness records the departure to the support matrix rather than failing, so on another broker a hard failure is first a question about whether that broker gives a term the meaning Libra does.

## Fuzz targets

`fuzz/` holds one `cargo-fuzz` target per parser that reads input from outside Libra's trust boundary: the query string and each selector in it (`q`, `scopeQ`, `type`, `attrs`/`pick`/`omit`, `orderBy`), a request body with its `Content-Type` and `Link` headers through the context layer, a self-contained `@context`, the `Link` header, the headers and parameters that choose a representation, `NGSILD-Tenant`, the method and path that classify an operation, a bearer token through the validator, a key id, a JWKS document, token claims, and a policy file. Every target fails on a panic. Where Libra writes a parsed value back out, as it does with a narrowed `q`, `scopeQ`, `type` or projection, the target also requires that the text it writes reads back to the same text. The query string target requires the same of the parameters it forwards. The bearer token target validates against a key set nobody holds the private key for, so an accepted token is a failure.

The fuzz crate is a workspace of its own, because libFuzzer builds only on nightly. It needs `cargo-fuzz`, installed with `cargo install cargo-fuzz`. Each target's seeds are in `fuzz/corpus/<target>`. Give it a scratch directory first. Then the inputs a run discovers are written there, and the checked-in seeds stay the reviewed ones:

```sh
cargo +nightly fuzz run q_filter "$(mktemp -d)" fuzz/corpus/q_filter -- -max_total_time=60
```

The targets that read several values take them one per line, since no header value holds a line break. `media_type` reads `Accept`, `Content-Type`, `options` and `format` in that order. `tenant` reads one `NGSILD-Tenant` header per line. `context_layer` reads the `Content-Type` on the first line, one `Link` header on each further line, a blank line, then the body. `resource_path` reads a method, a space and a path. The JWKS and bearer token targets serve their key set from a server on the loopback interface, and no target reaches any other network.

CI runs every target for 60 seconds on each change. A crash writes the failing input to the run's temporary directory and prints it in the job log, which is public. A crash that could be a vulnerability is reported privately, as `SECURITY.md` describes. Its input is committed only together with the fix.

CI runs no long campaign, because its log would be public too, and a long run is the one most likely to find a vulnerability in code already released. Before each release, a maintainer runs every target for at least 30 minutes on a private machine, each with its own scratch directory, and treats any crash as a private report:

```sh
for target in $(cargo +nightly fuzz list); do
  cargo +nightly fuzz run "$target" "$(mktemp -d)" "fuzz/corpus/$target" -- -max_total_time=1800
done
```

## Mutation testing

`cargo-mutants` changes the code that decides and enforces access, one small edit at a time (a comparison flipped, a branch removed, a return value replaced), and runs that crate's tests against each change. A change no test fails on is a surviving mutant: a way the enforcement path could break without anyone noticing. The crates examined are the policy engine, the policy layer, the five restriction enforcement crates (aggregation, attribute, scope, time and type), the steps the scope and type restrictions share (`libra-enforcement-member`), the policy vocabulary the engine decides with (`libra-policy-model`), the statuses refusals answer with (`libra-problem-details`), the layer that withholds a registration's source information (`libra-registration-disclosure`) and the layer that pages a restricted answer over the results its caller may see (`libra-visible-paging`), listed in `.cargo/mutants.toml`. Each mutant is tested against its own crate's tests only. A surviving mutant is killed by a new test. Only a mutant that changes no behaviour at all (an equivalent mutant) is excluded instead, in the configuration, with the reason beside it. The expected result of a run is no survivor. It needs `cargo-mutants` and `cargo-nextest`, installed with `cargo install --locked cargo-mutants cargo-nextest`. The configuration builds each mutant with the `mutants` profile, which leaves out debug information, and runs its tests with nextest, both to shorten a run. `--jobs` tests several mutants at once; about one job per two cores keeps the machine busy without starving the builds. Every run passes `--workspace`. The repository root is itself a package, and without the flag only that package is mutated, which the configuration does not examine. A full run, or one over the uncommitted changes:

```sh
cargo mutants --workspace --jobs 8
changes="$(mktemp -d)/changes.diff"
git diff > "$changes" && cargo mutants --workspace --jobs 8 --in-diff "$changes"
```

The results are written to `mutants.out`. `missed.txt` lists the survivors. CI runs the mutants in the code a pull request changes, and the whole path every week in eight shards. A surviving mutant fails either job.
