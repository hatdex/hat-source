#!/usr/bin/env bash
# Fetches, read-only, everything the router tests load from mainnet: Meteora's Dynamic Bonding Curve and
# DAMM v2 programs, the accounts they need, and the token programs they call. It reads accounts and sends nothing.
#
# Usage, from the repository root:
#   HATDEX_FIXTURES_RPC_URL=<a mainnet RPC URL> bash programs/scripts/fetch-fixtures.sh [out-dir]
# out-dir defaults to .fixtures/mainnet (git-ignored). The RPC URL is never printed.
# Exit 1 means a Meteora program on mainnet no longer matches scripts/mainnet-fixtures.json (it was upgraded).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
OUT="${1:-$ROOT/.fixtures/mainnet}"
: "${HATDEX_FIXTURES_RPC_URL:?set HATDEX_FIXTURES_RPC_URL to a mainnet RPC URL (https://api.mainnet-beta.solana.com works)}"

node "$ROOT/scripts/fetch-mainnet-fixtures.mjs" --out "$OUT" \
  --also TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb --also DoU57AYuPFu2QU514RktNPG22QhApEjnKxnBcu4BHDTY \
  --also TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA --also 3gvYRKWyXRR9xKWe1ZjPhLY5ZJRN7KDB4rFZFGoJfFk2 \
  --also ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL
