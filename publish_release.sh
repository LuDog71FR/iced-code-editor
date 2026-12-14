#!/bin/bash
#
# Release workflow for iced-code-editor.
#
# The `main` branch is protected: every change goes through a pull request
# with passing status checks. A release therefore runs in two steps:
#
#   1. ./publish_release.sh prepare "Release summary"
#        From `main` (or from an existing release/vX.Y.Z branch): runs the
#        checks, commits on release/vX.Y.Z, pushes the branch and opens the
#        pull request.
#
#   2. ./publish_release.sh publish
#        After the pull request is merged: tags the merge commit, publishes
#        the crate to crates.io and creates the GitHub release.
#
set -e

# === CONSTANTS ===
CARGO_TOML="Cargo.toml"
CHANGELOG="CHANGELOG.md"
CRATE="iced-code-editor"
BASE_BRANCH="main"
PR_TITLE_PREFIX="release:"

# === FUNCTIONS ===

# Prints the usage and exits.
usage() {
    echo "Usage:"
    echo "  ./publish_release.sh prepare \"Release summary\""
    echo "  ./publish_release.sh publish"
    echo ""
    echo "Example: ./publish_release.sh prepare \"Interactive minimap & LSP overlays\""
    exit 1
}

# Prompts user for confirmation
confirm() {
    local message=$1
    read -r -p "$message [y/N] " response
    if [[ ! "$response" =~ ^[yY]$ ]]; then
        echo "Aborted."
        exit 1
    fi
}

# Prints an error and exits.
fail() {
    echo ""
    echo "Error: $1"
    exit 1
}

# Extracts version from Cargo.toml (of the working tree, or of a commit)
extract_version() {
    local commit=$1
    if [ -n "$commit" ]; then
        git show "$commit:$CARGO_TOML"
    else
        cat "$CARGO_TOML"
    fi | grep '^version = "' | head -1 | sed 's/.*"\(.*\)".*/\1/'
}

# Extracts changelog section for a given version
extract_changelog_section() {
    local version=$1
    # Extract everything between "## [$version]" and the next "## [" (or EOF)
    # Remove leading and trailing blank lines
    sed -n "/^## \[$version\]/,/^## \[/{
        /^## \[$version\]/d
        /^## \[/d
        p
    }" "$CHANGELOG" | sed -e '/./,$!d' -e :a -e '/^\n*$/{$d;N;ba' -e '}'
}

# Prints the title banner.
banner() {
    echo "=========================================="
    echo "       Release Publishing Script ($1)"
    echo "=========================================="
    echo ""
}

# === PREPARE: checks, release branch, pull request ===
prepare() {
    local commit_msg=$1
    [ -z "$commit_msg" ] && usage

    banner "prepare"

    # 1. Extract version
    local version
    version=$(extract_version)
    [ -z "$version" ] && fail "Could not extract version from $CARGO_TOML"
    echo "Version from Cargo.toml: $version"
    local release_branch="release/v$version"

    # 2. Verify branch: main, or the release branch of this version
    local branch
    branch=$(git branch --show-current)
    if [ "$branch" != "$BASE_BRANCH" ] && [ "$branch" != "$release_branch" ]; then
        fail "Must be on '$BASE_BRANCH' or '$release_branch' (currently on '$branch')"
    fi
    echo "Branch: $branch"

    # 3. Verify version increment
    git fetch --tags --quiet origin
    local last_tag
    last_tag=$(git describe --tags --abbrev=0 2>/dev/null || echo "v0.0.0")
    echo "Last tag: $last_tag"
    if [ "$version" == "${last_tag#v}" ]; then
        fail "Version $version is same as last tag. Please increment version in $CARGO_TOML"
    fi
    if git rev-parse -q --verify "refs/tags/v$version" >/dev/null; then
        fail "Tag v$version already exists"
    fi
    echo "Version increment OK: ${last_tag#v} -> $version"

    # 4. Verify changelog
    if ! grep -q "^## \[$version\]" "$CHANGELOG"; then
        fail "$CHANGELOG does not contain section for version $version (expected line starting with: ## [$version])"
    fi
    echo "Changelog section found for $version"

    local changelog_content
    changelog_content=$(extract_changelog_section "$version")
    if [ -z "$changelog_content" ]; then
        echo ""
        echo "Warning: Changelog section for $version appears to be empty"
        confirm "Continue anyway?"
    fi

    # 5. Pre-commit checks
    echo ""
    echo "=== Running pre-commit checks ==="
    echo ""

    echo "Running tests..."
    cargo test --verbose --workspace --all-features

    echo ""
    echo "Running clippy..."
    cargo clippy --verbose --workspace --all-targets --all-features -- -D warnings

    echo ""
    echo "Checking semver compatibility against the last version on crates.io..."
    if ! cargo semver-checks --version >/dev/null 2>&1; then
        echo "Error: cargo-semver-checks is not installed."
        echo "Install it with: cargo install cargo-semver-checks --locked"
        exit 1
    fi
    # Fails when the API changes require a bigger bump than the last release
    cargo semver-checks check-release -p "$CRATE" --all-features

    echo ""
    echo "Formatting code..."
    cargo fmt --all

    echo ""
    echo "Generating documentation..."
    rm -rf target/doc && cargo doc --no-deps

    echo ""
    echo "All checks passed!"

    # 6. Release branch
    echo ""
    echo "=== Release Branch ==="
    if [ "$branch" == "$BASE_BRANCH" ]; then
        if git rev-parse -q --verify "refs/heads/$release_branch" >/dev/null; then
            fail "Branch '$release_branch' already exists: switch to it and run prepare again"
        fi
        git switch -c "$release_branch"
    fi
    echo "Branch: $release_branch"

    # 7. Commit tracked changes only (untracked files are never added)
    echo ""
    echo "=== Git Commit ==="
    echo ""
    git status
    echo ""
    if [ -z "$(git status --porcelain --untracked-files=no)" ]; then
        echo "No changes to commit, skipping commit step."
    else
        confirm "Commit all tracked changes with 'git add -u' ?"
        git add -u
        echo ""
        echo "Committing with message: $commit_msg"
        git commit -m "$commit_msg"
    fi

    # 8. Push the branch and open the pull request
    echo ""
    echo "=== Pull Request ==="
    git push -u origin "$release_branch"

    local pr_url
    pr_url=$(gh pr list --head "$release_branch" --state open --json url --jq '.[0].url // empty')
    if [ -n "$pr_url" ]; then
        echo "Pull request already open: $pr_url"
    else
        local pr_body
        pr_body=$(printf '%s\n\n---\n\nAfter merge, run `./publish_release.sh publish`.' "$changelog_content")
        gh pr create \
            --base "$BASE_BRANCH" \
            --head "$release_branch" \
            --title "$PR_TITLE_PREFIX v$version - $commit_msg" \
            --body "$pr_body"
    fi

    echo ""
    echo "=========================================="
    echo "   Release v$version prepared"
    echo "=========================================="
    echo ""
    echo "Next steps:"
    echo "  1. Wait for the status checks and merge the pull request"
    echo "  2. git switch $BASE_BRANCH && git pull"
    echo "  3. ./publish_release.sh publish"
}

# === PUBLISH: tag, crates.io, GitHub release ===
publish() {
    banner "publish"

    # 1. Up-to-date, clean working tree
    git fetch --tags --quiet origin
    if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
        fail "Working tree has uncommitted changes"
    fi

    # 2. Version and tag
    local version
    version=$(extract_version)
    [ -z "$version" ] && fail "Could not extract version from $CARGO_TOML"
    local tag="v$version"
    local release_branch="release/$tag"
    echo "Version from Cargo.toml: $version"
    if git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
        fail "Tag $tag already exists"
    fi

    # 3. Merged release pull request
    local pr_fields pr_title merge_commit pr_url
    pr_fields=$(gh pr list --head "$release_branch" --base "$BASE_BRANCH" --state merged \
        --json title,mergeCommit,url --jq '.[0] // empty | [.title, .mergeCommit.oid, .url] | @tsv')
    [ -z "$pr_fields" ] && fail "No merged pull request found for '$release_branch'"
    IFS=$'\t' read -r pr_title merge_commit pr_url <<<"$pr_fields"
    echo "Merged pull request: $pr_url"
    echo "Merge commit: $merge_commit"

    # 4. HEAD must be the merge commit, so the tag and the published crate match
    if [ "$(git rev-parse HEAD)" != "$merge_commit" ]; then
        echo ""
        echo "Error: HEAD is not the merge commit of the release pull request."
        echo "Run: git switch $BASE_BRANCH && git pull"
        echo "If $BASE_BRANCH has moved past it: git switch --detach $merge_commit"
        exit 1
    fi
    if [ "$(extract_version "$merge_commit")" != "$version" ]; then
        fail "Cargo.toml at $merge_commit does not hold version $version"
    fi

    local summary="${pr_title#"$PR_TITLE_PREFIX $tag - "}"
    local changelog_content
    changelog_content=$(extract_changelog_section "$version")
    [ -z "$changelog_content" ] && fail "Changelog section for $version is empty"

    # 5. Dry run before anything public
    echo ""
    echo "=== crates.io dry run ==="
    (cd "$CRATE" && cargo publish --dry-run)

    # 6. Tag
    local tag_msg="Release $tag - $summary"
    echo ""
    echo "=== Creating Tag ==="
    echo "Tag: $tag"
    echo "Tag message: $tag_msg"
    echo ""
    confirm "Create and push tag $tag ?"
    git tag -a "$tag" -m "$tag_msg" "$merge_commit"
    git push origin "$tag"

    # 7. Publish to crates.io
    echo ""
    echo "=== Publishing to crates.io ==="
    echo "Package: $CRATE $version"
    echo ""
    confirm "Publish $CRATE $version to crates.io ?"
    (cd "$CRATE" && cargo publish)

    # 8. GitHub release
    local release_title="$tag - $summary"
    echo ""
    echo "=== Creating GitHub Release ==="
    echo "Title: $release_title"
    echo ""
    echo "Release notes:"
    echo "---"
    echo "$changelog_content"
    echo "---"
    echo ""
    confirm "Create GitHub release ?"
    gh release create "$tag" --title "$release_title" --notes "$changelog_content" --verify-tag

    # 9. Remove the merged local release branch (not fatal)
    git branch -d "$release_branch" 2>/dev/null || true

    echo ""
    echo "=========================================="
    echo "   Successfully released $tag!"
    echo "=========================================="
    echo ""
    echo "Summary:"
    echo "  - Tag: $tag ($merge_commit)"
    echo "  - crates.io: $CRATE $version"
    echo "  - GitHub Release: $release_title"
    echo ""
    echo "Done!"
}

# === MAIN SCRIPT ===
case "$1" in
    prepare) prepare "$2" ;;
    publish) publish ;;
    *) usage ;;
esac
