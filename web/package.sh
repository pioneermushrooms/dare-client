#!/usr/bin/env bash
# Builds the browser client package for any zone: dist/subspace-browser-client-<version>.tar.gz
#
#   web/package.sh [--allow-dirty] [OUTPUT_DIRECTORY]   (default: dist/)
#   PACKAGE_VERSION=0.1.0 web/package.sh                (names the release)
#
# It holds play/ (the page and the game, to serve as static files), gateway/ (the WebTransport
# gateway, with a Dockerfile, a compose file and a systemd unit), examples/ (Caddy and nginx) and
# README.md. Needs what web/build-client.sh needs: the wasm32 target, wasm-bindgen 0.2.130 and
# the oss-core checkout beside this one.
#
# The page links to the exact source of the game it serves, so by default this refuses a client
# or core checkout with uncommitted changes, and warns when the commit is not on a remote.
set -euo pipefail
allow_dirty=0
if [[ "${1:-}" == "--allow-dirty" ]]; then allow_dirty=1; shift; fi
root="$(cd -- "$(dirname -- "$0")/.." && pwd)"
mkdir -p -- "${1:-$root/dist}"
out="$(cd -- "${1:-$root/dist}" && pwd)"
cd -- "$root"

for repo in . ../oss-core; do
  if [[ -n "$(git -C "$repo" status --porcelain --untracked-files=no)" ]]; then
    if (( allow_dirty )); then echo "warning: $repo has uncommitted changes; its source link won't match" >&2
    else echo "$repo has uncommitted changes: commit them (or pass --allow-dirty for a test build)" >&2; exit 1; fi
  fi
  if [[ -z "$(git -C "$repo" branch -r --contains HEAD 2>/dev/null)" ]]; then
    echo "warning: $(git -C "$repo" rev-parse --short HEAD) in $repo is on no remote branch: push it so the source link works" >&2
  fi
done

# PACKAGE_VERSION names a release; otherwise the latest v* tag (deploy tags are not versions) or
# the commit. A slash would make a directory of the file name.
version="${PACKAGE_VERSION:-$(git describe --tags --always --dirty --match 'v*')}"
version="${version//\//-}"
name="subspace-browser-client-$version"
stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
pkg="$stage/$name"

bash web/build-client.sh "$pkg/play"
# The Foundation site's own page and loader are not part of the package; this page is.
rm -f -- "$pkg/play/index.html" "$pkg/play/start.mjs"
install -m 0644 web/package/play/index.html web/package/play/play.mjs web/package/play/play.css web/package/play/setup.mjs \
  web/package/play/config.json "$pkg/play/"
# (types for the generated JS; not served)
rm -f -- "$pkg/play/pkg/"*.d.ts

# The package is a blank template: neither the game nor the page may carry Foundation's own zone.
if LC_ALL=C grep -raqE '5\.161\.238\.245|subspacefoundation\.com' "$pkg/play"; then
  echo "the package's play/ names Foundation's zone; the browser build must carry no zone" >&2
  exit 1
fi
mkdir -p "$pkg/gateway" "$pkg/examples"
install -m 0644 web/gateway/gateway.py web/gateway/requirements.txt web/package/gateway/* "$pkg/gateway/"
install -m 0644 web/package/examples/* "$pkg/examples/"
install -m 0644 web/package/README.md LICENSE "$pkg/"
install -m 0644 assets/classic/README.md "$pkg/ASSETS.md"
python3 - "$pkg/play/build.json" "$pkg/SOURCE.txt" <<'PY'
import json, sys
b = json.load(open(sys.argv[1]))
lines = [
    "This package was built from:",
    f"  client  {b.get('source', b.get('client', '?'))}",
    f"  core    {b.get('coreSource', b.get('core', '?'))}",
    "The client is GPL-2.0-or-later (LICENSE); the core crates are MIT (their LICENSE files).",
    "It is a fork of DangerMouse's Open SubSpace client, https://github.com/DangerMouseUK/oss-client",
]
if b.get("dirty"):
    lines.append("NOTE: built with uncommitted changes, so the links above are not its exact source.")
open(sys.argv[2], "w").write("\n".join(lines) + "\n")
PY

COPYFILE_DISABLE=1 tar --no-xattrs -C "$stage" -czf "$out/$name.tar.gz" "$name" 2>/dev/null ||
  COPYFILE_DISABLE=1 tar -C "$stage" -czf "$out/$name.tar.gz" "$name"
echo "$out/$name.tar.gz"
