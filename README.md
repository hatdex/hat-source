# HatDex programs

The on-chain source code of **HatDex**, a Solana launchpad where every trader holds each coin in a **hat**: a wallet used for one coin only, whose key only the trader's browser can derive. Users' SOL sits in a pooled vault, which keeps a user's wallet and their hats apart on chain, and HatDex publishes a proof of reserves for it.

This repository holds the two Anchor programs that do this, the tests that run against their built bytes, and the specification they implement. The TypeScript SDK that builds their transactions is in **[hatdex/hat-sdk](https://github.com/hatdex/hat-sdk)**.

> [!WARNING]
> **Not audited, and not deployed on mainnet.** Both programs have run only in-process (LiteSVM) and on a local chain. Both stay **upgradeable** by their upgrade authority, so nothing here is immutable. Read the custody section before relying on any of it.

| Program | Crate | Program id | What it holds |
| --- | --- | --- | --- |
| **HatDex exchange** | [`programs/hatdex`](programs/hatdex) | `HatSsFUmSXSEpmpYTSeraUeAsahyurRouAdxb3k7m5Kc` | Each coin's whole supply in a vault owned by its market, the curve's SOL, and each hat's position |
| **HatDex vault** | [`programs/hatdex-vault`](programs/hatdex-vault) ([README](programs/hatdex-vault/README.md)) | `HatVsBbuFH5T81iiw9U6qPVEC3JK9ijQV5NWJboX4PKc` | The pooled SOL behind users' HatDex balances, and the latest proof-of-reserves statement |

The program ids are the same on every cluster. Each crate's `declare_id!` is checked against them by a test.

## How HatDex works, in short

- **Hats.** A user connects a wallet and signs one free message. The SDK derives a *trading key* from that signature in the browser, and from it one hat per coin. A hat buys, holds and sells one coin. No server ever holds a hat key.
- **The vault.** SOL enters HatDex by a deposit from the user's wallet into the vault program, credited to an *account key* (also derived in the browser). When a hat buys, the vault pays the hat exactly what the trade spends, in the same transaction, so the hat ends where it started. When a hat sells, the proceeds go back to the vault in the same transaction. No transaction ever contains both the user's wallet and one of their hats.
- **Two launch modes**, chosen by the creator per coin and permanent:
  - **Private only:** the coin trades only on HatDex's own exchange program (this repository), on a constant-product bonding curve, and every holder is a hat.
  - **Hybrid:** the coin launches on Meteora's Dynamic Bonding Curve under HatDex's config, and trades on other exchanges too. HatDex users trade it through the *router*: the vault pays the hat in wrapped SOL, the hat swaps on Meteora, and the vault program's `sweep` returns what the hat did not spend, all in one transaction. Holders who trade elsewhere are ordinary public wallets.
- **What an observer can see.** Amounts, the coins each hat holds, and the vault's deposits and payments are public on chain. What the chain does not show is which wallet a hat belongs to. HatDex itself does know, because its ledger records whose hats are whose.

## Custody, stated plainly

- **The vault program holds users' SOL.** Whoever holds the vault's **operator key** can pay that SOL to any address. The vault's **admin** can replace the operator. There is no pause, no withdrawal cap, no time lock, and no instruction that pays out without the operator's signature, so **users depend on HatDex to withdraw.** The protection HatDex chose is a published proof of reserves: `publish_reserves` stores each statement on chain beside the vault's balance as measured at that moment, so a shortfall is published, not hidden.
- **The exchange program holds no HatDex balance.** No instruction lets the config admin, the upgrade authority, the relayer or the vault operator move a position's coins or SOL, or a market's reserve. Tests prove both (`admin_powers_stop_at_their_bounds_and_never_reach_funds`, `the_vault_operator_can_move_no_position_and_no_market`). The exchange has no pause either.
- The config admin can change only three things: the fee rate (hard ceiling 200 bps in code), the virtual reserve for coins created afterwards (1 to 1,000 SOL in code) and the fee recipient. Existing markets keep their terms.
- **Coins never leave their market's vault except to a position.** After `create_coin` the Token-2022 mint has no mint authority, no freeze authority and no metadata update authority. The vault token account is owned by the market PDA.
- `collect_fees` is permissionless: state fixes both the destination (`config.fee_recipient`) and the amount (`market.fees_unclaimed`).
- **The upgrade authority can replace either program, and with it every rule above.**

## Instructions

**Exchange** (`hatdex`): `initialize_config`, `update_config`, `create_coin`, `buy`, `sell`, `withdraw_quote`, `withdraw_quote_all`, `collect_fees`.
**Vault** (`hatdex_vault`): `initialize`, `update_authorities`, `deposit`, `return_funds`, `pay`, `publish_reserves`, `sweep`.

Each instruction's accounts, arguments, checks, effects, events and errors are specified in **[`docs/program.md`](docs/program.md)**. Byte layouts (discriminators, account offsets, events, error numbers) are frozen in `packages/contracts` in [hat-sdk](https://github.com/hatdex/hat-sdk). The JSON vectors the tests compare against are copied here in [`packages/contracts/vectors`](packages/contracts/vectors).

### How the two programs meet

They never call each other. Instead they share transactions, which the SDK builds and HatDex's operator service co-signs:

| Sequence | Instructions | Signers | What moves |
| --- | --- | --- | --- |
| DEP | `vault.deposit(account, amount)` | wallet | wallet → vault |
| BUY | `vault.pay(fund_holder)` to the hat; `hatdex.buy` | relayer, operator, hat | vault → hat → market; the hat ends where it started |
| SELL | `hatdex.sell`; `hatdex.withdraw_quote_all(0)` to the vault | relayer, hat | market → position → vault, in one transaction |
| CREATE | `vault.pay(fund_holder)`; `hatdex.create_coin`; `hatdex.buy` | relayer, operator, hat | vault → creator hat → rents and market |
| WD | `vault.pay(withdrawal)` with a relayer fee | relayer, operator | vault → destination, relayer repaid |
| MOVE | `hatdex.withdraw_quote_all` to the vault, or `vault.return_funds` with a relayer fee | relayer, hat | position or hat → vault, relayer repaid |
| POR | `vault.publish_reserves` | relayer, operator | nothing; the program measures the vault |
| Router (hybrid) | `vault.pay(fund_wrapped)`; Meteora swap signed by the hat; `vault.sweep` | relayer, operator, hat | vault → hat → Meteora pool; leftovers → vault |

The vault program never inspects the rest of a transaction. Checking that a `fund_holder` payment is spent by the trade beside it, and that a router trade has the exact allowed shape on a pool under HatDex's config, is the operator service's job before it co-signs.

## Repository layout

```
programs/
  hatdex/              the exchange program (curve, Token-2022 coin creation, positions)
  hatdex-vault/        the vault program (pooled SOL, payments, reserves statements, sweep)
  tests/               LiteSVM test suite on the built .so files (its own Cargo workspace)
  scripts/             build.sh, verify.sh, fetch-fixtures.sh
  Anchor.toml, Cargo.toml, Cargo.lock
packages/contracts/    the vectors and error tables the tests check the programs against
  vectors/             accounts, events, instructions, PDAs and curve cases (JSON)
  src/                 errors.ts, vault.ts and meteora.ts, read by the tests
scripts/               fetch-mainnet-fixtures.mjs and its pinned manifest (read-only mainnet reads)
docs/
  program.md           the specification of both programs
  evidence/programs/router/   the router transactions as run on Meteora's mainnet bytes (written by the tests)
```

## Build and test

### Requirements

| Tool | Version | Notes |
| --- | --- | --- |
| `cargo-build-sbf` | **4.5.0+** | Ships in the [Agave 4.4.1 release](https://github.com/anza-xyz/agave/releases/tag/v4.4.1). Emits SBPFv3 |
| platform-tools | **v1.58** | Pinned in each crate's `[package.metadata.solana]`. `cargo-build-sbf` downloads it if it is missing |
| Rust (host) | **1.97.1+** | For the LiteSVM 0.18.2 test crate |
| Node.js | 22+ | Only for fetching the mainnet fixtures |

`anchor-lang` is pinned at `=1.2.2`. You do not need the Anchor CLI: the build calls `cargo-build-sbf` directly. If you do use `anchor build`, pass `--tools-version v1.58`, because Anchor 1.2.2 otherwise forces v1.57 and the bytes will differ.

> Tip: to keep your machine's active Solana release untouched, unpack the Agave 4.4.1 tarball anywhere and put its `bin/` first on `PATH` for these commands.

### Build

```bash
bash programs/scripts/build.sh
# hatdex        368296 bytes  sha256 0f958e6419391a3c1ced3feabb569485d2696d742b5a76af18fe4c6ceb142b8e
# hatdex_vault  284040 bytes  sha256 8a4b00260c9b74512dec413dd74a23b46bbb81d7636302f1e345fd415a9a9954
```

The output goes to `target/programs/deploy/` (set `HATDEX_TARGET` to change it). The hashes above are what this commit produces with cargo-build-sbf 4.5.0 and platform-tools v1.58.

### Test

The router tests run HatDex's transactions against **Meteora's real program bytes**, dumped read-only from mainnet and checked against the sha256 hashes pinned in [`scripts/mainnet-fixtures.json`](scripts/mainnet-fixtures.json). Fetch them once:

```bash
HATDEX_FIXTURES_RPC_URL=https://api.mainnet-beta.solana.com bash programs/scripts/fetch-fixtures.sh
# reads accounts only and sends nothing; writes .fixtures/mainnet (git-ignored)
```

Then build and run the whole suite:

```bash
bash programs/scripts/verify.sh
```

`verify.sh` builds both programs, loads the `.so` files into LiteSVM at their program ids with the mainnet feature set and mainnet rent, and runs every test. Its exit status is the gate. It also writes the measured compute budgets to `target/programs/budgets.json`.

## Tests

There are 39 tests, all run on the built bytes. The harness checks every landed transaction in every test: no event is written to the logs, and each event is a self-CPI that names only its own program's event authority.

| File | Tests | What they pin |
| --- | --- | --- |
| [`tests/program.rs`](programs/tests/tests/program.rs) | 20 | Every PDA, instruction, account, event and error number byte for byte against the vectors; every curve case and a 300-step walk; money invariants after each of 500 steps of a multi-hat walk; refusals by error number with the target unchanged; spoofed accounts; admin bounds; config initialised once and only by the upgrade authority; pre-funded addresses; `withdraw_quote_all` equal to `withdraw_quote` of the whole credit across 56 cases |
| [`tests/vault.rs`](programs/tests/tests/vault.rs) | 11 | The vault run on the exact vector bytes emits the exact vector events; initialise once; operator hand-over; every refusal by error name, each followed by its positive control; every error raised by name and number; spoofs; a sweep of nothing and a sweep that names the vault as payer; `publish_reserves` stores the vault as measured, including a shortfall; a 400-step seeded walk where vault lamports always equal before + deposits + returns + sweeps − payments − relayer fees |
| [`tests/flows.rs`](programs/tests/tests/flows.rs) | 3 | Every sequence above, on both programs together, balances to the lamport: hats end where they started, the relayer is made whole, vault lamports equal the sum of the books, no transaction holds a wallet and a hat. The vault operator can reach no position and no market. The compute budgets |
| [`tests/router.rs`](programs/tests/tests/router.rs) | 5 | Hybrid creation, router buys and sells on the curve and on the graduated DAMM v2 pool, a partial fill past the curve's cap, and migration, all on Meteora's mainnet bytes. A buy without its sweep leaves lamports on the hat. A pool under another config still executes, which is why the operator's venue check is what stops it. Meteora constants re-derived |

## Compute budgets

Measured by `budgets_per_instruction_and_per_sequence` (LiteSVM 0.18.2, mainnet feature set and rent). The test is deterministic. Each instruction was measured alone, in a legacy transaction:

| Instruction | Compute units | Loaded account bytes |
| --- | ---: | ---: |
| `hatdex.create_coin` | 46,463 | 985,083 |
| `hatdex.buy`, creating the position / existing | 14,905 / 12,799 | 369,062 / 369,248 |
| `hatdex.sell`, partial / all | 11,655 / 11,657 | 369,099 |
| `hatdex.withdraw_quote(_all)`, keeping / closing the position | 11,175 / 10,907 | 369,163 / 369,269 |
| `hatdex.collect_fees` | 9,301 | 369,197 |
| `hatdex.update_config` | 6,498 | 368,789 |
| `vault.initialize` | 12,056 | 284,398 |
| `vault.deposit` | 8,157 | 284,568 |
| `vault.return_funds`, with a relayer fee | 10,060 | 284,632 |
| `vault.pay`, no relayer fee / with one | 7,692 / 7,899 | 284,547 |
| `vault.publish_reserves` | 9,128 | 284,665 |
| `vault.sweep`, nothing to move / no relayer fee / with one | 7,151 / 8,639 / 10,275 | 284,568 / 284,632 / 284,632 |

Each sequence was measured in the format it is sent in: version 1 with both compute limits set when relayed, legacy when the wallet signs.

| Sequence | Format | Signatures | Network fee (lamports) | Compute units | Loaded account bytes |
| --- | --- | ---: | ---: | ---: | ---: |
| DEP | legacy, wallet-signed | 1 | 5,000 | 8,157 | 284,568 |
| BUY, a hat's first | v1, relayed | 3 | 15,000 | 24,203 | 653,417 |
| BUY, repeat | v1, relayed | 3 | 15,000 | 22,098 | 653,603 |
| SELL, partial / all | v1, relayed | 2 | 10,000 | 23,028 / 22,760 | 369,269 |
| CREATE with a first buy | v1, relayed | 3 | 15,000 | 70,674 | 1,269,438 |
| WD | v1, relayed | 2 | 10,000 | 7,899 | 284,483 |
| MOVE, credit / hat lamports | v1, relayed | 2 | 10,000 | 11,369 / 10,060 | 369,269 / 284,632 |
| POR | v1, relayed | 2 | 10,000 | 9,128 | 284,665 |

**Address searches.** The figures assume each address was found on the first try (bump 255). `hatdex.buy` searches the position address, and `hatdex.create_coin` searches the mint, market and base vault addresses. Each extra try costs **1,500 compute units**. The client derives these addresses itself, so it knows every bump before it sends: add 1,500 × (255 − bump) per searched address. The SDK sets its limits from these figures with a margin of two.

## Design choices worth knowing

- **Token-2022 instructions are built by hand** ([`token2022.rs`](programs/hatdex/src/token2022.rs)), so the exchange depends on `anchor-lang` alone. Each layout is pinned against the bundled Token-2022 binary by `create_coin_makes_a_confined_mint_vault_and_market`. The mint carries only MetadataPointer and TokenMetadata.
- **PDAs are created by top-up, allocate and assign**, not by Anchor's `init`. That way an address someone pre-funded with lamports still creates, on every runtime.
- **The curve** ([`curve.rs`](programs/hatdex/src/curve.rs)) mirrors `packages/contracts/src/curve.ts` exactly: platform fee rounded up, coins out and lamports out rounded down. The program must reproduce every case in `vectors/curve.json`.
- **No embedded rent or fee constants.** Rent is read from the Rent sysvar at execution.
- **Every account is validated before the first write**: owner, discriminator, exact size, layout version, and seeds at the stored bump. Arithmetic is checked everywhere.
- **No IDL is generated.** Clients build from the frozen layouts in hat-sdk. The crates are `cdylib` only, so LTO stays on.
- **Events go out by `emit_cpi!`** through each program's own event authority, never through the logs. No event carries a wallet.
- Errors raised by Anchor's own constraints keep Anchor's numbers (seeds 2006, owner 3007, discriminator 3002, declared id 4100). Each program's own errors start at 6000 and are never renumbered. The two programs' custom numbers overlap, so key an error by program id and number.

## Related

- **[hatdex/hat-sdk](https://github.com/hatdex/hat-sdk)**: the TypeScript SDK (trading key and hats, transaction builders, the vault rail, flows, the reserves check) and the frozen contracts (byte layouts, curve maths, test vectors) these programs are tested against.

## License

No license has been chosen yet. Until one is added, all rights are reserved by the authors.
