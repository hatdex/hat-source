//! Raw Token-2022 instructions the program issues when it creates a coin.
//!
//! Built by hand from the published wire format so the program depends on
//! anchor-lang alone. Each layout is pinned by the program tests, which create a
//! coin in LiteSVM against the bundled Token-2022 binary and read the mint and
//! vault back.

use anchor_lang::prelude::*;
use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};

pub const TOKEN_2022_ID: Pubkey = pubkey!("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");

/// A mint with the MetadataPointer extension: 165 base + 1 account type + 4 TLV header + 64.
pub const MINT_WITH_METADATA_POINTER_LEN: usize = 234;
/// A token account with no extensions.
pub const TOKEN_ACCOUNT_LEN: usize = 165;

/// sha256("spl_token_metadata_interface:initialize_account")[0..8]
const METADATA_INITIALIZE: [u8; 8] = [0xd2, 0xe1, 0x1e, 0xa2, 0x58, 0xb8, 0x4d, 0x8d];
/// sha256("spl_token_metadata_interface:update_the_authority")[0..8]
const METADATA_UPDATE_AUTHORITY: [u8; 8] = [0xd7, 0xe4, 0xa6, 0xe4, 0x54, 0x64, 0x56, 0x7b];

const IX_SET_AUTHORITY: u8 = 6;
const IX_MINT_TO: u8 = 7;
const IX_INITIALIZE_ACCOUNT3: u8 = 18;
const IX_INITIALIZE_MINT2: u8 = 20;
const IX_METADATA_POINTER_EXTENSION: u8 = 39;
const METADATA_POINTER_INITIALIZE: u8 = 0;
const AUTHORITY_TYPE_MINT_TOKENS: u8 = 0;

/// Bytes the TokenMetadata TLV entry adds to the mint: a 4-byte TLV header, the
/// update authority (32), the mint (32), three Borsh strings and an empty
/// additional-metadata vector (4).
pub fn metadata_tlv_len(name: &str, symbol: &str, uri: &str) -> usize {
    4 + 32 + 32 + (4 + name.len()) + (4 + symbol.len()) + (4 + uri.len()) + 4
}

/// MetadataPointer pointing at the mint itself, with no authority to change it.
pub fn initialize_metadata_pointer(mint: &Pubkey) -> Instruction {
    let mut data = Vec::with_capacity(66);
    data.push(IX_METADATA_POINTER_EXTENSION);
    data.push(METADATA_POINTER_INITIALIZE);
    data.extend_from_slice(&[0u8; 32]); // authority: none
    data.extend_from_slice(mint.as_ref()); // metadata address: the mint
    Instruction { program_id: TOKEN_2022_ID, accounts: vec![AccountMeta::new(*mint, false)], data }
}

/// InitializeMint2 with no freeze authority.
pub fn initialize_mint2(mint: &Pubkey, mint_authority: &Pubkey, decimals: u8) -> Instruction {
    let mut data = Vec::with_capacity(35);
    data.push(IX_INITIALIZE_MINT2);
    data.push(decimals);
    data.extend_from_slice(mint_authority.as_ref());
    data.push(0); // freeze authority: none
    Instruction { program_id: TOKEN_2022_ID, accounts: vec![AccountMeta::new(*mint, false)], data }
}

fn push_string(data: &mut Vec<u8>, value: &str) {
    data.extend_from_slice(&(value.len() as u32).to_le_bytes());
    data.extend_from_slice(value.as_bytes());
}

/// TokenMetadata Initialize, with the metadata stored on the mint.
pub fn metadata_initialize(
    mint: &Pubkey,
    update_authority: &Pubkey,
    mint_authority: &Pubkey,
    name: &str,
    symbol: &str,
    uri: &str,
) -> Instruction {
    let mut data = Vec::with_capacity(8 + 12 + name.len() + symbol.len() + uri.len());
    data.extend_from_slice(&METADATA_INITIALIZE);
    push_string(&mut data, name);
    push_string(&mut data, symbol);
    push_string(&mut data, uri);
    Instruction {
        program_id: TOKEN_2022_ID,
        accounts: vec![
            AccountMeta::new(*mint, false),
            AccountMeta::new_readonly(*update_authority, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(*mint_authority, true),
        ],
        data,
    }
}

/// TokenMetadata UpdateAuthority to none: nobody can change the name, symbol or uri afterwards.
pub fn metadata_remove_update_authority(mint: &Pubkey, current_authority: &Pubkey) -> Instruction {
    let mut data = Vec::with_capacity(40);
    data.extend_from_slice(&METADATA_UPDATE_AUTHORITY);
    data.extend_from_slice(&[0u8; 32]);
    Instruction {
        program_id: TOKEN_2022_ID,
        accounts: vec![AccountMeta::new(*mint, false), AccountMeta::new_readonly(*current_authority, true)],
        data,
    }
}

pub fn initialize_account3(account: &Pubkey, mint: &Pubkey, owner: &Pubkey) -> Instruction {
    let mut data = Vec::with_capacity(33);
    data.push(IX_INITIALIZE_ACCOUNT3);
    data.extend_from_slice(owner.as_ref());
    Instruction {
        program_id: TOKEN_2022_ID,
        accounts: vec![AccountMeta::new(*account, false), AccountMeta::new_readonly(*mint, false)],
        data,
    }
}

pub fn mint_to(mint: &Pubkey, account: &Pubkey, authority: &Pubkey, amount: u64) -> Instruction {
    let mut data = Vec::with_capacity(9);
    data.push(IX_MINT_TO);
    data.extend_from_slice(&amount.to_le_bytes());
    Instruction {
        program_id: TOKEN_2022_ID,
        accounts: vec![
            AccountMeta::new(*mint, false),
            AccountMeta::new(*account, false),
            AccountMeta::new_readonly(*authority, true),
        ],
        data,
    }
}

/// SetAuthority(MintTokens, None): the supply can never change again.
pub fn remove_mint_authority(mint: &Pubkey, authority: &Pubkey) -> Instruction {
    Instruction {
        program_id: TOKEN_2022_ID,
        accounts: vec![AccountMeta::new(*mint, false), AccountMeta::new_readonly(*authority, true)],
        data: vec![IX_SET_AUTHORITY, AUTHORITY_TYPE_MINT_TOKENS, 0],
    }
}
