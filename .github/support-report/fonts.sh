#!/usr/bin/env bash
# Downloads the fonts the broker support report is set in into the directory given, each pinned to
# one release and checked against its SHA-256 before it is used:
#
#   .github/support-report/fonts.sh DIRECTORY
#
# Roboto and Audiowide are the type of the Libra documentation, Iosevka its code, all three under
# the SIL Open Font License 1.1. No font is kept in the repository. Only the faces the report uses
# are unpacked: Roboto Regular, Italic, Medium and Bold, Audiowide, and Iosevka Regular.
set -euo pipefail

readonly ROBOTO_URL=https://github.com/googlefonts/roboto-3-classic/releases/download/v3.016/Roboto_v3.016.zip
readonly ROBOTO_SHA256=1653dbe12f248da8fb0b9920db7b9496cd677ed3981154f6f15285c8bd4e334f
# Google Fonts publishes Audiowide in its repository only, so it is pinned to the commit that last
# changed it.
readonly AUDIOWIDE_URL=https://raw.githubusercontent.com/google/fonts/1b455676f8b151016e98875bb421405533fdb54a/ofl/audiowide/Audiowide-Regular.ttf
readonly AUDIOWIDE_SHA256=c7c0f2b0f6fad8c623e31772ce79f94a4edb9321ffce9fce978ea892d20ae730
readonly IOSEVKA_URL=https://github.com/be5invis/Iosevka/releases/download/v34.9.2/PkgTTF-Unhinted-Iosevka-34.9.2.zip
readonly IOSEVKA_SHA256=98d75a7d3587c6f981b999ed9229100babe102cb7917018963bca8aed567bbeb

die() {
    printf 'fonts: %s\n' "$*" >&2
    exit 1
}

sha256() {
    if command -v sha256sum > /dev/null; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

# Downloads $1 to $3 and fails unless its SHA-256 is $2.
fetch() {
    curl --fail --location --silent --show-error --retry 3 --output "$3" "$1"
    local actual
    actual=$(sha256 "$3")
    [[ "$actual" == "$2" ]] || die "$1 has SHA-256 $actual, not $2"
}

[[ $# -eq 1 ]] || die "usage: fonts.sh DIRECTORY"
target=$1
mkdir -p "$target"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch "$ROBOTO_URL" "$ROBOTO_SHA256" "$work/roboto.zip"
unzip -q -j -o "$work/roboto.zip" -d "$target" \
    unhinted/static/Roboto-Regular.ttf \
    unhinted/static/Roboto-Italic.ttf \
    unhinted/static/Roboto-Medium.ttf \
    unhinted/static/Roboto-Bold.ttf

fetch "$AUDIOWIDE_URL" "$AUDIOWIDE_SHA256" "$work/Audiowide-Regular.ttf"
mv "$work/Audiowide-Regular.ttf" "$target/"

fetch "$IOSEVKA_URL" "$IOSEVKA_SHA256" "$work/iosevka.zip"
unzip -q -j -o "$work/iosevka.zip" -d "$target" Iosevka-Regular.ttf
