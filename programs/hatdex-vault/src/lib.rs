//! HatDex vault program: the SOL HatDex holds for its users, and the
//! proof-of-reserves statements. Label: local prototype (real components). Not
//! audited; never deployed beyond a local chain.
//!
//! The vault is one program-owned account, PDA ["vault"], whose lamports above
//! its rent-exempt minimum are the pooled SOL (decisions.md D-15, C-15). Who is
//! owed what is HatDex's ledger (services/ledger), not chain state. Each
//! proof-of-reserves statement stores, beside HatDex's figures, what the vault
//! held at that moment, measured by this program (C-18).
//!
//! Custody, stated plainly:
//! - whoever holds the operator key can pay the vault's SOL to any address;
//! - the admin can replace the operator, and so reach the same power;
//! - there is no pause, no cap, no time lock and no instruction that pays out
//!   without the operator's signature, so users depend on HatDex to withdraw.
//!   An offline exit, withdrawal caps and a pause were offered to the owner and
//!   not chosen (decisions.md P-1 to P-3); none of them is here;
//! - the program's upgrade authority can replace this code, and with it every
//!   rule here (decisions.md O-11).
//!
//! What this program never does: hold or move a coin, or touch a market or a
//! position. Those belong to the exchange program (programs/hatdex) and to each
//! holder's hat.
//!
//! "Vault lamports", here and in every event field named `vault_lamports*`,
//! means the Vault account's lamports minus its rent-exempt minimum, read from
//! the Rent sysvar when the instruction runs. No rent figure is embedded. The
//! account never falls below that minimum, and only `pay` lowers its lamports.
//!
//! Contract: docs/program.md ("Vault program"). Bytes:
//! packages/contracts/src/program/vault.ts and packages/contracts/vectors/*.json;
//! where this file and those differ, those win.

use anchor_lang::prelude::*;
use anchor_lang::solana_program::bpf_loader_upgradeable::{self, UpgradeableLoaderState};
use anchor_lang::system_program;

declare_id!("HatVsBbuFH5T81iiw9U6qPVEC3JK9ijQV5NWJboX4PKc");

pub const LAYOUT_VERSION: u8 = 1;

pub const SEED_VAULT: &[u8] = b"vault";
pub const SEED_RESERVES: &[u8] = b"reserves";

// Why the operator pays (`PAY_KIND` in vault.ts). Stored in every `Paid` event,
// so each lamport that leaves the vault is typed on chain.

/// To a hat, in the same transaction as the trade it funds.
pub const PAY_KIND_FUND_HOLDER: u8 = 0;
/// To the address a user asked to withdraw to.
pub const PAY_KIND_WITHDRAWAL: u8 = 1;
/// To HatDex's own Rings funding account: an aggregate rebalance.
pub const PAY_KIND_TREASURY: u8 = 2;
/// Operator equity leaving the vault.
pub const PAY_KIND_OPERATOR: u8 = 3;
/// To the wrapped-SOL token account of a hat that signs the same transaction: the SOL a
/// router trade swaps on a hybrid coin's venue (D-27, C-38). The program pays any
/// recipient; that the account is the signing hat's own is the operator service's check.
pub const PAY_KIND_FUND_WRAPPED: u8 = 4;

#[program]
pub mod hatdex_vault {
    use super::*;

    /// Creates the Vault and the Reserves accounts. Only the program's upgrade
    /// authority may call it, read from the loader's ProgramData in the same
    /// instruction, so nobody can initialise the vault ahead of its deployer and
    /// name its admin or operator. Runs once: the Vault's existence stops a
    /// second call.
    pub fn initialize(ctx: Context<Initialize>, admin: Pubkey, operator: Pubkey) -> Result<()> {
        let accounts = &ctx.accounts;
        check_upgrade_authority(
            &accounts.program.to_account_info(),
            &accounts.program_data.to_account_info(),
            &accounts.authority.key(),
        )?;
        let authority = accounts.authority.to_account_info();
        let vault_info = accounts.vault.to_account_info();
        let reserves_info = accounts.reserves.to_account_info();
        let vault_bump = ctx.bumps.vault;
        let reserves_bump = ctx.bumps.reserves;
        create_pda_account(&authority, &vault_info, Vault::SIZE, &[SEED_VAULT, &[vault_bump]])?;
        create_pda_account(&authority, &reserves_info, Reserves::SIZE, &[SEED_RESERVES, &[reserves_bump]])?;
        write_account(
            &vault_info,
            &Vault { version: LAYOUT_VERSION, bump: vault_bump, admin, operator, reserved: [0; 32] },
        )?;
        write_account(
            &reserves_info,
            &Reserves {
                version: LAYOUT_VERSION,
                bump: reserves_bump,
                seq: 0,
                as_of_slot: 0,
                liabilities_total: 0,
                leaf_count: 0,
                root: [0; 32],
                treasury_claimed: 0,
                vault_lamports: 0,
                published_slot: 0,
                published_at: 0,
                reserved: [0; 16],
            },
        )
    }

    /// Replaces the admin, the operator, or both. Only the admin signs it. This
    /// is the admin's one power, and it reaches custody: a new operator can pay
    /// the vault's SOL anywhere.
    pub fn update_authorities(
        ctx: Context<UpdateAuthorities>,
        admin: Option<Pubkey>,
        operator: Option<Pubkey>,
    ) -> Result<()> {
        let vault = &mut ctx.accounts.vault;
        check_vault_layout(vault)?;
        require_keys_eq!(ctx.accounts.admin.key(), vault.admin, VaultError::Unauthorized);
        if let Some(value) = admin {
            vault.admin = value;
        }
        if let Some(value) = operator {
            vault.operator = value;
        }
        let event = AuthoritiesUpdated {
            admin: vault.admin,
            operator: vault.operator,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Pays `amount` lamports from the funder into the vault and names the
    /// HatDex account key to credit. Anyone may call it, for any account key.
    /// The program stores nothing about the account: it is in the instruction
    /// data and the event. The event carries no funder; the ledger reads it from
    /// the transaction.
    pub fn deposit(ctx: Context<Deposit>, account: Pubkey, amount: u64) -> Result<()> {
        let accounts = &ctx.accounts;
        check_vault_layout(&accounts.vault)?;
        require!(amount > 0, VaultError::ZeroAmount);
        let vault_info = accounts.vault.to_account_info();
        transfer_from_system_account(&accounts.funder.to_account_info(), &vault_info, amount)?;
        let event = Deposited {
            account,
            amount,
            vault_lamports_after: vault_lamports(&vault_info)?,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Pays stray lamports from a hat back into the vault, and `relayer_fee`
    /// from the same hat to the relayer that pays the transaction's network fee,
    /// as the exchange's instructions do. Names no account key: a hat must never
    /// appear beside an account key. The vault receives `amount` only.
    pub fn return_funds(ctx: Context<ReturnFunds>, amount: u64, relayer_fee: u64) -> Result<()> {
        let accounts = &ctx.accounts;
        check_vault_layout(&accounts.vault)?;
        require!(amount > 0, VaultError::ZeroAmount);
        let vault_info = accounts.vault.to_account_info();
        let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
        if relayer_fee > 0 && relayer.is_none() {
            return err!(VaultError::RelayerAccountRequired);
        }
        if let Some(r) = relayer.as_ref() {
            require!(r.key() != vault_info.key(), VaultError::AccountMismatch);
        }
        let payer = accounts.payer.to_account_info();
        transfer_from_system_account(&payer, &vault_info, amount)?;
        if relayer_fee > 0 {
            if let Some(r) = relayer.as_ref() {
                transfer_from_system_account(&payer, r, relayer_fee)?;
            }
        }
        let event = FundsReturned {
            payer: accounts.payer.key(),
            amount,
            vault_lamports_after: vault_lamports(&vault_info)?,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Sends every lamport of the payer (a hat) away: `relayer_fee` to the relayer and the
    /// rest into the vault, so the payer ends with none. Added 2026-11-28 for the router
    /// (D-27, C-38): it closes a router trade on a hybrid coin, returning sale proceeds,
    /// unspent SOL and the rent the hat was lent. The amount is measured here, not passed, so
    /// a swap's exact output need not be known when the hat signs; it may be zero. Names no
    /// account key. It does not look at what came before it in the transaction: that a sweep
    /// closes a router trade is the operator service's check. Anyone may sweep their own
    /// lamports into the vault; nothing here pays out of it.
    pub fn sweep(ctx: Context<Sweep>, relayer_fee: u64, reference: [u8; 16]) -> Result<()> {
        let accounts = &ctx.accounts;
        check_vault_layout(&accounts.vault)?;
        let vault_info = accounts.vault.to_account_info();
        let payer = accounts.payer.to_account_info();
        let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
        if relayer_fee > 0 && relayer.is_none() {
            return err!(VaultError::RelayerAccountRequired);
        }
        require!(payer.key() != vault_info.key(), VaultError::AccountMismatch);
        if let Some(r) = relayer.as_ref() {
            require!(r.key() != vault_info.key(), VaultError::AccountMismatch);
        }
        let held = payer.lamports();
        let amount = match held.checked_sub(relayer_fee) {
            Some(amount) => amount,
            None => return err!(VaultError::InsufficientPayer),
        };

        if relayer_fee > 0 {
            if let Some(r) = relayer.as_ref() {
                transfer_from_system_account(&payer, r, relayer_fee)?;
            }
        }
        if amount > 0 {
            transfer_from_system_account(&payer, &vault_info, amount)?;
        }

        let event = Swept {
            payer: payer.key(),
            amount,
            relayer_fee,
            reference,
            vault_lamports_after: vault_lamports(&vault_info)?,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// The custody power: the operator pays `amount` lamports to `recipient` and
    /// `relayer_fee` to the relayer, debited from the Vault account directly.
    /// `reference` is the 16 bytes of the ledger request's clientRef. The program
    /// does not look at what else the transaction does: that a `fund_holder`
    /// payment is spent by the trade beside it is the operator service's check
    /// before it signs (docs/contracts/relayer.md).
    pub fn pay(ctx: Context<Pay>, kind: u8, amount: u64, relayer_fee: u64, reference: [u8; 16]) -> Result<()> {
        let accounts = &ctx.accounts;
        check_vault_layout(&accounts.vault)?;
        require_keys_eq!(accounts.operator.key(), accounts.vault.operator, VaultError::Unauthorized);
        require!(kind <= PAY_KIND_FUND_WRAPPED, VaultError::InvalidPayKind);
        require!(amount > 0, VaultError::ZeroAmount);
        let vault_info = accounts.vault.to_account_info();
        let recipient = accounts.recipient.to_account_info();
        let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
        if relayer_fee > 0 && relayer.is_none() {
            return err!(VaultError::RelayerAccountRequired);
        }
        require!(recipient.key() != vault_info.key(), VaultError::AccountMismatch);
        if let Some(r) = relayer.as_ref() {
            require!(r.key() != vault_info.key(), VaultError::AccountMismatch);
        }
        // amount + relayer_fee must fit in what the vault holds above its rent. A
        // sum that does not fit in a u64 cannot fit in the vault either, so it is
        // the same refusal; no subtraction here can underflow.
        let available = vault_lamports(&vault_info)?;
        let total = match amount.checked_add(relayer_fee) {
            Some(total) if total <= available => total,
            _ => return err!(VaultError::InsufficientVault),
        };

        vault_info.sub_lamports(total)?;
        recipient.add_lamports(amount)?;
        if relayer_fee > 0 {
            if let Some(r) = relayer.as_ref() {
                r.add_lamports(relayer_fee)?;
            }
        }

        let event = Paid {
            kind,
            recipient: recipient.key(),
            amount,
            relayer_fee,
            reference,
            vault_lamports_after: vault_lamports(&vault_info)?,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Records a proof-of-reserves statement: HatDex's figures as given, and the
    /// vault's lamports as this instruction measures them. It refuses nothing
    /// about the figures themselves: a statement whose total exceeds the vault is
    /// stored as it is, so a shortfall is published, not hidden. History is the
    /// `ReservesPublished` events; the account holds the latest statement.
    pub fn publish_reserves(
        ctx: Context<PublishReserves>,
        seq: u64,
        as_of_slot: u64,
        liabilities_total: u64,
        leaf_count: u32,
        root: [u8; 32],
        treasury_claimed: u64,
    ) -> Result<()> {
        let accounts = &ctx.accounts;
        check_vault_layout(&accounts.vault)?;
        check_reserves_layout(&accounts.reserves)?;
        require_keys_eq!(accounts.operator.key(), accounts.vault.operator, VaultError::Unauthorized);
        let next = accounts.reserves.seq.checked_add(1).ok_or(VaultError::MathOverflow)?;
        require!(seq == next, VaultError::SeqOutOfOrder);
        let clock = Clock::get()?;
        require!(
            accounts.reserves.as_of_slot <= as_of_slot && as_of_slot <= clock.slot,
            VaultError::SlotOutOfRange
        );
        let measured = vault_lamports(&accounts.vault.to_account_info())?;

        let reserves = &mut ctx.accounts.reserves;
        reserves.seq = seq;
        reserves.as_of_slot = as_of_slot;
        reserves.liabilities_total = liabilities_total;
        reserves.leaf_count = leaf_count;
        reserves.root = root;
        reserves.treasury_claimed = treasury_claimed;
        reserves.vault_lamports = measured;
        reserves.published_slot = clock.slot;
        reserves.published_at = clock.unix_timestamp;
        let event = ReservesPublished {
            seq,
            as_of_slot,
            liabilities_total,
            leaf_count,
            root,
            treasury_claimed,
            vault_lamports: measured,
            timestamp: clock.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }
}

// ---------------------------------------------------------------- accounts

#[derive(Accounts)]
pub struct Initialize<'info> {
    /// The program's upgrade authority; pays both rents.
    #[account(mut)]
    pub authority: Signer<'info>,
    /// CHECK: created in the handler at ["vault"]; the address is checked by the seeds.
    #[account(mut, seeds = [SEED_VAULT], bump)]
    pub vault: UncheckedAccount<'info>,
    /// CHECK: created in the handler at ["reserves"]; the address is checked by the seeds.
    #[account(mut, seeds = [SEED_RESERVES], bump)]
    pub reserves: UncheckedAccount<'info>,
    /// CHECK: must be this program's account; checked in the handler.
    pub program: UncheckedAccount<'info>,
    /// CHECK: must be this program's ProgramData; checked in the handler.
    pub program_data: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct UpdateAuthorities<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [SEED_VAULT], bump = vault.bump)]
    pub vault: Account<'info, Vault>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Deposit<'info> {
    /// The user's wallet.
    #[account(mut)]
    pub funder: Signer<'info>,
    #[account(mut, seeds = [SEED_VAULT], bump = vault.bump)]
    pub vault: Account<'info, Vault>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct ReturnFunds<'info> {
    /// A hat.
    #[account(mut)]
    pub payer: Signer<'info>,
    /// CHECK: only receives the relayer fee; the payer's signature fixes its address and the fee.
    /// Pass this program's id to mean none.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_VAULT], bump = vault.bump)]
    pub vault: Account<'info, Vault>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Sweep<'info> {
    /// A hat. Ends with no lamports.
    #[account(mut)]
    pub payer: Signer<'info>,
    /// CHECK: only receives the relayer fee; the payer's signature fixes its address and the fee.
    /// Pass this program's id to mean none. Compared with the vault in the handler.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_VAULT], bump = vault.bump)]
    pub vault: Account<'info, Vault>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Pay<'info> {
    /// Compared with vault.operator in the handler.
    pub operator: Signer<'info>,
    /// CHECK: only receives the relayer fee; the operator's signature fixes its address and the fee.
    /// Pass this program's id to mean none.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_VAULT], bump = vault.bump)]
    pub vault: Account<'info, Vault>,
    /// CHECK: any writable account; the operator's signature fixes it. Compared with the vault in the handler.
    #[account(mut)]
    pub recipient: UncheckedAccount<'info>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct PublishReserves<'info> {
    /// Compared with vault.operator in the handler.
    pub operator: Signer<'info>,
    /// Read only: its lamports are measured, nothing is written.
    #[account(seeds = [SEED_VAULT], bump = vault.bump)]
    pub vault: Account<'info, Vault>,
    #[account(mut, seeds = [SEED_RESERVES], bump = reserves.bump)]
    pub reserves: Account<'info, Reserves>,
}

// ------------------------------------------------------------------- state

/// PDA ["vault"]. 106 bytes. Program-owned: its lamports above the rent-exempt
/// minimum are the pooled SOL, and only `pay` lowers them.
#[account]
#[derive(InitSpace)]
pub struct Vault {
    pub version: u8,
    pub bump: u8,
    /// May replace the admin and the operator. Nothing else.
    pub admin: Pubkey,
    /// Signs `pay` and `publish_reserves`. Can pay the vault's SOL anywhere.
    pub operator: Pubkey,
    pub reserved: [u8; 32],
}

/// PDA ["reserves"]. 118 bytes. The latest proof-of-reserves statement; `seq` is
/// 0 until the first. Earlier statements are the `ReservesPublished` events.
#[account]
#[derive(InitSpace)]
pub struct Reserves {
    pub version: u8,
    pub bump: u8,
    pub seq: u64,
    /// Chain events up to this slot are in the ledger the statement was cut from.
    pub as_of_slot: u64,
    /// What the ledger owes, in lamports: the sum of every leaf. HatDex's figure.
    pub liabilities_total: u64,
    pub leaf_count: u32,
    /// Merkle-sum root over every account's balance (packages/contracts/src/reserves.ts).
    pub root: [u8; 32],
    /// Lamports HatDex says it holds in Rings. HatDex's statement; nothing on chain checks it.
    pub treasury_claimed: u64,
    /// Vault lamports measured by this program when it stored the statement.
    pub vault_lamports: u64,
    pub published_slot: u64,
    pub published_at: i64,
    pub reserved: [u8; 16],
}

impl Vault {
    pub const SIZE: usize = 106;
}
impl Reserves {
    pub const SIZE: usize = 118;
}
const _: () = assert!(8 + Vault::INIT_SPACE == Vault::SIZE);
const _: () = assert!(8 + Reserves::INIT_SPACE == Reserves::SIZE);

// ------------------------------------------------------------------ events
// Emitted by self-CPI (emit_cpi!) through this program's ["__event_authority"].
// None carries a funder or a wallet. vault_lamports* fields are vault lamports
// (lamports minus the rent-exempt minimum) after the instruction.

#[event]
pub struct Deposited {
    pub account: Pubkey,
    pub amount: u64,
    pub vault_lamports_after: u64,
    pub timestamp: i64,
}

#[event]
pub struct FundsReturned {
    pub payer: Pubkey,
    pub amount: u64,
    pub vault_lamports_after: u64,
    pub timestamp: i64,
}

/// `amount` is what the vault received, as measured: the payer's lamports less relayer_fee.
#[event]
pub struct Swept {
    pub payer: Pubkey,
    pub amount: u64,
    pub relayer_fee: u64,
    pub reference: [u8; 16],
    pub vault_lamports_after: u64,
    pub timestamp: i64,
}

#[event]
pub struct Paid {
    pub kind: u8,
    pub recipient: Pubkey,
    pub amount: u64,
    pub relayer_fee: u64,
    pub reference: [u8; 16],
    pub vault_lamports_after: u64,
    pub timestamp: i64,
}

#[event]
pub struct ReservesPublished {
    pub seq: u64,
    pub as_of_slot: u64,
    pub liabilities_total: u64,
    pub leaf_count: u32,
    pub root: [u8; 32],
    pub treasury_claimed: u64,
    pub vault_lamports: u64,
    pub timestamp: i64,
}

#[event]
pub struct AuthoritiesUpdated {
    pub admin: Pubkey,
    pub operator: Pubkey,
    pub timestamp: i64,
}

// ------------------------------------------------------------------ errors
// Frozen order: Anchor numbers them from 6000 (VAULT_ERROR in vault.ts).

#[error_code]
pub enum VaultError {
    #[msg("The signer is not the admin or operator this instruction requires.")]
    Unauthorized,
    #[msg("The ProgramData account does not belong to this program or names another upgrade authority.")]
    InvalidProgramData,
    #[msg("An amount that must be positive is zero.")]
    ZeroAmount,
    #[msg("The vault holds less above its rent than amount + relayer_fee.")]
    InsufficientVault,
    #[msg("kind is not one of PAY_KIND.")]
    InvalidPayKind,
    #[msg("relayer_fee is positive but no relayer account was passed.")]
    RelayerAccountRequired,
    #[msg("An account is not the one its seeds or the instruction require.")]
    AccountMismatch,
    #[msg("seq is not the stored seq plus one.")]
    SeqOutOfOrder,
    #[msg("as_of_slot is before the previous statement or after the current slot.")]
    SlotOutOfRange,
    #[msg("Checked arithmetic failed.")]
    MathOverflow,
    #[msg("The account has a layout version this program does not read.")]
    UnsupportedVersion,
    // Appended 2026-11-28 (sweep). Never renumber the ones above.
    #[msg("sweep: the payer holds fewer lamports than relayer_fee.")]
    InsufficientPayer,
}

// ----------------------------------------------------------------- helpers

/// The vault's lamports minus its rent-exempt minimum, from the Rent sysvar now.
/// Saturating on purpose: a vault below its minimum (possible only if the
/// network raised rent) holds no pooled SOL, and reads as 0. Payments do not
/// rest on this rounding: `pay` refuses anything above this figure, so the
/// account cannot fall below its minimum.
fn vault_lamports(vault: &AccountInfo) -> Result<u64> {
    let rent_exempt_minimum = Rent::get()?.minimum_balance(Vault::SIZE);
    Ok(vault.lamports().saturating_sub(rent_exempt_minimum))
}

fn check_vault_layout(vault: &Account<Vault>) -> Result<()> {
    require!(vault.to_account_info().data_len() == Vault::SIZE, VaultError::AccountMismatch);
    require!(vault.version == LAYOUT_VERSION, VaultError::UnsupportedVersion);
    Ok(())
}

fn check_reserves_layout(reserves: &Account<Reserves>) -> Result<()> {
    require!(reserves.to_account_info().data_len() == Reserves::SIZE, VaultError::AccountMismatch);
    require!(reserves.version == LAYOUT_VERSION, VaultError::UnsupportedVersion);
    Ok(())
}

/// The program's upgrade authority must sign: `program` is this program, owned
/// by the upgradeable loader, pointing at `program_data`, whose upgrade
/// authority is `authority`. The same check as the exchange's initialize_config.
fn check_upgrade_authority(program: &AccountInfo, program_data: &AccountInfo, authority: &Pubkey) -> Result<()> {
    require_keys_eq!(program.key(), crate::ID, VaultError::InvalidProgramData);
    require_keys_eq!(*program.owner, bpf_loader_upgradeable::ID, VaultError::InvalidProgramData);
    let programdata_address = {
        let data = program.try_borrow_data()?;
        match UpgradeableLoaderState::try_deserialize_unchecked(&mut &data[..]) {
            Ok(UpgradeableLoaderState::Program { programdata_address }) => programdata_address,
            _ => return err!(VaultError::InvalidProgramData),
        }
    };
    require_keys_eq!(programdata_address, program_data.key(), VaultError::InvalidProgramData);
    require_keys_eq!(*program_data.owner, bpf_loader_upgradeable::ID, VaultError::InvalidProgramData);
    let upgrade_authority = {
        let data = program_data.try_borrow_data()?;
        match UpgradeableLoaderState::try_deserialize_unchecked(&mut &data[..]) {
            Ok(UpgradeableLoaderState::ProgramData { upgrade_authority_address, .. }) => upgrade_authority_address,
            _ => return err!(VaultError::InvalidProgramData),
        }
    };
    require!(upgrade_authority == Some(*authority), VaultError::Unauthorized);
    Ok(())
}

fn write_account<T: AccountSerialize>(info: &AccountInfo, value: &T) -> Result<()> {
    let mut data = info.try_borrow_mut_data()?;
    let mut writer: &mut [u8] = &mut data[..];
    value.try_serialize(&mut writer)
}

fn transfer_from_system_account<'info>(from: &AccountInfo<'info>, to: &AccountInfo<'info>, lamports: u64) -> Result<()> {
    system_program::transfer(
        CpiContext::new(system_program::ID, system_program::Transfer { from: from.clone(), to: to.clone() }),
        lamports,
    )
}

/// Creates a PDA owned by this program at the rent-exempt minimum for `space`.
/// Survives pre-funding: an address that already holds lamports is topped up,
/// allocated and assigned with the classic system instructions every runtime
/// supports (the exchange program's helper, programs/hatdex/src/lib.rs). An
/// address that already holds more keeps it: those lamports were sent by
/// someone else and belong to nobody.
fn create_pda_account<'info>(
    payer: &AccountInfo<'info>,
    target: &AccountInfo<'info>,
    space: usize,
    signer_seeds: &[&[u8]],
) -> Result<()> {
    let lamports = Rent::get()?.minimum_balance(space);
    let current = target.lamports();
    if current == 0 {
        return system_program::create_account(
            CpiContext::new_with_signer(
                system_program::ID,
                system_program::CreateAccount { from: payer.clone(), to: target.clone() },
                &[signer_seeds],
            ),
            lamports,
            space as u64,
            &crate::ID,
        );
    }
    require_keys_eq!(*target.owner, system_program::ID, VaultError::AccountMismatch);
    require!(target.data_is_empty(), VaultError::AccountMismatch);
    let top_up = lamports.saturating_sub(current);
    if top_up > 0 {
        transfer_from_system_account(payer, target, top_up)?;
    }
    system_program::allocate(
        CpiContext::new_with_signer(
            system_program::ID,
            system_program::Allocate { account_to_allocate: target.clone() },
            &[signer_seeds],
        ),
        space as u64,
    )?;
    system_program::assign(
        CpiContext::new_with_signer(
            system_program::ID,
            system_program::Assign { account_to_assign: target.clone() },
            &[signer_seeds],
        ),
        &crate::ID,
    )
}
