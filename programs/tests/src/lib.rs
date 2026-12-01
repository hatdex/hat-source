//! Test harness for the HatDex programs: loads the built .so files into LiteSVM at
//! their contract ids, builds instructions from the contract layouts
//! (packages/contracts), reads accounts and events back at the contract offsets and
//! checks the money invariants of both programs.
//!
//! Paths come from the environment: HATDEX_SO, HATDEX_VAULT_SO, HATDEX_VECTORS,
//! HATDEX_CONTRACTS (scripts/verify.sh sets them).

use litesvm::types::{FailedTransactionMetadata, TransactionMetadata};
use litesvm::LiteSVM;
use sha2::{Digest, Sha256};
use solana_account::Account;
use solana_address::Address;
use solana_clock::Clock;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::{v1, v1::TransactionConfig, Message, VersionedMessage};
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;
use solana_transaction::Transaction;
use solana_transaction_error::TransactionError;
use std::str::FromStr;

pub use solana_instruction::error::InstructionError;

pub mod meteora;

pub const HATDEX_PROGRAM_ID: &str = "HatSsFUmSXSEpmpYTSeraUeAsahyurRouAdxb3k7m5Kc";
pub const VAULT_PROGRAM_ID: &str = "HatVsBbuFH5T81iiw9U6qPVEC3JK9ijQV5NWJboX4PKc";
pub const TOKEN_2022_PROGRAM_ID: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
pub const LOADER_V3_ID: &str = "BPFLoaderUpgradeab1e11111111111111111111111";

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;
pub const LAMPORTS_PER_SIGNATURE: u64 = 5_000;
pub const BASE_SUPPLY: u64 = 1_000_000_000_000_000;
pub const DEFAULT_VIRTUAL_QUOTE: u64 = 30 * LAMPORTS_PER_SOL;
pub const DEFAULT_FEE_BPS: u16 = 100;
pub const CONFIG_SIZE: usize = 156;
pub const MARKET_SIZE: usize = 280;
pub const POSITION_SIZE: usize = 122;
pub const VAULT_SIZE: usize = 106;
pub const RESERVES_SIZE: usize = 118;

/// HatDex exchange error numbers (packages/contracts/src/program/errors.ts). Frozen.
pub mod hatdex_err {
    pub const UNAUTHORIZED: u32 = 6000;
    pub const INVALID_PROGRAM_DATA: u32 = 6001;
    pub const FEE_BPS_TOO_HIGH: u32 = 6002;
    pub const VIRTUAL_QUOTE_OUT_OF_RANGE: u32 = 6003;
    pub const INVALID_NAME: u32 = 6004;
    pub const INVALID_SYMBOL: u32 = 6005;
    pub const INVALID_URI: u32 = 6006;
    pub const ZERO_AMOUNT: u32 = 6007;
    pub const TRADE_TOO_SMALL: u32 = 6008;
    pub const SLIPPAGE_EXCEEDED: u32 = 6009;
    pub const INSUFFICIENT_POSITION: u32 = 6010;
    pub const INSUFFICIENT_CREDIT: u32 = 6011;
    pub const RELAYER_FEE_EXCEEDS_PROCEEDS: u32 = 6012;
    pub const RELAYER_ACCOUNT_REQUIRED: u32 = 6013;
    pub const ACCOUNT_MISMATCH: u32 = 6014;
    pub const INVALID_FEE_RECIPIENT: u32 = 6015;
    pub const NOTHING_TO_COLLECT: u32 = 6016;
    pub const MATH_OVERFLOW: u32 = 6017;
    pub const UNSUPPORTED_VERSION: u32 = 6018;
}

/// The exchange's error table by name, in declaration order.
pub const HATDEX_ERRORS: &[(&str, u32)] = &[
    ("Unauthorized", 6000),
    ("InvalidProgramData", 6001),
    ("FeeBpsTooHigh", 6002),
    ("VirtualQuoteOutOfRange", 6003),
    ("InvalidName", 6004),
    ("InvalidSymbol", 6005),
    ("InvalidUri", 6006),
    ("ZeroAmount", 6007),
    ("TradeTooSmall", 6008),
    ("SlippageExceeded", 6009),
    ("InsufficientPosition", 6010),
    ("InsufficientCredit", 6011),
    ("RelayerFeeExceedsProceeds", 6012),
    ("RelayerAccountRequired", 6013),
    ("AccountMismatch", 6014),
    ("InvalidFeeRecipient", 6015),
    ("NothingToCollect", 6016),
    ("MathOverflow", 6017),
    ("UnsupportedVersion", 6018),
];

/// The vault program's error table by name, in declaration order (VAULT_ERROR in vault.ts). Frozen.
pub const VAULT_ERRORS: &[(&str, u32)] = &[
    ("Unauthorized", 6000),
    ("InvalidProgramData", 6001),
    ("ZeroAmount", 6002),
    ("InsufficientVault", 6003),
    ("InvalidPayKind", 6004),
    ("RelayerAccountRequired", 6005),
    ("AccountMismatch", 6006),
    ("SeqOutOfOrder", 6007),
    ("SlotOutOfRange", 6008),
    ("MathOverflow", 6009),
    ("UnsupportedVersion", 6010),
    ("InsufficientPayer", 6011),
];

/// Anchor framework errors the account constraints raise, by name.
pub const ANCHOR_ERRORS: &[(&str, u32)] = &[
    ("ConstraintRaw", 2003),
    ("ConstraintSeeds", 2006),
    ("AccountDiscriminatorMismatch", 3002),
    ("AccountDidNotDeserialize", 3003),
    ("AccountOwnedByWrongProgram", 3007),
    ("AccountNotInitialized", 3012),
    ("DeclaredProgramIdMismatch", 4100),
];

/// Anchor framework errors the account constraints raise.
pub mod anchor_err {
    pub const CONSTRAINT_RAW: u32 = 2003;
    pub const CONSTRAINT_SEEDS: u32 = 2006;
    pub const ACCOUNT_DISCRIMINATOR_MISMATCH: u32 = 3002;
    pub const ACCOUNT_DID_NOT_DESERIALIZE: u32 = 3003;
    pub const ACCOUNT_OWNED_BY_WRONG_PROGRAM: u32 = 3007;
    pub const ACCOUNT_NOT_INITIALIZED: u32 = 3012;
    pub const DECLARED_PROGRAM_ID_MISMATCH: u32 = 4100;
}

/// PAY_KIND in vault.ts.
pub mod pay_kind {
    pub const FUND_HOLDER: u8 = 0;
    pub const WITHDRAWAL: u8 = 1;
    pub const TREASURY: u8 = 2;
    pub const OPERATOR: u8 = 3;
    /// To a hat's wrapped-SOL account in a router trade (2026-11-28).
    pub const FUND_WRAPPED: u8 = 4;
    pub const ALL: [u8; 5] = [FUND_HOLDER, WITHDRAWAL, TREASURY, OPERATOR, FUND_WRAPPED];
}

fn table_code(table: &[(&str, u32)], name: &str) -> u32 {
    table.iter().find(|(n, _)| *n == name).map(|(_, c)| *c).unwrap_or_else(|| panic!("no error named {name}"))
}
/// The vault program's number for an error name.
pub fn vault_code(name: &str) -> u32 {
    table_code(VAULT_ERRORS, name)
}
/// The exchange program's number for an error name.
pub fn hatdex_code(name: &str) -> u32 {
    table_code(HATDEX_ERRORS, name)
}
/// Anchor's number for one of its constraint errors.
pub fn anchor_code(name: &str) -> u32 {
    table_code(ANCHOR_ERRORS, name)
}

pub fn addr(text: &str) -> Address {
    Address::from_str(text).expect("valid base58 address")
}
pub fn hatdex_id() -> Address {
    addr(HATDEX_PROGRAM_ID)
}
pub fn vault_id() -> Address {
    addr(VAULT_PROGRAM_ID)
}
pub fn token_2022_id() -> Address {
    addr(TOKEN_2022_PROGRAM_ID)
}
pub fn system_id() -> Address {
    Address::default()
}

pub fn sha256(input: &[u8]) -> [u8; 32] {
    Sha256::digest(input).into()
}
pub fn sha8(input: &str) -> [u8; 8] {
    let digest = sha256(input.as_bytes());
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}
pub fn ix_discriminator(name: &str) -> [u8; 8] {
    sha8(&format!("global:{name}"))
}
pub fn account_discriminator(name: &str) -> [u8; 8] {
    sha8(&format!("account:{name}"))
}
pub fn event_discriminator(name: &str) -> [u8; 8] {
    sha8(&format!("event:{name}"))
}
/// sha256("anchor:event")[0..8] read as little-endian u64, i.e. these bytes on the wire.
pub const EVENT_IX_TAG: [u8; 8] = [0xe4, 0x45, 0xa5, 0x2e, 0x51, 0xcb, 0x9a, 0x1d];

/// A stable sample address of the shared vectors: sha256("hatdex vector <label>").
/// Nobody holds its key; tests that sign as one run with signature checks off.
pub fn sample_address(label: &str) -> Address {
    Address::new_from_array(sha256(format!("hatdex vector {label}").as_bytes()))
}

// ------------------------------------------------------------- addresses

pub fn pda(seeds: &[&[u8]], program: &Address) -> (Address, u8) {
    Address::find_program_address(seeds, program)
}
pub fn config_pda() -> Address {
    pda(&[b"config"], &hatdex_id()).0
}
pub fn event_authority() -> Address {
    pda(&[b"__event_authority"], &hatdex_id()).0
}
pub fn mint_pda(coin_id: &[u8; 16]) -> Address {
    pda(&[b"mint", coin_id], &hatdex_id()).0
}
pub fn market_pda(mint: &Address) -> Address {
    pda(&[b"market", mint.as_ref()], &hatdex_id()).0
}
/// The coin's Token-2022 account holding its whole supply, ["base_vault", mint].
pub fn base_vault_pda(mint: &Address) -> Address {
    pda(&[b"base_vault", mint.as_ref()], &hatdex_id()).0
}
pub fn position_pda(mint: &Address, hat: &Address) -> Address {
    pda(&[b"position", mint.as_ref(), hat.as_ref()], &hatdex_id()).0
}
/// The vault program's pooled-SOL account, ["vault"].
pub fn vault_pda() -> Address {
    pda(&[b"vault"], &vault_id()).0
}
pub fn reserves_pda() -> Address {
    pda(&[b"reserves"], &vault_id()).0
}
pub fn vault_event_authority() -> Address {
    pda(&[b"__event_authority"], &vault_id()).0
}
pub fn program_data_address(program: &Address) -> Address {
    pda(&[program.as_ref()], &addr(LOADER_V3_ID)).0
}

// ---------------------------------------------------------- instructions

fn optional(account: Option<Address>, program: Address) -> AccountMeta {
    match account {
        Some(a) => AccountMeta::new(a, false),
        None => AccountMeta::new_readonly(program, false),
    }
}

fn event_accounts() -> [AccountMeta; 2] {
    [AccountMeta::new_readonly(event_authority(), false), AccountMeta::new_readonly(hatdex_id(), false)]
}

fn vault_event_accounts() -> [AccountMeta; 2] {
    [AccountMeta::new_readonly(vault_event_authority(), false), AccountMeta::new_readonly(vault_id(), false)]
}

fn push_string(data: &mut Vec<u8>, value: &str) {
    data.extend_from_slice(&(value.len() as u32).to_le_bytes());
    data.extend_from_slice(value.as_bytes());
}

fn push_option_address(data: &mut Vec<u8>, value: Option<Address>) {
    match value {
        None => data.push(0),
        Some(a) => {
            data.push(1);
            data.extend_from_slice(a.as_ref());
        }
    }
}

pub fn ix_initialize_config(
    authority: &Address,
    program_data: &Address,
    admin: &Address,
    fee_recipient: &Address,
    trade_fee_bps: u16,
    default_virtual_quote: u64,
) -> Instruction {
    let mut data = ix_discriminator("initialize_config").to_vec();
    data.extend_from_slice(admin.as_ref());
    data.extend_from_slice(fee_recipient.as_ref());
    data.extend_from_slice(&trade_fee_bps.to_le_bytes());
    data.extend_from_slice(&default_virtual_quote.to_le_bytes());
    Instruction {
        program_id: hatdex_id(),
        accounts: vec![
            AccountMeta::new(*authority, true),
            AccountMeta::new(config_pda(), false),
            AccountMeta::new_readonly(hatdex_id(), false),
            AccountMeta::new_readonly(*program_data, false),
            AccountMeta::new_readonly(system_id(), false),
        ],
        data,
    }
}

pub struct ConfigUpdate {
    pub admin: Option<Address>,
    pub fee_recipient: Option<Address>,
    pub trade_fee_bps: Option<u16>,
    pub default_virtual_quote: Option<u64>,
}

pub fn ix_update_config(admin: &Address, update: &ConfigUpdate) -> Instruction {
    let mut data = ix_discriminator("update_config").to_vec();
    push_option_address(&mut data, update.admin);
    push_option_address(&mut data, update.fee_recipient);
    match update.trade_fee_bps {
        None => data.push(0),
        Some(v) => {
            data.push(1);
            data.extend_from_slice(&v.to_le_bytes());
        }
    }
    match update.default_virtual_quote {
        None => data.push(0),
        Some(v) => {
            data.push(1);
            data.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut accounts = vec![AccountMeta::new_readonly(*admin, true), AccountMeta::new(config_pda(), false)];
    accounts.extend(event_accounts());
    Instruction { program_id: hatdex_id(), accounts, data }
}

pub struct CoinArgs<'a> {
    pub coin_id: [u8; 16],
    pub name: &'a str,
    pub symbol: &'a str,
    pub uri: &'a str,
    pub metadata_hash: [u8; 32],
    pub relayer_fee: u64,
}

pub fn ix_create_coin(creator: &Address, relayer: Option<Address>, args: &CoinArgs) -> Instruction {
    let mut data = ix_discriminator("create_coin").to_vec();
    data.extend_from_slice(&args.coin_id);
    push_string(&mut data, args.name);
    push_string(&mut data, args.symbol);
    push_string(&mut data, args.uri);
    data.extend_from_slice(&args.metadata_hash);
    data.extend_from_slice(&args.relayer_fee.to_le_bytes());
    let mint = mint_pda(&args.coin_id);
    let mut accounts = vec![
        AccountMeta::new(*creator, true),
        optional(relayer, hatdex_id()),
        AccountMeta::new(config_pda(), false),
        AccountMeta::new(mint, false),
        AccountMeta::new(market_pda(&mint), false),
        AccountMeta::new(base_vault_pda(&mint), false),
        AccountMeta::new_readonly(token_2022_id(), false),
        AccountMeta::new_readonly(system_id(), false),
    ];
    accounts.extend(event_accounts());
    Instruction { program_id: hatdex_id(), accounts, data }
}

pub fn ix_buy(hat: &Address, relayer: Option<Address>, mint: &Address, quote_in: u64, min_base_out: u64, relayer_fee: u64) -> Instruction {
    let mut data = ix_discriminator("buy").to_vec();
    data.extend_from_slice(&quote_in.to_le_bytes());
    data.extend_from_slice(&min_base_out.to_le_bytes());
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new(*hat, true),
        optional(relayer, hatdex_id()),
        AccountMeta::new(market_pda(mint), false),
        AccountMeta::new(position_pda(mint, hat), false),
        AccountMeta::new_readonly(system_id(), false),
    ];
    accounts.extend(event_accounts());
    Instruction { program_id: hatdex_id(), accounts, data }
}

pub fn ix_sell(hat: &Address, relayer: Option<Address>, mint: &Address, base_in: u64, min_quote_out: u64, relayer_fee: u64) -> Instruction {
    let mut data = ix_discriminator("sell").to_vec();
    data.extend_from_slice(&base_in.to_le_bytes());
    data.extend_from_slice(&min_quote_out.to_le_bytes());
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new_readonly(*hat, true),
        optional(relayer, hatdex_id()),
        AccountMeta::new(market_pda(mint), false),
        AccountMeta::new(position_pda(mint, hat), false),
    ];
    accounts.extend(event_accounts());
    Instruction { program_id: hatdex_id(), accounts, data }
}

fn withdraw_accounts(hat: &Address, relayer: Option<Address>, mint: &Address, destination: &Address) -> Vec<AccountMeta> {
    let mut accounts = vec![
        AccountMeta::new_readonly(*hat, true),
        optional(relayer, hatdex_id()),
        AccountMeta::new(market_pda(mint), false),
        AccountMeta::new(position_pda(mint, hat), false),
        AccountMeta::new(*destination, false),
    ];
    accounts.extend(event_accounts());
    accounts
}

pub fn ix_withdraw_quote(
    hat: &Address,
    relayer: Option<Address>,
    mint: &Address,
    destination: &Address,
    amount: u64,
    relayer_fee: u64,
) -> Instruction {
    let mut data = ix_discriminator("withdraw_quote").to_vec();
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    Instruction { program_id: hatdex_id(), accounts: withdraw_accounts(hat, relayer, mint, destination), data }
}

/// withdraw_quote_all(relayer_fee): the same slots as withdraw_quote (instructions.ts).
pub fn ix_withdraw_quote_all(hat: &Address, relayer: Option<Address>, mint: &Address, destination: &Address, relayer_fee: u64) -> Instruction {
    let mut data = ix_discriminator("withdraw_quote_all").to_vec();
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    Instruction { program_id: hatdex_id(), accounts: withdraw_accounts(hat, relayer, mint, destination), data }
}

pub fn ix_collect_fees(mint: &Address, fee_recipient: &Address) -> Instruction {
    let mut accounts = vec![
        AccountMeta::new(market_pda(mint), false),
        AccountMeta::new_readonly(config_pda(), false),
        AccountMeta::new(*fee_recipient, false),
    ];
    accounts.extend(event_accounts());
    Instruction { program_id: hatdex_id(), accounts, data: ix_discriminator("collect_fees").to_vec() }
}

// ---- vault program (VAULT_INSTRUCTION_ACCOUNTS in vault.ts)

pub fn ix_vault_initialize(authority: &Address, program_data: &Address, admin: &Address, operator: &Address) -> Instruction {
    let mut data = ix_discriminator("initialize").to_vec();
    data.extend_from_slice(admin.as_ref());
    data.extend_from_slice(operator.as_ref());
    Instruction {
        program_id: vault_id(),
        accounts: vec![
            AccountMeta::new(*authority, true),
            AccountMeta::new(vault_pda(), false),
            AccountMeta::new(reserves_pda(), false),
            AccountMeta::new_readonly(vault_id(), false),
            AccountMeta::new_readonly(*program_data, false),
            AccountMeta::new_readonly(system_id(), false),
        ],
        data,
    }
}

pub fn ix_vault_update_authorities(signer: &Address, admin: Option<Address>, operator: Option<Address>) -> Instruction {
    let mut data = ix_discriminator("update_authorities").to_vec();
    push_option_address(&mut data, admin);
    push_option_address(&mut data, operator);
    let mut accounts = vec![AccountMeta::new_readonly(*signer, true), AccountMeta::new(vault_pda(), false)];
    accounts.extend(vault_event_accounts());
    Instruction { program_id: vault_id(), accounts, data }
}

pub fn ix_vault_deposit(funder: &Address, account: &Address, amount: u64) -> Instruction {
    let mut data = ix_discriminator("deposit").to_vec();
    data.extend_from_slice(account.as_ref());
    data.extend_from_slice(&amount.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new(*funder, true),
        AccountMeta::new(vault_pda(), false),
        AccountMeta::new_readonly(system_id(), false),
    ];
    accounts.extend(vault_event_accounts());
    Instruction { program_id: vault_id(), accounts, data }
}

/// vault.return_funds. `relayer: None` passes the vault program id, which means none.
pub fn ix_vault_return_funds(payer: &Address, relayer: Option<Address>, amount: u64, relayer_fee: u64) -> Instruction {
    let mut data = ix_discriminator("return_funds").to_vec();
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new(*payer, true),
        optional(relayer, vault_id()),
        AccountMeta::new(vault_pda(), false),
        AccountMeta::new_readonly(system_id(), false),
    ];
    accounts.extend(vault_event_accounts());
    Instruction { program_id: vault_id(), accounts, data }
}

/// vault.sweep (2026-11-28). `relayer: None` passes the vault program id, which means none.
pub fn ix_vault_sweep(payer: &Address, relayer: Option<Address>, relayer_fee: u64, reference: [u8; 16]) -> Instruction {
    let mut data = ix_discriminator("sweep").to_vec();
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    data.extend_from_slice(&reference);
    let mut accounts = vec![
        AccountMeta::new(*payer, true),
        optional(relayer, vault_id()),
        AccountMeta::new(vault_pda(), false),
        AccountMeta::new_readonly(system_id(), false),
    ];
    accounts.extend(vault_event_accounts());
    Instruction { program_id: vault_id(), accounts, data }
}

/// vault.pay. `relayer: None` passes the vault program id, which means none.
pub fn ix_vault_pay(
    operator: &Address,
    relayer: Option<Address>,
    recipient: &Address,
    kind: u8,
    amount: u64,
    relayer_fee: u64,
    reference: [u8; 16],
) -> Instruction {
    let mut data = ix_discriminator("pay").to_vec();
    data.push(kind);
    data.extend_from_slice(&amount.to_le_bytes());
    data.extend_from_slice(&relayer_fee.to_le_bytes());
    data.extend_from_slice(&reference);
    let mut accounts = vec![
        AccountMeta::new_readonly(*operator, true),
        optional(relayer, vault_id()),
        AccountMeta::new(vault_pda(), false),
        AccountMeta::new(*recipient, false),
    ];
    accounts.extend(vault_event_accounts());
    Instruction { program_id: vault_id(), accounts, data }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub seq: u64,
    pub as_of_slot: u64,
    pub liabilities_total: u64,
    pub leaf_count: u32,
    pub root: [u8; 32],
    pub treasury_claimed: u64,
}

pub fn ix_vault_publish_reserves(operator: &Address, s: &Statement) -> Instruction {
    let mut data = ix_discriminator("publish_reserves").to_vec();
    data.extend_from_slice(&s.seq.to_le_bytes());
    data.extend_from_slice(&s.as_of_slot.to_le_bytes());
    data.extend_from_slice(&s.liabilities_total.to_le_bytes());
    data.extend_from_slice(&s.leaf_count.to_le_bytes());
    data.extend_from_slice(&s.root);
    data.extend_from_slice(&s.treasury_claimed.to_le_bytes());
    let mut accounts = vec![
        AccountMeta::new_readonly(*operator, true),
        AccountMeta::new_readonly(vault_pda(), false),
        AccountMeta::new(reserves_pda(), false),
    ];
    accounts.extend(vault_event_accounts());
    Instruction { program_id: vault_id(), accounts, data }
}

/// A plain System transfer: lamports reaching an account outside any HatDex instruction.
pub fn ix_system_transfer(from: &Address, to: &Address, lamports: u64) -> Instruction {
    let mut data = vec![2, 0, 0, 0];
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction { program_id: system_id(), accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*to, false)], data }
}

// --------------------------------------------------------------- readers

fn u16_at(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes(d[o..o + 2].try_into().unwrap())
}
fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn u64_at(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
fn i64_at(d: &[u8], o: usize) -> i64 {
    i64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
fn u128_at(d: &[u8], o: usize) -> u128 {
    u128::from_le_bytes(d[o..o + 16].try_into().unwrap())
}
fn addr_at(d: &[u8], o: usize) -> Address {
    Address::new_from_array(d[o..o + 32].try_into().unwrap())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigView {
    pub version: u8,
    pub bump: u8,
    pub admin: Address,
    pub fee_recipient: Address,
    pub trade_fee_bps: u16,
    pub default_virtual_quote: u64,
    pub coin_count: u64,
}

/// Reads a Config at the offsets in packages/contracts/src/program/accounts.ts.
pub fn read_config(d: &[u8]) -> ConfigView {
    assert_eq!(d.len(), CONFIG_SIZE, "Config size");
    assert_eq!(d[..8], account_discriminator("Config"), "Config discriminator");
    assert!(d[92..156].iter().all(|b| *b == 0), "Config reserved bytes are zero");
    ConfigView {
        version: d[8],
        bump: d[9],
        admin: addr_at(d, 10),
        fee_recipient: addr_at(d, 42),
        trade_fee_bps: u16_at(d, 74),
        default_virtual_quote: u64_at(d, 76),
        coin_count: u64_at(d, 84),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarketView {
    pub version: u8,
    pub bump: u8,
    pub mint_bump: u8,
    pub base_vault_bump: u8,
    pub decimals: u8,
    pub trade_fee_bps: u16,
    pub coin_id: [u8; 16],
    pub mint: Address,
    pub creator_hat: Address,
    pub created_at: i64,
    pub created_slot: u64,
    pub base_supply: u64,
    pub virtual_quote: u64,
    pub base_reserve: u64,
    pub quote_reserve: u64,
    pub fees_unclaimed: u64,
    pub positions_count: u64,
    pub trades_count: u64,
    pub volume_quote: u128,
    pub metadata_hash: [u8; 32],
}

pub fn read_market(d: &[u8]) -> MarketView {
    assert_eq!(d.len(), MARKET_SIZE, "Market size");
    assert_eq!(d[..8], account_discriminator("Market"), "Market discriminator");
    assert_eq!(d[13], 0, "Market padding byte is zero");
    assert!(d[216..280].iter().all(|b| *b == 0), "Market reserved bytes are zero");
    MarketView {
        version: d[8],
        bump: d[9],
        mint_bump: d[10],
        base_vault_bump: d[11],
        decimals: d[12],
        trade_fee_bps: u16_at(d, 14),
        coin_id: d[16..32].try_into().unwrap(),
        mint: addr_at(d, 32),
        creator_hat: addr_at(d, 64),
        created_at: i64_at(d, 96),
        created_slot: u64_at(d, 104),
        base_supply: u64_at(d, 112),
        virtual_quote: u64_at(d, 120),
        base_reserve: u64_at(d, 128),
        quote_reserve: u64_at(d, 136),
        fees_unclaimed: u64_at(d, 144),
        positions_count: u64_at(d, 152),
        trades_count: u64_at(d, 160),
        volume_quote: u128_at(d, 168),
        metadata_hash: d[184..216].try_into().unwrap(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PositionView {
    pub version: u8,
    pub bump: u8,
    pub mint: Address,
    pub hat: Address,
    pub base_amount: u64,
    pub quote_credit: u64,
    pub opened_slot: u64,
    pub updated_slot: u64,
}

pub fn read_position(d: &[u8]) -> PositionView {
    assert_eq!(d.len(), POSITION_SIZE, "Position size");
    assert_eq!(d[..8], account_discriminator("Position"), "Position discriminator");
    assert!(d[106..122].iter().all(|b| *b == 0), "Position reserved bytes are zero");
    PositionView {
        version: d[8],
        bump: d[9],
        mint: addr_at(d, 10),
        hat: addr_at(d, 42),
        base_amount: u64_at(d, 74),
        quote_credit: u64_at(d, 82),
        opened_slot: u64_at(d, 90),
        updated_slot: u64_at(d, 98),
    }
}

/// The Vault account (vault.ts, VaultAccount). 106 bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct VaultView {
    pub version: u8,
    pub bump: u8,
    pub admin: Address,
    pub operator: Address,
}

pub fn read_vault(d: &[u8]) -> VaultView {
    assert_eq!(d.len(), VAULT_SIZE, "Vault size");
    assert_eq!(d[..8], account_discriminator("Vault"), "Vault discriminator");
    assert!(d[74..106].iter().all(|b| *b == 0), "Vault reserved bytes are zero");
    VaultView { version: d[8], bump: d[9], admin: addr_at(d, 10), operator: addr_at(d, 42) }
}

/// Writes a Vault at the contract offsets: the test's own encoder, independent of the program.
pub fn encode_vault(v: &VaultView) -> Vec<u8> {
    let mut d = account_discriminator("Vault").to_vec();
    d.push(v.version);
    d.push(v.bump);
    d.extend_from_slice(v.admin.as_ref());
    d.extend_from_slice(v.operator.as_ref());
    d.extend_from_slice(&[0u8; 32]);
    d
}

/// The Reserves account (vault.ts, ReservesAccount). 118 bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct ReservesView {
    pub version: u8,
    pub bump: u8,
    pub seq: u64,
    pub as_of_slot: u64,
    pub liabilities_total: u64,
    pub leaf_count: u32,
    pub root: [u8; 32],
    pub treasury_claimed: u64,
    pub vault_lamports: u64,
    pub published_slot: u64,
    pub published_at: i64,
}

pub fn read_reserves(d: &[u8]) -> ReservesView {
    assert_eq!(d.len(), RESERVES_SIZE, "Reserves size");
    assert_eq!(d[..8], account_discriminator("Reserves"), "Reserves discriminator");
    assert!(d[102..118].iter().all(|b| *b == 0), "Reserves reserved bytes are zero");
    ReservesView {
        version: d[8],
        bump: d[9],
        seq: u64_at(d, 10),
        as_of_slot: u64_at(d, 18),
        liabilities_total: u64_at(d, 26),
        leaf_count: u32_at(d, 34),
        root: d[38..70].try_into().unwrap(),
        treasury_claimed: u64_at(d, 70),
        vault_lamports: u64_at(d, 78),
        published_slot: u64_at(d, 86),
        published_at: i64_at(d, 94),
    }
}

pub fn encode_reserves(r: &ReservesView) -> Vec<u8> {
    let mut d = account_discriminator("Reserves").to_vec();
    d.push(r.version);
    d.push(r.bump);
    d.extend_from_slice(&r.seq.to_le_bytes());
    d.extend_from_slice(&r.as_of_slot.to_le_bytes());
    d.extend_from_slice(&r.liabilities_total.to_le_bytes());
    d.extend_from_slice(&r.leaf_count.to_le_bytes());
    d.extend_from_slice(&r.root);
    d.extend_from_slice(&r.treasury_claimed.to_le_bytes());
    d.extend_from_slice(&r.vault_lamports.to_le_bytes());
    d.extend_from_slice(&r.published_slot.to_le_bytes());
    d.extend_from_slice(&r.published_at.to_le_bytes());
    d.extend_from_slice(&[0u8; 16]);
    d
}

// ---------------------------------------------------------------- events

/// A HatDex exchange event decoded from inner-instruction data (packages/contracts/src/program/events.ts).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    CoinCreated { mint: Address, market: Address, creator_hat: Address, name: String, symbol: String, uri: String, base_supply: u64, virtual_quote: u64, trade_fee_bps: u16 },
    Trade(TradeEvent),
    QuoteWithdrawn { mint: Address, hat: Address, destination: Address, amount: u64, relayer_fee: u64, rent_returned: u64, position_closed: bool, position_credit_after: u64 },
    FeesCollected { mint: Address, recipient: Address, amount: u64 },
    ConfigUpdated { admin: Address, fee_recipient: Address, trade_fee_bps: u16, default_virtual_quote: u64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TradeEvent {
    pub mint: Address,
    pub hat: Address,
    pub side: u8,
    pub base_amount: u64,
    pub quote_gross: u64,
    pub fee: u64,
    pub relayer_fee: u64,
    pub quote_net: u64,
    pub base_reserve_after: u64,
    pub quote_reserve_after: u64,
    pub virtual_quote: u64,
    pub position_base_after: u64,
    pub position_credit_after: u64,
    pub decimals: u8,
}

/// A vault program event (vault.ts, VaultEvent), every field included.
#[derive(Clone, Debug, PartialEq)]
pub enum VaultEvent {
    Deposited { account: Address, amount: u64, vault_lamports_after: u64, timestamp: i64 },
    FundsReturned { payer: Address, amount: u64, vault_lamports_after: u64, timestamp: i64 },
    Paid { kind: u8, recipient: Address, amount: u64, relayer_fee: u64, reference: [u8; 16], vault_lamports_after: u64, timestamp: i64 },
    ReservesPublished { seq: u64, as_of_slot: u64, liabilities_total: u64, leaf_count: u32, root: [u8; 32], treasury_claimed: u64, vault_lamports: u64, timestamp: i64 },
    AuthoritiesUpdated { admin: Address, operator: Address, timestamp: i64 },
    Swept { payer: Address, amount: u64, relayer_fee: u64, reference: [u8; 16], vault_lamports_after: u64, timestamp: i64 },
}

impl VaultEvent {
    /// What the event says the vault holds above its rent after the instruction.
    pub fn vault_lamports_after(&self) -> Option<u64> {
        match self {
            VaultEvent::Deposited { vault_lamports_after, .. }
            | VaultEvent::FundsReturned { vault_lamports_after, .. }
            | VaultEvent::Paid { vault_lamports_after, .. }
            | VaultEvent::Swept { vault_lamports_after, .. } => Some(*vault_lamports_after),
            VaultEvent::ReservesPublished { vault_lamports, .. } => Some(*vault_lamports),
            VaultEvent::AuthoritiesUpdated { .. } => None,
        }
    }
    /// The vault's lamport change this event accounts for.
    pub fn vault_delta(&self) -> i128 {
        match self {
            VaultEvent::Deposited { amount, .. } | VaultEvent::FundsReturned { amount, .. } => *amount as i128,
            VaultEvent::Paid { amount, relayer_fee, .. } => -((*amount as i128) + (*relayer_fee as i128)),
            VaultEvent::Swept { amount, .. } => *amount as i128,
            _ => 0,
        }
    }
}

/// The test's own encoder for vault events: EVENT_IX_TAG + discriminator + Borsh body.
pub fn encode_vault_event(e: &VaultEvent) -> Vec<u8> {
    let (name, mut body): (&str, Vec<u8>) = match e {
        VaultEvent::Deposited { account, amount, vault_lamports_after, timestamp } => {
            let mut b = account.as_ref().to_vec();
            b.extend_from_slice(&amount.to_le_bytes());
            b.extend_from_slice(&vault_lamports_after.to_le_bytes());
            b.extend_from_slice(&timestamp.to_le_bytes());
            ("Deposited", b)
        }
        VaultEvent::FundsReturned { payer, amount, vault_lamports_after, timestamp } => {
            let mut b = payer.as_ref().to_vec();
            b.extend_from_slice(&amount.to_le_bytes());
            b.extend_from_slice(&vault_lamports_after.to_le_bytes());
            b.extend_from_slice(&timestamp.to_le_bytes());
            ("FundsReturned", b)
        }
        VaultEvent::Paid { kind, recipient, amount, relayer_fee, reference, vault_lamports_after, timestamp } => {
            let mut b = vec![*kind];
            b.extend_from_slice(recipient.as_ref());
            b.extend_from_slice(&amount.to_le_bytes());
            b.extend_from_slice(&relayer_fee.to_le_bytes());
            b.extend_from_slice(reference);
            b.extend_from_slice(&vault_lamports_after.to_le_bytes());
            b.extend_from_slice(&timestamp.to_le_bytes());
            ("Paid", b)
        }
        VaultEvent::ReservesPublished { seq, as_of_slot, liabilities_total, leaf_count, root, treasury_claimed, vault_lamports, timestamp } => {
            let mut b = seq.to_le_bytes().to_vec();
            b.extend_from_slice(&as_of_slot.to_le_bytes());
            b.extend_from_slice(&liabilities_total.to_le_bytes());
            b.extend_from_slice(&leaf_count.to_le_bytes());
            b.extend_from_slice(root);
            b.extend_from_slice(&treasury_claimed.to_le_bytes());
            b.extend_from_slice(&vault_lamports.to_le_bytes());
            b.extend_from_slice(&timestamp.to_le_bytes());
            ("ReservesPublished", b)
        }
        VaultEvent::AuthoritiesUpdated { admin, operator, timestamp } => {
            let mut b = admin.as_ref().to_vec();
            b.extend_from_slice(operator.as_ref());
            b.extend_from_slice(&timestamp.to_le_bytes());
            ("AuthoritiesUpdated", b)
        }
        VaultEvent::Swept { payer, amount, relayer_fee, reference, vault_lamports_after, timestamp } => {
            let mut b = payer.as_ref().to_vec();
            b.extend_from_slice(&amount.to_le_bytes());
            b.extend_from_slice(&relayer_fee.to_le_bytes());
            b.extend_from_slice(reference);
            b.extend_from_slice(&vault_lamports_after.to_le_bytes());
            b.extend_from_slice(&timestamp.to_le_bytes());
            ("Swept", b)
        }
    };
    let mut out = EVENT_IX_TAG.to_vec();
    out.extend_from_slice(&event_discriminator(name));
    out.append(&mut body);
    out
}

struct Cursor<'a> {
    d: &'a [u8],
    at: usize,
}
impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.d[self.at..self.at + n];
        self.at += n;
        s
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn addr(&mut self) -> Address {
        Address::new_from_array(self.take(32).try_into().unwrap())
    }
    fn string(&mut self) -> String {
        let n = u32::from_le_bytes(self.take(4).try_into().unwrap()) as usize;
        String::from_utf8(self.take(n).to_vec()).unwrap()
    }
    fn end(&self) {
        assert_eq!(self.at, self.d.len(), "event has trailing bytes");
    }
}

pub fn decode_event(data: &[u8]) -> Option<Event> {
    if data.len() < 16 || data[..8] != EVENT_IX_TAG {
        return None;
    }
    let disc: [u8; 8] = data[8..16].try_into().unwrap();
    let mut c = Cursor { d: data, at: 16 };
    let event = if disc == event_discriminator("CoinCreated") {
        let mint = c.addr();
        let market = c.addr();
        let creator_hat = c.addr();
        c.take(16);
        let name = c.string();
        let symbol = c.string();
        let uri = c.string();
        c.take(32);
        let base_supply = c.u64();
        let virtual_quote = c.u64();
        let trade_fee_bps = c.u16();
        c.u8();
        c.i64();
        Event::CoinCreated { mint, market, creator_hat, name, symbol, uri, base_supply, virtual_quote, trade_fee_bps }
    } else if disc == event_discriminator("Trade") {
        let e = TradeEvent {
            mint: c.addr(),
            hat: c.addr(),
            side: c.u8(),
            base_amount: c.u64(),
            quote_gross: c.u64(),
            fee: c.u64(),
            relayer_fee: c.u64(),
            quote_net: c.u64(),
            base_reserve_after: c.u64(),
            quote_reserve_after: c.u64(),
            virtual_quote: c.u64(),
            position_base_after: c.u64(),
            position_credit_after: c.u64(),
            decimals: c.u8(),
        };
        c.i64();
        Event::Trade(e)
    } else if disc == event_discriminator("QuoteWithdrawn") {
        let e = Event::QuoteWithdrawn {
            mint: c.addr(),
            hat: c.addr(),
            destination: c.addr(),
            amount: c.u64(),
            relayer_fee: c.u64(),
            rent_returned: c.u64(),
            position_closed: c.u8() == 1,
            position_credit_after: c.u64(),
        };
        c.i64();
        e
    } else if disc == event_discriminator("FeesCollected") {
        let e = Event::FeesCollected { mint: c.addr(), recipient: c.addr(), amount: c.u64() };
        c.i64();
        e
    } else if disc == event_discriminator("ConfigUpdated") {
        let e = Event::ConfigUpdated { admin: c.addr(), fee_recipient: c.addr(), trade_fee_bps: c.u16(), default_virtual_quote: c.u64() };
        c.i64();
        e
    } else {
        return None;
    };
    c.end();
    Some(event)
}

/// Strict decoder for vault events: unknown tags are None, trailing bytes panic.
pub fn decode_vault_event(data: &[u8]) -> Option<VaultEvent> {
    if data.len() < 16 || data[..8] != EVENT_IX_TAG {
        return None;
    }
    let disc: [u8; 8] = data[8..16].try_into().unwrap();
    let mut c = Cursor { d: data, at: 16 };
    let event = if disc == event_discriminator("Deposited") {
        VaultEvent::Deposited { account: c.addr(), amount: c.u64(), vault_lamports_after: c.u64(), timestamp: c.i64() }
    } else if disc == event_discriminator("FundsReturned") {
        VaultEvent::FundsReturned { payer: c.addr(), amount: c.u64(), vault_lamports_after: c.u64(), timestamp: c.i64() }
    } else if disc == event_discriminator("Paid") {
        VaultEvent::Paid {
            kind: c.u8(),
            recipient: c.addr(),
            amount: c.u64(),
            relayer_fee: c.u64(),
            reference: c.take(16).try_into().unwrap(),
            vault_lamports_after: c.u64(),
            timestamp: c.i64(),
        }
    } else if disc == event_discriminator("Swept") {
        VaultEvent::Swept {
            payer: c.addr(),
            amount: c.u64(),
            relayer_fee: c.u64(),
            reference: c.take(16).try_into().unwrap(),
            vault_lamports_after: c.u64(),
            timestamp: c.i64(),
        }
    } else if disc == event_discriminator("ReservesPublished") {
        VaultEvent::ReservesPublished {
            seq: c.u64(),
            as_of_slot: c.u64(),
            liabilities_total: c.u64(),
            leaf_count: c.u32(),
            root: c.take(32).try_into().unwrap(),
            treasury_claimed: c.u64(),
            vault_lamports: c.u64(),
            timestamp: c.i64(),
        }
    } else if disc == event_discriminator("AuthoritiesUpdated") {
        VaultEvent::AuthoritiesUpdated { admin: c.addr(), operator: c.addr(), timestamp: c.i64() }
    } else {
        return None;
    };
    c.end();
    Some(event)
}

// --------------------------------------------------------------- harness

/// One landed transaction: its metadata, the events of each program decoded and raw,
/// and every account key the message named.
pub struct Sent {
    pub meta: TransactionMetadata,
    pub events: Vec<Event>,
    pub raw_events: Vec<Vec<u8>>,
    pub vault_events: Vec<VaultEvent>,
    pub raw_vault_events: Vec<Vec<u8>>,
    pub account_keys: Vec<Address>,
}

impl Sent {
    fn new(meta: TransactionMetadata, account_keys: Vec<Address>) -> Self {
        // program.md, "Wire format": events go out by self-CPI and never into the logs.
        assert!(!meta.logs.iter().any(|l| l.starts_with("Program data: ")), "an event was written to the logs: {:#?}", meta.logs);
        let raw_events = raw_events_of(&meta, &account_keys, &hatdex_id());
        let raw_vault_events = raw_events_of(&meta, &account_keys, &vault_id());
        let events = raw_events.iter().filter_map(|d| decode_event(d)).collect();
        let vault_events = raw_vault_events.iter().filter_map(|d| decode_vault_event(d)).collect();
        Sent { meta, events, raw_events, vault_events, raw_vault_events, account_keys }
    }

    /// Lamports this transaction moved into (+) or out of (-) the vault, by its events:
    /// the vault program's own events, plus QuoteWithdrawn events whose destination is the vault.
    pub fn vault_delta_by_events(&self) -> i128 {
        let vault = vault_pda();
        let own: i128 = self.vault_events.iter().map(|e| e.vault_delta()).sum();
        let proceeds: i128 = self
            .events
            .iter()
            .map(|e| match e {
                Event::QuoteWithdrawn { destination, amount, rent_returned, .. } if *destination == vault => (*amount + *rent_returned) as i128,
                _ => 0,
            })
            .sum();
        own + proceeds
    }
}

/// Inner-instruction data of every event a program emitted: its self-CPIs, each of which must
/// name exactly one account, that program's own event authority ["__event_authority"].
pub fn raw_events_of(meta: &TransactionMetadata, account_keys: &[Address], program: &Address) -> Vec<Vec<u8>> {
    let authority = pda(&[b"__event_authority"], program).0;
    meta.inner_instructions
        .iter()
        .flatten()
        .filter(|inner| account_keys.get(inner.instruction.program_id_index as usize) == Some(program))
        .filter(|inner| inner.instruction.data.len() >= 16 && inner.instruction.data[..8] == EVENT_IX_TAG)
        .map(|inner| {
            let accounts: Vec<Option<&Address>> = inner.instruction.accounts.iter().map(|i| account_keys.get(*i as usize)).collect();
            assert_eq!(accounts, [Some(&authority)], "an event of {program} goes through its own event authority");
            inner.instruction.data.clone()
        })
        .collect()
}

pub struct Harness {
    pub svm: LiteSVM,
    /// Upgrade authority of both programs, the exchange's config admin and the vault's admin.
    pub admin: Keypair,
    /// The vault operator: signs vault.pay and vault.publish_reserves. Holds no SOL and pays no fee.
    pub operator: Keypair,
    pub fee_recipient: Address,
    /// Pays the network fee of every relayed transaction.
    pub relayer: Keypair,
    pub program_data: Address,
    pub vault_program_data: Address,
}

fn so_path(var: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| panic!("set {var} to the built program (scripts/verify.sh does)"))
}

impl Harness {
    /// LiteSVM (mainnet feature set and rent, signatures checked) with both programs at
    /// their contract ids, the admin as both upgrade authorities, and nothing initialised.
    pub fn uninitialized() -> Self {
        Self::with_svm(LiteSVM::new())
    }

    /// The same with signature checks off, so a test can sign as the sample addresses of the
    /// shared vectors, whose keys nobody holds. History is off too: unsigned transactions all
    /// carry the same empty signature.
    pub fn uninitialized_without_sigverify() -> Self {
        Self::with_svm(LiteSVM::new().with_sigverify(false).with_transaction_history(0))
    }

    fn with_svm(mut svm: LiteSVM) -> Self {
        svm.add_program_from_file(hatdex_id(), so_path("HATDEX_SO")).expect("load hatdex.so");
        svm.add_program_from_file(vault_id(), so_path("HATDEX_VAULT_SO")).expect("load hatdex_vault.so");
        let mut h = Harness {
            svm,
            admin: Keypair::new(),
            operator: Keypair::new(),
            fee_recipient: Keypair::new().pubkey(),
            relayer: Keypair::new(),
            program_data: program_data_address(&hatdex_id()),
            vault_program_data: program_data_address(&vault_id()),
        };
        let admin = h.admin.pubkey();
        h.set_upgrade_authority(Some(admin));
        h.set_vault_upgrade_authority(Some(admin));
        let relayer_key = h.relayer.pubkey();
        h.set_lamports(&admin, 100 * LAMPORTS_PER_SOL);
        h.set_lamports(&relayer_key, 100 * LAMPORTS_PER_SOL);
        // The fee recipient starts rent-exempt so any collected amount is accepted.
        let min = h.rent(0);
        h.set_lamports(&h.fee_recipient.clone(), min);
        h
    }

    /// Both programs initialised: Config at the proposed defaults, the vault with the admin
    /// as admin and the operator as operator. The vault holds nothing above its rent.
    pub fn new() -> Self {
        let mut h = Self::uninitialized();
        h.init_config();
        h.init_vault();
        h
    }

    pub fn init_config(&mut self) {
        let admin = self.admin.pubkey();
        let ix = ix_initialize_config(&admin, &self.program_data, &admin, &self.fee_recipient, DEFAULT_FEE_BPS, DEFAULT_VIRTUAL_QUOTE);
        let payer = self.admin.insecure_clone();
        self.send(&payer, &[ix], &[]).expect("initialize_config");
    }

    pub fn init_vault(&mut self) {
        let admin = self.admin.pubkey();
        let ix = ix_vault_initialize(&admin, &self.vault_program_data, &admin, &self.operator.pubkey());
        let payer = self.admin.insecure_clone();
        self.send(&payer, &[ix], &[]).expect("vault initialize");
    }

    /// An independent copy of the whole chain state and keys, for side-by-side runs.
    pub fn fork(&self) -> Harness {
        Harness {
            svm: self.svm.clone(),
            admin: self.admin.insecure_clone(),
            operator: self.operator.insecure_clone(),
            fee_recipient: self.fee_recipient,
            relayer: self.relayer.insecure_clone(),
            program_data: self.program_data,
            vault_program_data: self.vault_program_data,
        }
    }

    /// Rewrites a ProgramData header's upgrade authority (LiteSVM loads programs with none).
    pub fn set_upgrade_authority_of(&mut self, program_data: &Address, authority: Option<Address>) {
        let mut account = self.svm.get_account(program_data).expect("program data");
        // UpgradeableLoaderState::ProgramData: u32 tag (3), u64 slot, Option<Pubkey> at byte 12.
        assert_eq!(account.data[..4], [3, 0, 0, 0]);
        match authority {
            Some(a) => {
                account.data[12] = 1;
                account.data[13..45].copy_from_slice(a.as_ref());
            }
            None => {
                account.data[12] = 0;
                account.data[13..45].fill(0);
            }
        }
        self.svm.set_account(*program_data, account).expect("set program data");
    }

    /// The exchange program's upgrade authority.
    pub fn set_upgrade_authority(&mut self, authority: Option<Address>) {
        let pd = self.program_data;
        self.set_upgrade_authority_of(&pd, authority);
    }

    pub fn set_vault_upgrade_authority(&mut self, authority: Option<Address>) {
        let pd = self.vault_program_data;
        self.set_upgrade_authority_of(&pd, authority);
    }

    pub fn rent(&self, len: usize) -> u64 {
        self.svm.minimum_balance_for_rent_exemption(len)
    }

    pub fn lamports(&self, address: &Address) -> u64 {
        self.svm.get_account(address).map(|a| a.lamports).unwrap_or(0)
    }

    /// Sets a system account's balance outright.
    pub fn set_lamports(&mut self, address: &Address, lamports: u64) {
        self.svm
            .set_account(*address, Account { lamports, data: vec![], owner: system_id(), executable: false, rent_epoch: 0 })
            .expect("set lamports");
    }

    pub fn account(&self, address: &Address) -> Option<Account> {
        self.svm.get_account(address).filter(|a| a.lamports > 0 || !a.data.is_empty())
    }

    pub fn config(&self) -> ConfigView {
        read_config(&self.svm.get_account(&config_pda()).expect("config").data)
    }
    pub fn market(&self, mint: &Address) -> MarketView {
        read_market(&self.svm.get_account(&market_pda(mint)).expect("market").data)
    }
    pub fn position(&self, mint: &Address, hat: &Address) -> Option<PositionView> {
        self.account(&position_pda(mint, hat)).filter(|a| a.owner == hatdex_id()).map(|a| read_position(&a.data))
    }
    pub fn vault(&self) -> VaultView {
        let a = self.svm.get_account(&vault_pda()).expect("vault");
        assert_eq!(a.owner, vault_id(), "the vault is owned by the vault program");
        read_vault(&a.data)
    }
    pub fn reserves(&self) -> ReservesView {
        let a = self.svm.get_account(&reserves_pda()).expect("reserves");
        assert_eq!(a.owner, vault_id(), "reserves owned by the vault program");
        read_reserves(&a.data)
    }

    /// Vault lamports as the contract defines them, read independently of the program:
    /// the account's lamports minus LiteSVM's rent-exempt minimum for 106 bytes. Asserts
    /// the account is at or above that minimum.
    pub fn vault_lamports(&self) -> u64 {
        let lamports = self.lamports(&vault_pda());
        let rent = self.rent(VAULT_SIZE);
        assert!(lamports >= rent, "the vault never falls below its rent-exempt minimum: {lamports} < {rent}");
        lamports - rent
    }

    /// Token amount of a Token-2022 account (amount at offset 64).
    pub fn token_amount(&self, account: &Address) -> u64 {
        let a = self.svm.get_account(account).expect("token account");
        assert_eq!(a.owner, token_2022_id());
        u64_at(&a.data, 64)
    }

    pub fn clock(&self) -> Clock {
        self.svm.get_sysvar::<Clock>()
    }
    pub fn set_clock(&mut self, slot: u64, unix_timestamp: i64) {
        let mut clock = self.clock();
        clock.slot = slot;
        clock.unix_timestamp = unix_timestamp;
        self.svm.set_sysvar(&clock);
    }

    /// Sends one legacy transaction. Expires the blockhash first so a repeated
    /// instruction is a new transaction.
    pub fn send(&mut self, payer: &Keypair, ixs: &[Instruction], signers: &[&Keypair]) -> Result<Sent, FailedTransactionMetadata> {
        self.svm.expire_blockhash();
        let message = Message::new(ixs, Some(&payer.pubkey()));
        let account_keys = message.account_keys.clone();
        let mut all: Vec<&Keypair> = vec![payer];
        for s in signers {
            if !all.iter().any(|k| k.pubkey() == s.pubkey()) {
                all.push(s);
            }
        }
        let tx = Transaction::new(&all, message, self.svm.latest_blockhash());
        let meta = self.svm.send_transaction(tx)?;
        Ok(Sent::new(meta, account_keys))
    }

    /// A legacy transaction whose signatures are left empty. Only for a harness made with
    /// `uninitialized_without_sigverify`: it lets the sample addresses of the vectors sign.
    pub fn send_unsigned(&mut self, payer: &Address, ixs: &[Instruction]) -> Result<Sent, FailedTransactionMetadata> {
        assert!(!self.svm.get_sigverify(), "send_unsigned needs signature checks off");
        self.svm.expire_blockhash();
        let mut message = Message::new(ixs, Some(payer));
        message.recent_blockhash = self.svm.latest_blockhash();
        let account_keys = message.account_keys.clone();
        let tx = Transaction::new_unsigned(message);
        let meta = self.svm.send_transaction(tx)?;
        Ok(Sent::new(meta, account_keys))
    }

    /// A relayed transaction: the relayer pays the fee, the given keys also sign.
    pub fn relay(&mut self, ixs: &[Instruction], signers: &[&Keypair]) -> Result<Sent, FailedTransactionMetadata> {
        let relayer = self.relayer.insecure_clone();
        self.send(&relayer, ixs, signers)
    }

    /// A version-1 transaction (the relayed format, C-10) with both budgets set.
    pub fn send_v1(
        &mut self,
        payer: &Keypair,
        ixs: &[Instruction],
        signers: &[&Keypair],
        compute_unit_limit: u32,
        loaded_accounts_limit: u32,
    ) -> Result<Sent, FailedTransactionMetadata> {
        self.svm.expire_blockhash();
        let config = TransactionConfig::empty()
            .with_compute_unit_limit(compute_unit_limit)
            .with_loaded_accounts_data_size_limit(loaded_accounts_limit);
        let msg = v1::Message::try_compile_with_config(&payer.pubkey(), ixs, self.svm.latest_blockhash(), config).expect("compile v1");
        let account_keys = msg.account_keys.clone();
        let mut all: Vec<&Keypair> = vec![payer];
        for s in signers {
            if !all.iter().any(|k| k.pubkey() == s.pubkey()) {
                all.push(s);
            }
        }
        let tx = VersionedTransaction::try_new(VersionedMessage::V1(msg), &all).expect("sign v1");
        let meta = self.svm.send_transaction(tx)?;
        Ok(Sent::new(meta, account_keys))
    }

    /// A relayed version-1 transaction.
    pub fn relay_v1(&mut self, ixs: &[Instruction], signers: &[&Keypair], compute_unit_limit: u32, loaded_accounts_limit: u32) -> Result<Sent, FailedTransactionMetadata> {
        let relayer = self.relayer.insecure_clone();
        self.send_v1(&relayer, ixs, signers, compute_unit_limit, loaded_accounts_limit)
    }

    /// Creates a coin from `creator` (funded here with what creation costs).
    pub fn create_coin(&mut self, creator: &Keypair, seed: &str) -> Address {
        let args = coin_args(seed);
        let creator_key = creator.pubkey();
        let need = self.create_cost(&args);
        self.set_lamports(&creator_key, need);
        let ix = ix_create_coin(&creator_key, None, &args);
        self.relay(&[ix], &[creator]).expect("create_coin");
        mint_pda(&args.coin_id)
    }

    /// Lamports a creating hat spends: market, mint (with metadata) and vault rent.
    pub fn create_cost(&self, args: &CoinArgs) -> u64 {
        let metadata = 4 + 32 + 32 + 4 + args.name.len() + 4 + args.symbol.len() + 4 + args.uri.len() + 4;
        self.rent(MARKET_SIZE) + self.rent(234 + metadata) + self.rent(165)
    }

    /// Lamports a buy spends from the hat: quote_in, the relayer fee and the position's rent
    /// when the hat has no position yet. What the vault pays the hat in a BUY.
    pub fn buy_cost(&self, mint: &Address, hat: &Address, quote_in: u64, relayer_fee: u64) -> u64 {
        let rent = if self.position(mint, hat).is_some() { 0 } else { self.rent(POSITION_SIZE) };
        quote_in + relayer_fee + rent
    }

    /// Funds a hat with exactly what a buy spends (position rent when it has none) and buys.
    pub fn buy(&mut self, hat: &Keypair, mint: &Address, quote_in: u64) -> Result<Sent, FailedTransactionMetadata> {
        let hat_key = hat.pubkey();
        // Exactly what the buy spends, as the vault's payment funds it; nothing left over.
        let cost = self.buy_cost(mint, &hat_key, quote_in, 0);
        self.set_lamports(&hat_key, cost);
        self.relay(&[ix_buy(&hat_key, None, mint, quote_in, 0, 0)], &[hat])
    }

    pub fn sell(&mut self, hat: &Keypair, mint: &Address, base_in: u64) -> Result<Sent, FailedTransactionMetadata> {
        let hat_key = hat.pubkey();
        self.relay(&[ix_sell(&hat_key, None, mint, base_in, 0, 0)], &[hat])
    }

    /// A wallet's direct deposit (DEP): legacy, the wallet pays its own network fee.
    pub fn deposit(&mut self, wallet: &Keypair, account: &Address, amount: u64) -> Result<Sent, FailedTransactionMetadata> {
        self.send(wallet, &[ix_vault_deposit(&wallet.pubkey(), account, amount)], &[])
    }

    /// The operator pays from the vault in a relayed transaction (relayer and operator sign).
    pub fn pay(&mut self, kind: u8, recipient: &Address, amount: u64, relayer_fee: u64, reference: [u8; 16]) -> Result<Sent, FailedTransactionMetadata> {
        let operator = self.operator.insecure_clone();
        let relayer = if relayer_fee > 0 { Some(self.relayer.pubkey()) } else { None };
        let ix = ix_vault_pay(&operator.pubkey(), relayer, recipient, kind, amount, relayer_fee, reference);
        self.relay(&[ix], &[&operator])
    }

    /// The operator publishes a statement (relayer pays the fee).
    pub fn publish(&mut self, statement: &Statement) -> Result<Sent, FailedTransactionMetadata> {
        let operator = self.operator.insecure_clone();
        self.relay(&[ix_vault_publish_reserves(&operator.pubkey(), statement)], &[&operator])
    }

    /// Every invariant of docs/program.md, "Rules that hold for every instruction", 3.
    pub fn check_invariants(&self, mint: &Address) {
        let market = self.market(mint);
        let positions: Vec<PositionView> = self
            .svm
            .get_program_accounts(&hatdex_id())
            .into_iter()
            .filter(|(_, a)| a.data.len() == POSITION_SIZE && a.data[..8] == account_discriminator("Position"))
            .map(|(address, a)| {
                let p = read_position(&a.data);
                if p.mint == *mint {
                    assert_eq!(address, position_pda(mint, &p.hat), "position at its derived address");
                    assert_eq!(a.lamports, self.rent(POSITION_SIZE) + p.quote_credit, "position lamports == rent + quote_credit");
                }
                p
            })
            .filter(|p| p.mint == *mint)
            .collect();
        let held: u64 = positions.iter().map(|p| p.base_amount).sum();
        assert_eq!(market.base_reserve + held, market.base_supply, "base_reserve + positions == base_supply");
        assert_eq!(market.base_supply, BASE_SUPPLY);
        assert_eq!(self.token_amount(&base_vault_pda(mint)), market.base_supply, "vault balance == base_supply");
        assert_eq!(
            self.lamports(&market_pda(mint)),
            self.rent(MARKET_SIZE) + market.quote_reserve + market.fees_unclaimed,
            "market lamports == rent + quote_reserve + fees_unclaimed"
        );
        assert_eq!(market.positions_count, positions.len() as u64, "positions_count == open positions");
    }

    /// The vault's own invariants: program-owned, layout readable, at or above its rent.
    pub fn check_vault(&self) {
        let a = self.svm.get_account(&vault_pda()).expect("vault");
        assert_eq!(a.owner, vault_id());
        let v = read_vault(&a.data);
        assert_eq!(v.version, 1);
        let _ = self.vault_lamports();
    }
}

pub fn coin_args(seed: &str) -> CoinArgs<'static> {
    let digest = sha256(format!("hatdex test coin {seed}").as_bytes());
    let mut coin_id = [0u8; 16];
    coin_id.copy_from_slice(&digest[..16]);
    CoinArgs {
        coin_id,
        name: "Top Hat",
        symbol: "HAT",
        uri: "http://127.0.0.1:4320/v1/metadata/00.json",
        metadata_hash: sha256(b"hatdex vector metadata"),
        relayer_fee: 0,
    }
}

/// A request reference: 16 bytes, as clientRefBytes(clientRef) gives them.
pub fn reference(n: u64) -> [u8; 16] {
    let mut r = [0u8; 16];
    r[..8].copy_from_slice(&n.to_le_bytes());
    r[8..].copy_from_slice(&sha256(&n.to_le_bytes())[..8]);
    r
}

/// The custom error number of a failed transaction at instruction `index`.
pub fn custom_error(result: &Result<Sent, FailedTransactionMetadata>) -> Option<(u8, u32)> {
    match result {
        Err(failed) => match &failed.err {
            TransactionError::InstructionError(i, InstructionError::Custom(code)) => Some((*i, *code)),
            _ => None,
        },
        Ok(_) => None,
    }
}

/// Asserts a refusal by instruction index and error number, printing the logs otherwise.
pub fn expect_refusal(result: Result<Sent, FailedTransactionMetadata>, index: u8, code: u32, what: &str) {
    match &result {
        Ok(_) => panic!("{what}: expected error {code} at instruction {index}, but it succeeded"),
        Err(failed) => {
            let got = custom_error(&result);
            assert_eq!(got, Some((index, code)), "{what}: got {:?}\nlogs: {:#?}", failed.err, failed.meta.logs);
        }
    }
}

/// Asserts a refusal by the refusing program, the error's name and its number: the program
/// that failed is `program`, its log names the error, and the number is the frozen one.
pub fn expect_named_refusal(result: Result<Sent, FailedTransactionMetadata>, index: u8, program: &Address, name: &str, code: u32, what: &str) {
    match &result {
        Ok(_) => panic!("{what}: expected {name} ({code}) at instruction {index}, but it succeeded"),
        Err(failed) => {
            let got = custom_error(&result);
            assert_eq!(got, Some((index, code)), "{what}: got {:?}\nlogs: {:#?}", failed.err, failed.meta.logs);
            let logs = &failed.meta.logs;
            let named = format!("Error Code: {name}. Error Number: {code}.");
            assert!(logs.iter().any(|l| l.contains(&named)), "{what}: no log names {name}: {logs:#?}");
            // The runtime's line for the program that returned the error.
            let refused_by = format!("Program {program} failed: custom program error: {code:#x}");
            assert!(logs.iter().any(|l| l == &refused_by), "{what}: not refused by {program}: {logs:#?}");
        }
    }
}

/// expect_named_refusal for the vault program's own errors.
pub fn expect_vault_refusal(result: Result<Sent, FailedTransactionMetadata>, index: u8, name: &str, what: &str) {
    expect_named_refusal(result, index, &vault_id(), name, vault_code(name), what)
}

/// expect_named_refusal for the exchange program's own errors.
pub fn expect_hatdex_refusal(result: Result<Sent, FailedTransactionMetadata>, index: u8, name: &str, what: &str) {
    expect_named_refusal(result, index, &hatdex_id(), name, hatdex_code(name), what)
}

/// A deterministic generator (splitmix64), so walks replay identically.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn vectors_dir() -> String {
    std::env::var("HATDEX_VECTORS").unwrap_or_else(|_| format!("{}/../../packages/contracts/vectors", env!("CARGO_MANIFEST_DIR")))
}

fn contracts_dir() -> String {
    std::env::var("HATDEX_CONTRACTS").unwrap_or_else(|_| format!("{}/../../packages/contracts", env!("CARGO_MANIFEST_DIR")))
}

/// Reads a vectors file from packages/contracts/vectors.
pub fn vectors(name: &str) -> serde_json::Value {
    let dir = vectors_dir();
    let text = std::fs::read_to_string(format!("{dir}/{name}")).unwrap_or_else(|e| panic!("read {dir}/{name}: {e}"));
    serde_json::from_str(&text).expect("vectors json")
}

/// Reads `export const <name> = { Key: 6000, ... }` from packages/contracts/src/program/<file>,
/// in source order: the frozen error numbers as the contract states them.
pub fn contract_error_table(file: &str, name: &str) -> Vec<(String, u32)> {
    let path = format!("{}/src/program/{file}", contracts_dir());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let head = format!("export const {name} = {{");
    let start = text.find(&head).unwrap_or_else(|| panic!("{path}: no {head}")) + head.len();
    let body = &text[start..];
    let end = body.find('}').expect("closing brace");
    body[..end]
        .lines()
        .filter_map(|line| {
            let line = line.trim().trim_end_matches(',');
            let (key, value) = line.split_once(':')?;
            Some((key.trim().to_string(), value.trim().parse().ok()?))
        })
        .collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}
