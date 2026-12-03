FROM rust:1.100.1-trixie AS chef

RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /libra

FROM chef AS planner

COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder

COPY --from=planner /libra/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json
COPY . .
RUN cargo build --release --locked --bin libra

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

USER 999:999
EXPOSE 5667
VOLUME ["/var/lib/libra"]

ENTRYPOINT ["/usr/local/bin/libra"]
