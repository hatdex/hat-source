# hatdex_vault

The HatDex vault program: the SOL HatDex holds for its users, and the proof-of-reserves statements.

| | |
| --- | --- |
| Id (every cluster) | `HatVsBbuFH5T81iiw9U6qPVEC3JK9ijQV5NWJboX4PKc` (`declare_id!`, checked by `both_programs_refuse_to_run_at_another_address`) |
| Status | **Not audited.** Run on a local chain and in-process tests only; not deployed on mainnet |
| Upgrades | Upgradeable by its upgrade authority |
| Interface | `vault.ts` and the vectors in [hat-sdk](https://github.com/hatdex/hat-sdk) (`packages/contracts`); prose in [`docs/program.md`](../../docs/program.md) |
| Build | Anchor 1.2.2, `cargo-build-sbf` 4.5.0, platform-tools v1.58, SBPFv3 (`../scripts/build.sh`) |

## Custody, stated plainly

- **Whoever holds the operator key can pay the vault's SOL to any address.** That is the custody power, and `pay` is its only instruction.
- **The admin can replace the operator** (`update_authorities`), and so reach the same power. The admin has no other power.
- **There is no pause, no cap, no time lock and no instruction that pays out without the operator's signature.** Users depend on HatDex to withdraw. An offline exit, withdrawal caps and a pause switch were considered and not chosen; none of them is here, in part or in whole. The protection HatDex chose is a published proof of reserves (`publish_reserves`).
- **The program's upgrade authority can replace this code, and with it every rule here.**
- The program holds no coin and touches no market or position: those are the exchange program's and each holder's hat's.
- If the operator key is lost and the admin cannot replace it, no instruction can move the vault's SOL; only an upgrade could.

"Vault lamports" below, and every event field named `vault_lamports*`, means the Vault account's lamports minus its rent-exempt minimum, read from the Rent sysvar when the instruction runs. No rent figure is embedded. The account never falls below that minimum, and only `pay` lowers its lamports.

## Instructions

Data is the 8-byte discriminator `sha256("global:<name>")[0..8]` then Borsh arguments. Events go out by `emit_cpi!` through this program's own event authority `["__event_authority"]` (`83ySroiBd6znmhp6KM61ds8BfVaUhPvwcvTzaCPCc3tM`); none carries a funder or a wallet. Every account is validated before the first write: owner, discriminator, exact size, layout version, seeds at the stored bump.

| Instruction | Discriminator | Arguments | Accounts, in order | Refusals |
| --- | --- | --- | --- | --- |
| `initialize` | `afaf6d1f0d989bed` | `admin: Pubkey, operator: Pubkey` | authority (signer, writable, pays both rents), vault (writable, created), reserves (writable, created), program, program_data, system_program | `InvalidProgramData` (program or ProgramData not this program's), `Unauthorized` (signer is not the upgrade authority), `AccountMismatch` (already initialised) |
| `update_authorities` | `afe48912af46dca5` | `admin: Option<Pubkey>, operator: Option<Pubkey>` | admin (signer), vault (writable), event_authority, program | `Unauthorized` (signer is not `vault.admin`) |
| `deposit` | `f223c68952e1f2b6` | `account: Pubkey, amount: u64` | funder (signer, writable), vault (writable), system_program, event_authority, program | `ZeroAmount` |
| `return_funds` | `dc6877caba012d5a` | `amount: u64, relayer_fee: u64` (the fee added 2026-11-28) | payer (signer, writable; a hat), relayer (writable; this program's id means none; paid `relayer_fee` by the payer), vault (writable), system_program, event_authority, program | `ZeroAmount`, `RelayerAccountRequired`, `AccountMismatch` (the vault as relayer) |
| `pay` | `7712d841c0757adc` | `kind: u8, amount: u64, relayer_fee: u64, reference: [u8; 16]` | operator (signer), relayer (writable; this program's id means none), vault (writable), recipient (writable, any account), event_authority, program | `Unauthorized` (not `vault.operator`), `InvalidPayKind` (kind above 3), `ZeroAmount`, `RelayerAccountRequired`, `AccountMismatch` (the vault as recipient or relayer), `InsufficientVault` (amount + relayer_fee above vault lamports, a sum that overflows included) |
| `publish_reserves` | `2f05ad2f53426acd` | `seq: u64, as_of_slot: u64, liabilities_total: u64, leaf_count: u32, root: [u8; 32], treasury_claimed: u64` | operator (signer), vault (read only), reserves (writable), event_authority, program | `Unauthorized`, `SeqOutOfOrder` (not stored seq + 1), `SlotOutOfRange` (before the stored `as_of_slot` or after the current slot), `MathOverflow` (stored seq at `u64::MAX`) |

`kind` is `PAY_KIND`: 0 `fund_holder` (to a hat, in the transaction of the trade it funds), 1 `withdrawal`, 2 `treasury` (HatDex's Rings funding account), 3 `operator` (operator equity). The program does not look at the rest of the transaction: that a `fund_holder` payment is spent by the trade beside it is the operator service's check before it co-signs. `publish_reserves` refuses nothing about the figures: a statement whose total exceeds the vault is stored as it is, so a shortfall is published, not hidden.

## Accounts

| Account | Seeds | Address | Size | Layout (offsets) |
| --- | --- | --- | --- | --- |
| Vault | `["vault"]` | `GVAvA2PuVz8ow9FdzghbqtLmwBRkSoL9QHkV2ZNvMyZ7` (bump 255) | 106 | discriminator `d308e82b02987577` 0; version 8; bump 9; admin 10; operator 42; reserved 74..106 |
| Reserves | `["reserves"]` | `5737me4wH4U4id6G4kpTk1agMDB125rcNyPGkmji1hGY` (bump 255) | 118 | discriminator `32e5e05f980b7b34` 0; version 8; bump 9; seq 10; as_of_slot 18; liabilities_total 26; leaf_count 34 (u32); root 38; treasury_claimed 70; vault_lamports 78; published_slot 86; published_at 94 (i64); reserved 102..118 |

Both load only at version 1 and their exact size. The pooled SOL is the Vault's own lamports above its rent: the program keeps no balance field that could disagree with them.

## Events

| Event | Discriminator | Fields |
| --- | --- | --- |
| `Deposited` | `6f8d1a2da1236439` | account, amount, vault_lamports_after, timestamp |
| `FundsReturned` | `3867c2c2d178da42` | payer, amount, vault_lamports_after, timestamp |
| `Paid` | `f0c111eeeed281eb` | kind, recipient, amount, relayer_fee, reference, vault_lamports_after, timestamp |
| `ReservesPublished` | `60e25652d1beb39d` | seq, as_of_slot, liabilities_total, leaf_count, root, treasury_claimed, vault_lamports, timestamp |
| `AuthoritiesUpdated` | `432924b4df54dd4c` | admin, operator, timestamp (the values after the change) |

Inner-instruction data is `e445a52e51cb9a1d` + discriminator + Borsh body.

## Errors

Anchor custom errors, numbered from 6000 in this order, never renumbered: `Unauthorized` 6000, `InvalidProgramData` 6001, `ZeroAmount` 6002, `InsufficientVault` 6003, `InvalidPayKind` 6004, `RelayerAccountRequired` 6005, `AccountMismatch` 6006, `SeqOutOfOrder` 6007, `SlotOutOfRange` 6008, `MathOverflow` 6009, `UnsupportedVersion` 6010. Anchor's own constraint errors keep their numbers (seeds 2006, owner 3007, discriminator 3002, declared id 4100). Custom numbers overlap with the exchange's: key an error by program id and number.

## Money invariant

After every instruction: vault lamports == vault lamports before + deposits + returns − payments − relayer fees, plus any lamports sent to the vault from outside an instruction of this program (an exchange `withdraw_quote_all` to the vault, or a plain transfer); each event's `vault_lamports*` equals the account; the account is at or above its rent-exempt minimum. Proven on the built bytes by `the_vault_moves_only_by_its_own_instructions_in_a_seeded_walk` and by `the_design_sequences_on_both_programs_balance_to_the_lamport` (see the [repository README](../../README.md#tests)).

## Compute

Measured per instruction and per sequence in the [repository README](../../README.md#compute-budgets).
