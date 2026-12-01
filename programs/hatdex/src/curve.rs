//! The HatDex curve, mirroring `packages/contracts/src/curve.ts` exactly.
//!
//! Q = virtual_quote + quote_reserve, B = base_reserve. Rounding favours the
//! market: the platform fee rounds up, coins out and lamports out round down.
//! Overflow bound: B <= 1e15 and Q < 6.2e17, so Q * B < 1e33 < 2^128; every
//! product is computed in u128 with checked arithmetic, and a failure there is
//! a bug, reported as MathOverflow. The program's results are tested case by
//! case against `packages/contracts/vectors/curve.json`.

use crate::HatdexError;

pub const BPS_DENOMINATOR: u128 = 10_000;

pub struct BuyResult {
    pub fee: u64,
    pub quote_net: u64,
    pub base_out: u64,
}

pub struct SellResult {
    pub quote_gross: u64,
    pub fee: u64,
    pub quote_after_fee: u64,
}

/// ceil(amount * fee_bps / 10_000). Never larger than `amount` while fee_bps <= 10_000.
pub fn fee_of(amount: u64, fee_bps: u16) -> Result<u64, HatdexError> {
    let numerator = (amount as u128)
        .checked_mul(fee_bps as u128)
        .and_then(|n| n.checked_add(BPS_DENOMINATOR - 1))
        .ok_or(HatdexError::MathOverflow)?;
    u64::try_from(numerator / BPS_DENOMINATOR).map_err(|_| HatdexError::MathOverflow)
}

/// Buy with an exact amount of lamports, platform fee included.
pub fn buy(
    virtual_quote: u64,
    quote_reserve: u64,
    base_reserve: u64,
    fee_bps: u16,
    quote_in: u64,
) -> Result<BuyResult, HatdexError> {
    if quote_in == 0 {
        return Err(HatdexError::ZeroAmount);
    }
    let fee = fee_of(quote_in, fee_bps)?;
    let quote_net = quote_in.checked_sub(fee).ok_or(HatdexError::MathOverflow)?;
    if quote_net == 0 {
        return Err(HatdexError::TradeTooSmall);
    }
    let q = (virtual_quote as u128)
        .checked_add(quote_reserve as u128)
        .ok_or(HatdexError::MathOverflow)?;
    let denominator = q.checked_add(quote_net as u128).ok_or(HatdexError::MathOverflow)?;
    let numerator = (base_reserve as u128)
        .checked_mul(quote_net as u128)
        .ok_or(HatdexError::MathOverflow)?;
    let base_out = u64::try_from(numerator / denominator).map_err(|_| HatdexError::MathOverflow)?;
    if base_out == 0 {
        return Err(HatdexError::TradeTooSmall);
    }
    Ok(BuyResult { fee, quote_net, base_out })
}

/// Sell an exact number of coins, before any relayer fee.
pub fn sell(
    virtual_quote: u64,
    quote_reserve: u64,
    base_reserve: u64,
    fee_bps: u16,
    base_in: u64,
) -> Result<SellResult, HatdexError> {
    if base_in == 0 {
        return Err(HatdexError::ZeroAmount);
    }
    let q = (virtual_quote as u128)
        .checked_add(quote_reserve as u128)
        .ok_or(HatdexError::MathOverflow)?;
    let denominator = (base_reserve as u128)
        .checked_add(base_in as u128)
        .ok_or(HatdexError::MathOverflow)?;
    let numerator = q.checked_mul(base_in as u128).ok_or(HatdexError::MathOverflow)?;
    let quote_gross = u64::try_from(numerator / denominator).map_err(|_| HatdexError::MathOverflow)?;
    if quote_gross == 0 {
        return Err(HatdexError::TradeTooSmall);
    }
    // Cannot happen while positions are consistent with the curve (design.md 4.4):
    // selling every coin back never asks for more than buyers paid in.
    if quote_gross > quote_reserve {
        return Err(HatdexError::MathOverflow);
    }
    let fee = fee_of(quote_gross, fee_bps)?;
    let quote_after_fee = quote_gross.checked_sub(fee).ok_or(HatdexError::MathOverflow)?;
    if quote_after_fee == 0 {
        return Err(HatdexError::TradeTooSmall);
    }
    Ok(SellResult { quote_gross, fee, quote_after_fee })
}
