#!/usr/bin/env bash
# Builds both HatDex programs and runs the LiteSVM suite on the built bytes.
#
# Usage, from the repository root:  bash programs/scripts/verify.sh
# Needs: cargo-build-sbf 4.5.0+ (see build.sh), a host Rust toolchain 1.97.1+ for LiteSVM 0.18.2,
# and the mainnet fixtures in $HATDEX_FIXTURES_DIR (default ./.fixtures/mainnet), fetched read-only:
#   HATDEX_FIXTURES_RPC_URL=<a mainnet RPC URL> bash programs/scripts/fetch-fixtures.sh
# The exit status is the gate. Measured compute budgets land in $HATDEX_TARGET/programs/budgets.json.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HATDEX_TARGET="${HATDEX_TARGET:-$ROOT/target}"
export HATDEX_TARGET

# The router proof runs on Meteora's program bytes, dumped read-only from mainnet.
FIXTURES="${HATDEX_FIXTURES_DIR:-$ROOT/.fixtures/mainnet}"
for f in dbc.so damm_v2.so accounts/DoU57AYuPFu2QU514RktNPG22QhApEjnKxnBcu4BHDTY.json; do
  if [ ! -s "$FIXTURES/$f" ]; then
    echo "verify.sh: $FIXTURES/$f is missing. Fetch the fixtures first (read-only mainnet reads):" >&2
    echo "  HATDEX_FIXTURES_RPC_URL=<a mainnet RPC URL> bash programs/scripts/fetch-fixtures.sh $FIXTURES" >&2
    exit 1
  fi
done
export HATDEX_FIXTURES_DIR="$FIXTURES"

bash "$ROOT/programs/scripts/build.sh"

DEPLOY="$HATDEX_TARGET/programs/deploy"
export HATDEX_SO="$DEPLOY/hatdex.so"
export HATDEX_VAULT_SO="$DEPLOY/hatdex_vault.so"
export HATDEX_VECTORS="$ROOT/packages/contracts/vectors"
export HATDEX_CONTRACTS="$ROOT/packages/contracts"
export HATDEX_BUDGETS_OUT="$HATDEX_TARGET/programs/budgets.json"
export CARGO_TARGET_DIR="$HATDEX_TARGET/programs-tests"

# A stale budgets file must not pass for a fresh one: the budgets test writes it again.
rm -f "$HATDEX_BUDGETS_OUT"
cargo test --manifest-path "$ROOT/programs/tests/Cargo.toml" -- --test-threads 1
test -s "$HATDEX_BUDGETS_OUT" || { echo "verify.sh: $HATDEX_BUDGETS_OUT was not written" >&2; exit 1; }
echo "verify.sh: programs built and tested; budgets in $HATDEX_BUDGETS_OUT"
