//! Meteora's Dynamic Bonding Curve and DAMM v2, and the token programs, as mainnet runs them:
//! the program bytes and accounts dumped read-only from mainnet by
//! scripts/fetch-mainnet-fixtures.mjs, loaded into LiteSVM, and the instructions of a router
//! trade built from the bytes of packages/contracts/src/meteora.ts and program/vault.ts.
//!
//! Fixtures come from HATDEX_FIXTURES_DIR (default .fixtures/mainnet at the repository root). A missing
//! fixture fails the test with the command that fetches it; nothing here is ever skipped.

use crate::*;
use litesvm::types::{FailedTransactionMetadata, TransactionMetadata};
use litesvm::LiteSVM;
use solana_account::Account;
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::{v1, v1::TransactionConfig, VersionedMessage};
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;

// ------------------------------------------------------------------ ids (meteora.ts)

pub const DBC_PROGRAM_ID: &str = "dbcij3LWUppWqq96dh6gJWwBifmcGfLSB5D4DuSMaqN";
pub const DAMM_V2_PROGRAM_ID: &str = "cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG";
pub const DBC_POOL_AUTHORITY: &str = "FhVo3mqL8PW5pH5U2CN4XE33DokiyZnUwuGpH2hmHLuM";
pub const DAMM_V2_POOL_AUTHORITY: &str = "HLnpSz9h2S4hiLQ43rnSD9XkcUThA7B8hQMKmDaiTLcC";
pub const DAMM_V2_MIGRATION_CONFIG: &str = "A8gMrEPJkacWkcb3DGwtJwTe16HktSEfvwtuDh2MCtck";
pub const TOKEN_PROGRAM_ID: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const ATA_PROGRAM_ID: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
pub const WRAPPED_SOL_MINT: &str = "So11111111111111111111111111111111111111112";
pub const COMPUTE_BUDGET_PROGRAM_ID: &str = "ComputeBudget111111111111111111111111111111";
pub const SYSVAR_INSTRUCTIONS_ID: &str = "Sysvar1nstructions1111111111111111111111111";
pub const BPF_LOADER_2_ID: &str = "BPFLoader2111111111111111111111111111111111";
/// Program data accounts of the upgradeable token programs on mainnet (fetched with --also).
pub const TOKEN_2022_PROGRAM_DATA: &str = "DoU57AYuPFu2QU514RktNPG22QhApEjnKxnBcu4BHDTY";
pub const TOKEN_PROGRAM_DATA: &str = "3gvYRKWyXRR9xKWe1ZjPhLY5ZJRN7KDB4rFZFGoJfFk2";

pub fn dbc_id() -> Address {
    addr(DBC_PROGRAM_ID)
}
pub fn damm_id() -> Address {
    addr(DAMM_V2_PROGRAM_ID)
}
pub fn token_id() -> Address {
    addr(TOKEN_PROGRAM_ID)
}
pub fn ata_program_id() -> Address {
    addr(ATA_PROGRAM_ID)
}
pub fn wsol_mint() -> Address {
    addr(WRAPPED_SOL_MINT)
}
pub fn compute_budget_id() -> Address {
    addr(COMPUTE_BUDGET_PROGRAM_ID)
}

/// Instruction discriminators of meteora.ts, METEORA_INSTRUCTION_DISCRIMINATOR.
pub const SWAP2: [u8; 8] = [0x41, 0x4b, 0x3f, 0x4c, 0xeb, 0x5b, 0x5b, 0x88];
pub const INITIALIZE_VIRTUAL_POOL_WITH_TOKEN2022: [u8; 8] = [0xa9, 0x76, 0x33, 0x4e, 0x91, 0x6e, 0xdc, 0x9b];
pub const CREATE_CONFIG: [u8; 8] = [0xc9, 0xcf, 0xf3, 0x72, 0x4b, 0x6f, 0x2f, 0xbd];
pub const MIGRATION_DAMM_V2: [u8; 8] = [0x9c, 0xa9, 0xe6, 0x67, 0x35, 0xe4, 0x50, 0x40];
/// Event discriminators (METEORA_EVENT_DISCRIMINATOR).
pub const EVT_SWAP2: [u8; 8] = [0xbd, 0x42, 0x33, 0xa8, 0x26, 0x50, 0x75, 0x99];
pub const EVT_INITIALIZE_POOL: [u8; 8] = [0xe4, 0x32, 0xf6, 0x55, 0xcb, 0x42, 0x86, 0x25];
pub const EVT_CURVE_COMPLETE: [u8; 8] = [0xe5, 0xe7, 0x56, 0x54, 0x9c, 0x86, 0x4b, 0x18];

pub const SWAP_MODE_EXACT_IN: u8 = 0;
pub const SWAP_MODE_PARTIAL_FILL: u8 = 1;

/// Bytes of a plain SPL token account (wrapped SOL is one).
pub const TOKEN_ACCOUNT_SIZE: usize = 165;

// ------------------------------------------------------------------ fixtures

pub fn fixtures_dir() -> String {
    std::env::var("HATDEX_FIXTURES_DIR").unwrap_or_else(|_| format!("{}/../../.fixtures/mainnet", env!("CARGO_MANIFEST_DIR")))
}

const FETCH: &str = "HATDEX_FIXTURES_RPC_URL=<a mainnet RPC URL> node scripts/fetch-mainnet-fixtures.mjs --out .fixtures/mainnet \
--also TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb --also DoU57AYuPFu2QU514RktNPG22QhApEjnKxnBcu4BHDTY \
--also TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA --also 3gvYRKWyXRR9xKWe1ZjPhLY5ZJRN7KDB4rFZFGoJfFk2 \
--also ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL (from the repository root; read-only)";

fn fixture_bytes(relative: &str) -> Vec<u8> {
    let path = format!("{}/{relative}", fixtures_dir());
    std::fs::read(&path).unwrap_or_else(|e| panic!("mainnet fixture {path} is missing ({e}). Fetch it with: {FETCH}"))
}

/// One dumped account, in the format of `solana account --output json`.
pub fn fixture_account(address: &str) -> Account {
    let text = String::from_utf8(fixture_bytes(&format!("accounts/{address}.json"))).expect("utf8");
    let v: serde_json::Value = serde_json::from_str(&text).expect("fixture json");
    let a = &v["account"];
    assert_eq!(a["data"][1].as_str(), Some("base64"), "{address}: base64 data");
    Account {
        lamports: a["lamports"].as_u64().expect("lamports"),
        data: base64_decode(a["data"][0].as_str().expect("data")),
        owner: addr(a["owner"].as_str().expect("owner")),
        executable: a["executable"].as_bool().expect("executable"),
        rent_epoch: 0,
    }
}

/// sha256 of each Meteora program file as the manifest pins it (scripts/mainnet-fixtures.json,
/// meteora.ts METEORA_FACTS). A different file is a Meteora upgrade: the proof stops.
pub const DBC_SHA256: &str = "e2bfc853c1a1778dd8ee40ea9a0f3edf5587442360c57c685e7e3024ad0cad47";
pub const DAMM_V2_SHA256: &str = "967ff9fb161eec2e62f66d2c899100739fb747c445f697b8625c86b31b9a2022";

/// What was loaded, for the evidence.
#[derive(Clone, Debug)]
pub struct LoadedPrograms {
    pub entries: Vec<(String, String, usize, String)>, // (name, address, bytes, sha256)
}

/// Loads DBC, DAMM v2, SPL Token, Token-2022 and the Associated Token program from the mainnet
/// dumps (replacing LiteSVM's bundled token programs), and the accounts they read.
pub fn load_mainnet_meteora(svm: &mut LiteSVM) -> LoadedPrograms {
    let mut entries = vec![];
    let dbc = fixture_bytes("dbc.so");
    let damm = fixture_bytes("damm_v2.so");
    assert_eq!(hex(&sha256(&dbc)), DBC_SHA256, "dbc.so differs from the manifest: Meteora upgraded the program; stop and report");
    assert_eq!(hex(&sha256(&damm)), DAMM_V2_SHA256, "damm_v2.so differs from the manifest: Meteora upgraded the program; stop and report");
    svm.add_program(dbc_id(), &dbc).expect("load dbc.so");
    svm.add_program(damm_id(), &damm).expect("load damm_v2.so");
    entries.push(("dbc".into(), DBC_PROGRAM_ID.into(), dbc.len(), hex(&sha256(&dbc))));
    entries.push(("damm_v2".into(), DAMM_V2_PROGRAM_ID.into(), damm.len(), hex(&sha256(&damm))));
    for (name, program, data) in [("token_2022", TOKEN_2022_PROGRAM_ID, TOKEN_2022_PROGRAM_DATA), ("token", TOKEN_PROGRAM_ID, TOKEN_PROGRAM_DATA)] {
        let account = fixture_account(data);
        assert_eq!(account.owner, addr(LOADER_V3_ID), "{name}: program data owned by the upgradeable loader");
        let elf = &account.data[45..];
        svm.add_program(addr(program), elf).unwrap_or_else(|e| panic!("load {name}: {e:?}"));
        entries.push((name.into(), program.into(), elf.len(), hex(&sha256(elf))));
    }
    let ata = fixture_account(ATA_PROGRAM_ID);
    assert_eq!(ata.owner, addr(BPF_LOADER_2_ID), "the Associated Token program is a BPFLoader2 program");
    svm.add_program_with_loader(ata_program_id(), &ata.data, addr(BPF_LOADER_2_ID)).expect("load the associated token program");
    entries.push(("associated_token".into(), ATA_PROGRAM_ID.into(), ata.data.len(), hex(&sha256(&ata.data))));
    for address in [DAMM_V2_MIGRATION_CONFIG, DBC_POOL_AUTHORITY, DAMM_V2_POOL_AUTHORITY, WRAPPED_SOL_MINT] {
        svm.set_account(addr(address), fixture_account(address)).expect("set fixture account");
    }
    LoadedPrograms { entries }
}

pub fn base64_decode(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut table = [255u8; 256];
    for (i, c) in ALPHABET.iter().enumerate() {
        table[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0;
    for c in text.bytes() {
        if c == b'=' {
            break;
        }
        let v = table[c as usize];
        assert!(v != 255, "not base64");
        buffer = (buffer << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    out
}

// ------------------------------------------------------------------ addresses

pub fn ata(owner: &Address, mint: &Address, token_program: &Address) -> Address {
    pda(&[owner.as_ref(), token_program.as_ref(), mint.as_ref()], &ata_program_id()).0
}

fn ordered<'a>(a: &'a Address, b: &'a Address) -> (&'a Address, &'a Address) {
    if a.as_ref() > b.as_ref() {
        (a, b)
    } else {
        (b, a)
    }
}

/// DBC virtual pool: ["pool", config, larger mint, smaller mint].
pub fn dbc_pool(config: &Address, base_mint: &Address, quote_mint: &Address) -> Address {
    let (larger, smaller) = ordered(base_mint, quote_mint);
    pda(&[b"pool", config.as_ref(), larger.as_ref(), smaller.as_ref()], &dbc_id()).0
}
pub fn dbc_token_vault(mint: &Address, pool: &Address) -> Address {
    pda(&[b"token_vault", mint.as_ref(), pool.as_ref()], &dbc_id()).0
}
pub fn damm_pool(damm_config: &Address, a: &Address, b: &Address) -> Address {
    let (larger, smaller) = ordered(a, b);
    pda(&[b"pool", damm_config.as_ref(), larger.as_ref(), smaller.as_ref()], &damm_id()).0
}
pub fn damm_token_vault(mint: &Address, pool: &Address) -> Address {
    pda(&[b"token_vault", mint.as_ref(), pool.as_ref()], &damm_id()).0
}
pub fn damm_position(nft_mint: &Address) -> Address {
    pda(&[b"position", nft_mint.as_ref()], &damm_id()).0
}
pub fn damm_position_nft_account(nft_mint: &Address) -> Address {
    pda(&[b"position_nft_account", nft_mint.as_ref()], &damm_id()).0
}
pub fn dbc_damm_v2_migration_metadata(pool: &Address) -> Address {
    pda(&[b"damm_v2", pool.as_ref()], &dbc_id()).0
}
pub fn event_authority_of(program: &Address) -> Address {
    pda(&[b"__event_authority"], program).0
}
pub fn pool_authority_of(program: &Address) -> Address {
    pda(&[b"pool_authority"], program).0
}

// ------------------------------------------------------------------ instructions

/// Associated Token CreateIdempotent (data [1]).
pub fn ix_ata_create_idempotent(payer: &Address, owner: &Address, mint: &Address, token_program: &Address) -> Instruction {
    Instruction {
        program_id: ata_program_id(),
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(ata(owner, mint, token_program), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(system_id(), false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1],
    }
}

/// Token SyncNative (tag 17) on a wrapped-SOL account.
pub fn ix_sync_native(account: &Address) -> Instruction {
    Instruction { program_id: token_id(), accounts: vec![AccountMeta::new(*account, false)], data: vec![17] }
}

/// Token CloseAccount (tag 9): account, destination, owner.
pub fn ix_close_account(token_program: &Address, account: &Address, destination: &Address, owner: &Address) -> Instruction {
    Instruction {
        program_id: *token_program,
        accounts: vec![AccountMeta::new(*account, false), AccountMeta::new(*destination, false), AccountMeta::new_readonly(*owner, true)],
        data: vec![9],
    }
}

pub fn ix_set_compute_unit_limit(units: u32) -> Instruction {
    let mut data = vec![2];
    data.extend_from_slice(&units.to_le_bytes());
    Instruction { program_id: compute_budget_id(), accounts: vec![], data }
}
pub fn ix_set_compute_unit_price(micro_lamports: u64) -> Instruction {
    let mut data = vec![3];
    data.extend_from_slice(&micro_lamports.to_le_bytes());
    Instruction { program_id: compute_budget_id(), accounts: vec![], data }
}
pub fn ix_set_loaded_accounts_data_size_limit(bytes: u32) -> Instruction {
    let mut data = vec![4];
    data.extend_from_slice(&bytes.to_le_bytes());
    Instruction { program_id: compute_budget_id(), accounts: vec![], data }
}

pub fn encode_swap2(amount0: u64, amount1: u64, mode: u8) -> Vec<u8> {
    let mut d = SWAP2.to_vec();
    d.extend_from_slice(&amount0.to_le_bytes());
    d.extend_from_slice(&amount1.to_le_bytes());
    d.push(mode);
    d
}

/// The accounts a DBC pool's swap needs, read from the pool account.
#[derive(Clone, Debug)]
pub struct DbcVenue {
    pub config: Address,
    pub pool: Address,
    pub base_mint: Address,
    pub base_vault: Address,
    pub quote_vault: Address,
    pub base_token_program: Address,
}

/// DBC swap2 in the account order of DBC_SWAP2_ACCOUNTS, referral "none" (the DBC program id),
/// then `extra` as remaining accounts.
pub fn ix_dbc_swap2(v: &DbcVenue, payer: &Address, input: &Address, output: &Address, amount0: u64, amount1: u64, mode: u8, extra: &[AccountMeta]) -> Instruction {
    let mut accounts = vec![
        AccountMeta::new_readonly(addr(DBC_POOL_AUTHORITY), false),
        AccountMeta::new_readonly(v.config, false),
        AccountMeta::new(v.pool, false),
        AccountMeta::new(*input, false),
        AccountMeta::new(*output, false),
        AccountMeta::new(v.base_vault, false),
        AccountMeta::new(v.quote_vault, false),
        AccountMeta::new_readonly(v.base_mint, false),
        AccountMeta::new_readonly(wsol_mint(), false),
        AccountMeta::new_readonly(*payer, true),
        AccountMeta::new_readonly(v.base_token_program, false),
        AccountMeta::new_readonly(token_id(), false),
        AccountMeta::new_readonly(dbc_id(), false),
        AccountMeta::new_readonly(event_authority_of(&dbc_id()), false),
        AccountMeta::new_readonly(dbc_id(), false),
    ];
    accounts.extend_from_slice(extra);
    Instruction { program_id: dbc_id(), accounts, data: encode_swap2(amount0, amount1, mode) }
}

/// A graduated coin's DAMM v2 pool: token A the coin, token B wrapped SOL.
#[derive(Clone, Debug)]
pub struct DammVenue {
    pub pool: Address,
    pub token_a_mint: Address,
    pub token_b_mint: Address,
    pub token_a_vault: Address,
    pub token_b_vault: Address,
    pub token_a_program: Address,
    pub token_b_program: Address,
}

/// DAMM v2 swap2 in the account order of DAMM_V2_SWAP2_ACCOUNTS, referral "none".
pub fn ix_damm_swap2(v: &DammVenue, payer: &Address, input: &Address, output: &Address, amount0: u64, amount1: u64, mode: u8) -> Instruction {
    Instruction {
        program_id: damm_id(),
        accounts: vec![
            AccountMeta::new_readonly(addr(DAMM_V2_POOL_AUTHORITY), false),
            AccountMeta::new(v.pool, false),
            AccountMeta::new(*input, false),
            AccountMeta::new(*output, false),
            AccountMeta::new(v.token_a_vault, false),
            AccountMeta::new(v.token_b_vault, false),
            AccountMeta::new_readonly(v.token_a_mint, false),
            AccountMeta::new_readonly(v.token_b_mint, false),
            AccountMeta::new_readonly(*payer, true),
            AccountMeta::new_readonly(v.token_a_program, false),
            AccountMeta::new_readonly(v.token_b_program, false),
            AccountMeta::new_readonly(damm_id(), false),
            AccountMeta::new_readonly(event_authority_of(&damm_id()), false),
            AccountMeta::new_readonly(damm_id(), false),
        ],
        data: encode_swap2(amount0, amount1, mode),
    }
}

/// DBC initialize_virtual_pool_with_token2022 in the order of DBC_INITIALIZE_POOL_ACCOUNTS.
pub fn ix_dbc_initialize_pool(config: &Address, creator: &Address, base_mint: &Address, payer: &Address, name: &str, symbol: &str, uri: &str) -> Instruction {
    let pool = dbc_pool(config, base_mint, &wsol_mint());
    let mut data = INITIALIZE_VIRTUAL_POOL_WITH_TOKEN2022.to_vec();
    for s in [name, symbol, uri] {
        data.extend_from_slice(&(s.len() as u32).to_le_bytes());
        data.extend_from_slice(s.as_bytes());
    }
    Instruction {
        program_id: dbc_id(),
        accounts: vec![
            AccountMeta::new_readonly(*config, false),
            AccountMeta::new_readonly(addr(DBC_POOL_AUTHORITY), false),
            AccountMeta::new_readonly(*creator, true),
            AccountMeta::new(*base_mint, true),
            AccountMeta::new_readonly(wsol_mint(), false),
            AccountMeta::new(pool, false),
            AccountMeta::new(dbc_token_vault(base_mint, &pool), false),
            AccountMeta::new(dbc_token_vault(&wsol_mint(), &pool), false),
            AccountMeta::new(*payer, true),
            AccountMeta::new_readonly(token_id(), false),
            AccountMeta::new_readonly(token_2022_id(), false),
            AccountMeta::new_readonly(system_id(), false),
            AccountMeta::new_readonly(event_authority_of(&dbc_id()), false),
            AccountMeta::new_readonly(dbc_id(), false),
        ],
        data,
    }
}

/// The terms of a DBC config in the shape of HATDEX_DBC_CONFIG_TERMS, with the curve to encode.
#[derive(Clone, Debug)]
pub struct ConfigTerms {
    pub trade_fee_numerator: u64, // of 1e9: 1% = 10,000,000
    pub migration_quote_threshold: u64,
    pub sqrt_start_price: u128,
    pub total_supply: u64,
    pub curve: Vec<(u128, u128)>, // (sqrt_price, liquidity)
    pub migrated_pool_fee_bps: u16,
}

/// Borsh of ConfigParameters (dynamic_bonding_curve 0.2.1, the IDL in the SDK 1.5.13), field by
/// field, with the HATDEX_DBC_CONFIG_TERMS values: wrapped-SOL quote fees (collect mode 0), DAMM v2
/// migration (1), timestamp activation (1), Token-2022 (1), 6 decimals, 100% of the liquidity
/// permanently locked for the partner, nothing for the creator, no vesting, migration fee option 6
/// (customizable), fixed supply, metadata immutable (1), no migration fee, no creation fee, first
/// swap with the minimum fee.
pub fn encode_config_parameters(t: &ConfigTerms) -> Vec<u8> {
    let mut d = vec![];
    // pool_fees.base_fee: cliff_fee_numerator, first_factor (periods), second_factor, third_factor, base_fee_mode
    d.extend_from_slice(&t.trade_fee_numerator.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&0u64.to_le_bytes());
    d.extend_from_slice(&0u64.to_le_bytes());
    d.push(0);
    d.push(0); // dynamic_fee: None
    d.push(0); // collect_fee_mode: quote
    d.push(1); // migration_option: DAMM v2
    d.push(1); // activation_type: timestamp
    d.push(1); // token_type: Token-2022
    d.push(6); // token_decimal
    d.push(0); // partner_liquidity_percentage
    d.push(100); // partner_permanent_locked_liquidity_percentage
    d.push(0); // creator_liquidity_percentage
    d.push(0); // creator_permanent_locked_liquidity_percentage
    d.extend_from_slice(&t.migration_quote_threshold.to_le_bytes());
    d.extend_from_slice(&t.sqrt_start_price.to_le_bytes());
    for _ in 0..5 {
        d.extend_from_slice(&0u64.to_le_bytes()); // locked_vesting
    }
    d.push(6); // migration_fee_option: customizable
    d.push(1); // token_supply: Some
    d.extend_from_slice(&t.total_supply.to_le_bytes());
    d.extend_from_slice(&t.total_supply.to_le_bytes());
    d.push(0); // creator_trading_fee_percentage
    d.push(1); // token_update_authority: immutable
    d.push(0); // migration_fee.fee_percentage
    d.push(0); // migration_fee.creator_fee_percentage
    d.push(0); // migrated_pool_fee.collect_fee_mode: quote
    d.push(0); // migrated_pool_fee.dynamic_fee: off
    d.extend_from_slice(&t.migrated_pool_fee_bps.to_le_bytes());
    d.extend_from_slice(&0u64.to_le_bytes()); // pool_creation_fee
    for _ in 0..2 {
        // partner and creator liquidity vesting: none
        d.push(0);
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(&0u16.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
    }
    d.push(0); // migrated_pool_base_fee_mode: time scheduler, linear
    d.extend_from_slice(&0u16.to_le_bytes()); // market cap scheduler: none
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&0u64.to_le_bytes());
    d.push(1); // enable_first_swap_with_min_fee
    d.extend_from_slice(&0u16.to_le_bytes()); // compounding_fee_bps
    d.extend_from_slice(&[0, 0]); // padding
    d.extend_from_slice(&(t.curve.len() as u32).to_le_bytes());
    for (sqrt_price, liquidity) in &t.curve {
        d.extend_from_slice(&sqrt_price.to_le_bytes());
        d.extend_from_slice(&liquidity.to_le_bytes());
    }
    d
}

pub fn ix_dbc_create_config(config: &Address, fee_claimer: &Address, leftover_receiver: &Address, payer: &Address, terms: &ConfigTerms) -> Instruction {
    let mut data = CREATE_CONFIG.to_vec();
    data.extend(encode_config_parameters(terms));
    Instruction {
        program_id: dbc_id(),
        accounts: vec![
            AccountMeta::new(*config, true),
            AccountMeta::new_readonly(*fee_claimer, false),
            AccountMeta::new_readonly(*leftover_receiver, false),
            AccountMeta::new_readonly(wsol_mint(), false),
            AccountMeta::new(*payer, true),
            AccountMeta::new_readonly(system_id(), false),
            AccountMeta::new_readonly(event_authority_of(&dbc_id()), false),
            AccountMeta::new_readonly(dbc_id(), false),
        ],
        data,
    }
}

/// DBC migration_damm_v2 as the SDK's migrateToDammV2 builds it, the DAMM v2 config as the one
/// remaining account.
pub fn ix_dbc_migration_damm_v2(pool: &Address, config: &Address, base_mint: &Address, base_vault: &Address, quote_vault: &Address, payer: &Address, first_nft: &Address, second_nft: &Address) -> Instruction {
    let damm_config = addr(DAMM_V2_MIGRATION_CONFIG);
    let damm = damm_pool(&damm_config, base_mint, &wsol_mint());
    Instruction {
        program_id: dbc_id(),
        accounts: vec![
            AccountMeta::new(*pool, false),
            AccountMeta::new_readonly(dbc_damm_v2_migration_metadata(pool), false),
            AccountMeta::new_readonly(*config, false),
            AccountMeta::new(addr(DBC_POOL_AUTHORITY), false),
            AccountMeta::new(damm, false),
            AccountMeta::new(*first_nft, true),
            AccountMeta::new(damm_position_nft_account(first_nft), false),
            AccountMeta::new(damm_position(first_nft), false),
            AccountMeta::new(*second_nft, true),
            AccountMeta::new(damm_position_nft_account(second_nft), false),
            AccountMeta::new(damm_position(second_nft), false),
            AccountMeta::new_readonly(addr(DAMM_V2_POOL_AUTHORITY), false),
            AccountMeta::new_readonly(damm_id(), false),
            AccountMeta::new(*base_mint, false),
            AccountMeta::new(wsol_mint(), false),
            AccountMeta::new(damm_token_vault(base_mint, &damm), false),
            AccountMeta::new(damm_token_vault(&wsol_mint(), &damm), false),
            AccountMeta::new(*base_vault, false),
            AccountMeta::new(*quote_vault, false),
            AccountMeta::new(*payer, true),
            AccountMeta::new_readonly(token_2022_id(), false),
            AccountMeta::new_readonly(token_id(), false),
            AccountMeta::new_readonly(token_2022_id(), false),
            AccountMeta::new_readonly(event_authority_of(&damm_id()), false),
            AccountMeta::new_readonly(system_id(), false),
            AccountMeta::new_readonly(damm_config, false),
        ],
        data: MIGRATION_DAMM_V2.to_vec(),
    }
}

// ------------------------------------------------------------------ accounts

pub fn u64_le(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
pub fn u128_le(d: &[u8], o: usize) -> u128 {
    u128::from_le_bytes(d[o..o + 16].try_into().unwrap())
}
pub fn address_at(d: &[u8], o: usize) -> Address {
    Address::new_from_array(d[o..o + 32].try_into().unwrap())
}

/// DBC VirtualPool byte offsets (account discriminator included), from the 0.2.1 IDL's PoolState
/// laid out sequentially; the proof checks each against an account the dumped program wrote.
pub mod virtual_pool {
    pub const SIZE: usize = 424;
    pub const DISCRIMINATOR: [u8; 8] = [0xd5, 0xe0, 0x05, 0xd1, 0x62, 0x45, 0x77, 0x5c];
    pub const CONFIG: usize = 72;
    pub const CREATOR: usize = 104;
    pub const BASE_MINT: usize = 136;
    pub const BASE_VAULT: usize = 168;
    pub const QUOTE_VAULT: usize = 200;
    pub const BASE_RESERVE: usize = 232;
    pub const QUOTE_RESERVE: usize = 240;
    pub const SQRT_PRICE: usize = 280;
    pub const ACTIVATION_POINT: usize = 296;
    pub const IS_MIGRATED: usize = 305;
    pub const MIGRATION_PROGRESS: usize = 308;
}

/// DBC PoolConfig byte offsets (discriminator included), from the 0.2.1 IDL.
pub mod pool_config {
    pub const SIZE: usize = 1048;
    pub const DISCRIMINATOR: [u8; 8] = [0x1a, 0x6c, 0x0e, 0x7b, 0x74, 0xe6, 0x81, 0x2b];
    pub const QUOTE_MINT: usize = 8;
    pub const FEE_CLAIMER: usize = 40;
    pub const LEFTOVER_RECEIVER: usize = 72;
    pub const POOL_FEES: usize = 104; // base fee: cliff_fee_numerator u64 first
    pub const COLLECT_FEE_MODE: usize = 232;
    pub const MIGRATION_OPTION: usize = 233;
    pub const ACTIVATION_TYPE: usize = 234;
    pub const TOKEN_DECIMAL: usize = 235;
    pub const VERSION: usize = 236;
    pub const TOKEN_TYPE: usize = 237;
    pub const QUOTE_TOKEN_FLAG: usize = 238;
    pub const PARTNER_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE: usize = 239;
    pub const PARTNER_LIQUIDITY_PERCENTAGE: usize = 240;
    pub const CREATOR_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE: usize = 241;
    pub const CREATOR_LIQUIDITY_PERCENTAGE: usize = 242;
    pub const MIGRATION_FEE_OPTION: usize = 243;
    pub const FIXED_TOKEN_SUPPLY_FLAG: usize = 244;
    pub const CREATOR_TRADING_FEE_PERCENTAGE: usize = 245;
    pub const TOKEN_UPDATE_AUTHORITY: usize = 246;
    pub const MIGRATION_FEE_PERCENTAGE: usize = 247;
    pub const CREATOR_MIGRATION_FEE_PERCENTAGE: usize = 248;
    pub const SWAP_BASE_AMOUNT: usize = 256;
    pub const MIGRATION_QUOTE_THRESHOLD: usize = 264;
    pub const MIGRATION_BASE_THRESHOLD: usize = 272;
    pub const MIGRATION_SQRT_PRICE: usize = 280;
    pub const PRE_MIGRATION_TOKEN_SUPPLY: usize = 344;
    pub const POST_MIGRATION_TOKEN_SUPPLY: usize = 352;
    pub const MIGRATED_COLLECT_FEE_MODE: usize = 360;
    pub const MIGRATED_DYNAMIC_FEE: usize = 361;
    pub const MIGRATED_POOL_FEE_BPS: usize = 362;
    pub const ENABLE_FIRST_SWAP_WITH_MIN_FEE: usize = 365;
    pub const POOL_CREATION_FEE: usize = 368;
    pub const SQRT_START_PRICE: usize = 392;
    pub const CURVE: usize = 408; // [ (sqrt_price u128, liquidity u128); 20 ]
}

/// DAMM v2 Pool byte offsets (discriminator included), from the cp_amm 0.2.4 IDL.
pub mod damm_pool_layout {
    pub const SIZE: usize = 1112;
    pub const TOKEN_A_MINT: usize = 168;
    pub const TOKEN_B_MINT: usize = 200;
    pub const TOKEN_A_VAULT: usize = 232;
    pub const TOKEN_B_VAULT: usize = 264;
    pub const LIQUIDITY: usize = 360;
    pub const SQRT_PRICE: usize = 456;
    pub const POOL_STATUS: usize = 481;
    pub const CREATOR: usize = 648;
    pub const PERMANENT_LOCK_LIQUIDITY: usize = 552;
}

/// Token amount of a token account of either program (amount at offset 64), 0 when it does not exist.
pub fn token_balance(svm: &LiteSVM, account: &Address) -> u64 {
    match svm.get_account(account) {
        Some(a) if a.data.len() >= 72 && (a.owner == token_id() || a.owner == token_2022_id()) => u64_le(&a.data, 64),
        _ => 0,
    }
}

// ------------------------------------------------------------------ maths

/// The high 128 bits of a 128 x 128 bit product: floor(a * b / 2^128).
pub fn mul_shr_128(a: u128, b: u128) -> u128 {
    let (a1, a0) = (a >> 64, a & u64::MAX as u128);
    let (b1, b0) = (b >> 64, b & u64::MAX as u128);
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 64) + (p01 & u64::MAX as u128) + (p10 & u64::MAX as u128);
    p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64)
}

pub fn isqrt(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = (n as f64).sqrt() as u128;
    while x * x > n {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= n {
        x += 1;
    }
    x
}

/// Q64.64 square root of the price (lamports per base unit) at which `supply` base units are
/// worth `market_cap` lamports: sqrt(market_cap / supply) * 2^64, rounded down.
pub fn sqrt_price_from_market_cap(market_cap: u64, supply: u64) -> u128 {
    let price_x64 = ((market_cap as u128) << 64) / supply as u128;
    isqrt(price_x64 << 64)
}

/// meteora.ts marketCapFromSqrtPrice: floor(sqrtPrice^2 * supply / 2^128).
pub fn market_cap_from_sqrt_price(sqrt_price: u128, supply: u64) -> u128 {
    let squared_hi = mul_shr_128(sqrt_price, sqrt_price); // sqrt^2 / 2^128
    let lo = sqrt_price.wrapping_mul(sqrt_price); // the low 128 bits
    // floor((hi * 2^128 + lo) * supply / 2^128) = hi * supply + floor(lo * supply / 2^128)
    squared_hi * supply as u128 + mul_shr_128(lo, supply as u128)
}

/// getDeltaAmountQuoteUnsigned(lower, upper, liquidity, Down): floor(L * (upper - lower) / 2^128).
pub fn quote_for_liquidity(lower: u128, upper: u128, liquidity: u128) -> u128 {
    mul_shr_128(liquidity, upper - lower)
}

// ------------------------------------------------------------------ the router's money (router.ts)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RouterBuyMoney {
    pub pay_amount: u64,
    pub pay_relayer_fee: u64,
    pub sweep_relayer_fee: u64,
    pub hold: u64,
}

/// routerBuyMoney, line for line.
pub fn router_buy_money(quote_in: u64, relayer_fee: u64, coin_account_rent: u64, wsol_account_rent: u64) -> RouterBuyMoney {
    assert!(quote_in > 0, "quoteIn must be positive");
    let pay_relayer_fee = relayer_fee + coin_account_rent;
    RouterBuyMoney { pay_amount: quote_in, pay_relayer_fee, sweep_relayer_fee: wsol_account_rent, hold: quote_in + pay_relayer_fee }
}

/// routerSellSweepFee.
pub fn router_sell_sweep_fee(relayer_fee: u64, wsol_account_rent: u64) -> u64 {
    relayer_fee + wsol_account_rent
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HybridCreateMoney {
    pub pay_holder: (u64, u64),
    pub pay_wrapped: Option<(u64, u64)>,
    pub sweep_relayer_fee: u64,
    pub hold: u64,
}

/// hybridCreateMoney, line for line. first_buy: (quote_in, coin_account_rent, wsol_account_rent).
pub fn hybrid_create_money(creation_lamports: u64, relayer_fee: u64, first_buy: Option<(u64, u64, u64)>) -> HybridCreateMoney {
    assert!(creation_lamports > 0, "creationLamports must be positive");
    match first_buy {
        None => HybridCreateMoney { pay_holder: (creation_lamports, relayer_fee), pay_wrapped: None, sweep_relayer_fee: 0, hold: creation_lamports + relayer_fee },
        Some((quote_in, coin_rent, wsol_rent)) => {
            let buy = router_buy_money(quote_in, relayer_fee, coin_rent, wsol_rent);
            HybridCreateMoney {
                pay_holder: (creation_lamports, 0),
                pay_wrapped: Some((buy.pay_amount, buy.pay_relayer_fee)),
                sweep_relayer_fee: buy.sweep_relayer_fee,
                hold: creation_lamports + buy.hold,
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RouterSimulation {
    pub vault_delta: i128,
    pub hat_lamports_before: u64,
    pub hat_lamports_after: u64,
    pub relayer_delta: i128,
    pub operator_delta: i128,
    pub coin_delta: i128,
    pub swept: u64,
}

/// routerSimulationProblems, line for line. kind: "router_buy" | "router_sell" | "hybrid_create".
pub fn router_simulation_problems(kind: &str, sim: &RouterSimulation, hold: u64, minimum_out: Option<u64>, amount_in: Option<u64>) -> Vec<&'static str> {
    let mut problems: Vec<&'static str> = vec![];
    let hold = hold as i128;
    if sim.vault_delta < -hold {
        problems.push("vault_paid_more_than_hold");
    }
    if sim.vault_delta != sim.swept as i128 - hold {
        problems.push("vault_paid_more_than_hold");
    }
    if sim.hat_lamports_after != 0 {
        problems.push("hat_keeps_lamports");
    }
    if sim.relayer_delta < 0 {
        problems.push("relayer_loses");
    }
    if sim.operator_delta != 0 {
        problems.push("operator_balance_changed");
    }
    if kind == "router_sell" {
        if amount_in.map(|a| sim.coin_delta != -(a as i128)).unwrap_or(true) {
            problems.push("sale_took_no_coins");
        }
        if sim.swept == 0 {
            problems.push("sale_pays_nothing");
        }
    } else if let Some(min) = minimum_out {
        if sim.coin_delta <= 0 || sim.coin_delta < min as i128 {
            problems.push("below_minimum_out");
        }
    }
    problems.dedup();
    problems
}

// ------------------------------------------------------------------ sending, and what was sent

/// A version-1 transaction as sent: the compiled message, its size, and the result.
pub struct V1Sent {
    pub message: v1::Message,
    pub size: usize,
    pub signers: Vec<Address>,
    pub result: Result<TransactionMetadata, FailedTransactionMetadata>,
}

impl V1Sent {
    pub fn meta(&self) -> &TransactionMetadata {
        match &self.result {
            Ok(m) => m,
            Err(f) => panic!("the transaction failed: {:?}\n{:#?}", f.err, f.meta.logs),
        }
    }
    pub fn ok(&self) -> bool {
        self.result.is_ok()
    }
    pub fn logs(&self) -> &Vec<String> {
        match &self.result {
            Ok(m) => &m.logs,
            Err(f) => &f.meta.logs,
        }
    }
    pub fn keys(&self) -> &Vec<Address> {
        &self.message.account_keys
    }
    /// Inner-instruction data of every self-CPI event of `program`, as with raw_events_of.
    pub fn events_of(&self, program: &Address) -> Vec<Vec<u8>> {
        let keys = self.keys();
        self.meta()
            .inner_instructions
            .iter()
            .flatten()
            .filter(|inner| keys.get(inner.instruction.program_id_index as usize) == Some(program))
            .filter(|inner| inner.instruction.data.len() >= 16 && inner.instruction.data[..8] == EVENT_IX_TAG)
            .map(|inner| inner.instruction.data.clone())
            .collect()
    }
    pub fn vault_events(&self) -> Vec<VaultEvent> {
        self.events_of(&vault_id()).iter().filter_map(|d| decode_vault_event(d)).collect()
    }
}

/// Compiles and sends a version-1 transaction with its budgets in the message config, as the
/// relayed transactions of this product are (C-10, the harness's send_v1).
pub fn send_v1(svm: &mut LiteSVM, payer: &Keypair, ixs: &[Instruction], signers: &[&Keypair], config: TransactionConfig) -> V1Sent {
    svm.expire_blockhash();
    let message = v1::Message::try_compile_with_config(&payer.pubkey(), ixs, svm.latest_blockhash(), config).expect("compile v1");
    let mut all: Vec<&Keypair> = vec![payer];
    for s in signers {
        if !all.iter().any(|k| k.pubkey() == s.pubkey()) {
            all.push(s);
        }
    }
    let size = message.size() + 64 * message.header.num_required_signatures as usize;
    let signer_keys = message.account_keys[..message.header.num_required_signatures as usize].to_vec();
    let tx = VersionedTransaction::try_new(VersionedMessage::V1(message.clone()), &all).expect("sign v1");
    let result = svm.send_transaction(tx);
    V1Sent { message, size, signers: signer_keys, result }
}

/// The same, simulated: nothing changes.
pub fn simulate_v1(svm: &mut LiteSVM, payer: &Keypair, ixs: &[Instruction], signers: &[&Keypair], config: TransactionConfig) -> Result<(), FailedTransactionMetadata> {
    svm.expire_blockhash();
    let message = v1::Message::try_compile_with_config(&payer.pubkey(), ixs, svm.latest_blockhash(), config).expect("compile v1");
    let mut all: Vec<&Keypair> = vec![payer];
    for s in signers {
        if !all.iter().any(|k| k.pubkey() == s.pubkey()) {
            all.push(s);
        }
    }
    let tx = VersionedTransaction::try_new(VersionedMessage::V1(message), &all).expect("sign v1");
    svm.simulate_transaction(tx).map(|_| ())
}

/// The writable flag of account `i` in a compiled message (header arithmetic).
pub fn is_writable(message: &v1::Message, i: usize) -> bool {
    let h = &message.header;
    let signers = h.num_required_signatures as usize;
    if i < signers {
        i < signers - h.num_readonly_signed_accounts as usize
    } else {
        i < message.account_keys.len() - h.num_readonly_unsigned_accounts as usize
    }
}
