FROM rust:1.100.1-trixie@sha256:6dcfb310c01d394058c01a3ab1ce8aea6a6c2b837ec4a8d0ce388251d7abcfc5 AS chef

# The cargo tools the build runs, as their release binaries, each checked against the checksum of the
# release asset. cargo-chef caches the dependency build. cargo-auditable embeds the binary's
# dependency list in it, where SBOM generators and scanners read the image's crates from.
# cargo-audit checks that list against the advisory database. cargo-about writes the licence texts
# the image ships.
ARG CARGO_ABOUT_VERSION=0.9.3
ARG CARGO_AUDIT_VERSION=0.23.0
ARG CARGO_AUDITABLE_VERSION=0.7.8
ARG CARGO_CHEF_VERSION=0.1.78
RUN set -eu; \
    arch="$(uname -m)"; \
    case "$arch" in \
        x86_64) about=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4; audit=b77993532b253fcbf550996d7716465ec3d734d4e74e7f87bfb65a19add0fb59; auditable=6de0005fc0d414551da45d679bca258565d521ff8ee51c9da10ceed6b957a033; chef=aca691abfbfbbe00d482e0ed2249eec3091b65e96a0ce92947fb5b254d48b16d ;; \
        aarch64) about=eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e; audit=00eff3158429b9629abe8748e971f29f99ee53d4cff54a25072cbb15167bdda8; auditable=3a84e9242f1309e519e7eeb941e08c7857ca62ce663913c222a73481120461a5; chef=cd59b90fce5fa84c4189648fec33404ec5491791eebdb812df5e7fca8336408d ;; \
        *) echo "no pinned cargo tools for $arch" >&2; exit 1 ;; \
    esac; \
    fetch() { \
        curl -fsSLo /tmp/tool "$1"; \
        echo "$2  /tmp/tool" | sha256sum -c -; \
        tar -xf /tmp/tool -C /usr/local/bin --no-same-owner --strip-components=1 --wildcards "*/$3"; \
        rm /tmp/tool; \
    }; \
    fetch "https://github.com/EmbarkStudios/cargo-about/releases/download/${CARGO_ABOUT_VERSION}/cargo-about-${CARGO_ABOUT_VERSION}-${arch}-unknown-linux-musl.tar.gz" "$about" cargo-about; \
    fetch "https://github.com/rustsec/rustsec/releases/download/cargo-audit/v${CARGO_AUDIT_VERSION}/cargo-audit-${arch}-unknown-linux-gnu-v${CARGO_AUDIT_VERSION}.tgz" "$audit" cargo-audit; \
    fetch "https://github.com/rust-secure-code/cargo-auditable/releases/download/v${CARGO_AUDITABLE_VERSION}/cargo-auditable-${arch}-unknown-linux-musl.tar.xz" "$auditable" cargo-auditable; \
    fetch "https://github.com/LukeMathWalker/cargo-chef/releases/download/v${CARGO_CHEF_VERSION}/cargo-chef-${arch}-unknown-linux-musl.tar.xz" "$chef" cargo-chef
WORKDIR /libra

FROM chef AS planner

COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder

COPY --from=planner /libra/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
# cargo-about reads the metadata of every locked package, every platform's included, and the build
# downloads only the packages of its own.
RUN cargo fetch --locked
COPY . .
RUN cargo auditable build --release --locked --bin libra
# Fails the image on an advisory against a crate the binary links, read from the list the build
# embedded. An unmaintained crate is reported without failing: deny.toml rules on those.
RUN cargo audit bin target/release/libra
# The licence text of every crate the binary links, for the platform it is built for, and Libra's
# own licence and notice beside them.
RUN doc=/usr/share/doc/libra \
    && mkdir -p "$doc" \
    && third-party-licenses/generate.sh "$(uname -m)-unknown-linux-gnu" "$doc/third-party-licenses.md" \
    && install -m 0644 -t "$doc" LICENSE.md NOTICE.md

FROM chef AS rootfs

# The runtime image has no shell to create these in.
RUN mkdir -p /rootfs/etc/libra/policies /rootfs/var/lib/libra

# glibc, libgcc_s, CA certificates and time zone data. No shell, no package manager.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:29ee70762214fe8190cea04ef1c0a84a8365879e047ce8f911ae5a5ab2355fa2 AS runtime

# The key store and the policy directory belong to the user Libra runs as, never to root: whoever
# can write either one decides who gets in.
#
# 999 is the UID and GID of the `libra` system user that earlier, Debian-based images created, so a
# key store volume one of them initialised stays writable. The user has no passwd entry, and Libra
# needs none.
COPY --from=rootfs /rootfs/etc/libra /etc/libra
COPY --from=rootfs --chown=999:999 /rootfs/var/lib/libra /var/lib/libra
COPY --from=builder /libra/target/release/libra /usr/local/bin/libra
COPY --from=builder /usr/share/doc/libra /usr/share/doc/libra

# The image build sets the rest: when it was built, from which commit, and which version it is.
LABEL org.opencontainers.image.title="Libra" \
      org.opencontainers.image.description="Authentication and authorization in front of an NGSI-LD context broker." \
      org.opencontainers.image.url="https://vela-tools.github.io/libra/" \
      org.opencontainers.image.documentation="https://vela-tools.github.io/libra/docs/deployment" \
      org.opencontainers.image.source="https://github.com/vela-tools/libra" \
      org.opencontainers.image.licenses="EUPL-1.2"

USER 999:999
EXPOSE 5667
VOLUME ["/var/lib/libra"]

ENTRYPOINT ["/usr/local/bin/libra"]
