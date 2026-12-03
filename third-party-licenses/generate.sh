#!/usr/bin/env bash
# Writes the licence texts of the crates the `libra` binary links for one target, then appends the
# NOTICE file of each linked crate that ships one: cargo-about collects licences only, and
# Apache-2.0 asks for the notice to be kept with the binary too.
#
#   third-party-licenses/generate.sh <target> <output> [cargo feature arguments...]
set -euo pipefail

target="$1"
output="$2"
shift 2

cargo about generate --frozen --fail --target "$target" "$@" --output-file "$output" "$(dirname "$0")/template.hbs"

registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"

cargo tree --frozen --package libra --edges normal --target "$target" "$@" --prefix none --format '{p}' \
    | cut -d ' ' -f 1,2 \
    | sort -u \
    | while read -r name version; do
        for notice in "$registry"/*/"$name-${version#v}"/NOTICE*; do
            [ -f "$notice" ] || continue
            printf '### %s %s\n\n~~~text\n' "$name" "${version#v}"
            cat "$notice"
            printf '\n~~~\n\n'
        done
    done >> "$output"
