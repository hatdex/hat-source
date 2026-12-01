#!/usr/bin/env bash
# Builds both HatDex programs (SBPFv3, platform-tools v1.58 from [package.metadata.solana]).
#
# Needs cargo-build-sbf 4.5.0 or later on PATH (it ships in the Agave 4.4.1 release).
# Usage, from the repository root:  bash programs/scripts/build.sh
# Output: $HATDEX_TARGET/programs/deploy/{hatdex,hatdex_vault}.so (default HATDEX_TARGET: ./target),
# each printed with its size and sha256.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HATDEX_TARGET="${HATDEX_TARGET:-$ROOT/target}"
export CARGO_TARGET_DIR="$HATDEX_TARGET/programs"

if ! command -v cargo-build-sbf >/dev/null; then
  echo "build.sh: cargo-build-sbf is not on PATH (install the Agave 4.4.1 release or later)" >&2
  exit 1
fi
version="$(cargo-build-sbf --version | head -1 | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -1)"
if [ "$(printf '%s\n4.5.0\n' "$version" | sort -V | head -1)" != "4.5.0" ]; then
  echo "build.sh: cargo-build-sbf $version is older than 4.5.0; the pinned bytes need 4.5.0+ (SBPFv3, platform-tools v1.58)" >&2
  exit 1
fi

cargo-build-sbf --manifest-path "$ROOT/programs/Cargo.toml"

for name in hatdex hatdex_vault; do
  so="$CARGO_TARGET_DIR/deploy/$name.so"
  test -s "$so" || { echo "build.sh: $so is missing" >&2; exit 1; }
  printf '%s  %s bytes  sha256 %s\n' "$name" "$(stat -c %s "$so")" "$(sha256sum "$so" | cut -d' ' -f1)"
done
