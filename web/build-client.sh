#!/usr/bin/env bash
set -euo pipefail
if [[ $# -ne 1 ]]; then
  echo "Usage: $0 OUTPUT_DIRECTORY" >&2
  exit 2
fi
mkdir -p -- "$1"
output="$(cd -- "$1" && pwd)"
cd -- "$(dirname -- "$0")/.."
target="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_DIR="$target"
cargo build --locked --release --target wasm32-unknown-unknown -p oss-client --lib
wasm-bindgen --target web --out-dir "$output/pkg" \
  "$target/wasm32-unknown-unknown/release/oss_client.wasm"
# The sounds, which the game no longer builds in: one file the page fetches after the game
# starts. Each entry is a 1-byte name length, the name ("sound/<file>"), a 4-byte
# little-endian size and the file.
python3 - "assets/classic/sound" "$output/pkg/sounds.pack" <<'PY'
import os, struct, sys
folder, out = sys.argv[1], sys.argv[2]
with open(out, "wb") as pack:
    for name in sorted(os.listdir(folder)):
        path = os.path.join(folder, name)
        if not os.path.isfile(path):
            continue
        key = f"sound/{name.lower()}".encode()
        data = open(path, "rb").read()
        pack.write(bytes([len(key)]) + key + struct.pack("<I", len(data)) + data)
PY
# build.json: the game's uncompressed size (for the page's progress) and the exact source it was
# built from, client and core, which the page links to (the GPL asks for the source of what is
# served). SOURCE_URL / CORE_SOURCE_URL name the public repositories (defaults: this fork's).
python3 - "$output/pkg/oss_client_bg.wasm" "$output/build.json" \
  "${SOURCE_URL:-https://github.com/subspace-foundation/dare-client}" \
  "${CORE_SOURCE_URL:-https://github.com/subspace-foundation/oss-core}" <<'PY'
import json, os, subprocess, sys
wasm, out, client_url, core_url = sys.argv[1:]
def rev(path):
    try:
        git = lambda *a: subprocess.run(["git", "-C", path, *a], capture_output=True, text=True, check=True).stdout.strip()
        return git("rev-parse", "HEAD"), bool(git("status", "--porcelain", "--untracked-files=no"))
    except (OSError, subprocess.CalledProcessError):
        return "", False
client, client_dirty = rev(".")
core, core_dirty = rev("../oss-core")
info = {"wasmBytes": os.path.getsize(wasm), "client": client, "core": core}
if client:
    info["source"] = f"{client_url}/tree/{client}"
if core:
    info["coreSource"] = f"{core_url}/tree/{core}"
if client_dirty or core_dirty:
    info["dirty"] = True  # built with uncommitted changes: the links are not the exact source
with open(out, "w") as f:
    f.write(json.dumps(info) + "\n")
PY
install -m 0644 web/client/index.html web/client/start.mjs web/transport.mjs "$output/"
# The client's licence and the note on the bundled graphics and sounds, served beside the game.
install -m 0644 LICENSE "$output/LICENSE.txt"
install -m 0644 assets/classic/README.md "$output/ASSETS.md"
