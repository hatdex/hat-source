# Specification: the HatDex programs

The byte-level definition is `packages/contracts/src/program/*.ts` in [hat-sdk](https://github.com/hatdex/hat-sdk); the shared vectors are `packages/contracts/vectors/*.json` (copied into this repository for the program tests). This file states what each instruction checks and does. Where prose and those files differ on a byte, the files win.

Two programs, both Anchor 1.2.2, built for SBPFv3 with platform-tools v1.58:

| Program | Crate | Id (every cluster) |
| --- | --- | --- |
| HatDex exchange | `programs/hatdex` (`hatdex`) | `HatSsFUmSXSEpmpYTSeraUeAsahyurRouAdxb3k7m5Kc` |
| HatDex vault: users' pooled SOL and the reserves statements | `programs/hatdex-vault` (`hatdex_vault`) | `HatVsBbuFH5T81iiw9U6qPVEC3JK9ijQV5NWJboX4PKc` |

Deploy keypairs are never in this repository. A test asserts each crate's `declare_id!` equals the id above.

## Wire format

- Instruction data: 8-byte discriminator `sha256("global:<snake_case name>")[0..8]`, then Borsh arguments in the order listed.
- Account data: 8-byte discriminator `sha256("account:<Name>")[0..8]`, then the fields at the exact offsets in `accounts.ts`, including the padding byte and reserved bytes. Sizes: Config 156, Market 280, Position 122; vault program: Vault 106, Reserves 118. An account loads only at its exact size and at `version == 1`.
- Events: `emit_cpi!`. Inner-instruction data is `e445a52e51cb9a1d` + `sha256("event:<Name>")[0..8]` + Borsh body, with the event authority PDA `["__event_authority"]`. No event is written to logs. Events never contain a wallet.
- Errors: Anchor custom errors from 6000 in the order of `errors.ts`. Never renumbered.
- If Anchor's defaults would produce different bytes, override them explicitly (`#[instruction(discriminator = ...)]`, `#[account(discriminator = ...)]`, `#[event(discriminator = ...)]`) so the bytes above hold.

## Addresses

| Account | Seeds (program: hatdex) | Notes |
| --- | --- | --- |
| Config | `["config"]` | One per program |
| Mint | `["mint", coin_id[16]]` | Token-2022 mint; `coin_id` is 16 random bytes from the creator |
| Market | `["market", mint]` | Also holds the curve's SOL as its own lamports |
| Base vault | `["base_vault", mint]` | Token-2022 token account, authority = Market |
| Position | `["position", mint, hat]` | Also holds the hat's unswept SOL as its own lamports |
| Event authority | `["__event_authority"]` | Anchor's |

Every PDA is checked at its stored canonical bump. A Position's `mint` and `hat` and a Market's `mint` are cross-checked against the accounts passed on every call.

## Rules that hold for every instruction

1. Validate every account before the first write, each failure with its own error: signer and writability, program ids, owner, discriminator, size, version, stored relations, seeds and bump.
2. Checked arithmetic on every balance and reserve; `MathOverflow` on failure. `trades_count`, `volume_quote` and `coin_count` saturate.
3. Money invariants, asserted by tests after every instruction:
   - Coin: `market.base_reserve + sum(position.base_amount over the mint) == market.base_supply == base vault token balance`.
   - Market SOL: `market lamports == rent_exempt_minimum(280) + quote_reserve + fees_unclaimed`.
   - Position SOL: `position lamports == rent_exempt_minimum(122) + quote_credit`.
   - Lamports sent to a Market or Position from outside are never counted and never paid out.
4. Rounding: platform fee up; coins out down; lamports out down. The formulas are `packages/contracts/src/curve.ts`; the program's results must equal `vectors/curve.json` case by case.
5. No instruction of the exchange lets the admin, the upgrade authority, the relayer or the vault operator move a position's coins or SOL, or a market's reserve. There is no pause. Custody of users' SOL is the vault program's alone (below).
6. The `relayer` slot is optional. `relayer_fee > 0` requires it (`RelayerAccountRequired`). It need not sign: the hat's signature over the transaction already fixes its address and fee. Pass the program id to mean "none" (Anchor's `Option<UncheckedAccount>`).
7. The program embeds no rent or fee constant. Rent comes from the Rent sysvar at execution.

## Instructions

### initialize_config

Args: `admin: Pubkey, fee_recipient: Pubkey, trade_fee_bps: u16, default_virtual_quote: u64`.
Accounts: `authority` (signer, writable), `config` (writable, created), `program` (the HatDex program), `program_data` (its ProgramData), `system_program`.

- Only the program's upgrade authority may call it: `program.programdata_address == program_data` and `program_data.upgrade_authority_address == authority`; otherwise `InvalidProgramData` or `Unauthorized`.
- `trade_fee_bps <= 200` (`FeeBpsTooHigh`); `1 SOL <= default_virtual_quote <= 1000 SOL` (`VirtualQuoteOutOfRange`).
- Creates Config with `version = 1`, `coin_count = 0`. Runs once: the account's existence stops a second call.

### update_config

Args: `admin: Option<Pubkey>, fee_recipient: Option<Pubkey>, trade_fee_bps: Option<u16>, default_virtual_quote: Option<u64>`. `None` leaves a field unchanged.
Accounts: `admin` (signer), `config` (writable), `event_authority`, `program`.

- Signer must equal `config.admin` (`Unauthorized`). Same bounds as initialize.
- Changes apply to coins created afterwards. Existing markets keep the fee and virtual reserve they were created with.
- Emits `ConfigUpdated`.

### create_coin

Args: `coin_id: [u8; 16], name: String, symbol: String, uri: String, metadata_hash: [u8; 32], relayer_fee: u64`.
Accounts: `creator_hat` (signer, writable), `relayer` (writable, optional), `config` (writable), `mint` (writable, created), `market` (writable, created), `base_vault` (writable, created), `token_program` (Token-2022), `system_program`, `event_authority`, `program`.

- `name` 1..32 bytes (`InvalidName`), `symbol` 1..10 (`InvalidSymbol`), `uri` 1..200 (`InvalidUri`).
- `creator_hat` pays every rent and the relayer fee.
- Creates the mint: Token-2022, 6 decimals, MetadataPointer pointing at the mint itself, TokenMetadata with `name`, `symbol`, `uri` and no update authority, no freeze authority, no other extension.
- Creates the base vault (authority = Market), mints `base_supply = 1_000_000_000_000_000` into it, then removes the mint authority.
- Creates Market: `trade_fee_bps` and `virtual_quote` copied from Config, `base_reserve = base_supply`, `quote_reserve = 0`, `creator_hat`, `coin_id`, `metadata_hash`, `created_at` and `created_slot` from the clock.
- `config.coin_count += 1` (saturating).
- Pays `relayer_fee` from `creator_hat` to `relayer` when positive.
- Emits `CoinCreated`.
- Creation survives pre-funding: an address that already holds lamports is topped up, allocated and assigned (Anchor `init`).

### buy

Args: `quote_in: u64, min_base_out: u64, relayer_fee: u64`.
Accounts: `hat` (signer, writable), `relayer` (writable, optional), `market` (writable), `position` (writable, created if absent), `system_program`, `event_authority`, `program`.

- `quote_in > 0` (`ZeroAmount`).
- `fee = ceil(quote_in × trade_fee_bps / 10_000)`; `quote_net = quote_in − fee`; `base_out = floor(base_reserve × quote_net / (virtual_quote + quote_reserve + quote_net))`. `quote_net == 0` or `base_out == 0` is `TradeTooSmall`. `base_out < min_base_out` is `SlippageExceeded`.
- Creates the Position if absent (rent from `hat`; `positions_count += 1`), checks it otherwise.
- Transfers `quote_in` lamports from `hat` to `market` (System transfer). `quote_reserve += quote_net`; `fees_unclaimed += fee`; `base_reserve −= base_out`; `position.base_amount += base_out`.
- Pays `relayer_fee` from `hat` to `relayer` when positive.
- Updates `trades_count`, `volume_quote` (by `quote_in`), `position.updated_slot`.
- Emits `Trade { side: 0, base_amount: base_out, quote_gross: quote_in, fee, relayer_fee, quote_net, ... }`.
- The hat must end the transaction with zero lamports or at least the rent-exempt minimum; the runtime enforces it. Clients fund the hat with exactly what the transaction spends.

### sell

Args: `base_in: u64, min_quote_out: u64, relayer_fee: u64`.
Accounts: `hat` (signer), `relayer` (writable, optional), `market` (writable), `position` (writable), `event_authority`, `program`.

- `base_in > 0` (`ZeroAmount`); `base_in <= position.base_amount` (`InsufficientPosition`).
- `quote_gross = floor((virtual_quote + quote_reserve) × base_in / (base_reserve + base_in))`; `fee = ceil(quote_gross × trade_fee_bps / 10_000)`. `quote_gross == 0` or `quote_gross − fee == 0` is `TradeTooSmall`. `relayer_fee > quote_gross − fee` is `RelayerFeeExceedsProceeds`.
- `quote_out = quote_gross − fee − relayer_fee`; `quote_out < min_quote_out` is `SlippageExceeded`.
- `position.base_amount −= base_in`; `base_reserve += base_in`; `quote_reserve −= quote_gross`; `fees_unclaimed += fee`.
- Moves `quote_out` lamports from `market` to `position` and `relayer_fee` from `market` to `relayer`. `position.quote_credit += quote_out`.
- Updates `trades_count`, `volume_quote` (by `quote_gross`), `position.updated_slot`.
- Emits `Trade { side: 1, base_amount: base_in, quote_gross, fee, relayer_fee, quote_net: quote_out, ... }`.
- The position stays open even at zero coins while it holds credit.

### withdraw_quote

Args: `amount: u64, relayer_fee: u64`.
Accounts: `hat` (signer), `relayer` (writable, optional), `market` (writable), `position` (writable), `destination` (writable, any account), `event_authority`, `program`.

- `amount + relayer_fee <= position.quote_credit` (`InsufficientCredit`). `amount + relayer_fee == 0` is allowed only to close a position that holds no coins and no credit; otherwise `ZeroAmount`.
- Moves `amount` from `position` to `destination` and `relayer_fee` to `relayer`; `quote_credit −= amount + relayer_fee`.
- If afterwards `base_amount == 0` and `quote_credit == 0`: close the Position completely (zero the data, move every remaining lamport to `destination`, shrink to zero length, assign to the System program), `positions_count −= 1`, and report the rent in `rent_returned`.
- `destination` may be any account, the vault included.
- Emits `QuoteWithdrawn`.
- `destination` must not be the `market`, the `position` or the `relayer` slot's account (`AccountMismatch`).

### collect_fees

No args. Accounts: `market` (writable), `config`, `fee_recipient` (writable), `event_authority`, `program`.

- Permissionless: the destination and amount are fixed by state, so a caller chooses only the timing.
- `fee_recipient == config.fee_recipient` (`InvalidFeeRecipient`); `fees_unclaimed > 0` (`NothingToCollect`).
- Moves `fees_unclaimed` from `market` to `fee_recipient`, sets it to zero, emits `FeesCollected`.

### withdraw_quote_all

Args: `relayer_fee: u64`.
Accounts: the same slots as `withdraw_quote`: `hat` (signer), `relayer` (writable, optional), `market` (writable), `position` (writable), `destination` (writable, any account), `event_authority`, `program`.

- Sends the position's whole credit: `amount = position.quote_credit − relayer_fee`. `relayer_fee > quote_credit` is `InsufficientCredit`.
- `quote_credit == 0` (so `amount == 0` and `relayer_fee == 0`) is allowed only to close a position that holds no coins; otherwise `ZeroAmount`.
- Everything else is `withdraw_quote`'s: the same moves, the same close rule and `rent_returned`, the same `destination` restrictions, the same `QuoteWithdrawn` event.
- A sale is `sell` followed by `withdraw_quote_all(0)` to the vault in one transaction: whatever the sale credited, at whatever price it filled, leaves in the same transaction, with the position's rent when the sale emptied it.

## Vault program

Crate `programs/hatdex-vault` (`hatdex_vault`), id `HatVsBbuFH5T81iiw9U6qPVEC3JK9ijQV5NWJboX4PKc`. Bytes: `packages/contracts/src/program/vault.ts`. Same wire rules as the exchange (discriminators, `emit_cpi!` events through its own `["__event_authority"]`, errors from 6000 in the order of `VAULT_ERROR`, PDAs created by top up, allocate, assign so a pre-funded address still creates).

It holds users' SOL. **Custody, stated in the crate's README and doc comments:** whoever holds the operator key can pay the vault's SOL anywhere; the admin can replace the operator; there is no pause, no cap and no instruction that pays out without the operator.

| Account | Seeds | Size | Notes |
| --- | --- | --- | --- |
| Vault | `["vault"]` | 106 | Program-owned. Pooled SOL = lamports − rent_exempt_minimum(106). Holds `admin` and `operator` |
| Reserves | `["reserves"]` | 118 | The latest statement. `seq` is 0 until the first |
| Event authority | `["__event_authority"]` | — | Anchor's |

"Vault lamports" below, and in every event field named `vault_lamports*`, means the Vault account's lamports minus its rent-exempt minimum, read from the Rent sysvar at execution.

Rules for every instruction: validate every account before the first write (owner, discriminator, size, version, seeds and stored bump); checked arithmetic, `MathOverflow` on failure; the Vault account's lamports never fall below its rent-exempt minimum; no instruction but `pay` lowers them.

### initialize

Args: `admin: Pubkey, operator: Pubkey`. Accounts: `authority` (signer, writable), `vault` (writable, created), `reserves` (writable, created), `program`, `program_data`, `system_program`.

- Only the program's upgrade authority may call it, checked as the exchange's `initialize_config` does (`InvalidProgramData`, `Unauthorized`). Runs once.
- Creates Vault (`version = 1`) and Reserves (`version = 1`, everything else zero).

### update_authorities

Args: `admin: Option<Pubkey>, operator: Option<Pubkey>`. Accounts: `admin` (signer), `vault` (writable), `event_authority`, `program`.

- Signer must equal `vault.admin` (`Unauthorized`). `None` leaves a field unchanged. Emits `AuthoritiesUpdated`.

### deposit

Args: `account: Pubkey, amount: u64`. Accounts: `funder` (signer, writable), `vault` (writable), `system_program`, `event_authority`, `program`.

- `amount > 0` (`ZeroAmount`). System transfer of `amount` from `funder` to `vault`.
- `account` is the HatDex account key to credit. The program stores nothing about it; it is in the instruction data and the event. Emits `Deposited { account, amount, vault_lamports_after, timestamp }`. The event carries no funder: the ledger reads it from the transaction.
- Anyone may call it. A deposit can be made to any account key.

### return_funds

It takes a relayer fee and slot, as `pay` and the exchange's instructions do, so a relayed MOVE of a hat's stray lamports repays the relayer.

Args: `amount: u64, relayer_fee: u64`. Accounts: `payer` (signer, writable), `relayer` (writable, optional), `vault` (writable), `system_program`, `event_authority`, `program`.

- `amount > 0` (`ZeroAmount`). `relayer_fee > 0` requires the relayer account (`RelayerAccountRequired`); pass the vault program id to mean none. The relayer must not be the vault (`AccountMismatch`). It need not sign: the payer's signature over the transaction fixes its address and the fee.
- System transfer of `amount` from `payer` to `vault`, and of `relayer_fee` from `payer` to `relayer` when positive.
- Emits `FundsReturned { payer, amount, vault_lamports_after, timestamp }` (unchanged: the vault receives `amount` only). Names no account key: a hat uses it, and a hat must never appear with an account key.

### pay

Args: `kind: u8, amount: u64, relayer_fee: u64, reference: [u8; 16]`. Accounts: `operator` (signer), `relayer` (writable, optional), `vault` (writable), `recipient` (writable, any account), `event_authority`, `program`.

- Signer must equal `vault.operator` (`Unauthorized`). `kind` is one of `PAY_KIND` (`InvalidPayKind`). `amount > 0` (`ZeroAmount`).
- `relayer_fee > 0` requires the relayer account (`RelayerAccountRequired`); pass the vault program id to mean none.
- `amount + relayer_fee <= vault lamports` (`InsufficientVault`).
- `recipient` and `relayer` must not be the vault (`AccountMismatch`).
- Moves `amount` to `recipient` and `relayer_fee` to `relayer` by debiting the program-owned Vault account directly.
- Emits `Paid { kind, recipient, amount, relayer_fee, reference, vault_lamports_after, timestamp }`.
- The program does not check what follows it in the transaction. That a `fund_holder` payment is spent by a trade is the operator service's check before it signs.

### publish_reserves

Args: `seq: u64, as_of_slot: u64, liabilities_total: u64, leaf_count: u32, root: [u8; 32], treasury_claimed: u64`. Accounts: `operator` (signer), `vault` (read-only), `reserves` (writable), `event_authority`, `program`.

- Signer must equal `vault.operator`. `seq == reserves.seq + 1` (`SeqOutOfOrder`). `reserves.as_of_slot <= as_of_slot <= current slot` (`SlotOutOfRange`).
- Stores the arguments, and `vault_lamports` as measured now, `published_slot` and `published_at` from the clock.
- Emits `ReservesPublished` with the same fields.
- It refuses nothing about the figures themselves: a statement whose total exceeds the vault is recorded as it is, so a shortfall is published, not hidden.

## What the tests prove

- The shared vectors: every `curve.json` case (named and walk) through the program; every `instructions.json` and `accounts.json` and `events.json` entry byte for byte; the `pda.json` addresses.
- The invariants above after every instruction of a seeded multi-hat walk that reaches: first buy, repeat buy, partial sell, full sell, `withdraw_quote_all` with close, re-entry after close, dust refusals.
- A spoof suite: wrong owner, wrong discriminator, wrong size, wrong mint, another hat's position, a position of another market, a fake market, the same account in two slots.
- Refusals by program and error name, each with a positive control and the target shown unchanged.
- Admin powers: a test per parameter that the ceiling holds, and one proving the admin cannot touch a market's reserve or a position.
- Pre-funded addresses for mint, market, vault and position still create.
- A compute and size budget per instruction, recorded in the [README](../README.md#compute-budgets).
- `withdraw_quote_all`: equals `withdraw_quote` of the whole credit case by case; a sale followed by it in one transaction leaves no credit at any fill price; its refusals.
- Vault: every `instructions.json` `vault` entry, `accounts.json` `vault` and `reserves`, and `events.json` `vaultEvents` entry byte for byte; the vault PDAs in `pda.json`.
- Vault invariants after every instruction of a seeded walk of deposits, returns and payments of every kind: `vault lamports after == before + deposits + returns − payments − relayer fees`, each event's `vault_lamports_after` equals the account, the account never falls below its rent.
- Vault refusals by error name, each with a positive control and the vault unchanged: a stranger or the admin signing `pay`; the old operator after `update_authorities`; a payment above the vault's lamports by one; `relayer_fee` without a relayer, in `pay` and in `return_funds`; the vault as recipient, or as either instruction's relayer; an unknown kind; a zero amount; a stranger calling `update_authorities`; `publish_reserves` with a repeated or skipped `seq`, a slot in the future, a slot before the last.
- `publish_reserves` stores a `vault_lamports` equal to an independent read of the account in the same test, including when the stated total exceeds it.
- The design's sequences on both programs together, to the lamport: BUY, SELL, CREATE with a first buy, WD, MOVE (both ways, the relayer repaid in each). Hats end where they started, the relayer is made whole, the vault's change equals the sum of its events, and no transaction holds a wallet and a hat.
- A test that the exchange's own guarantees are untouched: the vault operator can move no position and no market.

## The vault's part of the router (hybrid coins)

A hybrid coin trades on Meteora's Dynamic Bonding Curve (and, after it graduates, its DAMM v2 pool). HatDex users trade it through the router: the vault pays the user's hat in wrapped SOL, the hat swaps on Meteora, and whatever the hat did not spend is swept back to the vault in the same transaction. The vault program's part is one more pay kind and one instruction. Bytes: `packages/contracts/src/program/vault.ts`; vectors: the `sweep` and `pay (fund_wrapped)` entries of `vectors/instructions.json` and the `Swept` entry of `vectors/events.json`.

### pay, kind fund_wrapped

`PAY_KIND.fundWrapped = 4` is accepted like the other kinds. The recipient is a wrapped-SOL token account, which the program pays as it pays any recipient; that it belongs to a hat that signs the same transaction is the signer's check.

### sweep

Args: `relayer_fee: u64, reference: [u8; 16]`. Accounts: `payer` (signer, writable), `relayer` (writable, optional), `vault` (writable), `system_program`, `event_authority`, `program`.

- `payer lamports >= relayer_fee` (`InsufficientPayer`, 6011). `relayer_fee > 0` requires the relayer account (`RelayerAccountRequired`). Neither the payer nor the relayer is the vault (`AccountMismatch`).
- Moves `relayer_fee` from the payer to the relayer and every other lamport of the payer to the vault. The payer ends with no lamports. The amount moved to the vault may be zero.
- Emits `Swept { payer, amount, relayer_fee, reference, vault_lamports_after, timestamp }`, with `amount` as moved. Names no account key.
- It does not check what came before it in the transaction: that a sweep closes a router trade is the signer's check.

### What the tests prove, beside the above

- The new vector entries byte for byte; `sweep`'s refusals by error name, each with a positive control and the vault unchanged; the vault invariant extended with sweeps (`after == before + deposits + returns + sweeps − payments − relayer fees`); a sweep of exactly the relayer fee (amount zero).
- The in-process proof of the router's transactions on Meteora's dumped bytes, with its evidence (`docs/evidence/programs/router/`) and the pinned offsets.
- The compute and size budget of `sweep` and of each router transaction.
