#!/usr/bin/env bash
# Copies a package built by web/package.sh into a checkout of the standalone repository
# (subspace-foundation/subspace-browser-client), ready to commit and release.
#
#   web/publish-package.sh dist/subspace-browser-client-<version>.tar.gz PATH/TO/CHECKOUT
#
# The checkout gets everything in the package except the built game (play/pkg/), which is
# large and generated: it is attached to the release as the tarball instead. Commit the result,
# tag it with the version, and attach the tarball to that release.
set -euo pipefail
if [[ $# -ne 2 ]]; then
  echo "Usage: $0 PACKAGE.tar.gz CHECKOUT" >&2
  exit 2
fi
tarball="$1"
checkout="$2"
test -f "$tarball"
test -d "$checkout/.git" || { echo "$checkout is not a git checkout" >&2; exit 1; }

stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
tar -xzf "$tarball" -C "$stage"
set -- "$stage"/subspace-browser-client-*
test -d "$1" || { echo "unexpected package layout" >&2; exit 1; }
pkg="$1"
rm -rf -- "$pkg/play/pkg"

# Replace the checkout's files with the package's, keeping .git and .gitignore.
find "$checkout" -mindepth 1 -maxdepth 1 ! -name .git ! -name .gitignore -exec rm -rf -- {} +
cp -R "$pkg"/. "$checkout"/
echo "$(basename "$pkg")" | sed 's/^subspace-browser-client-//' > "$checkout/VERSION"
echo "Updated $checkout to $(cat "$checkout/VERSION")"
