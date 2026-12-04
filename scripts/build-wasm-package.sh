#!/usr/bin/env bash
# Build a standalone package; the recipe may live outside the selected core checkout.
set -euo pipefail

RECIPE_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CORE_SOURCE_DIR="$(cd "${CORE_SOURCE_DIR:-$RECIPE_ROOT}" && pwd)"
export WASM_PACKAGE_DIR="${WASM_PACKAGE_DIR:-$RECIPE_ROOT/target/wasm-pkg}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$CORE_SOURCE_DIR/target}"
mkdir -p "$CARGO_TARGET_DIR"
export CARGO_TARGET_DIR="$(cd "$CARGO_TARGET_DIR" && pwd)"
cd "$CORE_SOURCE_DIR"

# Read pins from the selected source, not the checkout containing this recipe.
TOOLCHAIN="$(python3 -I -c 'import sys,tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["toolchain"]["channel"])' "$CORE_SOURCE_DIR/rust-toolchain.toml")"
BINDGEN_VERSION="$(python3 -I -c 'import sys,tomllib; lock=tomllib.load(open(sys.argv[1], "rb")); versions={p["version"] for p in lock["package"] if p["name"] == "wasm-bindgen"}; assert len(versions)==1, "Expected one locked wasm-bindgen version"; print(versions.pop())' "$CORE_SOURCE_DIR/Cargo.lock")"
export PICOLI_RUST_TOOLCHAIN="$TOOLCHAIN"
rustup toolchain install "$TOOLCHAIN" --profile minimal
rustup target add --toolchain "$TOOLCHAIN" wasm32-unknown-unknown
if ! command -v wasm-bindgen >/dev/null || [[ "$(wasm-bindgen --version)" != "wasm-bindgen $BINDGEN_VERSION" ]]; then
  cargo "+$TOOLCHAIN" install wasm-bindgen-cli --version "=$BINDGEN_VERSION" --locked
fi
command -v wasm-opt >/dev/null

# Honor caller-provided LLVM paths (including Homebrew LLVM on macOS).
export CC_wasm32_unknown_unknown="${CC_wasm32_unknown_unknown:-clang}"
export AR_wasm32_unknown_unknown="${AR_wasm32_unknown_unknown:-llvm-ar}"
export CFLAGS_wasm32_unknown_unknown="${CFLAGS_wasm32_unknown_unknown:--O3 -msimd128}"
export RUSTFLAGS="${RUSTFLAGS:--C target-feature=+simd128}"
# CARGO_ENCODED_RUSTFLAGS takes precedence over RUSTFLAGS; do not record misleading flags.
if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
  printf '%s\n' 'Use RUSTFLAGS, not CARGO_ENCODED_RUSTFLAGS, for this package recipe.' >&2
  exit 1
fi
export PICOLI_WASM_OPT_FLAGS='-O3 --enable-simd --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-multivalue --enable-reference-types'

# Metadata for license collection needs every locked manifest cached first.
cargo "+$TOOLCHAIN" fetch --locked
cargo "+$TOOLCHAIN" build --locked -p picoli-wasm --target wasm32-unknown-unknown --profile wasm-release
export WASM_BINDGEN_DIR
WASM_BINDGEN_DIR="$(mktemp -d "$CARGO_TARGET_DIR/wasm-bindgen.XXXXXX")"
trap 'rm -rf "$WASM_BINDGEN_DIR"' EXIT
wasm-bindgen "$CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm-release/picoli_wasm.wasm" --target web --out-dir "$WASM_BINDGEN_DIR"
# The list is fixed by recipe v1; word splitting here is intentional.
# shellcheck disable=SC2086
wasm-opt $PICOLI_WASM_OPT_FLAGS "$WASM_BINDGEN_DIR/picoli_wasm_bg.wasm" -o "$WASM_BINDGEN_DIR/picoli_wasm_bg.wasm"
node "$RECIPE_ROOT/scripts/package-wasm.mjs" assemble
node "$RECIPE_ROOT/scripts/package-wasm.mjs" verify "$WASM_PACKAGE_DIR" "$(git rev-parse HEAD)"
