// Wire format of the HatDex vault program (crate hatdex_vault, HATDEX_VAULT_PROGRAM_ID).
//
// The vault is where HatDex holds users' SOL (D-15, pooled custody). It is one
// program-owned account whose lamports above its rent are the pooled balance.
// Who is owed what is HatDex's ledger (services/ledger), not chain state.
//
// What the program does:
//   deposit          a wallet pays SOL in and names the HatDex account to credit
//   return_funds     a hat pays stray lamports back in, and the relayer its fee; names nobody
//   sweep            a hat sends every lamport it holds back in, and the relayer its fee, with
//                    the request's reference (2026-11-28, D-27): how a router trade on a
//                    hybrid coin returns sale proceeds, unspent SOL and temporary rent
//   pay              the operator pays SOL out: to a hat for a trade, to a hat's
//                    wrapped-SOL token account for a router trade, to a withdrawal
//                    address, to HatDex's Rings treasury, or to the operator
//   publish_reserves the operator records a proof-of-reserves statement; the
//                    program measures the vault itself and stores that figure beside it
//
// What it never does: hold or move a coin, or touch a position. Those belong to
// the exchange program and to each holder's own key.
//
// Custody, stated plainly: whoever holds the operator key can pay the vault's
// SOL anywhere. The admin can replace the operator. There is no pause, no cap
// and no exit that works without the operator (decisions.md, P-1 to P-3).
//
// docs/program.md states each instruction's checks and effects.

import { type Address, ByteReader, ByteWriter, bytesEqual, concatBytes, hexDecode } from '../bytes.ts';
import { LAYOUT_VERSION } from './constants.ts';
import { EVENT_IX_TAG } from './events.ts';
import type { AccountSlot } from './instructions.ts';

const text = new TextEncoder();

export const VAULT_SEEDS = {
  vault: text.encode('vault'),
  reserves: text.encode('reserves'),
  eventAuthority: text.encode('__event_authority'),
} as const;

export const vaultPdaSeeds = {
  vault: (): Uint8Array[] => [VAULT_SEEDS.vault],
  reserves: (): Uint8Array[] => [VAULT_SEEDS.reserves],
  eventAuthority: (): Uint8Array[] => [VAULT_SEEDS.eventAuthority],
} as const;

/** Exact account sizes in bytes, discriminator included. */
export const VAULT_ACCOUNT_SIZE = {
  vault: 106,
  reserves: 118,
} as const;

export const VAULT_INSTRUCTION_DISCRIMINATOR = {
  initialize: hexDecode('afaf6d1f0d989bed'),
  updateAuthorities: hexDecode('afe48912af46dca5'),
  deposit: hexDecode('f223c68952e1f2b6'),
  returnFunds: hexDecode('dc6877caba012d5a'),
  sweep: hexDecode('2817eaaf0e3d9ab1'),
  pay: hexDecode('7712d841c0757adc'),
  publishReserves: hexDecode('2f05ad2f53426acd'),
} as const;

export type VaultInstructionName = keyof typeof VAULT_INSTRUCTION_DISCRIMINATOR;

export const VAULT_INSTRUCTION_RUST_NAME: Record<VaultInstructionName, string> = {
  initialize: 'initialize',
  updateAuthorities: 'update_authorities',
  deposit: 'deposit',
  returnFunds: 'return_funds',
  sweep: 'sweep',
  pay: 'pay',
  publishReserves: 'publish_reserves',
};

export const VAULT_ACCOUNT_DISCRIMINATOR = {
  vault: hexDecode('d308e82b02987577'),
  reserves: hexDecode('32e5e05f980b7b34'),
} as const;

export const VAULT_EVENT_DISCRIMINATOR = {
  deposited: hexDecode('6f8d1a2da1236439'),
  fundsReturned: hexDecode('3867c2c2d178da42'),
  swept: hexDecode('fe8a09c6c03da587'),
  paid: hexDecode('f0c111eeeed281eb'),
  reservesPublished: hexDecode('60e25652d1beb39d'),
  authoritiesUpdated: hexDecode('432924b4df54dd4c'),
} as const;

export type VaultEventName = keyof typeof VAULT_EVENT_DISCRIMINATOR;

export const VAULT_EVENT_RUST_NAME: Record<VaultEventName, string> = {
  deposited: 'Deposited',
  fundsReturned: 'FundsReturned',
  swept: 'Swept',
  paid: 'Paid',
  reservesPublished: 'ReservesPublished',
  authoritiesUpdated: 'AuthoritiesUpdated',
};

/** Anchor custom errors of the vault program, from 6000 in declaration order. Never renumbered. */
export const VAULT_ERROR = {
  Unauthorized: 6000,
  InvalidProgramData: 6001,
  ZeroAmount: 6002,
  InsufficientVault: 6003,
  InvalidPayKind: 6004,
  RelayerAccountRequired: 6005,
  AccountMismatch: 6006,
  SeqOutOfOrder: 6007,
  SlotOutOfRange: 6008,
  MathOverflow: 6009,
  UnsupportedVersion: 6010,
  InsufficientPayer: 6011,
} as const;

export type VaultErrorName = keyof typeof VAULT_ERROR;

export const VAULT_ERROR_MEANING: Record<VaultErrorName, string> = {
  Unauthorized: 'The signer is not the admin or operator this instruction requires.',
  InvalidProgramData: 'The ProgramData account does not belong to this program or names another upgrade authority.',
  ZeroAmount: 'An amount that must be positive is zero.',
  InsufficientVault: 'The vault holds less above its rent than amount + relayer_fee.',
  InvalidPayKind: 'kind is not one of PAY_KIND.',
  RelayerAccountRequired: 'relayer_fee is positive but no relayer account was passed.',
  AccountMismatch: 'An account is not the one its seeds or the instruction require (for example the recipient is the vault).',
  SeqOutOfOrder: 'seq is not the stored seq plus one.',
  SlotOutOfRange: 'as_of_slot is before the previous statement or after the current slot.',
  MathOverflow: 'Checked arithmetic failed. This indicates a bug, not a user error.',
  UnsupportedVersion: 'The account has a layout version this program does not read.',
  InsufficientPayer: 'sweep: the payer holds fewer lamports than relayer_fee.',
};

export function vaultErrorName(code: number): VaultErrorName | null {
  for (const [name, value] of Object.entries(VAULT_ERROR)) {
    if (value === code) return name as VaultErrorName;
  }
  return null;
}

/**
 * Why the operator pays. Stored in the Paid event so every lamport that leaves
 * the vault is typed on chain and matches one ledger row by `reference`.
 */
export const PAY_KIND = {
  /** To a hat, in the same transaction as the trade it funds. */
  fundHolder: 0,
  /** To the address a user asked to withdraw to. */
  withdrawal: 1,
  /** To HatDex's own Rings funding account: an aggregate rebalance, never one user's amount. */
  treasury: 2,
  /** Operator equity leaving the vault. The ledger refuses more than it has booked as equity. */
  operator: 3,
  /**
   * To the wrapped-SOL token account of a hat that signs the same transaction: the SOL a router trade
   * swaps on a hybrid coin's venue (D-27, 2026-11-28). The program pays any recipient; that it is the
   * signing hat's own associated token account for WRAPPED_SOL_MINT is the signer's check (signer.ts).
   */
  fundWrapped: 4,
} as const;
export type PayKindName = keyof typeof PAY_KIND;

const slot = (name: string, signer: boolean, writable: boolean, optional = false): AccountSlot =>
  optional ? { name, signer, writable, optional } : { name, signer, writable };

/** Account order per instruction. An optional slot takes the vault program id to mean "none". */
export const VAULT_INSTRUCTION_ACCOUNTS: Record<VaultInstructionName, readonly AccountSlot[]> = {
  initialize: [
    slot('authority', true, true), // the program's upgrade authority; pays both rents
    slot('vault', false, true),
    slot('reserves', false, true),
    slot('program', false, false),
    slot('program_data', false, false),
    slot('system_program', false, false),
  ],
  updateAuthorities: [
    slot('admin', true, false),
    slot('vault', false, true),
    slot('event_authority', false, false),
    slot('program', false, false),
  ],
  deposit: [
    slot('funder', true, true), // the user's wallet
    slot('vault', false, true),
    slot('system_program', false, false),
    slot('event_authority', false, false),
    slot('program', false, false),
  ],
  returnFunds: [
    slot('payer', true, true), // a hat
    slot('relayer', false, true, true), // added 2026-11-28: receives relayer_fee from the hat
    slot('vault', false, true),
    slot('system_program', false, false),
    slot('event_authority', false, false),
    slot('program', false, false),
  ],
  sweep: [
    slot('payer', true, true), // a hat: ends with no lamports
    slot('relayer', false, true, true), // receives relayer_fee from the hat
    slot('vault', false, true),
    slot('system_program', false, false),
    slot('event_authority', false, false),
    slot('program', false, false),
  ],
  pay: [
    slot('operator', true, false),
    slot('relayer', false, true, true),
    slot('vault', false, true),
    slot('recipient', false, true),
    slot('event_authority', false, false),
    slot('program', false, false),
  ],
  publishReserves: [
    slot('operator', true, false),
    slot('vault', false, false),
    slot('reserves', false, true),
    slot('event_authority', false, false),
    slot('program', false, false),
  ],
};

/** PDA ["vault"]. 106 bytes. Pooled SOL = lamports - rent_exempt_minimum(106). */
export interface VaultAccount {
  version: number; //   offset 8,  u8
  bump: number; //      offset 9,  u8
  admin: Address; //    offset 10, Pubkey. May replace the admin and the operator. Nothing else.
  operator: Address; // offset 42, Pubkey. Signs pay and publish_reserves.
  //                    offset 74, [u8; 32] reserved, zero.
}

/** PDA ["reserves"]. 118 bytes. The latest proof-of-reserves statement. History is the ReservesPublished events. */
export interface ReservesAccount {
  version: number; //           offset 8,  u8
  bump: number; //              offset 9,  u8
  seq: bigint; //               offset 10, u64. 0 before the first statement, then 1, 2, ...
  asOfSlot: bigint; //          offset 18, u64. Chain events up to this slot are in the ledger the statement was cut from.
  liabilitiesTotal: bigint; //  offset 26, u64 lamports. Sum of every leaf: what the ledger owes.
  leafCount: number; //         offset 34, u32
  root: Uint8Array; //          offset 38, [u8; 32]. Merkle-sum root (reserves.ts).
  treasuryClaimed: bigint; //   offset 70, u64 lamports HatDex says it holds in Rings. HatDex's statement; no chain check exists for it.
  vaultLamports: bigint; //     offset 78, u64. Measured by the program when it stored this: vault lamports minus rent.
  publishedSlot: bigint; //     offset 86, u64
  publishedAt: bigint; //       offset 94, i64 unix seconds
  //                            offset 102, [u8; 16] reserved, zero.
}

export const RESERVES_OFFSET = { seq: 10, asOfSlot: 18, liabilitiesTotal: 26, leafCount: 34, root: 38, vaultLamports: 78 } as const;

export interface VaultInitializeArgs {
  admin: Address;
  operator: Address;
}

/** Each field: null leaves the stored value unchanged. */
export interface VaultUpdateAuthoritiesArgs {
  admin: Address | null;
  operator: Address | null;
}

export interface VaultDepositArgs {
  /** The HatDex account key to credit (keys.ts, "account"). Public: it ties this wallet to that account key, and to nothing on chain after it. */
  account: Address;
  amount: bigint; // u64 lamports
}

export interface VaultReturnFundsArgs {
  /** Lamports the vault receives. */
  amount: bigint; // u64 lamports
  /** Lamports the hat pays the relayer beside it, on top of amount. 0 with no relayer. Added 2026-11-28. */
  relayerFee: bigint;
}

/**
 * sweep: the payer sends relayer_fee to the relayer and every other lamport it holds to the vault,
 * and ends with none. No amount is passed: the program measures it, so a swap's exact output need
 * not be known when the transaction is signed. The amount may be zero (a buy that spent everything).
 */
export interface VaultSweepArgs {
  /** Lamports the payer pays the relayer first. 0 with no relayer. */
  relayerFee: bigint;
  /** The request this settles: the 16 bytes of its clientRef UUID. */
  reference: Uint8Array;
}

export interface VaultPayArgs {
  kind: number; // u8, PAY_KIND
  /** Lamports sent to recipient. */
  amount: bigint;
  /** Lamports sent to the relayer, on top of amount. 0 with no relayer. */
  relayerFee: bigint;
  /** The ledger request this payment settles: the 16 bytes of its clientRef UUID. */
  reference: Uint8Array;
}

export interface VaultPublishReservesArgs {
  seq: bigint;
  asOfSlot: bigint;
  liabilitiesTotal: bigint;
  leafCount: number;
  root: Uint8Array; // [u8; 32]
  treasuryClaimed: bigint;
}

const start = (name: VaultInstructionName): ByteWriter => new ByteWriter().bytes(VAULT_INSTRUCTION_DISCRIMINATOR[name]);

export function encodeVaultInitialize(a: VaultInitializeArgs): Uint8Array {
  return start('initialize').address(a.admin).address(a.operator).finish();
}

export function encodeVaultUpdateAuthorities(a: VaultUpdateAuthoritiesArgs): Uint8Array {
  return start('updateAuthorities')
    .option(a.admin, (w, v) => w.address(v))
    .option(a.operator, (w, v) => w.address(v))
    .finish();
}

export function encodeVaultDeposit(a: VaultDepositArgs): Uint8Array {
  return start('deposit').address(a.account).u64(a.amount).finish();
}

export function encodeVaultReturnFunds(a: VaultReturnFundsArgs): Uint8Array {
  return start('returnFunds').u64(a.amount).u64(a.relayerFee).finish();
}

export function encodeVaultSweep(a: VaultSweepArgs): Uint8Array {
  return start('sweep').u64(a.relayerFee).fixed(a.reference, 16).finish();
}

export function encodeVaultPay(a: VaultPayArgs): Uint8Array {
  return start('pay').u8(a.kind).u64(a.amount).u64(a.relayerFee).fixed(a.reference, 16).finish();
}

export function encodeVaultPublishReserves(a: VaultPublishReservesArgs): Uint8Array {
  return start('publishReserves')
    .u64(a.seq)
    .u64(a.asOfSlot)
    .u64(a.liabilitiesTotal)
    .u32(a.leafCount)
    .fixed(a.root, 32)
    .u64(a.treasuryClaimed)
    .finish();
}

export type DecodedVaultInstruction =
  | { name: 'initialize'; args: VaultInitializeArgs }
  | { name: 'updateAuthorities'; args: VaultUpdateAuthoritiesArgs }
  | { name: 'deposit'; args: VaultDepositArgs }
  | { name: 'returnFunds'; args: VaultReturnFundsArgs }
  | { name: 'sweep'; args: VaultSweepArgs }
  | { name: 'pay'; args: VaultPayArgs }
  | { name: 'publishReserves'; args: VaultPublishReservesArgs };

/** Strict decoder: unknown discriminators and trailing bytes are errors. The relayer validates with this. */
export function decodeVaultInstruction(data: Uint8Array): DecodedVaultInstruction {
  if (data.length < 8) throw new Error('instruction data shorter than a discriminator');
  const head = data.subarray(0, 8);
  const r = new ByteReader(data);
  r.bytes(8);
  const is = (name: VaultInstructionName): boolean => bytesEqual(head, VAULT_INSTRUCTION_DISCRIMINATOR[name]);
  let decoded: DecodedVaultInstruction;
  if (is('initialize')) {
    decoded = { name: 'initialize', args: { admin: r.address(), operator: r.address() } };
  } else if (is('updateAuthorities')) {
    decoded = { name: 'updateAuthorities', args: { admin: r.option((x) => x.address()), operator: r.option((x) => x.address()) } };
  } else if (is('deposit')) {
    decoded = { name: 'deposit', args: { account: r.address(), amount: r.u64() } };
  } else if (is('returnFunds')) {
    decoded = { name: 'returnFunds', args: { amount: r.u64(), relayerFee: r.u64() } };
  } else if (is('sweep')) {
    decoded = { name: 'sweep', args: { relayerFee: r.u64(), reference: r.bytes(16) } };
  } else if (is('pay')) {
    decoded = { name: 'pay', args: { kind: r.u8(), amount: r.u64(), relayerFee: r.u64(), reference: r.bytes(16) } };
  } else if (is('publishReserves')) {
    decoded = {
      name: 'publishReserves',
      args: {
        seq: r.u64(),
        asOfSlot: r.u64(),
        liabilitiesTotal: r.u64(),
        leafCount: r.u32(),
        root: r.bytes(32),
        treasuryClaimed: r.u64(),
      },
    };
  } else {
    throw new Error('unknown vault instruction discriminator');
  }
  r.end();
  return decoded;
}

function sized(data: Uint8Array, size: number, disc: Uint8Array, name: string): ByteReader {
  if (data.length !== size) throw new Error(`${name}: expected ${size} bytes, got ${data.length}`);
  if (!bytesEqual(data.subarray(0, 8), disc)) throw new Error(`${name}: wrong discriminator`);
  const r = new ByteReader(data);
  r.bytes(8);
  return r;
}

export function decodeVault(data: Uint8Array): VaultAccount {
  const r = sized(data, VAULT_ACCOUNT_SIZE.vault, VAULT_ACCOUNT_DISCRIMINATOR.vault, 'Vault');
  const version = r.u8();
  if (version !== LAYOUT_VERSION) throw new Error(`Vault: unsupported layout version ${version}`);
  const account: VaultAccount = { version, bump: r.u8(), admin: r.address(), operator: r.address() };
  r.bytes(32);
  r.end();
  return account;
}

export function encodeVault(a: VaultAccount): Uint8Array {
  return new ByteWriter()
    .bytes(VAULT_ACCOUNT_DISCRIMINATOR.vault)
    .u8(a.version)
    .u8(a.bump)
    .address(a.admin)
    .address(a.operator)
    .bytes(new Uint8Array(32))
    .finish();
}

export function decodeReserves(data: Uint8Array): ReservesAccount {
  const r = sized(data, VAULT_ACCOUNT_SIZE.reserves, VAULT_ACCOUNT_DISCRIMINATOR.reserves, 'Reserves');
  const version = r.u8();
  if (version !== LAYOUT_VERSION) throw new Error(`Reserves: unsupported layout version ${version}`);
  const account: ReservesAccount = {
    version,
    bump: r.u8(),
    seq: r.u64(),
    asOfSlot: r.u64(),
    liabilitiesTotal: r.u64(),
    leafCount: r.u32(),
    root: r.bytes(32),
    treasuryClaimed: r.u64(),
    vaultLamports: r.u64(),
    publishedSlot: r.u64(),
    publishedAt: r.i64(),
  };
  r.bytes(16);
  r.end();
  return account;
}

export function encodeReserves(a: ReservesAccount): Uint8Array {
  return new ByteWriter()
    .bytes(VAULT_ACCOUNT_DISCRIMINATOR.reserves)
    .u8(a.version)
    .u8(a.bump)
    .u64(a.seq)
    .u64(a.asOfSlot)
    .u64(a.liabilitiesTotal)
    .u32(a.leafCount)
    .fixed(a.root, 32)
    .u64(a.treasuryClaimed)
    .u64(a.vaultLamports)
    .u64(a.publishedSlot)
    .i64(a.publishedAt)
    .bytes(new Uint8Array(16))
    .finish();
}

/** `vaultLamportsAfter` and `vaultLamports` always mean the vault's lamports minus its rent: the pooled SOL. */
export interface DepositedEvent {
  account: Address;
  amount: bigint;
  vaultLamportsAfter: bigint;
  timestamp: bigint; // i64 unix seconds
}

export interface FundsReturnedEvent {
  payer: Address;
  amount: bigint;
  vaultLamportsAfter: bigint;
  timestamp: bigint;
}

/** `amount` is what the vault received, as the program measured it: the payer's lamports less relayer_fee. */
export interface SweptEvent {
  payer: Address;
  amount: bigint;
  relayerFee: bigint;
  reference: Uint8Array; // [u8; 16]
  vaultLamportsAfter: bigint;
  timestamp: bigint;
}

export interface PaidEvent {
  kind: number; // u8, PAY_KIND
  recipient: Address;
  amount: bigint;
  relayerFee: bigint;
  reference: Uint8Array; // [u8; 16]
  vaultLamportsAfter: bigint;
  timestamp: bigint;
}

export interface ReservesPublishedEvent {
  seq: bigint;
  asOfSlot: bigint;
  liabilitiesTotal: bigint;
  leafCount: number; // u32
  root: Uint8Array; // [u8; 32]
  treasuryClaimed: bigint;
  vaultLamports: bigint;
  timestamp: bigint;
}

export interface AuthoritiesUpdatedEvent {
  admin: Address;
  operator: Address;
  timestamp: bigint;
}

export type VaultEvent =
  | { name: 'deposited'; data: DepositedEvent }
  | { name: 'fundsReturned'; data: FundsReturnedEvent }
  | { name: 'swept'; data: SweptEvent }
  | { name: 'paid'; data: PaidEvent }
  | { name: 'reservesPublished'; data: ReservesPublishedEvent }
  | { name: 'authoritiesUpdated'; data: AuthoritiesUpdatedEvent };

function vaultEventBody(event: VaultEvent): Uint8Array {
  const w = new ByteWriter();
  switch (event.name) {
    case 'deposited': {
      const e = event.data;
      w.address(e.account).u64(e.amount).u64(e.vaultLamportsAfter).i64(e.timestamp);
      break;
    }
    case 'fundsReturned': {
      const e = event.data;
      w.address(e.payer).u64(e.amount).u64(e.vaultLamportsAfter).i64(e.timestamp);
      break;
    }
    case 'swept': {
      const e = event.data;
      w.address(e.payer).u64(e.amount).u64(e.relayerFee).fixed(e.reference, 16).u64(e.vaultLamportsAfter).i64(e.timestamp);
      break;
    }
    case 'paid': {
      const e = event.data;
      w.u8(e.kind).address(e.recipient).u64(e.amount).u64(e.relayerFee).fixed(e.reference, 16).u64(e.vaultLamportsAfter).i64(e.timestamp);
      break;
    }
    case 'reservesPublished': {
      const e = event.data;
      w.u64(e.seq).u64(e.asOfSlot).u64(e.liabilitiesTotal).u32(e.leafCount).fixed(e.root, 32);
      w.u64(e.treasuryClaimed).u64(e.vaultLamports).i64(e.timestamp);
      break;
    }
    case 'authoritiesUpdated': {
      const e = event.data;
      w.address(e.admin).address(e.operator).i64(e.timestamp);
      break;
    }
  }
  return w.finish();
}

/** The full inner-instruction data for a vault event: EVENT_IX_TAG + discriminator + Borsh body. */
export function encodeVaultEventInstructionData(event: VaultEvent): Uint8Array {
  return concatBytes(EVENT_IX_TAG, VAULT_EVENT_DISCRIMINATOR[event.name], vaultEventBody(event));
}

/**
 * Decodes inner-instruction data of the vault program. Null when it is not a
 * vault event; throws when it is one but malformed. The caller must already
 * have checked that the inner instruction's program is the vault program.
 */
export function decodeVaultEventInstructionData(data: Uint8Array): VaultEvent | null {
  if (data.length < 16 || !bytesEqual(data.subarray(0, 8), EVENT_IX_TAG)) return null;
  const disc = data.subarray(8, 16);
  const r = new ByteReader(data);
  r.bytes(16);
  let event: VaultEvent;
  if (bytesEqual(disc, VAULT_EVENT_DISCRIMINATOR.deposited)) {
    event = { name: 'deposited', data: { account: r.address(), amount: r.u64(), vaultLamportsAfter: r.u64(), timestamp: r.i64() } };
  } else if (bytesEqual(disc, VAULT_EVENT_DISCRIMINATOR.fundsReturned)) {
    event = { name: 'fundsReturned', data: { payer: r.address(), amount: r.u64(), vaultLamportsAfter: r.u64(), timestamp: r.i64() } };
  } else if (bytesEqual(disc, VAULT_EVENT_DISCRIMINATOR.swept)) {
    event = {
      name: 'swept',
      data: { payer: r.address(), amount: r.u64(), relayerFee: r.u64(), reference: r.bytes(16), vaultLamportsAfter: r.u64(), timestamp: r.i64() },
    };
  } else if (bytesEqual(disc, VAULT_EVENT_DISCRIMINATOR.paid)) {
    event = {
      name: 'paid',
      data: {
        kind: r.u8(),
        recipient: r.address(),
        amount: r.u64(),
        relayerFee: r.u64(),
        reference: r.bytes(16),
        vaultLamportsAfter: r.u64(),
        timestamp: r.i64(),
      },
    };
  } else if (bytesEqual(disc, VAULT_EVENT_DISCRIMINATOR.reservesPublished)) {
    event = {
      name: 'reservesPublished',
      data: {
        seq: r.u64(),
        asOfSlot: r.u64(),
        liabilitiesTotal: r.u64(),
        leafCount: r.u32(),
        root: r.bytes(32),
        treasuryClaimed: r.u64(),
        vaultLamports: r.u64(),
        timestamp: r.i64(),
      },
    };
  } else if (bytesEqual(disc, VAULT_EVENT_DISCRIMINATOR.authoritiesUpdated)) {
    event = { name: 'authoritiesUpdated', data: { admin: r.address(), operator: r.address(), timestamp: r.i64() } };
  } else {
    return null;
  }
  r.end();
  return event;
}
