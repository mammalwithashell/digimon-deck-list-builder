#!/usr/bin/env bash
# Build `code/digimon-engine-wasm` into `code/frontend/src/wasm/pkg/` so Vite
# can bundle the WebAssembly engine inside `wasmEngineWorker.ts`.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${REPO_ROOT}/code/frontend/src/wasm/pkg"
WASM_TARGET="${REPO_ROOT}/target/wasm32-unknown-unknown/release/digimon_engine_wasm.wasm"

PROFILE="${WASM_PROFILE:-release}"
if [[ "${PROFILE}" == "debug" ]]; then
  CARGO_FLAGS=()
  WASM_TARGET="${REPO_ROOT}/target/wasm32-unknown-unknown/debug/digimon_engine_wasm.wasm"
else
  CARGO_FLAGS=(--release)
fi

echo "[build_wasm] Compiling digimon-engine-wasm (${PROFILE}) for wasm32-unknown-unknown..."
cargo build \
  --manifest-path "${REPO_ROOT}/code/digimon-engine-wasm/Cargo.toml" \
  --target wasm32-unknown-unknown \
  "${CARGO_FLAGS[@]}"

mkdir -p "${OUT_DIR}"

if command -v wasm-bindgen >/dev/null 2>&1; then
  echo "[build_wasm] Running wasm-bindgen -> ${OUT_DIR}"
  wasm-bindgen "${WASM_TARGET}" \
    --target web \
    --out-dir "${OUT_DIR}" \
    --no-typescript || true
  wasm-bindgen "${WASM_TARGET}" \
    --target web \
    --out-dir "${OUT_DIR}"
else
  echo "[build_wasm] ERROR: wasm-bindgen CLI not found." >&2
  echo "Install it matching Cargo.lock's wasm-bindgen version:" >&2
  echo "  cargo install wasm-bindgen-cli --version 0.2.118" >&2
  exit 1
fi

if command -v wasm-opt >/dev/null 2>&1 && [[ "${PROFILE}" == "release" ]]; then
  echo "[build_wasm] Optimizing WASM size with wasm-opt -Oz..."
  wasm-opt -Oz "${OUT_DIR}/digimon_engine_wasm_bg.wasm" -o "${OUT_DIR}/digimon_engine_wasm_bg.wasm"
fi

echo "[build_wasm] Done:"
ls -lh "${OUT_DIR}"
