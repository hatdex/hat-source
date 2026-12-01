//! HatDex exchange program.
//!
//! Every coin is a Token-2022 mint whose whole supply sits in a vault the
//! coin's market controls. One permanent constant-product curve per coin is the
//! only counterparty. Holdings are Position records keyed by (mint, hat), where a
//! hat is an address used for one coin only.
//!
//! Contract: docs/program.md. Bytes: packages/contracts/src/program/*.ts
//! and packages/contracts/vectors/*.json; where this file and those differ, those win.
//!
//! What this program can never do: no instruction lets the admin, the upgrade
//! authority, the relayer or the vault operator move a position's coins or SOL,
//! or a market's reserve. There is no pause. The config admin can change only
//! the fee rate and the virtual reserve for coins created afterwards (within hard
//! bounds) and the fee recipient (decisions.md C-9). The pooled SOL behind users'
//! HatDex balances is the vault program's (programs/hatdex-vault), never this one's.
//!
//! Label: local prototype (real components). Not audited; never deployed beyond
//! a local chain.

use anchor_lang::prelude::*;
use anchor_lang::solana_program::bpf_loader_upgradeable::{self, UpgradeableLoaderState};
use anchor_lang::solana_program::program::{invoke, invoke_signed};
use anchor_lang::system_program;

pub mod curve;
pub mod token2022;

use token2022::{TOKEN_2022_ID, MINT_WITH_METADATA_POINTER_LEN, TOKEN_ACCOUNT_LEN};

declare_id!("HatSsFUmSXSEpmpYTSeraUeAsahyurRouAdxb3k7m5Kc");

pub const LAYOUT_VERSION: u8 = 1;
pub const BASE_DECIMALS: u8 = 6;
/// 1,000,000,000 coins of 6 decimals, minted once into the vault.
pub const BASE_SUPPLY: u64 = 1_000_000_000_000_000;
/// Hard ceiling on the platform fee. No configuration can raise it.
pub const MAX_TRADE_FEE_BPS: u16 = 200;
pub const MIN_VIRTUAL_QUOTE: u64 = 1_000_000_000;
pub const MAX_VIRTUAL_QUOTE: u64 = 1_000_000_000_000;
pub const MAX_NAME_BYTES: usize = 32;
pub const MAX_SYMBOL_BYTES: usize = 10;
pub const MAX_URI_BYTES: usize = 200;
pub const SIDE_BUY: u8 = 0;
pub const SIDE_SELL: u8 = 1;

pub const SEED_CONFIG: &[u8] = b"config";
pub const SEED_MINT: &[u8] = b"mint";
pub const SEED_MARKET: &[u8] = b"market";
pub const SEED_BASE_VAULT: &[u8] = b"base_vault";
pub const SEED_POSITION: &[u8] = b"position";

#[program]
pub mod hatdex {
    use super::*;

    /// Creates the Config account. Only the program's upgrade authority may call
    /// it, read from the loader's ProgramData in the same instruction, so nobody
    /// can initialise the program ahead of its deployer.
    pub fn initialize_config(
        ctx: Context<InitializeConfig>,
        admin: Pubkey,
        fee_recipient: Pubkey,
        trade_fee_bps: u16,
        default_virtual_quote: u64,
    ) -> Result<()> {
        let accounts = &ctx.accounts;
        let program = accounts.program.to_account_info();
        let program_data = accounts.program_data.to_account_info();
        require_keys_eq!(program.key(), crate::ID, HatdexError::InvalidProgramData);
        require_keys_eq!(*program.owner, bpf_loader_upgradeable::ID, HatdexError::InvalidProgramData);
        let programdata_address = {
            let data = program.try_borrow_data()?;
            match UpgradeableLoaderState::try_deserialize_unchecked(&mut &data[..]) {
                Ok(UpgradeableLoaderState::Program { programdata_address }) => programdata_address,
                _ => return err!(HatdexError::InvalidProgramData),
            }
        };
        require_keys_eq!(programdata_address, program_data.key(), HatdexError::InvalidProgramData);
        require_keys_eq!(*program_data.owner, bpf_loader_upgradeable::ID, HatdexError::InvalidProgramData);
        let upgrade_authority = {
            let data = program_data.try_borrow_data()?;
            match UpgradeableLoaderState::try_deserialize_unchecked(&mut &data[..]) {
                Ok(UpgradeableLoaderState::ProgramData { upgrade_authority_address, .. }) => upgrade_authority_address,
                _ => return err!(HatdexError::InvalidProgramData),
            }
        };
        require!(upgrade_authority == Some(accounts.authority.key()), HatdexError::Unauthorized);
        check_fee_bps(trade_fee_bps)?;
        check_virtual_quote(default_virtual_quote)?;

        let bump = ctx.bumps.config;
        let config_info = accounts.config.to_account_info();
        create_pda_account(
            &accounts.authority.to_account_info(),
            &config_info,
            Config::SIZE,
            &crate::ID,
            &[SEED_CONFIG, &[bump]],
        )?;
        write_account(
            &config_info,
            &Config {
                version: LAYOUT_VERSION,
                bump,
                admin,
                fee_recipient,
                trade_fee_bps,
                default_virtual_quote,
                coin_count: 0,
                reserved: [0; 64],
            },
        )
    }

    /// Changes parameters for coins created afterwards. Existing markets keep the
    /// fee and virtual reserve they were created with.
    pub fn update_config(
        ctx: Context<UpdateConfig>,
        admin: Option<Pubkey>,
        fee_recipient: Option<Pubkey>,
        trade_fee_bps: Option<u16>,
        default_virtual_quote: Option<u64>,
    ) -> Result<()> {
        let config = &mut ctx.accounts.config;
        check_config_layout(config)?;
        require_keys_eq!(ctx.accounts.admin.key(), config.admin, HatdexError::Unauthorized);
        if let Some(value) = trade_fee_bps {
            check_fee_bps(value)?;
        }
        if let Some(value) = default_virtual_quote {
            check_virtual_quote(value)?;
        }
        if let Some(value) = admin {
            config.admin = value;
        }
        if let Some(value) = fee_recipient {
            config.fee_recipient = value;
        }
        if let Some(value) = trade_fee_bps {
            config.trade_fee_bps = value;
        }
        if let Some(value) = default_virtual_quote {
            config.default_virtual_quote = value;
        }
        let event = ConfigUpdated {
            admin: config.admin,
            fee_recipient: config.fee_recipient,
            trade_fee_bps: config.trade_fee_bps,
            default_virtual_quote: config.default_virtual_quote,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Creates a coin: its mint (with metadata and no authorities), its vault
    /// holding the whole supply, and its market. The creating hat pays every rent
    /// and the relayer fee.
    pub fn create_coin(
        ctx: Context<CreateCoin>,
        coin_id: [u8; 16],
        name: String,
        symbol: String,
        uri: String,
        metadata_hash: [u8; 32],
        relayer_fee: u64,
    ) -> Result<()> {
        require!(!name.is_empty() && name.len() <= MAX_NAME_BYTES, HatdexError::InvalidName);
        require!(!symbol.is_empty() && symbol.len() <= MAX_SYMBOL_BYTES, HatdexError::InvalidSymbol);
        require!(!uri.is_empty() && uri.len() <= MAX_URI_BYTES, HatdexError::InvalidUri);
        let accounts = &ctx.accounts;
        check_config_layout(&accounts.config)?;
        let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
        if relayer_fee > 0 && relayer.is_none() {
            return err!(HatdexError::RelayerAccountRequired);
        }
        let creator = accounts.creator_hat.to_account_info();
        let mint = accounts.mint.to_account_info();
        let market_info = accounts.market.to_account_info();
        let vault = accounts.base_vault.to_account_info();
        let token_program = accounts.token_program.to_account_info();
        if let Some(r) = relayer.as_ref() {
            require!(
                r.key() != market_info.key() && r.key() != mint.key() && r.key() != vault.key(),
                HatdexError::AccountMismatch
            );
        }
        let mint_bump = ctx.bumps.mint;
        let market_bump = ctx.bumps.market;
        let vault_bump = ctx.bumps.base_vault;
        let mint_key = mint.key();
        let market_seeds: &[&[u8]] = &[SEED_MARKET, mint_key.as_ref(), &[market_bump]];

        // The market first, so a taken address fails before any token account exists.
        create_pda_account(&creator, &market_info, Market::SIZE, &crate::ID, market_seeds)?;

        // The mint: MetadataPointer to itself, 6 decimals, the market as the only
        // authority until the supply is minted, then no authority at all.
        let mint_rent = Rent::get()?
            .minimum_balance(MINT_WITH_METADATA_POINTER_LEN + token2022::metadata_tlv_len(&name, &symbol, &uri));
        create_pda_account_funded(
            &creator,
            &mint,
            MINT_WITH_METADATA_POINTER_LEN,
            mint_rent,
            &TOKEN_2022_ID,
            &[SEED_MINT, coin_id.as_ref(), &[mint_bump]],
        )?;
        invoke(&token2022::initialize_metadata_pointer(&mint_key), &[mint.clone(), token_program.clone()])?;
        invoke(
            &token2022::initialize_mint2(&mint_key, &market_info.key(), BASE_DECIMALS),
            &[mint.clone(), token_program.clone()],
        )?;
        invoke_signed(
            &token2022::metadata_initialize(&mint_key, &market_info.key(), &market_info.key(), &name, &symbol, &uri),
            &[mint.clone(), market_info.clone(), token_program.clone()],
            &[market_seeds],
        )?;
        invoke_signed(
            &token2022::metadata_remove_update_authority(&mint_key, &market_info.key()),
            &[mint.clone(), market_info.clone(), token_program.clone()],
            &[market_seeds],
        )?;

        // The vault holds the whole supply; its owner is the market.
        create_pda_account(
            &creator,
            &vault,
            TOKEN_ACCOUNT_LEN,
            &TOKEN_2022_ID,
            &[SEED_BASE_VAULT, mint_key.as_ref(), &[vault_bump]],
        )?;
        invoke(
            &token2022::initialize_account3(&vault.key(), &mint_key, &market_info.key()),
            &[vault.clone(), mint.clone(), token_program.clone()],
        )?;
        invoke_signed(
            &token2022::mint_to(&mint_key, &vault.key(), &market_info.key(), BASE_SUPPLY),
            &[mint.clone(), vault.clone(), market_info.clone(), token_program.clone()],
            &[market_seeds],
        )?;
        invoke_signed(
            &token2022::remove_mint_authority(&mint_key, &market_info.key()),
            &[mint.clone(), market_info.clone(), token_program.clone()],
            &[market_seeds],
        )?;

        let clock = Clock::get()?;
        let config = &accounts.config;
        let market = Market {
            version: LAYOUT_VERSION,
            bump: market_bump,
            mint_bump,
            base_vault_bump: vault_bump,
            decimals: BASE_DECIMALS,
            padding: 0,
            trade_fee_bps: config.trade_fee_bps,
            coin_id,
            mint: mint_key,
            creator_hat: creator.key(),
            created_at: clock.unix_timestamp,
            created_slot: clock.slot,
            base_supply: BASE_SUPPLY,
            virtual_quote: config.default_virtual_quote,
            base_reserve: BASE_SUPPLY,
            quote_reserve: 0,
            fees_unclaimed: 0,
            positions_count: 0,
            trades_count: 0,
            volume_quote: 0,
            metadata_hash,
            reserved: [0; 64],
        };
        write_account(&market_info, &market)?;

        if relayer_fee > 0 {
            if let Some(r) = relayer.as_ref() {
                transfer_from_system_account(&creator, r, relayer_fee)?;
            }
        }
        let event = CoinCreated {
            mint: mint_key,
            market: market_info.key(),
            creator_hat: creator.key(),
            coin_id,
            name,
            symbol,
            uri,
            metadata_hash,
            base_supply: BASE_SUPPLY,
            virtual_quote: market.virtual_quote,
            trade_fee_bps: market.trade_fee_bps,
            decimals: BASE_DECIMALS,
            timestamp: clock.unix_timestamp,
        };
        let config = &mut ctx.accounts.config;
        config.coin_count = config.coin_count.saturating_add(1); // statistic
        emit_cpi!(event);
        Ok(())
    }

    /// Buys coins with exactly `quote_in` lamports from the hat, platform fee
    /// included. Creates the hat's position when it has none. The hat pays the
    /// relayer fee on top.
    pub fn buy(ctx: Context<Buy>, quote_in: u64, min_base_out: u64, relayer_fee: u64) -> Result<()> {
        let accounts = &ctx.accounts;
        check_market_layout(&accounts.market)?;
        let hat = accounts.hat.to_account_info();
        let market_info = accounts.market.to_account_info();
        let position_info = accounts.position.to_account_info();
        let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
        if relayer_fee > 0 && relayer.is_none() {
            return err!(HatdexError::RelayerAccountRequired);
        }
        if let Some(r) = relayer.as_ref() {
            require!(r.key() != market_info.key() && r.key() != position_info.key(), HatdexError::AccountMismatch);
        }
        let mint = accounts.market.mint;
        let position_bump = ctx.bumps.position;
        let market = &accounts.market;
        let result = curve::buy(market.virtual_quote, market.quote_reserve, market.base_reserve, market.trade_fee_bps, quote_in)?;
        require!(result.base_out >= min_base_out, HatdexError::SlippageExceeded);

        let clock = Clock::get()?;
        let fresh = position_info.owner == &system_program::ID && position_info.data_is_empty();
        let mut position = if fresh {
            Position {
                version: LAYOUT_VERSION,
                bump: position_bump,
                mint,
                hat: hat.key(),
                base_amount: 0,
                quote_credit: 0,
                opened_slot: clock.slot,
                updated_slot: clock.slot,
                reserved: [0; 16],
            }
        } else {
            load_position(&position_info, &mint, &hat.key(), position_bump)?
        };
        if fresh {
            let hat_key = hat.key();
            create_pda_account(
                &hat,
                &position_info,
                Position::SIZE,
                &crate::ID,
                &[SEED_POSITION, mint.as_ref(), hat_key.as_ref(), &[position_bump]],
            )?;
        }

        transfer_from_system_account(&hat, &market_info, quote_in)?;
        if relayer_fee > 0 {
            if let Some(r) = relayer.as_ref() {
                transfer_from_system_account(&hat, r, relayer_fee)?;
            }
        }

        let market = &mut ctx.accounts.market;
        if fresh {
            market.positions_count = market.positions_count.checked_add(1).ok_or(HatdexError::MathOverflow)?;
        }
        market.quote_reserve = market.quote_reserve.checked_add(result.quote_net).ok_or(HatdexError::MathOverflow)?;
        market.fees_unclaimed = market.fees_unclaimed.checked_add(result.fee).ok_or(HatdexError::MathOverflow)?;
        market.base_reserve = market.base_reserve.checked_sub(result.base_out).ok_or(HatdexError::MathOverflow)?;
        market.trades_count = market.trades_count.saturating_add(1); // statistic
        market.volume_quote = market.volume_quote.saturating_add(quote_in as u128); // statistic
        position.base_amount = position.base_amount.checked_add(result.base_out).ok_or(HatdexError::MathOverflow)?;
        position.updated_slot = clock.slot;
        write_account(&position_info, &position)?;

        let event = Trade {
            mint,
            hat: hat.key(),
            side: SIDE_BUY,
            base_amount: result.base_out,
            quote_gross: quote_in,
            fee: result.fee,
            relayer_fee,
            quote_net: result.quote_net,
            base_reserve_after: market.base_reserve,
            quote_reserve_after: market.quote_reserve,
            virtual_quote: market.virtual_quote,
            position_base_after: position.base_amount,
            position_credit_after: position.quote_credit,
            decimals: market.decimals,
            timestamp: clock.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Sells `base_in` coins back to the curve. Proceeds, after the platform fee
    /// and the relayer fee, are credited to the position and held as its lamports.
    pub fn sell(ctx: Context<Sell>, base_in: u64, min_quote_out: u64, relayer_fee: u64) -> Result<()> {
        let accounts = &ctx.accounts;
        check_market_layout(&accounts.market)?;
        check_position_layout(&accounts.position)?;
        let market_info = accounts.market.to_account_info();
        let position_info = accounts.position.to_account_info();
        let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
        if relayer_fee > 0 && relayer.is_none() {
            return err!(HatdexError::RelayerAccountRequired);
        }
        if let Some(r) = relayer.as_ref() {
            require!(r.key() != market_info.key() && r.key() != position_info.key(), HatdexError::AccountMismatch);
        }
        require!(base_in > 0, HatdexError::ZeroAmount);
        require!(base_in <= accounts.position.base_amount, HatdexError::InsufficientPosition);
        let market = &accounts.market;
        let result = curve::sell(market.virtual_quote, market.quote_reserve, market.base_reserve, market.trade_fee_bps, base_in)?;
        require!(relayer_fee <= result.quote_after_fee, HatdexError::RelayerFeeExceedsProceeds);
        let quote_out = result.quote_after_fee - relayer_fee;
        require!(quote_out >= min_quote_out, HatdexError::SlippageExceeded);

        let paid_out = quote_out.checked_add(relayer_fee).ok_or(HatdexError::MathOverflow)?;
        market_info.sub_lamports(paid_out)?;
        position_info.add_lamports(quote_out)?;
        if relayer_fee > 0 {
            if let Some(r) = relayer.as_ref() {
                r.add_lamports(relayer_fee)?;
            }
        }

        let clock = Clock::get()?;
        let position = &mut ctx.accounts.position;
        position.base_amount = position.base_amount.checked_sub(base_in).ok_or(HatdexError::MathOverflow)?;
        position.quote_credit = position.quote_credit.checked_add(quote_out).ok_or(HatdexError::MathOverflow)?;
        position.updated_slot = clock.slot;
        let position_base_after = position.base_amount;
        let position_credit_after = position.quote_credit;
        let hat = position.hat;
        let market = &mut ctx.accounts.market;
        market.base_reserve = market.base_reserve.checked_add(base_in).ok_or(HatdexError::MathOverflow)?;
        market.quote_reserve = market.quote_reserve.checked_sub(result.quote_gross).ok_or(HatdexError::MathOverflow)?;
        market.fees_unclaimed = market.fees_unclaimed.checked_add(result.fee).ok_or(HatdexError::MathOverflow)?;
        market.trades_count = market.trades_count.saturating_add(1); // statistic
        market.volume_quote = market.volume_quote.saturating_add(result.quote_gross as u128); // statistic

        let event = Trade {
            mint: market.mint,
            hat,
            side: SIDE_SELL,
            base_amount: base_in,
            quote_gross: result.quote_gross,
            fee: result.fee,
            relayer_fee,
            quote_net: quote_out,
            base_reserve_after: market.base_reserve,
            quote_reserve_after: market.quote_reserve,
            virtual_quote: market.virtual_quote,
            position_base_after,
            position_credit_after,
            decimals: market.decimals,
            timestamp: clock.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }

    /// Sends position credit to `destination` (and the relayer fee to the
    /// relayer). Closes the position completely once it holds no coins and no
    /// credit, returning its rent to `destination`.
    pub fn withdraw_quote(ctx: Context<WithdrawQuote>, amount: u64, relayer_fee: u64) -> Result<()> {
        withdraw_credit(ctx, Credit::Exact(amount), relayer_fee)
    }

    /// Sends the position's whole credit, less `relayer_fee` to the relayer, to
    /// `destination`, and closes the position when that leaves it with no coins
    /// and no credit (decisions.md C-17). Same accounts, checks, moves, close rule
    /// and event as `withdraw_quote`; `relayer_fee` above the credit is
    /// `InsufficientCredit`. A sale is `sell` then `withdraw_quote_all(0)` to the
    /// vault in one transaction: whatever the sale credited, at whatever price it
    /// filled, leaves with it.
    pub fn withdraw_quote_all(ctx: Context<WithdrawQuote>, relayer_fee: u64) -> Result<()> {
        withdraw_credit(ctx, Credit::All, relayer_fee)
    }

    /// Sends a market's uncollected platform fees to the configured recipient.
    /// Permissionless: state fixes the destination and the amount, so a caller
    /// chooses only the timing and cannot profit from calling it.
    pub fn collect_fees(ctx: Context<CollectFees>) -> Result<()> {
        let accounts = &ctx.accounts;
        check_market_layout(&accounts.market)?;
        check_config_layout(&accounts.config)?;
        require_keys_eq!(accounts.fee_recipient.key(), accounts.config.fee_recipient, HatdexError::InvalidFeeRecipient);
        let amount = accounts.market.fees_unclaimed;
        require!(amount > 0, HatdexError::NothingToCollect);
        accounts.market.to_account_info().sub_lamports(amount)?;
        accounts.fee_recipient.to_account_info().add_lamports(amount)?;
        let market = &mut ctx.accounts.market;
        market.fees_unclaimed = 0;
        let event = FeesCollected {
            mint: market.mint,
            recipient: ctx.accounts.fee_recipient.key(),
            amount,
            timestamp: Clock::get()?.unix_timestamp,
        };
        emit_cpi!(event);
        Ok(())
    }
}

// ---------------------------------------------------------------- accounts

#[derive(Accounts)]
pub struct InitializeConfig<'info> {
    #[account(mut)]
    pub authority: Signer<'info>,
    /// CHECK: created in the handler at ["config"]; the address is checked by the seeds.
    #[account(mut, seeds = [SEED_CONFIG], bump)]
    pub config: UncheckedAccount<'info>,
    /// CHECK: must be this program's account; checked in the handler.
    pub program: UncheckedAccount<'info>,
    /// CHECK: must be this program's ProgramData; checked in the handler.
    pub program_data: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct UpdateConfig<'info> {
    pub admin: Signer<'info>,
    #[account(mut, seeds = [SEED_CONFIG], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
}

#[event_cpi]
#[derive(Accounts)]
#[instruction(coin_id: [u8; 16])]
pub struct CreateCoin<'info> {
    #[account(mut)]
    pub creator_hat: Signer<'info>,
    /// CHECK: only receives the relayer fee; the hat's signature fixes its address and the fee.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_CONFIG], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: created in the handler as a Token-2022 mint at ["mint", coin_id].
    #[account(mut, seeds = [SEED_MINT, coin_id.as_ref()], bump)]
    pub mint: UncheckedAccount<'info>,
    /// CHECK: created in the handler at ["market", mint].
    #[account(mut, seeds = [SEED_MARKET, mint.key().as_ref()], bump)]
    pub market: UncheckedAccount<'info>,
    /// CHECK: created in the handler as the Token-2022 account at ["base_vault", mint].
    #[account(mut, seeds = [SEED_BASE_VAULT, mint.key().as_ref()], bump)]
    pub base_vault: UncheckedAccount<'info>,
    /// CHECK: must be Token-2022.
    #[account(address = TOKEN_2022_ID @ HatdexError::AccountMismatch)]
    pub token_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Buy<'info> {
    #[account(mut)]
    pub hat: Signer<'info>,
    /// CHECK: only receives the relayer fee; the hat's signature fixes its address and the fee.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_MARKET, market.mint.as_ref()], bump = market.bump)]
    pub market: Box<Account<'info, Market>>,
    /// CHECK: created in the handler when absent, otherwise loaded and checked there.
    #[account(mut, seeds = [SEED_POSITION, market.mint.as_ref(), hat.key().as_ref()], bump)]
    pub position: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct Sell<'info> {
    pub hat: Signer<'info>,
    /// CHECK: only receives the relayer fee; the hat's signature fixes its address and the fee.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_MARKET, market.mint.as_ref()], bump = market.bump)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        mut,
        seeds = [SEED_POSITION, market.mint.as_ref(), hat.key().as_ref()],
        bump = position.bump,
        constraint = position.mint == market.mint @ HatdexError::AccountMismatch,
        constraint = position.hat == hat.key() @ HatdexError::AccountMismatch,
    )]
    pub position: Box<Account<'info, Position>>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct WithdrawQuote<'info> {
    pub hat: Signer<'info>,
    /// CHECK: only receives the relayer fee; the hat's signature fixes its address and the fee.
    #[account(mut)]
    pub relayer: Option<UncheckedAccount<'info>>,
    #[account(mut, seeds = [SEED_MARKET, market.mint.as_ref()], bump = market.bump)]
    pub market: Box<Account<'info, Market>>,
    #[account(
        mut,
        seeds = [SEED_POSITION, market.mint.as_ref(), hat.key().as_ref()],
        bump = position.bump,
        constraint = position.mint == market.mint @ HatdexError::AccountMismatch,
        constraint = position.hat == hat.key() @ HatdexError::AccountMismatch,
    )]
    pub position: Box<Account<'info, Position>>,
    /// CHECK: any writable account; the hat's signature fixes it. Checked against the other slots.
    #[account(mut)]
    pub destination: UncheckedAccount<'info>,
}

#[event_cpi]
#[derive(Accounts)]
pub struct CollectFees<'info> {
    #[account(mut, seeds = [SEED_MARKET, market.mint.as_ref()], bump = market.bump)]
    pub market: Box<Account<'info, Market>>,
    #[account(seeds = [SEED_CONFIG], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: compared with config.fee_recipient in the handler.
    #[account(mut)]
    pub fee_recipient: UncheckedAccount<'info>,
}

// ------------------------------------------------------------------- state

/// Global settings. PDA ["config"]. 156 bytes. Bounded parameters for new markets only.
#[account]
#[derive(InitSpace)]
pub struct Config {
    pub version: u8,
    pub bump: u8,
    pub admin: Pubkey,
    pub fee_recipient: Pubkey,
    pub trade_fee_bps: u16,
    pub default_virtual_quote: u64,
    pub coin_count: u64,
    pub reserved: [u8; 64],
}

/// One coin's market. PDA ["market", mint]. 280 bytes. Its lamports hold the curve's SOL:
/// lamports == rent_exempt_minimum(280) + quote_reserve + fees_unclaimed.
#[account]
#[derive(InitSpace)]
pub struct Market {
    pub version: u8,
    pub bump: u8,
    pub mint_bump: u8,
    pub base_vault_bump: u8,
    pub decimals: u8,
    pub padding: u8,
    pub trade_fee_bps: u16,
    pub coin_id: [u8; 16],
    pub mint: Pubkey,
    pub creator_hat: Pubkey,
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
    pub reserved: [u8; 64],
}

/// One hat's holding of one coin. PDA ["position", mint, hat]. 122 bytes. Its lamports hold
/// the hat's unswept SOL: lamports == rent_exempt_minimum(122) + quote_credit.
#[account]
#[derive(InitSpace)]
pub struct Position {
    pub version: u8,
    pub bump: u8,
    pub mint: Pubkey,
    pub hat: Pubkey,
    pub base_amount: u64,
    pub quote_credit: u64,
    pub opened_slot: u64,
    pub updated_slot: u64,
    pub reserved: [u8; 16],
}

impl Config {
    pub const SIZE: usize = 156;
}
impl Market {
    pub const SIZE: usize = 280;
}
impl Position {
    pub const SIZE: usize = 122;
}
const _: () = assert!(8 + Config::INIT_SPACE == Config::SIZE);
const _: () = assert!(8 + Market::INIT_SPACE == Market::SIZE);
const _: () = assert!(8 + Position::INIT_SPACE == Position::SIZE);

// ------------------------------------------------------------------ events
// Emitted by self-CPI (emit_cpi!). None carries a wallet; hats are public by design.

#[event]
pub struct CoinCreated {
    pub mint: Pubkey,
    pub market: Pubkey,
    pub creator_hat: Pubkey,
    pub coin_id: [u8; 16],
    pub name: String,
    pub symbol: String,
    pub uri: String,
    pub metadata_hash: [u8; 32],
    pub base_supply: u64,
    pub virtual_quote: u64,
    pub trade_fee_bps: u16,
    pub decimals: u8,
    pub timestamp: i64,
}

#[event]
pub struct Trade {
    pub mint: Pubkey,
    pub hat: Pubkey,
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
    pub timestamp: i64,
}

#[event]
pub struct QuoteWithdrawn {
    pub mint: Pubkey,
    pub hat: Pubkey,
    pub destination: Pubkey,
    pub amount: u64,
    pub relayer_fee: u64,
    pub rent_returned: u64,
    pub position_closed: bool,
    pub position_credit_after: u64,
    pub timestamp: i64,
}

#[event]
pub struct FeesCollected {
    pub mint: Pubkey,
    pub recipient: Pubkey,
    pub amount: u64,
    pub timestamp: i64,
}

#[event]
pub struct ConfigUpdated {
    pub admin: Pubkey,
    pub fee_recipient: Pubkey,
    pub trade_fee_bps: u16,
    pub default_virtual_quote: u64,
    pub timestamp: i64,
}

// ------------------------------------------------------------------ errors
// Frozen order: Anchor numbers them from 6000 (packages/contracts/src/program/errors.ts).

#[error_code]
pub enum HatdexError {
    #[msg("The signer is not the account this instruction requires.")]
    Unauthorized,
    #[msg("The ProgramData account does not belong to this program or names another upgrade authority.")]
    InvalidProgramData,
    #[msg("trade_fee_bps is above MAX_TRADE_FEE_BPS.")]
    FeeBpsTooHigh,
    #[msg("default_virtual_quote is outside MIN_VIRTUAL_QUOTE..MAX_VIRTUAL_QUOTE.")]
    VirtualQuoteOutOfRange,
    #[msg("The name is empty or longer than MAX_NAME_BYTES.")]
    InvalidName,
    #[msg("The symbol is empty or longer than MAX_SYMBOL_BYTES.")]
    InvalidSymbol,
    #[msg("The uri is empty or longer than MAX_URI_BYTES.")]
    InvalidUri,
    #[msg("An amount that must be positive is zero.")]
    ZeroAmount,
    #[msg("The trade rounds to nothing.")]
    TradeTooSmall,
    #[msg("The result is below the minimum the signer set.")]
    SlippageExceeded,
    #[msg("The position holds fewer coins than base_in.")]
    InsufficientPosition,
    #[msg("The position holds less credit than amount + relayer_fee.")]
    InsufficientCredit,
    #[msg("The relayer fee is larger than the proceeds after the platform fee.")]
    RelayerFeeExceedsProceeds,
    #[msg("relayer_fee is positive but no relayer account was passed.")]
    RelayerAccountRequired,
    #[msg("An account does not match the market, mint, hat or seeds it must belong to.")]
    AccountMismatch,
    #[msg("The fee recipient is not the one stored in Config.")]
    InvalidFeeRecipient,
    #[msg("The market has no uncollected fees.")]
    NothingToCollect,
    #[msg("Checked arithmetic failed.")]
    MathOverflow,
    #[msg("The account has a layout version this program does not read.")]
    UnsupportedVersion,
}

// ----------------------------------------------------------------- helpers

/// How much credit a withdrawal takes.
enum Credit {
    /// `withdraw_quote`: exactly this many lamports to the destination.
    Exact(u64),
    /// `withdraw_quote_all`: everything the position holds as credit, less the relayer fee.
    All,
}

/// The one body of `withdraw_quote` and `withdraw_quote_all`, so both make the
/// same checks, in the same order, with the same moves, close rule and event.
fn withdraw_credit<'a, 'info>(ctx: Context<'a, WithdrawQuote<'info>>, credit: Credit, relayer_fee: u64) -> Result<()> {
    let accounts = &ctx.accounts;
    check_market_layout(&accounts.market)?;
    check_position_layout(&accounts.position)?;
    let market_info = accounts.market.to_account_info();
    let position_info = accounts.position.to_account_info();
    let destination = accounts.destination.to_account_info();
    let relayer = accounts.relayer.as_ref().map(|r| r.to_account_info());
    if relayer_fee > 0 && relayer.is_none() {
        return err!(HatdexError::RelayerAccountRequired);
    }
    require!(
        destination.key() != market_info.key() && destination.key() != position_info.key(),
        HatdexError::AccountMismatch
    );
    if let Some(r) = relayer.as_ref() {
        require!(
            r.key() != market_info.key() && r.key() != position_info.key() && r.key() != destination.key(),
            HatdexError::AccountMismatch
        );
    }
    let position = &accounts.position;
    let amount = match credit {
        Credit::Exact(amount) => amount,
        // relayer_fee > quote_credit is InsufficientCredit (program.md, withdraw_quote_all).
        Credit::All => position.quote_credit.checked_sub(relayer_fee).ok_or(HatdexError::InsufficientCredit)?,
    };
    let total = amount.checked_add(relayer_fee).ok_or(HatdexError::MathOverflow)?;
    if total == 0 {
        require!(position.base_amount == 0 && position.quote_credit == 0, HatdexError::ZeroAmount);
    }
    require!(total <= position.quote_credit, HatdexError::InsufficientCredit);

    position_info.sub_lamports(total)?;
    destination.add_lamports(amount)?;
    if relayer_fee > 0 {
        if let Some(r) = relayer.as_ref() {
            r.add_lamports(relayer_fee)?;
        }
    }

    let clock = Clock::get()?;
    let position = &mut ctx.accounts.position;
    position.quote_credit -= total; // checked above: total <= quote_credit
    position.updated_slot = clock.slot;
    let mint = position.mint;
    let hat = position.hat;
    let credit_after = position.quote_credit;
    let closing = position.base_amount == 0 && position.quote_credit == 0;
    let mut rent_returned = 0;
    if closing {
        rent_returned = close_account(&position_info, &destination)?;
        let market = &mut ctx.accounts.market;
        market.positions_count = market.positions_count.checked_sub(1).ok_or(HatdexError::MathOverflow)?;
    }
    let event = QuoteWithdrawn {
        mint,
        hat,
        destination: destination.key(),
        amount,
        relayer_fee,
        rent_returned,
        position_closed: closing,
        position_credit_after: credit_after,
        timestamp: clock.unix_timestamp,
    };
    emit_cpi!(event);
    Ok(())
}

fn check_fee_bps(value: u16) -> Result<()> {
    require!(value <= MAX_TRADE_FEE_BPS, HatdexError::FeeBpsTooHigh);
    Ok(())
}

fn check_virtual_quote(value: u64) -> Result<()> {
    require!((MIN_VIRTUAL_QUOTE..=MAX_VIRTUAL_QUOTE).contains(&value), HatdexError::VirtualQuoteOutOfRange);
    Ok(())
}

fn check_config_layout(config: &Account<Config>) -> Result<()> {
    require!(config.to_account_info().data_len() == Config::SIZE, HatdexError::AccountMismatch);
    require!(config.version == LAYOUT_VERSION, HatdexError::UnsupportedVersion);
    Ok(())
}

fn check_market_layout(market: &Account<Market>) -> Result<()> {
    require!(market.to_account_info().data_len() == Market::SIZE, HatdexError::AccountMismatch);
    require!(market.version == LAYOUT_VERSION, HatdexError::UnsupportedVersion);
    Ok(())
}

fn check_position_layout(position: &Account<Position>) -> Result<()> {
    require!(position.to_account_info().data_len() == Position::SIZE, HatdexError::AccountMismatch);
    require!(position.version == LAYOUT_VERSION, HatdexError::UnsupportedVersion);
    Ok(())
}

fn load_position(info: &AccountInfo, mint: &Pubkey, hat: &Pubkey, bump: u8) -> Result<Position> {
    require_keys_eq!(*info.owner, crate::ID, HatdexError::AccountMismatch);
    require!(info.data_len() == Position::SIZE, HatdexError::AccountMismatch);
    let position = {
        let data = info.try_borrow_data()?;
        Position::try_deserialize(&mut &data[..])?
    };
    require!(position.version == LAYOUT_VERSION, HatdexError::UnsupportedVersion);
    require!(
        position.bump == bump && position.mint == *mint && position.hat == *hat,
        HatdexError::AccountMismatch
    );
    Ok(position)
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

/// Creates a PDA at the rent-exempt minimum for `space`.
fn create_pda_account<'info>(
    payer: &AccountInfo<'info>,
    target: &AccountInfo<'info>,
    space: usize,
    owner: &Pubkey,
    signer_seeds: &[&[u8]],
) -> Result<()> {
    let lamports = Rent::get()?.minimum_balance(space);
    create_pda_account_funded(payer, target, space, lamports, owner, signer_seeds)
}

/// Creates a PDA holding `lamports`. Survives pre-funding: an address that
/// already holds lamports is topped up, allocated and assigned, with the classic
/// system instructions every runtime supports.
fn create_pda_account_funded<'info>(
    payer: &AccountInfo<'info>,
    target: &AccountInfo<'info>,
    space: usize,
    lamports: u64,
    owner: &Pubkey,
    signer_seeds: &[&[u8]],
) -> Result<()> {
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
            owner,
        );
    }
    require_keys_eq!(*target.owner, system_program::ID, HatdexError::AccountMismatch);
    require!(target.data_is_empty(), HatdexError::AccountMismatch);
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
        owner,
    )
}

/// Closes a program account completely: zeroes the data, moves every lamport to
/// `destination`, shrinks it to zero length and hands it to the System program, so
/// a refund later in the same transaction makes an empty system account, never the
/// old record. Returns the lamports moved.
fn close_account<'info>(info: &AccountInfo<'info>, destination: &AccountInfo<'info>) -> Result<u64> {
    {
        let mut data = info.try_borrow_mut_data()?;
        data.fill(0);
    }
    let lamports = info.lamports();
    info.sub_lamports(lamports)?;
    destination.add_lamports(lamports)?;
    info.assign(&system_program::ID);
    info.resize(0)?;
    Ok(lamports)
}
