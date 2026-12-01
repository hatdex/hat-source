// Error numbers of the HatDex exchange program (the vault program's are in vault.ts). Frozen: a number is
// never reused or renumbered. Anchor custom errors start at 6000, in the order
// the Rust enum declares them. Custom codes overlap between programs, so always
// key an error by program id and number.
//
// UnsupportedVersion (6018) is the last number. 6019 to 6026 were joined here on
// 2026-11-30 for launch structures and removed the same day: D-59 (owner,
// 2026-11-30: "no onchain programs..") means the exchange program gains no
// error, and no build of it ever returned one of those numbers.

export const HATDEX_ERROR = {
  Unauthorized: 6000,
  InvalidProgramData: 6001,
  FeeBpsTooHigh: 6002,
  VirtualQuoteOutOfRange: 6003,
  InvalidName: 6004,
  InvalidSymbol: 6005,
  InvalidUri: 6006,
  ZeroAmount: 6007,
  TradeTooSmall: 6008,
  SlippageExceeded: 6009,
  InsufficientPosition: 6010,
  InsufficientCredit: 6011,
  RelayerFeeExceedsProceeds: 6012,
  RelayerAccountRequired: 6013,
  AccountMismatch: 6014,
  InvalidFeeRecipient: 6015,
  NothingToCollect: 6016,
  MathOverflow: 6017,
  UnsupportedVersion: 6018,
} as const;

export type HatdexErrorName = keyof typeof HATDEX_ERROR;

/** What each refusal means, for logs and tests. Interface wording is the web app's (docs/design.md, "Copy"). */
export const HATDEX_ERROR_MEANING: Record<HatdexErrorName, string> = {
  Unauthorized: 'The signer is not the account this instruction requires.',
  InvalidProgramData: 'The ProgramData account does not belong to this program or names another upgrade authority.',
  FeeBpsTooHigh: 'trade_fee_bps is above MAX_TRADE_FEE_BPS.',
  VirtualQuoteOutOfRange: 'default_virtual_quote is outside MIN_VIRTUAL_QUOTE..MAX_VIRTUAL_QUOTE.',
  InvalidName: 'The name is empty or longer than MAX_NAME_BYTES.',
  InvalidSymbol: 'The symbol is empty or longer than MAX_SYMBOL_BYTES.',
  InvalidUri: 'The uri is empty or longer than MAX_URI_BYTES.',
  ZeroAmount: 'An amount that must be positive is zero.',
  TradeTooSmall: 'The trade rounds to nothing: zero coins out, or zero lamports out.',
  SlippageExceeded: 'The result is below the minimum the signer set.',
  InsufficientPosition: 'The position holds fewer coins than base_in.',
  InsufficientCredit: 'The position holds less credit than amount + relayer_fee.',
  RelayerFeeExceedsProceeds: 'The relayer fee is larger than the proceeds after the platform fee.',
  RelayerAccountRequired: 'relayer_fee is positive but no relayer account was passed.',
  AccountMismatch: 'An account does not match the market, mint, hat or seeds it must belong to.',
  InvalidFeeRecipient: 'The fee recipient is not the one stored in Config.',
  NothingToCollect: 'The market has no uncollected fees.',
  MathOverflow: 'Checked arithmetic failed. This indicates a bug, not a user error.',
  UnsupportedVersion: 'The account has a layout version this program does not read.',
};

export function hatdexErrorName(code: number): HatdexErrorName | null {
  for (const [name, value] of Object.entries(HATDEX_ERROR)) {
    if (value === code) return name as HatdexErrorName;
  }
  return null;
}
