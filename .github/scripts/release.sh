#!/usr/bin/env bash
# Releases this repository in two steps around a pull request. Run it from anywhere in the clone.
#
#   .github/scripts/release.sh prepare <version> [--notes <file>]
#       Bumps the version, regenerates CHANGELOG.md, commits both as "chore(release): v<version>" on a
#       new branch from main on GitHub and pushes it, then goes back to the branch you were on. Open the pull request from the link
#       the push prints, and merge it with any merge method.
#
#   .github/scripts/release.sh publish <version> [--notes <file>]
#       Checks on main on GitHub that the release pull request was merged unchanged, then tags its
#       commit and pushes the tag, which starts the release workflow. Pass the same notes as to
#       prepare.
#
#   .github/scripts/release.sh changelog [git-cliff options]
#       Previews the changelog without releasing anything, for example with --unreleased.
#
# <version> is 1.2.0, or a pre-release such as 1.2.0-alpha.1, 1.2.0-beta.1 or 1.2.0-rc.1. The notes
# file is Markdown: the highlights, breaking changes and security sections of the release. They head
# the release's section of the changelog and its GitHub release, and become the tag's message.
#
# Versions follow SemVer, one release after another: after a pre-release comes the next one of the
# same version, a later stage of it or the version itself, so 1.0.0-beta.2 is followed by 1.0.0-beta.3,
# 1.0.0-rc.1 or 1.0.0. After a stable release comes the next patch, minor or major version, or the
# alpha.1, beta.1 or rc.1 of one: 1.0.0 is followed by 1.0.1, 1.1.0 or 2.0.0. prepare and publish
# refuse anything else, and say which versions may come next.
#
# How releases are listed. A pre-release lists the changes since the release before it, of either
# kind. A stable release lists everything since the stable release before it: once it is tagged, the
# pre-releases before it fold into its section of the changelog. The first release says "Initial
# release." instead.
#
# The release workflow runs two more commands, which are not for people:
#   verify <tag>   fails unless the tag is a release commit on main with the tag's version.
#   notes <tag>    prints, as name=value lines for $GITHUB_OUTPUT, the git-cliff version, the commit
#                  range of the tag's notes and the tags git-cliff folds while writing them.
set -euo pipefail

# The git-cliff release the changelog and the release notes are written with.
readonly GIT_CLIFF_VERSION=2.14.2
# The tags cliff.toml counts as releases: its tag_pattern.
readonly RELEASE_TAG='^v[1-9][0-9]*\.'
# A release tag with a pre-release suffix. Build metadata, as in v1.2.0+build.5, is not one.
readonly PRERELEASE_TAG='^v[0-9]+\.[0-9]+\.[0-9]+-'
# The versions the release workflow publishes: the tags it starts on, without the v.
readonly PUBLISHED_VERSION='^[1-9][0-9]*\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$'
# A pattern that folds no tag. An empty one would match, and fold, every tag.
readonly FOLD_NONE='^$'

die() {
    printf 'release: %s\n' "$*" >&2
    exit 1
}

step() {
    printf '\n==> %s\n' "$*"
}

# --- Versions -------------------------------------------------------------------------------------

# The version of a release tag, without the leading v, the pre-release suffix or the build metadata.
core_version() {
    local version="${1#v}"
    version="${version%%+*}"
    printf '%s\n' "${version%%-*}"
}

# Whether core version $1 is at most core version $2, comparing major, minor and patch as numbers.
core_at_most() {
    local IFS=. index
    local -a left right
    read -r -a left <<< "$1"
    read -r -a right <<< "$2"
    for index in 0 1 2; do
        if ((10#${left[index]} != 10#${right[index]})); then
            ((10#${left[index]} < 10#${right[index]}))
            return
        fi
    done
    return 0
}

is_prerelease() {
    [[ "$1" =~ $PRERELEASE_TAG ]]
}

# --- Version order --------------------------------------------------------------------------------
# Published versions follow SemVer, and their releases follow one another without gaps: after a
# pre-release, only the next one of the same version, a later stage of it or the version itself;
# after a stable release, the next patch, minor or major version, or its first pre-release.

readonly STAGES=(alpha beta rc)

# A published version as five numbers: major, minor, patch, stage (0 alpha, 1 beta, 2 rc, 3 stable)
# and the pre-release number (0 when stable).
version_fields() {
    local version="${1#v}" core suffix stage=3 number=0 index
    core="${version%%-*}"
    if [[ "$version" == *-* ]]; then
        suffix="${version#*-}"
        for index in 0 1 2; do
            [[ "${suffix%%.*}" == "${STAGES[index]}" ]] && stage="$index"
        done
        number="${suffix#*.}"
    fi
    printf '%s %s %s\n' "${core//./ }" "$stage" "$number"
}

# Whether published version $1 comes before published version $2 in SemVer order.
precedes() {
    local index
    local -a left right
    read -r -a left <<< "$(version_fields "$1")"
    read -r -a right <<< "$(version_fields "$2")"
    for index in 0 1 2 3 4; do
        if ((10#${left[index]} != 10#${right[index]})); then
            ((10#${left[index]} < 10#${right[index]}))
            return
        fi
    done
    return 1
}

# The newest published version tagged in the repository, without the v, leaving out tag $1 if given.
# Empty when there is none.
latest_release() {
    local skip="${1:-}" tag newest=""
    while IFS= read -r tag; do
        [[ -n "$tag" && "$tag" != "$skip" && "${tag#v}" =~ $PUBLISHED_VERSION ]] || continue
        if [[ -z "$newest" ]] || precedes "$newest" "${tag#v}"; then
            newest="${tag#v}"
        fi
    done < <(git tag --list 'v*')
    printf '%s\n' "$newest"
}

# The versions that may follow published version $1, one per line.
versions_after() {
    local major minor patch stage number later core
    read -r major minor patch stage number <<< "$(version_fields "$1")"
    if ((stage < 3)); then
        core="$major.$minor.$patch"
        printf '%s-%s.%s\n' "$core" "${STAGES[stage]}" "$((number + 1))"
        for ((later = stage + 1; later < 3; later++)); do
            printf '%s-%s.1\n' "$core" "${STAGES[later]}"
        done
        printf '%s\n' "$core"
    else
        for core in "$major.$minor.$((patch + 1))" "$major.$((minor + 1)).0" "$((major + 1)).0.0"; do
            printf '%s\n' "$core" "$core-alpha.1" "$core-beta.1" "$core-rc.1"
        done
    fi
}

# Fails unless published version $1 may follow the newest release, leaving out tag $2 if given. The
# first release may be any version, but a pre-release one starts at 1.
require_next_version() {
    local version="$1" latest allowed
    latest="$(latest_release "${2:-}")"
    if [[ -z "$latest" ]]; then
        [[ "$version" != *-* || "${version##*.}" == 1 ]] || die "the first release can't be $version: a pre-release starts at .1, as in ${version%.*}.1"
        return 0
    fi
    allowed="$(versions_after "$latest")"
    grep -qxF -- "$version" <<< "$allowed" || die "$version can't follow $latest, the newest release. $(next_versions_sentence "$latest")"
}

# The versions that may follow published version $1, as a sentence.
next_versions_sentence() {
    local major minor patch stage number
    read -r major minor patch stage number <<< "$(version_fields "$1")"
    if ((stage < 3)); then
        printf 'After %s comes %s.\n' "$1" "$(versions_after "$1" | paste -s -d ',' - | sed -e 's/,\([^,]*\)$/ or \1/' -e 's/,/, /g')"
    else
        printf 'After %s comes %s.%s.%s, %s.%s.0 or %s.0.0, or the alpha.1, beta.1 or rc.1 of one of them.\n' \
            "$1" "$major" "$minor" "$((patch + 1))" "$major" "$((minor + 1))" "$((major + 1))"
    fi
}

# --- Where this project keeps its version ---------------------------------------------------------
# A package.json at the root holds it for npm projects. For a Cargo workspace, it is the version
# under [workspace.package] in the root Cargo.toml. Any other layout is refused rather than guessed.

version_layout() {
    if [[ -f package.json ]]; then
        echo npm
    elif [[ -f Cargo.toml ]] && [[ -n "$(cargo_workspace_version < Cargo.toml)" ]]; then
        echo cargo
    else
        die "this project keeps its version neither in package.json nor under [workspace.package] in Cargo.toml"
    fi
}

# The version under [workspace.package] in the Cargo.toml on standard input.
cargo_workspace_version() {
    awk '/^\[/ { section = $0 } section == "[workspace.package]" && /^version *= *"/ { sub(/^version *= *"/, ""); sub(/".*$/, ""); print; exit }'
}

# The version of the project at commit $1.
version_at() {
    case "$(version_layout)" in
        npm) git show "$1:package.json" | node -e 'let text = ""; process.stdin.on("data", (chunk) => (text += chunk)).on("end", () => console.log(JSON.parse(text).version))' ;;
        cargo) git show "$1:Cargo.toml" | cargo_workspace_version ;;
    esac
}

# Sets the project's version to $1 in the working tree, lockfiles included.
bump_version() {
    local version="$1" lockfile
    case "$(version_layout)" in
        npm)
            npm version "$version" --no-git-tag-version > /dev/null
            ;;
        cargo)
            awk -v version="$version" '
                /^\[/ { section = $0 }
                section == "[workspace.package]" && !done && /^version *= *"/ { print "version = \"" version "\""; done = 1; next }
                { print }
            ' Cargo.toml > Cargo.toml.release && mv Cargo.toml.release Cargo.toml
            # Every lockfile records the workspace crates' versions, the root one and any of a
            # workspace of its own, such as the fuzz targets'. Resolving rewrites them.
            while IFS= read -r lockfile; do
                cargo metadata --quiet --format-version 1 --manifest-path "$(dirname "$lockfile")/Cargo.toml" > /dev/null
            done < <(git ls-files '*Cargo.lock' 'Cargo.lock')
            ;;
    esac
    [[ "$(version_at_worktree)" == "$version" ]] || die "the version did not change to $version"
}

version_at_worktree() {
    case "$(version_layout)" in
        npm) node -p 'require("./package.json").version' ;;
        cargo) cargo_workspace_version < Cargo.toml ;;
    esac
}

# --- Changelog ------------------------------------------------------------------------------------

# The release tags reachable from HEAD, one per line.
release_tags() {
    git tag --merged HEAD --list 'v*' | grep -E "$RELEASE_TAG" || true
}

# The pattern of the tags git-cliff folds for the changelog: the pre-releases the newest stable
# release has taken in, which are those of its version or an earlier one. $1, when given, is a tag
# about to be created, counted as if it existed.
fold_pattern() {
    local pending="${1:-}" tag stable="" alternatives=""
    while IFS= read -r tag; do
        [[ -z "$tag" ]] || is_prerelease "$tag" && continue
        if [[ -z "$stable" ]] || core_at_most "$(core_version "$stable")" "$(core_version "$tag")"; then
            stable="$tag"
        fi
    done < <(release_tags; [[ -n "$pending" ]] && printf '%s\n' "$pending")
    [[ -n "$stable" ]] || { printf '%s\n' "$FOLD_NONE"; return; }
    while IFS= read -r tag; do
        if [[ -n "$tag" ]] && is_prerelease "$tag" && core_at_most "$(core_version "$tag")" "$(core_version "$stable")"; then
            # A tag name holds letters, digits, dots, hyphens and plus signs, of which the dot and
            # the plus sign mean something in a pattern.
            tag="${tag//./\\.}"
            alternatives+="${alternatives:+|}${tag//+/\\+}"
        fi
    done < <(release_tags)
    if [[ -n "$alternatives" ]]; then
        printf '^(%s)$\n' "$alternatives"
    else
        printf '%s\n' "$FOLD_NONE"
    fi
}

require_git_cliff() {
    command -v git-cliff > /dev/null || die "git-cliff $GIT_CLIFF_VERSION is not installed"
    local installed
    installed="$(git cliff --version | awk '{ print $2 }')"
    [[ "$installed" == "$GIT_CLIFF_VERSION" ]] || die "git-cliff $installed is installed; the release needs $GIT_CLIFF_VERSION, the version the release workflow uses"
}

# Writes the changelog of HEAD to $1. With a tag in $2, the commits after the last release are that
# release's, headed by the notes in file $3 when given.
write_changelog() {
    local output="$1" pending="${2:-}" notes="${3:-}"
    local log
    local -a arguments=(--config cliff.toml --output "$output")
    if [[ -n "$notes" ]]; then
        arguments+=(--with-tag-message "$(cat "$notes")")
    fi
    log="$(mktemp)"
    if ! GIT_CLIFF_TAG="$pending" GIT_CLIFF__GIT__IGNORE_TAGS="$(fold_pattern "$pending")" git cliff "${arguments[@]}" 2> "$log"; then
        cat "$log" >&2
        rm -f "$log"
        die "git-cliff could not write the changelog"
    fi
    rm -f "$log"
}

# The files a release commit may change, as a pattern: the version, its lockfiles and the changelog.
release_files() {
    case "$(version_layout)" in
        npm) echo '^(package\.json|package-lock\.json|CHANGELOG\.md)$' ;;
        cargo) echo '^(Cargo\.toml|(.*/)?Cargo\.lock|CHANGELOG\.md)$' ;;
    esac
}

# --- Checks ---------------------------------------------------------------------------------------

# The version argument, without a leading v, refused unless the release workflow publishes it.
published_version() {
    local version="${1#v}"
    [[ "$version" =~ $PUBLISHED_VERSION ]] || die "$1 is not a version the release workflow publishes: use 1.2.0, or 1.2.0-alpha.1, 1.2.0-beta.1 or 1.2.0-rc.1"
    printf '%s\n' "$version"
}

# The notes file argument as an absolute path, refused unless it holds something. A relative path is
# read from the directory the script was started in.
notes_file() {
    local file="$1"
    [[ "$file" == /* ]] || file="$STARTED_IN/$file"
    [[ -f "$file" ]] || die "no notes file $1"
    [[ -n "$(tr -d '[:space:]' < "$file")" ]] || die "the notes file $file is empty"
    printf '%s/%s\n' "$(cd "$(dirname "$file")" && pwd)" "$(basename "$file")"
}

# Both commands work from main as it is on GitHub, not from the local branch, so they need no pull.
fetch_main() {
    git fetch --quiet --tags origin main
    git rev-parse --quiet --verify origin/main > /dev/null || die "origin has no main branch"
}

require_new_tag() {
    if git rev-parse --quiet --verify "refs/tags/$1" > /dev/null || [[ -n "$(git ls-remote --tags origin "refs/tags/$1")" ]]; then
        die "$1 is already tagged"
    fi
}

# --- Commands -------------------------------------------------------------------------------------

prepare() {
    local version="$1" notes="$2" tag branch latest current started_on
    tag="v$version"
    branch="chore/release-$tag"
    require_git_cliff
    [[ -z "$(git status --porcelain --untracked-files=no)" ]] || die "commit or stash your changes first: prepare switches branches"
    fetch_main
    require_new_tag "$tag"
    require_next_version "$version"
    latest="$(latest_release)"
    current="$(version_at origin/main)"
    if [[ -n "$latest" && "$current" != "$latest" ]]; then
        die "main is at version $current, but the newest release is $latest. If a release pull request for $current was merged, publish it first: .github/scripts/release.sh publish $current"
    fi
    if git rev-parse --quiet --verify "refs/heads/$branch" > /dev/null || [[ -n "$(git ls-remote --heads origin "$branch")" ]]; then
        die "the branch $branch already exists: delete it, locally and on origin, to prepare again"
    fi

    step "Preparing $tag on $branch"
    started_on="$(git symbolic-ref --quiet --short HEAD || git rev-parse HEAD)"
    git switch --quiet --create "$branch" --no-track origin/main
    bump_version "$version"
    write_changelog CHANGELOG.md "$tag" "$notes"
    git add --update
    git add CHANGELOG.md
    git commit --quiet --message "chore(release): $tag"
    git show --stat --format='%h %s' HEAD | cat

    step "Pushing $branch"
    git push --set-upstream origin "$branch"
    git switch --quiet "$started_on"

    step "Next"
    cat <<EOF
1. Open the pull request from the link above. Keep the title "chore(release): $tag".
2. Read the new section at the top of CHANGELOG.md in it: it is what the release will say.
3. Merge it once its checks pass, with any merge method.
4. Then: .github/scripts/release.sh publish $version${notes:+ --notes $notes}
EOF
}

# The temporary files publish checks the release commit with, removed on exit.
EXPECTED=""
WORKTREE=""
cleanup() {
    if [[ -n "$WORKTREE" ]]; then
        git worktree remove --force "$WORKTREE" > /dev/null 2>&1 || true
        rm -rf "$WORKTREE"
    fi
    [[ -z "$EXPECTED" ]] || rm -f "$EXPECTED"
}
trap cleanup EXIT

publish() {
    local version="$1" notes="$2" tag commit changed extra
    tag="v$version"
    require_git_cliff
    fetch_main
    require_new_tag "$tag"
    require_next_version "$version"

    step "Finding the release commit on main"
    commit="$(git log --format='%H %s' origin/main | awk -v subject="chore(release): $tag" '
        $0 ~ /^[0-9a-f]+ / { text = substr($0, index($0, " ") + 1); sub(/ \(#[0-9]+\)$/, "", text); if (text == subject) print $1 }
    ')"
    [[ -n "$commit" ]] || die "main has no commit \"chore(release): $tag\": merge the release pull request first"
    [[ "$(wc -l <<< "$commit")" -eq 1 ]] || die "main has more than one commit \"chore(release): $tag\""
    git log -1 --format='%h %s' "$commit" | cat
    if [[ -n "$(git rev-list "$commit..origin/main")" ]]; then
        echo "These commits on main come after it, so they are not part of $tag:"
        git log --format='  %h %s' "$commit..origin/main" | cat
    fi

    step "Checking it"
    [[ "$(version_at "$commit")" == "$version" ]] || die "the release commit has version $(version_at "$commit"), not $version"
    extra="$(git diff-tree --no-commit-id --name-only -r "$commit" | grep -E -v "$(release_files)" || true)"
    [[ -z "$extra" ]] || die "the release commit changes more than the version and the changelog: $(tr '\n' ' ' <<< "$extra")"
    EXPECTED="$(mktemp)"
    WORKTREE="$(mktemp -d)"
    git worktree add --quiet --detach "$WORKTREE" "$commit"
    (cd "$WORKTREE" && write_changelog "$EXPECTED" "$tag" "$notes")
    if ! changed="$(git show "$commit:CHANGELOG.md" | diff -u - "$EXPECTED")"; then
        printf '%s\n' "$changed" | head -n 40 >&2
        die "the changelog in the release commit is not the one its history and notes give. Either the pull request gained commits after prepare, or the notes differ from the ones passed to prepare. Prepare the release again."
    fi
    echo "version $version, changelog up to date"

    step "Tagging $(git rev-parse --short "$commit") as $tag"
    if [[ -n "$notes" ]]; then
        git tag --annotate --cleanup=verbatim --file "$notes" "$tag" "$commit"
    else
        git tag --annotate --message "$tag" "$tag" "$commit"
    fi
    git tag --list --format='%(contents)' "$tag"

    step "Pushing $tag"
    git push origin "refs/tags/$tag"
    echo "The release workflow is running: $(git remote get-url origin | sed -E 's#^git@github.com:#https://github.com/#; s#\.git$##')/actions"
}

# For the release workflow: fails unless $1 is a release commit on main with the tag's version.
verify() {
    local tag="$1" version
    version="$(published_version "$tag")"
    git rev-parse --quiet --verify "refs/tags/$tag" > /dev/null || die "no tag $tag"
    git merge-base --is-ancestor "$tag" origin/main || die "$tag is not on main"
    require_next_version "$version" "$tag"
    [[ "$(version_at "$tag")" == "$version" ]] || die "$tag has version $(version_at "$tag"), not $version"
}

# For the release workflow: the range and folded tags of the notes of tag $1. A pre-release runs from
# the release tag before it, of either kind, and folds nothing. A stable release runs from the stable
# release before it and folds every pre-release. With no release before it, the range starts at the
# first commit, so it ends at the tag whatever is checked out: the notes say only "Initial release."
# then, and leaving out the first commit changes nothing.
notes() {
    local tag="$1" previous="" candidate ignore
    git rev-parse --quiet --verify "refs/tags/$tag" > /dev/null || die "no tag $tag"
    if is_prerelease "$tag"; then
        ignore="$FOLD_NONE"
        previous="$(git -c versionsort.suffix=- tag --merged "${tag}^" --list 'v*' --sort=v:refname | grep -E "$RELEASE_TAG" | tail -n 1 || true)"
    else
        ignore="$PRERELEASE_TAG"
        while IFS= read -r candidate; do
            [[ -n "$candidate" ]] && ! is_prerelease "$candidate" && previous="$candidate"
        done < <(git -c versionsort.suffix=- tag --merged "${tag}^" --list 'v*' --sort=v:refname | grep -E "$RELEASE_TAG" || true)
    fi
    [[ -n "$previous" ]] || previous="$(git rev-list --max-parents=0 "$tag" | tail -n 1)"
    printf 'git_cliff_version=v%s\n' "$GIT_CLIFF_VERSION"
    printf 'range=%s..%s\n' "$previous" "$tag"
    printf 'ignore=%s\n' "$ignore"
}

usage() {
    sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'
    exit "${1:-0}"
}

readonly STARTED_IN="$PWD"
cd "$(git rev-parse --show-toplevel)"
command="${1:-help}"
[[ $# -gt 0 ]] && shift
case "$command" in
    prepare | publish)
        [[ $# -ge 1 ]] || usage 2
        version="$(published_version "$1")"
        shift
        notes=""
        if [[ $# -gt 0 ]]; then
            [[ "$1" == --notes && $# -eq 2 ]] || usage 2
            notes="$(notes_file "$2")"
        fi
        "$command" "$version" "$notes"
        ;;
    changelog)
        require_git_cliff
        GIT_CLIFF__GIT__IGNORE_TAGS="$(fold_pattern)" exec git cliff --config cliff.toml "$@"
        ;;
    verify | notes)
        [[ $# -eq 1 ]] || usage 2
        "$command" "$1"
        ;;
    help | -h | --help) usage ;;
    *) usage 2 ;;
esac
