#!/usr/bin/env bash
# Build moru for the browser into a folder: the module with its JavaScript and
# types, the game's language files it may ask for, and a README.md that says
# which commit it is.
#
#   scripts/build-wasm.sh ../moru-web/src/lib/maps/moru
#
# Needs the wasm32-unknown-unknown target, wasm-bindgen in the version of
# Cargo.lock and wasm-opt from binaryen.
set -euo pipefail

OUT="${1:?usage: build-wasm.sh <folder>}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

BINDGEN="$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;}' Cargo.lock)"
if [[ "$(wasm-bindgen --version 2>/dev/null)" != "wasm-bindgen $BINDGEN" ]]; then
  echo "error: needs wasm-bindgen $BINDGEN: cargo install wasm-bindgen-cli --version $BINDGEN" >&2
  exit 1
fi
command -v wasm-opt >/dev/null || { echo "error: needs wasm-opt (binaryen)" >&2; exit 1; }

# Panics name the files they are in: without this, those on this computer.
CARGO="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS="--remap-path-prefix=$ROOT=moru --remap-path-prefix=$CARGO/registry/src=crates"
cargo build --locked -p moru-wasm --profile wasm --target wasm32-unknown-unknown

rm -rf "$OUT"/{moru.js,moru.d.ts,moru_bg.wasm,lang,README.md}
wasm-bindgen --target web --out-name moru --out-dir "$OUT" \
  "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/wasm/moru_wasm.wasm"
rm "$OUT/moru_bg.wasm.d.ts"
# Its types are in moru.d.ts: a project that checks its JavaScript, too, leaves this file alone.
{ echo '// @ts-nocheck'; cat "$OUT/moru.js"; } > "$OUT/moru.js.new" && mv "$OUT/moru.js.new" "$OUT/moru.js"
wasm-opt -Oz --enable-bulk-memory --enable-multivalue --enable-mutable-globals \
  --enable-nontrapping-float-to-int --enable-reference-types --enable-sign-ext \
  --strip-debug --strip-producers -o "$OUT/moru_bg.wasm" "$OUT/moru_bg.wasm"
mkdir "$OUT/lang"
cp crates/moru-core/assets/vanilla/*/*.json "$OUT/lang/"

COMMIT="$(git rev-parse HEAD)"
[[ -z "$(git status --porcelain -- Cargo.toml Cargo.lock rust-toolchain.toml crates scripts/build-wasm.sh)" ]] || COMMIT="$COMMIT with changes"
SHA="$( (sha256sum "$OUT/moru_bg.wasm" 2>/dev/null || shasum -a 256 "$OUT/moru_bg.wasm") | cut -d' ' -f1)"
cat > "$OUT/README.md" <<EOF
# moru for the browser

Built with \`scripts/build-wasm.sh\` from [moru-app](https://github.com/kunho-park/moru-app); nothing here is edited by hand.

- commit \`$COMMIT\`
- \`moru_bg.wasm\` sha256 \`$SHA\`
EOF
cat "$OUT/README.md"
