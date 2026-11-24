#!/usr/bin/env bash
# Sync the Rust workspace and app versions and cut a release commit.
#
#   scripts/bump-version.sh 0.2.0            # bump + commit
#   scripts/bump-version.sh 0.2.0 --tag      # bump + commit + tag v0.2.0
set -euo pipefail

VERSION="${1:?usage: bump-version.sh <semver> [--tag]}"
if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "error: '$VERSION' is not X.Y.Z" >&2
  exit 1
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# Every crate inherits version.workspace, so [workspace.package] is the one place.
sed -i.bak '/^\[workspace\.package\]/,/^\[/ s/^version = ".*"/version = "'"$VERSION"'"/' Cargo.toml
rm -f Cargo.toml.bak
grep -q "^version = \"$VERSION\"" Cargo.toml || { echo "error: Cargo.toml version not updated" >&2; exit 1; }

# Refresh only the workspace crates' entries in Cargo.lock.
cargo update --workspace --offline >/dev/null 2>&1 || cargo update --workspace >/dev/null

sed -i.bak 's/^  "version": ".*",$/  "version": "'"$VERSION"'",/' app/package.json
rm -f app/package.json.bak
grep -q "\"version\": \"$VERSION\"" app/package.json || { echo "error: app/package.json version not updated" >&2; exit 1; }

git add Cargo.toml Cargo.lock app/package.json
git commit -m "release: v$VERSION"

if [[ "${2:-}" == "--tag" ]]; then
  git tag "v$VERSION"
  echo "tagged v$VERSION — push with: git push origin HEAD v$VERSION"
else
  echo "bumped to $VERSION — tag with: git tag v$VERSION"
fi
