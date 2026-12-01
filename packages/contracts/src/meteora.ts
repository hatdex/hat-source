// The bytes of the hybrid launch mode (D-27, 2026-11-28): the programs HatDex
// does not own that a router trade calls, the exact instructions it may carry,
// and how each is encoded and strictly decoded. One implementation for both
// ends: the SDK builds with these, the signer decodes and refuses with these.
//
// A hybrid coin lives on Meteora's Dynamic Bonding Curve (DBC) under HatDex's
// config, then on the DAMM v2 pool that curve graduates into. A hat trades it
// with its own token accounts; the vault funds the hat and is paid back in the
// same transaction (program/vault.ts: pay kind fund_wrapped, and sweep).
//
// Sources, read 2026-11-28: the IDLs inside @meteora-ag/dynamic-bonding-curve-sdk
// 1.5.13 (dynamic_bonding_curve 0.2.1) and @meteora-ag/cp-amm-sdk 1.4.9 (cp_amm
// 0.2.4), and read-only mainnet account reads at slot 475,084,259 (METEORA_FACTS).
// Both programs are upgradeable by Meteora, so every layout here is confirmed by
// the programs task's in-process proof on the bytes dumped from mainnet
// (docs/contracts/router.md) before anything is built on it, and again by the
// mainnet simulation. A difference is a contract change request, never a guess.
//
// Meteora's own SDK is used in Node only: by the launch command, to build and
// verify HatDex's config, and by tests as the reference client these bytes are
// compared with. It is never in the site bundle (C-39).

import { type Address, ByteReader, ByteWriter, bytesEqual, hexDecode } from './bytes.ts';
import { PRICE_SCALE } from './curve.ts';
import type { AccountSlot } from './program/instructions.ts';

export const METEORA_DBC_PROGRAM_ID: Address = 'dbcij3LWUppWqq96dh6gJWwBifmcGfLSB5D4DuSMaqN';
export const METEORA_DAMM_V2_PROGRAM_ID: Address = 'cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG';
/** PDA ["pool_authority"] of each program: the owner of every pool's token vaults. */
export const METEORA_DBC_POOL_AUTHORITY: Address = 'FhVo3mqL8PW5pH5U2CN4XE33DokiyZnUwuGpH2hmHLuM';
export const METEORA_DAMM_V2_POOL_AUTHORITY: Address = 'HLnpSz9h2S4hiLQ43rnSD9XkcUThA7B8hQMKmDaiTLcC';
/** The DAMM v2 config a DBC pool with the customizable migration fee option (6) graduates under. */
export const METEORA_DAMM_V2_MIGRATION_CONFIG: Address = 'A8gMrEPJkacWkcb3DGwtJwTe16HktSEfvwtuDh2MCtck';

export const TOKEN_PROGRAM_ID: Address = 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA';
export const ASSOCIATED_TOKEN_PROGRAM_ID: Address = 'ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL';
/** Wrapped SOL: the quote token of every hybrid coin. An SPL Token mint. */
export const WRAPPED_SOL_MINT: Address = 'So11111111111111111111111111111111111111112';

/**
 * What mainnet showed on 2026-11-28 (read-only). Not a pin: Meteora can upgrade
 * both programs. scripts/fetch-mainnet-fixtures.mjs dumps the bytes and checks
 * them against scripts/mainnet-fixtures.json; doctor and the signer's health
 * report the deploy slot they see beside these (docs/contracts/router.md,
 * "When Meteora upgrades").
 */
export const METEORA_FACTS = {
  readAt: '2026-11-28',
  slot: 475_084_259,
  upgradeAuthority: 'JADaUV8kvDpDbJr55wxXJHVaBS3VCj8thZZHjfeuCVLd',
  dbc: {
    programData: 'HUfnSSiJxgspQm6C1rkqv6L3XgVtn7AESApgCQpCXCYh',
    lastDeploySlot: 457_502_600,
    /** The program bytes as `solana program dump` writes them (padding included) and their sha256. */
    bytes: 2_326_577,
    sha256: 'e2bfc853c1a1778dd8ee40ea9a0f3edf5587442360c57c685e7e3024ad0cad47',
  },
  dammV2: {
    programData: 'AUh8bm2XsMfex3KjYGcM3G4uBqUNSDw6HEhWaWMYnyPH',
    lastDeploySlot: 457_080_014,
    bytes: 2_174_352,
    sha256: '967ff9fb161eec2e62f66d2c899100739fb747c445f697b8625c86b31b9a2022',
  },
  /** SPL Token and the Associated Token program cannot be upgraded; Token-2022 can (authority AeLmXCbPaQHGWRLr2saFsEVfmMNuKnxRAbWCT9P5twgz). */
  immutable: ['TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA', 'ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL'],
} as const;

const text = new TextEncoder();

/** PDA seeds. Two mints in a pool address are ordered: the larger 32 bytes first (compared as big-endian byte strings). */
export const meteoraPdaSeeds = {
  eventAuthority: (): Uint8Array[] => [text.encode('__event_authority')],
  poolAuthority: (): Uint8Array[] => [text.encode('pool_authority')],
  /** DBC virtual pool: ["pool", config, max(base, quote), min(base, quote)] under the DBC program. */
  dbcPool: (config: Uint8Array, largerMint: Uint8Array, smallerMint: Uint8Array): Uint8Array[] => [text.encode('pool'), config, largerMint, smallerMint],
  /** A pool's token vault, on either program: ["token_vault", mint, pool]. */
  tokenVault: (mint: Uint8Array, pool: Uint8Array): Uint8Array[] => [text.encode('token_vault'), mint, pool],
  /** The DAMM v2 pool a DBC pool graduates into: ["pool", damm config, max(mints), min(mints)] under the DAMM v2 program. */
  dammV2Pool: (dammConfig: Uint8Array, largerMint: Uint8Array, smallerMint: Uint8Array): Uint8Array[] => [text.encode('pool'), dammConfig, largerMint, smallerMint],
  /** An associated token account, under the Associated Token program: [owner, token program, mint]. */
  associatedToken: (owner: Uint8Array, tokenProgram: Uint8Array, mint: Uint8Array): Uint8Array[] => [owner, tokenProgram, mint],
} as const;

/** Orders two 32-byte mints as the pool seeds need them. */
export function orderMints(a: Uint8Array, b: Uint8Array): { larger: Uint8Array; smaller: Uint8Array } {
  for (let i = 0; i < 32; i++) {
    if (a[i]! !== b[i]!) return a[i]! > b[i]! ? { larger: a, smaller: b } : { larger: b, smaller: a };
  }
  throw new Error('a pool needs two different mints');
}

// ---------------------------------------------------------------------------
// Instructions. Discriminators are Anchor's sha256("global:<name>")[..8].
// ---------------------------------------------------------------------------

export const METEORA_INSTRUCTION_DISCRIMINATOR = {
  /** DBC and DAMM v2 both name their swap "swap2"; the program id tells them apart. */
  swap2: hexDecode('414b3f4ceb5b5b88'),
  /** DBC initialize_virtual_pool_with_token2022: creates the mint (with its metadata), the pool and its vaults. */
  initializeVirtualPoolWithToken2022: hexDecode('a976334e916edc9b'),
  /** DBC create_config. Sent only by the launch command. Never relayed. */
  createConfig: hexDecode('c9cff3724b6f2fbd'),
  /** DBC migration_damm_v2. Sent only by the graduate command. Never relayed. */
  migrationDammV2: hexDecode('9ca9e66735e45040'),
} as const;

/** Anchor event discriminators, after EVENT_IX_TAG, in the self-CPI inner instruction. EvtSwap2 has one discriminator and two layouts: one per program. */
export const METEORA_EVENT_DISCRIMINATOR = {
  evtSwap2: hexDecode('bd4233a826507599'),
  evtInitializePool: hexDecode('e432f655cb428625'),
  evtCurveComplete: hexDecode('e5e756549c864b18'),
} as const;

const slot = (name: string, signer: boolean, writable: boolean, optional = false): AccountSlot =>
  optional ? { name, signer, writable, optional } : { name, signer, writable };

/** DBC swap2. An optional slot takes the DBC program id to mean "none". The router never passes a referral account. */
export const DBC_SWAP2_ACCOUNTS: readonly AccountSlot[] = [
  slot('pool_authority', false, false), // METEORA_DBC_POOL_AUTHORITY
  slot('config', false, false), // HatDex's config (HATDEX_DBC_CONFIG)
  slot('pool', false, true),
  slot('input_token_account', false, true), // the hat's own associated token account
  slot('output_token_account', false, true), // the hat's own associated token account
  slot('base_vault', false, true),
  slot('quote_vault', false, true),
  slot('base_mint', false, false),
  slot('quote_mint', false, false), // WRAPPED_SOL_MINT
  slot('payer', true, false), // the hat
  slot('token_base_program', false, false),
  slot('token_quote_program', false, false), // TOKEN_PROGRAM_ID
  slot('referral_token_account', false, true, true), // always "none"
  slot('event_authority', false, false),
  slot('program', false, false),
];

/** DAMM v2 swap2, on the pool a hybrid coin graduated into. Token A is the coin, token B wrapped SOL, as the DBC migration creates the pool. */
export const DAMM_V2_SWAP2_ACCOUNTS: readonly AccountSlot[] = [
  slot('pool_authority', false, false), // METEORA_DAMM_V2_POOL_AUTHORITY
  slot('pool', false, true),
  slot('input_token_account', false, true),
  slot('output_token_account', false, true),
  slot('token_a_vault', false, true),
  slot('token_b_vault', false, true),
  slot('token_a_mint', false, false),
  slot('token_b_mint', false, false),
  slot('payer', true, false), // the hat
  slot('token_a_program', false, false),
  slot('token_b_program', false, false),
  slot('referral_token_account', false, true, true), // always "none"
  slot('event_authority', false, false),
  slot('program', false, false),
];

/** DBC initialize_virtual_pool_with_token2022: a hybrid coin's creation. creator and payer are the hat; base_mint is a key made in the browser for this one signature. */
export const DBC_INITIALIZE_POOL_ACCOUNTS: readonly AccountSlot[] = [
  slot('config', false, false), // HatDex's config
  slot('pool_authority', false, false),
  slot('creator', true, false), // the hat
  slot('base_mint', true, true), // the new mint
  slot('quote_mint', false, false), // WRAPPED_SOL_MINT
  slot('pool', false, true),
  slot('base_vault', false, true),
  slot('quote_vault', false, true),
  slot('payer', true, true), // the hat, funded by the vault in the same transaction
  slot('token_quote_program', false, false),
  slot('token_program', false, false), // TOKEN_2022_PROGRAM_ID
  slot('system_program', false, false),
  slot('event_authority', false, false),
  slot('program', false, false),
];

export const SWAP_MODE = {
  /** amount0 in, at least amount1 out. Fails when the curve cannot take all of amount0. Sells, and every trade on a graduated pool. */
  exactIn: 0,
  /** As exactIn, but a buy that would overfill the curve fills what is left and leaves the rest with the buyer. Every buy on the curve. */
  partialFill: 1,
  /** Not used by the router. */
  exactOut: 2,
} as const;

/** DBC's EvtSwap2.trade_direction. */
export const DBC_TRADE_DIRECTION = { baseToQuote: 0, quoteToBase: 1 } as const;

export interface Swap2Args {
  /** Amount in. */
  amount0: bigint;
  /** Minimum amount out. */
  amount1: bigint;
  swapMode: number;
}

export function encodeSwap2(a: Swap2Args): Uint8Array {
  return new ByteWriter().bytes(METEORA_INSTRUCTION_DISCRIMINATOR.swap2).u64(a.amount0).u64(a.amount1).u8(a.swapMode).finish();
}

/** Strict: the discriminator, 17 bytes of arguments, nothing after, and a swap mode the router uses. */
export function decodeSwap2(data: Uint8Array): Swap2Args {
  if (data.length < 8 || !bytesEqual(data.subarray(0, 8), METEORA_INSTRUCTION_DISCRIMINATOR.swap2)) throw new Error('not a swap2 instruction');
  const r = new ByteReader(data);
  r.bytes(8);
  const args = { amount0: r.u64(), amount1: r.u64(), swapMode: r.u8() };
  r.end();
  if (args.swapMode !== SWAP_MODE.exactIn && args.swapMode !== SWAP_MODE.partialFill) throw new Error('swap2: a swap mode the router does not use');
  return args;
}

export interface InitializeVirtualPoolArgs {
  name: string;
  symbol: string;
  uri: string;
}

export function encodeInitializeVirtualPool(a: InitializeVirtualPoolArgs): Uint8Array {
  return new ByteWriter().bytes(METEORA_INSTRUCTION_DISCRIMINATOR.initializeVirtualPoolWithToken2022).string(a.name).string(a.symbol).string(a.uri).finish();
}

export function decodeInitializeVirtualPool(data: Uint8Array): InitializeVirtualPoolArgs {
  if (data.length < 8 || !bytesEqual(data.subarray(0, 8), METEORA_INSTRUCTION_DISCRIMINATOR.initializeVirtualPoolWithToken2022)) {
    throw new Error('not an initialize_virtual_pool_with_token2022 instruction');
  }
  const r = new ByteReader(data);
  r.bytes(8);
  const args = { name: r.string(), symbol: r.string(), uri: r.string() };
  r.end();
  return args;
}

// The three token-program instructions a router trade carries, and no other.

/** Associated Token program, CreateIdempotent: one byte. Accounts: payer (signer, writable), the account, its owner, the mint, the System program, the token program. */
export const ATA_CREATE_IDEMPOTENT_DATA: Uint8Array = Uint8Array.of(1);
export const ATA_CREATE_ACCOUNTS: readonly AccountSlot[] = [
  slot('payer', true, true),
  slot('associated_token', false, true),
  slot('owner', false, false),
  slot('mint', false, false),
  slot('system_program', false, false),
  slot('token_program', false, false),
];

/** SPL Token and Token-2022 share these two tags and layouts. */
export const TOKEN_INSTRUCTION_TAG = { closeAccount: 9, syncNative: 17 } as const;
/** SyncNative: accounts [the wrapped-SOL account (writable)]. */
export const TOKEN_SYNC_NATIVE_ACCOUNTS: readonly AccountSlot[] = [slot('account', false, true)];
/** CloseAccount: accounts [the account (writable), the destination (writable), the owner (signer)]. */
export const TOKEN_CLOSE_ACCOUNT_ACCOUNTS: readonly AccountSlot[] = [slot('account', false, true), slot('destination', false, true), slot('owner', true, false)];

export type RouterTokenInstruction = 'sync_native' | 'close_account';

/** Strict: exactly one byte, one of the two tags. Transfer, Approve, SetAuthority, Burn and everything else throw. */
export function decodeRouterTokenInstruction(data: Uint8Array): RouterTokenInstruction {
  if (data.length !== 1) throw new Error('a token instruction the router does not carry');
  if (data[0] === TOKEN_INSTRUCTION_TAG.syncNative) return 'sync_native';
  if (data[0] === TOKEN_INSTRUCTION_TAG.closeAccount) return 'close_account';
  throw new Error('a token instruction the router does not carry');
}

/** Strict: the Associated Token program's CreateIdempotent and nothing else (not Create, not RecoverNested). */
export function isAtaCreateIdempotent(data: Uint8Array): boolean {
  return data.length === 1 && data[0] === 1;
}

// ---------------------------------------------------------------------------
// Events the indexer and the quote read. Bodies follow EVENT_IX_TAG and the
// discriminator, as with HatDex's own events.
// ---------------------------------------------------------------------------

/** DBC's EvtSwap2 body. Amounts are raw units: lamports for wrapped SOL, base units for the coin. */
export interface DbcSwapEvent {
  pool: Address;
  config: Address;
  /** DBC_TRADE_DIRECTION. quoteToBase is a buy. */
  tradeDirection: number;
  hasReferral: boolean;
  params: Swap2Args;
  /** What the trader gave, trading fee included. */
  includedFeeInputAmount: bigint;
  excludedFeeInputAmount: bigint;
  /** Input a partial fill did not use; it never left the trader. */
  amountLeft: bigint;
  outputAmount: bigint;
  /** Q64.64 square root of the price (wrapped SOL per coin, raw units) after the trade. */
  nextSqrtPrice: bigint;
  tradingFee: bigint;
  protocolFee: bigint;
  referralFee: bigint;
  /** Wrapped SOL the curve holds after the trade, and what it must reach to graduate. */
  quoteReserveAmount: bigint;
  migrationThreshold: bigint;
  currentTimestamp: bigint;
}

/** Decodes the body of a DBC EvtSwap2 (the bytes after the 16-byte tag and discriminator). Strict: trailing bytes throw. */
export function decodeDbcSwapEventBody(body: Uint8Array): DbcSwapEvent {
  const r = new ByteReader(body);
  const event: DbcSwapEvent = {
    pool: r.address(),
    config: r.address(),
    tradeDirection: r.u8(),
    hasReferral: r.bool(),
    params: { amount0: r.u64(), amount1: r.u64(), swapMode: r.u8() },
    includedFeeInputAmount: r.u64(),
    excludedFeeInputAmount: r.u64(),
    amountLeft: r.u64(),
    outputAmount: r.u64(),
    nextSqrtPrice: r.u128(),
    tradingFee: r.u64(),
    protocolFee: r.u64(),
    referralFee: r.u64(),
    quoteReserveAmount: r.u64(),
    migrationThreshold: r.u64(),
    currentTimestamp: r.u64(),
  };
  r.end();
  return event;
}

export function encodeDbcSwapEventBody(e: DbcSwapEvent): Uint8Array {
  return new ByteWriter()
    .address(e.pool)
    .address(e.config)
    .u8(e.tradeDirection)
    .bool(e.hasReferral)
    .u64(e.params.amount0)
    .u64(e.params.amount1)
    .u8(e.params.swapMode)
    .u64(e.includedFeeInputAmount)
    .u64(e.excludedFeeInputAmount)
    .u64(e.amountLeft)
    .u64(e.outputAmount)
    .u128(e.nextSqrtPrice)
    .u64(e.tradingFee)
    .u64(e.protocolFee)
    .u64(e.referralFee)
    .u64(e.quoteReserveAmount)
    .u64(e.migrationThreshold)
    .u64(e.currentTimestamp)
    .finish();
}

// ---------------------------------------------------------------------------
// Price and market cap of a hybrid coin, from the pool's Q64.64 square-root
// price (wrapped SOL per coin, both in raw units). The same two figures a
// private-only coin gets from its curve (curve.ts), so candles, the headline
// and the board read one way for both modes.
// ---------------------------------------------------------------------------

const Q128 = 1n << 128n;

/** Market cap in lamports: floor(sqrtPrice^2 * baseSupply / 2^128). baseSupply in base units. */
export function marketCapFromSqrtPrice(sqrtPriceX64: bigint, baseSupply: bigint): bigint {
  if (sqrtPriceX64 < 0n || baseSupply < 0n) throw new RangeError('negative input');
  return (sqrtPriceX64 * sqrtPriceX64 * baseSupply) / Q128;
}

/** Lamports per whole coin times PRICE_SCALE: floor(sqrtPrice^2 * 10^decimals * PRICE_SCALE / 2^128). */
export function priceScaledFromSqrtPrice(sqrtPriceX64: bigint, baseDecimals: number): bigint {
  if (sqrtPriceX64 < 0n) throw new RangeError('negative input');
  if (!Number.isInteger(baseDecimals) || baseDecimals < 0 || baseDecimals > 18) throw new RangeError('decimals out of range');
  return (sqrtPriceX64 * sqrtPriceX64 * 10n ** BigInt(baseDecimals) * PRICE_SCALE) / Q128;
}

/** Progress of a curve toward graduation in basis points, rounded down, capped at 10,000. */
export function graduationProgressBps(quoteReserve: bigint, migrationThreshold: bigint): number {
  if (migrationThreshold <= 0n) throw new RangeError('a threshold is positive');
  if (quoteReserve <= 0n) return 0;
  const bps = (quoteReserve * 10_000n) / migrationThreshold;
  return bps >= 10_000n ? 10_000 : Number(bps);
}

// ---------------------------------------------------------------------------
// HatDex's DBC config (D-27). One config, quoted in wrapped SOL, for every
// hybrid coin (C-41). A config is permanent: the launch command builds it from
// these terms, simulates its creation, creates it, and compares every field of
// the on-chain account with what it built before it prints the address.
// The terms are the architect's defaults until the owner confirms them
// (decisions.md, O-22); a later config changes them for later coins only.
// ---------------------------------------------------------------------------

export const HATDEX_DBC_CONFIG_TERMS = {
  quoteMint: WRAPPED_SOL_MINT,
  /** Token-2022, 6 decimals, 1,000,000,000 coins, fixed supply, no mint authority, metadata fixed: the same coin shape as a private-only coin. */
  tokenType: 1,
  tokenDecimal: 6,
  totalSupply: 1_000_000_000_000_000n,
  fixedTokenSupply: true,
  tokenUpdateAuthorityImmutable: true,
  /** A coin opens at the private-only curve's launch value and graduates at this market cap, both in lamports. The raise the two imply is about 86 SOL; the command prints the exact figure. */
  startMarketCapLamports: 30_000_000_000n,
  graduationMarketCapLamports: 400_000_000_000n,
  /** 1% of each trade, flat, taken in wrapped SOL (collect fee mode 0). Meteora keeps a fifth of it; HatDex's fee claimer receives the rest. No opening window. */
  tradeFeeBps: 100,
  antiSniper: null,
  /** A buy inside the creation transaction pays the base fee. */
  enableFirstSwapWithMinFee: true,
  /** Graduates into DAMM v2 with the launch's own fee (migration option 1, fee option 6), liquidity locked for good in the partner's name, nothing to the creator. */
  migrationOption: 1,
  migrationFeeOption: 6,
  partnerLockedLpPercentage: 100,
  partnerLpPercentage: 0,
  creatorLockedLpPercentage: 0,
  creatorLpPercentage: 0,
  creatorTradingFeePercentage: 0,
  migrationFeePercentage: 0,
  /** No fee to create a pool. */
  poolCreationFeeLamports: 0n,
  /** Activation by timestamp (1), so a coin trades from its creation. */
  activationType: 1,
} as const;

/** Whose address a config names. On mainnet both are the owner key (D-25: it "receives fees" and is "HatDex's DBC config authority"). */
export interface HatDexDbcConfigRoles {
  feeClaimer: Address;
  leftoverReceiver: Address;
}
