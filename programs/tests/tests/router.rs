#![recursion_limit = "512"]
//! The router's three transactions (docs/contracts/router.md) on the bytes Meteora has deployed on
//! mainnet: LiteSVM with the HatDex vault as built here, and Meteora's Dynamic Bonding Curve and
//! DAMM v2, SPL Token, Token-2022 and the Associated Token program as dumped read-only from mainnet
//! (scripts/fetch-mainnet-fixtures.mjs). Each transaction is built from the bytes of
//! packages/contracts/src/meteora.ts and program/vault.ts in the order of ROUTER_SHAPES, and each
//! asserts routerSimulationProblems' conditions from real balances and the money functions of
//! router.ts. Evidence: docs/evidence/programs/router/.
//!
//! Label: local prototype (real components). Nothing here touched a cluster.

use hatdex_program_tests::meteora::*;
use hatdex_program_tests::*;
use serde_json::{json, Value};
use solana_address::Address;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_message::v1::TransactionConfig;
use solana_signer::Signer;
use std::collections::BTreeMap;

const T0: i64 = 1_795_000_000;
const SUPPLY: u64 = 1_000_000_000_000_000;
const START_MCAP: u64 = 30_000_000_000;
const GRADUATION_MCAP: u64 = 400_000_000_000;
const REHEARSAL_GRADUATION_MCAP: u64 = 40_000_000_000;
const TRADE_FEE_NUMERATOR: u64 = 10_000_000; // 1% of 1e9
const PRIORITY_FEE: u64 = 10_000; // lamports, in the v1 message config
const CU_LIMIT: u32 = 600_000;
const LOADED_LIMIT: u32 = 16 * 1024 * 1024;
const SLIPPAGE_BPS: u64 = 100;

fn key(label: &str) -> Keypair {
    Keypair::new_from_array(sha256(format!("hatdex router proof {label}").as_bytes()))
}

fn budget() -> TransactionConfig {
    TransactionConfig::empty().with_compute_unit_limit(CU_LIMIT).with_loaded_accounts_data_size_limit(LOADED_LIMIT).with_priority_fee(PRIORITY_FEE)
}

/// The network fee of a v1 transaction with `signatures` signatures and PRIORITY_FEE.
fn network_fee(signatures: u64) -> u64 {
    LAMPORTS_PER_SIGNATURE * signatures + PRIORITY_FEE
}

#[derive(Clone, Debug)]
enum Venue {
    Dbc(DbcVenue),
    Damm(DammVenue),
}

struct BuiltConfig {
    address: Address,
    terms: ConfigTerms,
    attempts: u32,
    boundary_error: String,
    swap_base_amount: u64,
    migration_base_threshold: u64,
    dust: u64,
}

struct World {
    h: Harness,
    /// The config authority, fee claimer and leftover receiver (the owner key on mainnet).
    partner: Keypair,
    /// The one wallet: it deposited the vault's SOL. It must appear in no router transaction.
    wallet: Keypair,
    loaded: LoadedPrograms,
    roles: BTreeMap<Address, String>,
    evidence: Vec<(String, Value)>,
    wsol_rent: u64,
    reference_seq: u64,
}

impl World {
    fn new() -> World {
        let mut h = Harness::uninitialized();
        // Deterministic keys, so the evidence is the same on every run.
        h.admin = key("admin");
        h.operator = key("operator");
        h.relayer = key("relayer");
        h.fee_recipient = key("fee recipient").pubkey();
        let admin = h.admin.pubkey();
        h.set_upgrade_authority(Some(admin));
        h.set_vault_upgrade_authority(Some(admin));
        h.set_lamports(&admin, 100 * LAMPORTS_PER_SOL);
        let relayer = h.relayer.pubkey();
        h.set_lamports(&relayer, 100 * LAMPORTS_PER_SOL);
        let slot = h.clock().slot;
        h.set_clock(slot, T0);
        h.init_vault();
        let loaded = load_mainnet_meteora(&mut h.svm);
        let partner = key("partner");
        h.set_lamports(&partner.pubkey(), 10 * LAMPORTS_PER_SOL);
        let wallet = key("wallet");
        h.set_lamports(&wallet.pubkey(), 2_000 * LAMPORTS_PER_SOL);
        h.deposit(&wallet, &sample_address("account"), 1_000 * LAMPORTS_PER_SOL).expect("the wallet deposits");
        let wsol_rent = h.rent(TOKEN_ACCOUNT_SIZE);
        let mut roles = BTreeMap::new();
        for (a, r) in [
            (relayer, "relayer"),
            (h.operator.pubkey(), "operator"),
            (vault_pda(), "vault"),
            (vault_id(), "hatdex_vault program (also: no relayer)"),
            (vault_event_authority(), "hatdex_vault event authority"),
            (dbc_id(), "Meteora DBC program (also: no referral)"),
            (damm_id(), "Meteora DAMM v2 program (also: no referral)"),
            (event_authority_of(&dbc_id()), "DBC event authority"),
            (event_authority_of(&damm_id()), "DAMM v2 event authority"),
            (addr(DBC_POOL_AUTHORITY), "DBC pool authority"),
            (addr(DAMM_V2_POOL_AUTHORITY), "DAMM v2 pool authority"),
            (addr(DAMM_V2_MIGRATION_CONFIG), "DAMM v2 config (customizable migration)"),
            (token_id(), "SPL Token program"),
            (token_2022_id(), "Token-2022 program"),
            (ata_program_id(), "Associated Token program"),
            (system_id(), "System program"),
            (wsol_mint(), "wrapped SOL mint"),
            (compute_budget_id(), "Compute Budget program"),
            (partner.pubkey(), "partner (config authority, fee claimer, leftover receiver)"),
            (wallet.pubkey(), "WALLET"),
        ] {
            roles.insert(a, r.to_string());
        }
        World { h, partner, wallet, loaded, roles, evidence: vec![], wsol_rent, reference_seq: 0 }
    }

    fn role(&mut self, a: Address, r: &str) {
        self.roles.insert(a, r.to_string());
    }

    fn next_reference(&mut self) -> [u8; 16] {
        self.reference_seq += 1;
        reference(1_000 + self.reference_seq)
    }

    fn relayer(&self) -> Keypair {
        self.h.relayer.insecure_clone()
    }
    fn operator(&self) -> Keypair {
        self.h.operator.insecure_clone()
    }

    /// Creates a config of HATDEX_DBC_CONFIG_TERMS' shape whose single-segment curve runs from
    /// `start` to `graduation` market cap, its liquidity the largest the program accepts: found by
    /// doubling and then bisection, asking the dumped DBC program itself (a simulated create_config
    /// per candidate), never an SDK market-cap builder.
    fn build_config(&mut self, label: &str, start: u64, graduation: u64) -> BuiltConfig {
        let s_start = sqrt_price_from_market_cap(start, SUPPLY);
        let s_grad = sqrt_price_from_market_cap(graduation, SUPPLY);
        let partner = self.partner.insecure_clone();
        let terms_for = |liquidity: u128| -> Option<ConfigTerms> {
            let threshold = quote_for_liquidity(s_start, s_grad, liquidity);
            if threshold == 0 || threshold > u64::MAX as u128 {
                return None;
            }
            Some(ConfigTerms { trade_fee_numerator: TRADE_FEE_NUMERATOR, migration_quote_threshold: threshold as u64, sqrt_start_price: s_start, total_supply: SUPPLY, curve: vec![(s_grad, liquidity)], migrated_pool_fee_bps: 100 })
        };
        let mut attempts = 0u32;
        let mut last_error = String::new();
        let mut accepts = |w: &mut World, liquidity: u128, last_error: &mut String| -> bool {
            attempts += 1;
            let Some(terms) = terms_for(liquidity) else { return false };
            let candidate = Keypair::new_from_array(sha256(format!("candidate {label} {liquidity}").as_bytes()));
            let ix = ix_dbc_create_config(&candidate.pubkey(), &partner.pubkey(), &partner.pubkey(), &partner.pubkey(), &terms);
            match simulate_v1(&mut w.h.svm, &partner, &[ix], &[&candidate], budget()) {
                Ok(()) => true,
                Err(f) => {
                    *last_error = f.meta.logs.iter().filter(|l| l.contains("Error")).cloned().collect::<Vec<_>>().join(" | ");
                    false
                }
            }
        };
        // Doubling from 2^64 until the program first accepts, then until it refuses.
        let mut low = 1u128 << 64;
        while !accepts(self, low, &mut last_error) {
            low = low.checked_mul(2).expect("no liquidity is accepted");
        }
        let mut high = low;
        while accepts(self, high, &mut last_error) {
            low = high;
            high = high.checked_mul(2).expect("every liquidity is accepted");
        }
        let boundary_error = last_error.clone();
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if accepts(self, mid, &mut last_error) {
                low = mid;
            } else {
                high = mid;
            }
        }
        let terms = terms_for(low).unwrap();
        let config_key = key(&format!("config {label}"));
        let ix = ix_dbc_create_config(&config_key.pubkey(), &partner.pubkey(), &partner.pubkey(), &partner.pubkey(), &terms);
        let sent = send_v1(&mut self.h.svm, &partner, &[ix], &[&config_key], budget());
        assert!(sent.ok(), "create_config {label}: {:#?}", sent.logs());
        let account = self.h.svm.get_account(&config_key.pubkey()).expect("config");
        assert_eq!(account.owner, dbc_id());
        assert_eq!(account.data.len(), pool_config::SIZE, "PoolConfig size");
        let d = &account.data;
        assert_eq!(d[..8], pool_config::DISCRIMINATOR, "PoolConfig discriminator");
        the_config_the_program_stores_is_the_one_built(d, &terms, &partner.pubkey());
        let swap_base_amount = u64_le(d, pool_config::SWAP_BASE_AMOUNT);
        let migration_base_threshold = u64_le(d, pool_config::MIGRATION_BASE_THRESHOLD);
        let dust = SUPPLY - swap_base_amount - migration_base_threshold;
        self.role(config_key.pubkey(), &format!("HatDex DBC config ({label})"));
        let name = format!("create_config ({label})");
        self.record(&name, "launch", &sent, json!({ "note": "sent by the launch command, never relayed; payer and authority: the partner key (the owner key on mainnet)" }));
        BuiltConfig { address: config_key.pubkey(), terms, attempts, boundary_error, swap_base_amount, migration_base_threshold, dust }
    }

    /// Records one transaction's evidence.
    fn record(&mut self, name: &str, kind: &str, sent: &V1Sent, extra: Value) {
        let keys = sent.keys().clone();
        let role = |a: &Address| self.roles.get(a).cloned().unwrap_or_else(|| "other".into());
        let accounts: Vec<Value> = keys
            .iter()
            .enumerate()
            .map(|(i, a)| json!({ "index": i, "address": a.to_string(), "role": role(a), "signer": i < sent.message.header.num_required_signatures as usize, "writable": is_writable(&sent.message, i) }))
            .collect();
        let instructions: Vec<Value> = sent
            .message
            .instructions
            .iter()
            .map(|ix| {
                let program = keys[ix.program_id_index as usize];
                json!({ "program": program.to_string(), "programRole": role(&program), "accounts": ix.accounts.iter().map(|i| *i as u64).collect::<Vec<_>>(), "dataHex": hex(&ix.data) })
            })
            .collect();
        let (inner, cu, fee, logs_tail, loaded) = match &sent.result {
            Ok(meta) => {
                let inner: Vec<Value> = meta
                    .inner_instructions
                    .iter()
                    .enumerate()
                    .flat_map(|(top, list)| {
                        let keys = &keys;
                        list.iter().map(move |inner| {
                            let program = keys[inner.instruction.program_id_index as usize];
                            json!({ "topLevelIndex": top, "stackHeight": inner.stack_height, "program": program.to_string(), "accounts": inner.instruction.accounts.iter().map(|i| *i as u64).collect::<Vec<_>>(), "dataHex": hex(&inner.instruction.data) })
                        })
                    })
                    .collect();
                (inner, meta.compute_units_consumed, meta.fee, Value::Null, meta.loaded_accounts_data_size)
            }
            Err(f) => (vec![], f.meta.compute_units_consumed, f.meta.fee, json!(f.meta.logs.iter().rev().take(6).rev().collect::<Vec<_>>()), f.meta.loaded_accounts_data_size),
        };
        let wallet = self.wallet.pubkey();
        let operator = self.h.operator.pubkey();
        let hats: Vec<Address> = self.roles.iter().filter(|(_, r)| r.starts_with("hat")).map(|(a, _)| *a).collect();
        let has_wallet = keys.contains(&wallet);
        let has_hat = keys.iter().any(|k| hats.contains(k));
        let operator_in_foreign = operator_in_foreign_instruction(sent, &operator);
        let value = json!({
            "name": name,
            "kind": kind,
            "label": "local prototype (real components): LiteSVM 0.18.2, the hatdex_vault.so built here, Meteora DBC and DAMM v2, SPL Token, Token-2022 and the Associated Token program as dumped read-only from mainnet; no cluster was sent anything",
            "landed": sent.ok(),
            "version": 1,
            "feePayer": keys[0].to_string(),
            "signers": sent.signers.iter().map(|a| json!({ "address": a.to_string(), "role": role(a) })).collect::<Vec<_>>(),
            "budget": { "computeUnitLimit": CU_LIMIT, "loadedAccountsDataSizeLimit": LOADED_LIMIT, "priorityFeeLamports": PRIORITY_FEE, "where": "the v1 message config" },
            "accounts": accounts,
            "instructions": instructions,
            "innerInstructions": inner,
            "sizeBytes": sent.size,
            "computeUnits": cu,
            "loadedAccountsBytes": loaded,
            "networkFeeLamports": fee,
            "failureLogsTail": logs_tail,
            "walletAndHatTogether": has_wallet && has_hat,
            "statement": if has_wallet { "a wallet appears in this transaction" } else { "no wallet appears in this transaction: its keys are HatDex's relayer, operator and vault, hats, a new mint, and program and pool accounts" },
            "operatorInAForeignInstruction": operator_in_foreign,
            "details": extra,
        });
        assert!(!(has_wallet && has_hat), "{name}: a wallet and a hat in one transaction");
        assert!(!operator_in_foreign, "{name}: the operator is in an instruction of a program HatDex does not own");
        if kind.starts_with("router") || kind == "hybrid_create" {
            keys_in_their_slots(name, sent, &self.h.relayer.pubkey(), &self.h.operator.pubkey());
        }
        self.evidence.push((name.to_string(), value));
    }

    fn write_evidence(&self, pinned: Value) {
        let dir = format!("{}/../../docs/evidence/programs/router", env!("CARGO_MANIFEST_DIR"));
        std::fs::create_dir_all(&dir).expect("evidence dir");
        for (i, (name, value)) in self.evidence.iter().enumerate() {
            let slug: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
            let slug = slug.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
            let path = format!("{dir}/{:02}-{slug}.json", i + 1);
            std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(value).unwrap())).expect("write evidence");
        }
        let programs: Vec<Value> = self.loaded.entries.iter().map(|(n, a, b, s)| json!({ "name": n, "address": a, "bytes": b, "sha256": s })).collect();
        let mut pinned = pinned;
        pinned["programsLoaded"] = json!(programs);
        std::fs::write(format!("{dir}/pinned.json"), format!("{}\n", serde_json::to_string_pretty(&pinned).unwrap())).expect("write pinned");
    }
}

/// True when the operator is in the account list of any instruction (top level or inner) of a
/// program other than the HatDex vault.
fn operator_in_foreign_instruction(sent: &V1Sent, operator: &Address) -> bool {
    let keys = sent.keys();
    let Some(op_index) = keys.iter().position(|k| k == operator) else { return false };
    let foreign = |program_index: u8| keys[program_index as usize] != vault_id();
    let top = sent.message.instructions.iter().any(|ix| foreign(ix.program_id_index) && ix.accounts.contains(&(op_index as u8)));
    let inner = match &sent.result {
        Ok(meta) => meta.inner_instructions.iter().flatten().any(|i| foreign(i.instruction.program_id_index) && i.instruction.accounts.contains(&(op_index as u8))),
        Err(_) => false,
    };
    top || inner
}

/// ROUTER_KEY_SLOTS on a built transaction: the relayer is the fee payer, the relayer slot of
/// vault.pay and vault.sweep, and the payer of the Associated Token creations, nothing else; the
/// operator only vault.pay's operator; the vault only the vault slot of pay and sweep. And
/// sweep_is_last: the last instruction is vault.sweep.
fn keys_in_their_slots(name: &str, sent: &V1Sent, relayer: &Address, operator: &Address) {
    let keys = sent.keys();
    assert_eq!(keys[0], *relayer, "{name}: the relayer is the fee payer");
    let index = |a: &Address| keys.iter().position(|k| k == a).map(|i| i as u8);
    let (r, o, v) = (index(relayer), index(operator), index(&vault_pda()));
    let pay = ix_discriminator("pay");
    let sweep = ix_discriminator("sweep");
    for (n, ix) in sent.message.instructions.iter().enumerate() {
        let program = keys[ix.program_id_index as usize];
        let at = |i: Option<u8>| -> Vec<usize> { i.map(|i| ix.accounts.iter().enumerate().filter(|(_, a)| **a == i).map(|(p, _)| p).collect()).unwrap_or_default() };
        if program == vault_id() {
            let head = &ix.data[..8];
            if head == pay {
                assert_eq!((at(o), at(v)), (vec![0], vec![2]), "{name}: vault.pay's operator and vault slots (instruction {n})");
                assert!(at(r).iter().all(|p| *p == 1), "{name}: the relayer only in vault.pay's relayer slot (instruction {n})");
            } else if head == sweep {
                assert!(at(o).is_empty(), "{name}: the operator is not in a sweep");
                assert!(at(r).iter().all(|p| *p == 1), "{name}: the relayer only in sweep's relayer slot");
                assert_eq!(at(v), vec![2], "{name}: the vault in sweep's vault slot");
            } else {
                panic!("{name}: a vault instruction other than pay and sweep");
            }
        } else if program == ata_program_id() {
            assert_eq!(at(r), vec![0], "{name}: the relayer pays the account creation and is nothing else in it");
            assert!(at(o).is_empty() && at(v).is_empty(), "{name}: no operator or vault in an account creation");
        } else {
            assert!(at(r).is_empty(), "{name}: the relayer is in an instruction of {program}");
            assert!(at(o).is_empty(), "{name}: the operator is in an instruction of {program}");
            assert!(at(v).is_empty(), "{name}: the vault is in an instruction of {program}");
        }
    }
    let last = sent.message.instructions.last().unwrap();
    assert!(keys[last.program_id_index as usize] == vault_id() && last.data[..8] == sweep, "{name}: sweep is last");
}

/// Balances a router transaction is judged on.
#[derive(Clone, Copy, Debug)]
struct Before {
    vault: u64,
    hat: u64,
    relayer: u64,
    operator: u64,
    coin: u64,
}

fn before(w: &World, hat: &Address, coin_account: &Address) -> Before {
    Before { vault: w.h.lamports(&vault_pda()), hat: w.h.lamports(hat), relayer: w.h.lamports(&w.h.relayer.pubkey()), operator: w.h.lamports(&w.h.operator.pubkey()), coin: token_balance(&w.h.svm, coin_account) }
}

fn simulation(w: &World, b: &Before, hat: &Address, coin_account: &Address, swept: u64) -> RouterSimulation {
    RouterSimulation {
        vault_delta: w.h.lamports(&vault_pda()) as i128 - b.vault as i128,
        hat_lamports_before: b.hat,
        hat_lamports_after: w.h.lamports(hat),
        relayer_delta: w.h.lamports(&w.h.relayer.pubkey()) as i128 - b.relayer as i128,
        operator_delta: w.h.lamports(&w.h.operator.pubkey()) as i128 - b.operator as i128,
        coin_delta: token_balance(&w.h.svm, coin_account) as i128 - b.coin as i128,
        swept,
    }
}

fn the_swept(sent: &V1Sent, hat: &Address, reference: [u8; 16], relayer_fee: u64) -> u64 {
    let swept: Vec<(u64, u64)> = sent
        .vault_events()
        .iter()
        .filter_map(|e| match e {
            VaultEvent::Swept { payer, amount, relayer_fee: fee, reference: r, .. } if payer == hat && *r == reference => Some((*amount, *fee)),
            _ => None,
        })
        .collect();
    assert_eq!(swept.len(), 1, "one Swept for the hat: {:?}", sent.vault_events());
    assert_eq!(swept[0].1, relayer_fee, "Swept carries the sweep's relayer fee");
    swept[0].0
}

fn paid(sent: &V1Sent) -> Vec<(u8, Address, u64, u64)> {
    sent.vault_events()
        .iter()
        .filter_map(|e| match e {
            VaultEvent::Paid { kind, recipient, amount, relayer_fee, .. } => Some((*kind, *recipient, *amount, *relayer_fee)),
            _ => None,
        })
        .collect()
}

/// The DBC swap's EvtSwap2 body, decoded with meteora.ts's layout (strict: the body is exactly
/// the size that layout gives). Returns (amount_left, output_amount, quote_reserve, threshold).
fn dbc_swap_event(sent: &V1Sent) -> (u64, u64, u64, u64, Value, u64) {
    let events: Vec<Vec<u8>> = sent.events_of(&dbc_id()).into_iter().filter(|d| d[8..16] == EVT_SWAP2).collect();
    assert_eq!(events.len(), 1, "one EvtSwap2");
    let body = &events[0][16..];
    // pool 32, config 32, direction 1, has_referral 1, params 17, included 8, excluded 8, left 8, out 8,
    // next_sqrt_price 16, trading_fee 8, protocol_fee 8, referral_fee 8, quote_reserve 8, threshold 8, timestamp 8
    assert_eq!(body.len(), 32 + 32 + 1 + 1 + 17 + 8 * 4 + 16 + 8 * 3 + 8 * 3, "EvtSwap2 is exactly the size of meteora.ts DbcSwapEvent");
    let at = 32 + 32 + 1 + 1 + 17;
    let included = u64_le(body, at);
    let excluded = u64_le(body, at + 8);
    let left = u64_le(body, at + 16);
    let out = u64_le(body, at + 24);
    let next_sqrt = u128_le(body, at + 32);
    let trading_fee = u64_le(body, at + 48);
    let protocol_fee = u64_le(body, at + 56);
    let reserve = u64_le(body, at + 72);
    let threshold = u64_le(body, at + 80);
    let v = json!({ "pool": address_at(body, 0).to_string(), "config": address_at(body, 32).to_string(), "tradeDirection": body[64], "includedFeeInputAmount": included, "excludedFeeInputAmount": excluded, "amountLeft": left, "outputAmount": out, "nextSqrtPrice": next_sqrt.to_string(), "tradingFee": trading_fee, "protocolFee": protocol_fee, "quoteReserveAmount": reserve, "migrationThreshold": threshold });
    (left, out, reserve, threshold, v, included)
}

fn dbc_venue(w: &World, pool: &Address) -> DbcVenue {
    let a = w.h.svm.get_account(pool).expect("pool");
    assert_eq!(a.owner, dbc_id());
    let d = &a.data;
    let base_mint = address_at(d, virtual_pool::BASE_MINT);
    DbcVenue { config: address_at(d, virtual_pool::CONFIG), pool: *pool, base_mint, base_vault: address_at(d, virtual_pool::BASE_VAULT), quote_vault: address_at(d, virtual_pool::QUOTE_VAULT), base_token_program: token_2022_id() }
}

fn damm_venue(w: &World, pool: &Address) -> DammVenue {
    let a = w.h.svm.get_account(pool).expect("damm pool");
    assert_eq!(a.owner, damm_id());
    assert_eq!(a.data.len(), damm_pool_layout::SIZE, "DAMM v2 Pool size");
    let d = &a.data;
    DammVenue {
        pool: *pool,
        token_a_mint: address_at(d, damm_pool_layout::TOKEN_A_MINT),
        token_b_mint: address_at(d, damm_pool_layout::TOKEN_B_MINT),
        token_a_vault: address_at(d, damm_pool_layout::TOKEN_A_VAULT),
        token_b_vault: address_at(d, damm_pool_layout::TOKEN_B_VAULT),
        token_a_program: token_2022_id(),
        token_b_program: token_id(),
    }
}

/// The swap instruction of a buy (wrapped SOL in, coins out) on a venue.
fn buy_swap(v: &Venue, hat: &Address, mint: &Address, quote_in: u64, min_out: u64) -> Instruction {
    let wsol = ata(hat, &wsol_mint(), &token_id());
    let coin = ata(hat, mint, &token_2022_id());
    match v {
        Venue::Dbc(v) => ix_dbc_swap2(v, hat, &wsol, &coin, quote_in, min_out, SWAP_MODE_PARTIAL_FILL, &[]),
        Venue::Damm(v) => ix_damm_swap2(v, hat, &wsol, &coin, quote_in, min_out, SWAP_MODE_EXACT_IN),
    }
}

fn sell_swap(v: &Venue, hat: &Address, mint: &Address, coins: u64, min_out: u64) -> Instruction {
    let wsol = ata(hat, &wsol_mint(), &token_id());
    let coin = ata(hat, mint, &token_2022_id());
    match v {
        Venue::Dbc(v) => ix_dbc_swap2(v, hat, &coin, &wsol, coins, min_out, SWAP_MODE_EXACT_IN, &[]),
        Venue::Damm(v) => ix_damm_swap2(v, hat, &coin, &wsol, coins, min_out, SWAP_MODE_EXACT_IN),
    }
}

/// ROUTER_SHAPES.router_buy steps 2 to 7 (create_coin_account .. close_wsol_account), the swap given.
fn buy_steps(relayer: &Address, operator: &Address, hat: &Address, mint: &Address, money: &RouterBuyMoney, reference: [u8; 16], swap: Instruction) -> Vec<Instruction> {
    let wsol = ata(hat, &wsol_mint(), &token_id());
    vec![
        ix_ata_create_idempotent(relayer, hat, mint, &token_2022_id()),
        ix_ata_create_idempotent(relayer, hat, &wsol_mint(), &token_id()),
        ix_vault_pay(operator, Some(*relayer), &wsol, pay_kind::FUND_WRAPPED, money.pay_amount, money.pay_relayer_fee, reference),
        ix_sync_native(&wsol),
        swap,
        ix_close_account(&token_id(), &wsol, hat, hat),
    ]
}

/// The rent of the hat's coin account for this mint, read by creating one on a copy of the chain.
fn coin_account_rent(w: &World, mint: &Address) -> (u64, usize) {
    let mut svm = w.h.svm.clone();
    let probe = key("coin account size probe");
    let relayer = w.relayer();
    let sent = send_v1(&mut svm, &relayer, &[ix_ata_create_idempotent(&relayer.pubkey(), &probe.pubkey(), mint, &token_2022_id())], &[], budget());
    assert!(sent.ok(), "{:#?}", sent.logs());
    let len = svm.get_account(&ata(&probe.pubkey(), mint, &token_2022_id())).unwrap().data.len();
    (w.h.rent(len), len)
}

/// A router buy as the SDK would send it: quoted on a copy of the chain with no minimum, then
/// sent with the minimum the quote less SLIPPAGE_BPS. Returns the evidence-ready result.
fn router_buy(w: &mut World, name: &str, hat: &Keypair, mint: &Address, venue: &Venue, quote_in: u64) -> (u64, u64) {
    let hat_key = hat.pubkey();
    let relayer = w.relayer();
    let operator = w.operator();
    let coin_account = ata(&hat_key, mint, &token_2022_id());
    let exists = w.h.account(&coin_account).is_some();
    let (rent, _) = coin_account_rent(w, mint);
    let coin_rent = if exists { 0 } else { rent };
    let relayer_fee = network_fee(3);
    let money = router_buy_money(quote_in, relayer_fee, coin_rent, w.wsol_rent);
    let reference = w.next_reference();
    let build = |min_out: u64| {
        let mut ixs = buy_steps(&relayer.pubkey(), &operator.pubkey(), &hat_key, mint, &money, reference, buy_swap(venue, &hat_key, mint, quote_in, min_out));
        ixs.push(ix_vault_sweep(&hat_key, Some(relayer.pubkey()), money.sweep_relayer_fee, reference));
        ixs
    };
    // The quote: the same transaction with no minimum, on a copy.
    let mut copy = w.h.svm.clone();
    let quoted = send_v1(&mut copy, &relayer, &build(0), &[&operator, hat], budget());
    assert!(quoted.ok(), "{name}: quote: {:#?}", quoted.logs());
    let quoted_out = token_balance(&copy, &coin_account) - token_balance(&w.h.svm, &coin_account);
    let min_out = quoted_out - quoted_out * SLIPPAGE_BPS / 10_000;

    let b = before(w, &hat_key, &coin_account);
    let sent = send_v1(&mut w.h.svm, &relayer, &build(min_out), &[&operator, hat], budget());
    assert!(sent.ok(), "{name}: {:#?}", sent.logs());
    assert_eq!(sent.meta().fee, relayer_fee, "{name}: the relayer fee equals the network fee");
    let swept = the_swept(&sent, &hat_key, reference, money.sweep_relayer_fee);
    let sim = simulation(w, &b, &hat_key, &coin_account, swept);
    let problems = router_simulation_problems("router_buy", &sim, money.hold, Some(min_out), None);
    assert!(problems.is_empty(), "{name}: {problems:?} {sim:?}");
    assert_eq!(paid(&sent), [(pay_kind::FUND_WRAPPED, ata(&hat_key, &wsol_mint(), &token_id()), money.pay_amount, money.pay_relayer_fee)], "{name}: the payment is routerBuyMoney's");
    assert_eq!(sim.relayer_delta, 0, "{name}: the relayer ends where it started");
    let swap_event = match venue {
        Venue::Dbc(_) => {
            let (left, out, reserve, threshold, mut v, included) = dbc_swap_event(&sent);
            assert_eq!(out as i128, sim.coin_delta, "{name}: EvtSwap2.output_amount is what the hat received");
            // What the swap did not spend is in the sweep: the input less what the curve took, fee included.
            assert_eq!(swept, quote_in - included, "{name}: the sweep returned exactly the input the curve did not take (amount0 - included_fee_input_amount)");
            v["unspentInput (amount0 - includedFeeInputAmount)"] = json!(quote_in - included);
            v["amountLeftEqualsUnspent"] = json!(left == quote_in - included);
            let _ = (reserve, threshold);
            v
        }
        Venue::Damm(_) => {
            assert_eq!(swept, 0, "{name}: an exact-in swap spends all it was paid");
            json!({ "note": "DAMM v2 EvtSwap2 is not decoded by meteora.ts; the coin delta is read from the hat's account" })
        }
    };
    let details = json!({
        "money": { "function": "routerBuyMoney", "quoteIn": quote_in, "relayerFee": relayer_fee, "coinAccountRent": coin_rent, "wsolAccountRent": w.wsol_rent, "pay": { "amount": money.pay_amount, "relayerFee": money.pay_relayer_fee }, "sweepRelayerFee": money.sweep_relayer_fee, "hold": money.hold },
        "minimumOut": min_out,
        "quotedOut": quoted_out,
        "swept": swept,
        "simulation": { "vaultDelta": sim.vault_delta.to_string(), "hatLamportsBefore": sim.hat_lamports_before, "hatLamportsAfter": sim.hat_lamports_after, "relayerDelta": sim.relayer_delta.to_string(), "operatorDelta": sim.operator_delta.to_string(), "coinDelta": sim.coin_delta.to_string() },
        "routerSimulationProblems": problems,
        "coinAccountExisted": exists,
        "swapEvent": swap_event,
    });
    w.record(name, "router_buy", &sent, details);
    (sim.coin_delta as u64, swept)
}

fn router_sell(w: &mut World, name: &str, hat: &Keypair, mint: &Address, venue: &Venue, coins: u64, close: bool) -> u64 {
    let hat_key = hat.pubkey();
    let relayer = w.relayer();
    let coin_account = ata(&hat_key, mint, &token_2022_id());
    let relayer_fee = network_fee(2);
    let sweep_fee = router_sell_sweep_fee(relayer_fee, w.wsol_rent);
    let reference = w.next_reference();
    let wsol = ata(&hat_key, &wsol_mint(), &token_id());
    let build = |min_out: u64| {
        let mut ixs = vec![ix_ata_create_idempotent(&relayer.pubkey(), &hat_key, &wsol_mint(), &token_id()), sell_swap(venue, &hat_key, mint, coins, min_out), ix_close_account(&token_id(), &wsol, &hat_key, &hat_key)];
        if close {
            ixs.push(ix_close_account(&token_2022_id(), &coin_account, &hat_key, &hat_key));
        }
        ixs.push(ix_vault_sweep(&hat_key, Some(relayer.pubkey()), sweep_fee, reference));
        ixs
    };
    let mut copy = w.h.svm.clone();
    let vault_before = copy.get_account(&vault_pda()).unwrap().lamports;
    let quoted = send_v1(&mut copy, &relayer, &build(0), &[hat], budget());
    assert!(quoted.ok(), "{name}: quote: {:#?}", quoted.logs());
    let coin_rent_back = if close { w.h.lamports(&coin_account) } else { 0 };
    let quoted_out = copy.get_account(&vault_pda()).unwrap().lamports - vault_before - coin_rent_back;
    let min_out = quoted_out - quoted_out * SLIPPAGE_BPS / 10_000;

    let b = before(w, &hat_key, &coin_account);
    let sent = send_v1(&mut w.h.svm, &relayer, &build(min_out), &[hat], budget());
    assert!(sent.ok(), "{name}: {:#?}", sent.logs());
    assert_eq!(sent.meta().fee, relayer_fee);
    let swept = the_swept(&sent, &hat_key, reference, sweep_fee);
    let sim = simulation(w, &b, &hat_key, &coin_account, swept);
    let problems = router_simulation_problems("router_sell", &sim, 0, None, Some(coins));
    assert!(problems.is_empty(), "{name}: {problems:?} {sim:?}");
    assert!(paid(&sent).is_empty(), "{name}: a sale pays nothing out of the vault");
    assert_eq!(sim.relayer_delta, 0, "{name}: the relayer ends where it started");
    if close {
        assert!(w.h.account(&coin_account).is_none(), "{name}: the coin account is closed");
    }
    let swap_event = match venue {
        Venue::Dbc(_) => {
            let (_, out, _, _, v, _) = dbc_swap_event(&sent);
            assert_eq!(swept, out + coin_rent_back - relayer_fee, "{name}: the sweep is the proceeds plus the closed account's rent, less the relayer fee");
            v
        }
        Venue::Damm(_) => json!({ "note": "DAMM v2 EvtSwap2 is not decoded by meteora.ts" }),
    };
    let details = json!({
        "money": { "function": "routerSellSweepFee", "relayerFee": relayer_fee, "wsolAccountRent": w.wsol_rent, "sweepRelayerFee": sweep_fee, "hold": 0 },
        "coinsIn": coins, "minimumOut": min_out, "quotedProceeds": quoted_out, "closedCoinAccount": close, "coinAccountRentReturned": coin_rent_back,
        "swept": swept,
        "simulation": { "vaultDelta": sim.vault_delta.to_string(), "hatLamportsBefore": sim.hat_lamports_before, "hatLamportsAfter": sim.hat_lamports_after, "relayerDelta": sim.relayer_delta.to_string(), "operatorDelta": sim.operator_delta.to_string(), "coinDelta": sim.coin_delta.to_string() },
        "routerSimulationProblems": problems,
        "swapEvent": swap_event,
    });
    w.record(name, "router_sell", &sent, details);
    swept
}

/// What the pool's creation takes from the hat, read by running it on a copy of the chain.
fn creation_lamports(w: &World, config: &Address, hat: &Keypair, mint: &Keypair) -> u64 {
    let mut svm = w.h.svm.clone();
    svm.set_account(hat.pubkey(), solana_account::Account { lamports: 10 * LAMPORTS_PER_SOL, data: vec![], owner: system_id(), executable: false, rent_epoch: 0 }).unwrap();
    let relayer = w.relayer();
    let ix = ix_dbc_initialize_pool(config, &hat.pubkey(), &mint.pubkey(), &hat.pubkey(), "Top Hat", "HAT", "https://hatdex.example/v1/metadata/00.json");
    let sent = send_v1(&mut svm, &relayer, &[ix], &[hat, mint], budget());
    assert!(sent.ok(), "creation probe: {:#?}", sent.logs());
    10 * LAMPORTS_PER_SOL - svm.get_account(&hat.pubkey()).map(|a| a.lamports).unwrap_or(0)
}

/// hybrid_create: pay(fund_holder), DBC initialize, [the first buy], sweep. Returns (mint, pool).
fn hybrid_create(w: &mut World, name: &str, config: &Address, hat: &Keypair, mint: &Keypair, first_buy: Option<u64>) -> (Address, Address) {
    let hat_key = hat.pubkey();
    let mint_key = mint.pubkey();
    let relayer = w.relayer();
    let operator = w.operator();
    let creation = creation_lamports(w, config, hat, mint);
    let relayer_fee = network_fee(4);
    let pool = dbc_pool(config, &mint_key, &wsol_mint());
    let coin_account = ata(&hat_key, &mint_key, &token_2022_id());
    // The coin account's rent for a mint that does not exist yet: the probe needs the mint, so
    // read it on a copy where the pool was created.
    let coin_rent = {
        let mut copy = w.h.svm.clone();
        copy.set_account(hat_key, solana_account::Account { lamports: 10 * LAMPORTS_PER_SOL, data: vec![], owner: system_id(), executable: false, rent_epoch: 0 }).unwrap();
        let ix = ix_dbc_initialize_pool(config, &hat_key, &mint_key, &hat_key, "Top Hat", "HAT", "https://hatdex.example/v1/metadata/00.json");
        assert!(send_v1(&mut copy, &relayer, &[ix], &[hat, mint], budget()).ok());
        let probe = key("coin account size probe");
        assert!(send_v1(&mut copy, &relayer, &[ix_ata_create_idempotent(&relayer.pubkey(), &probe.pubkey(), &mint_key, &token_2022_id())], &[], budget()).ok());
        w.h.rent(copy.get_account(&ata(&probe.pubkey(), &mint_key, &token_2022_id())).unwrap().data.len())
    };
    let money = hybrid_create_money(creation, relayer_fee, first_buy.map(|q| (q, coin_rent, w.wsol_rent)));
    let reference = w.next_reference();
    let init = ix_dbc_initialize_pool(config, &hat_key, &mint_key, &hat_key, "Top Hat", "HAT", "https://hatdex.example/v1/metadata/00.json");
    let venue = DbcVenue { config: *config, pool, base_mint: mint_key, base_vault: dbc_token_vault(&mint_key, &pool), quote_vault: dbc_token_vault(&wsol_mint(), &pool), base_token_program: token_2022_id() };
    let build = |min_out: u64, extra: &[AccountMeta]| {
        let pay_relayer = if money.pay_holder.1 > 0 { Some(relayer.pubkey()) } else { None };
        let mut ixs = vec![ix_vault_pay(&operator.pubkey(), pay_relayer, &hat_key, pay_kind::FUND_HOLDER, money.pay_holder.0, money.pay_holder.1, reference), init.clone()];
        if let Some((amount, fee)) = money.pay_wrapped {
            let buy = RouterBuyMoney { pay_amount: amount, pay_relayer_fee: fee, sweep_relayer_fee: money.sweep_relayer_fee, hold: 0 };
            let wsol = ata(&hat_key, &wsol_mint(), &token_id());
            let coin = ata(&hat_key, &mint_key, &token_2022_id());
            let swap = ix_dbc_swap2(&venue, &hat_key, &wsol, &coin, amount, min_out, SWAP_MODE_PARTIAL_FILL, extra);
            ixs.extend(buy_steps(&relayer.pubkey(), &operator.pubkey(), &hat_key, &mint_key, &buy, reference, swap));
        }
        let sweep_relayer = if money.sweep_relayer_fee > 0 { Some(relayer.pubkey()) } else { None };
        ixs.push(ix_vault_sweep(&hat_key, sweep_relayer, money.sweep_relayer_fee, reference));
        ixs
    };
    // The DBC swap with the instructions sysvar as its remaining account, as the SDK passes it to every
    // swap under a config with enable_first_swap_with_min_fee; first without it, as DBC_SWAP2_ACCOUNTS freezes it.
    let sysvar = [AccountMeta::new_readonly(addr(SYSVAR_INSTRUCTIONS_ID), false)];
    let mut extra: &[AccountMeta] = &[];
    let mut quoted_out = 0;
    let mut without_sysvar_error = Value::Null;
    if first_buy.is_some() {
        let mut copy = w.h.svm.clone();
        let quoted = send_v1(&mut copy, &relayer, &build(0, &[]), &[&operator, hat, mint], budget());
        if !quoted.ok() {
            without_sysvar_error = json!(quoted.logs().iter().rev().take(4).rev().collect::<Vec<_>>());
            extra = &sysvar;
            let mut copy2 = w.h.svm.clone();
            let quoted = send_v1(&mut copy2, &relayer, &build(0, extra), &[&operator, hat, mint], budget());
            assert!(quoted.ok(), "{name}: quote with the sysvar too: {:#?}", quoted.logs());
            quoted_out = token_balance(&copy2, &coin_account);
        } else {
            quoted_out = token_balance(&copy, &coin_account);
        }
    }
    let min_out = quoted_out - quoted_out * SLIPPAGE_BPS / 10_000;
    let b = before(w, &hat_key, &coin_account);
    let sent = send_v1(&mut w.h.svm, &relayer, &build(min_out, extra), &[&operator, hat, mint], budget());
    assert!(sent.ok(), "{name}: {:#?}", sent.logs());
    assert_eq!(sent.meta().fee, relayer_fee);
    let swept = the_swept(&sent, &hat_key, reference, money.sweep_relayer_fee);
    let sim = simulation(w, &b, &hat_key, &coin_account, swept);
    let problems = router_simulation_problems("hybrid_create", &sim, money.hold, first_buy.map(|_| min_out), None);
    assert!(problems.is_empty(), "{name}: {problems:?} {sim:?}");
    let mut expected_paid = vec![(pay_kind::FUND_HOLDER, hat_key, money.pay_holder.0, money.pay_holder.1)];
    if let Some((amount, fee)) = money.pay_wrapped {
        expected_paid.push((pay_kind::FUND_WRAPPED, ata(&hat_key, &wsol_mint(), &token_id()), amount, fee));
    }
    assert_eq!(paid(&sent), expected_paid, "{name}: the payments are hybridCreateMoney's");
    assert_eq!(sim.relayer_delta, 0, "{name}: the relayer ends where it started");
    // The pool the program wrote, read at the offsets this proof pins.
    let p = w.h.svm.get_account(&pool).expect("pool");
    assert_eq!((p.owner, p.data.len()), (dbc_id(), virtual_pool::SIZE));
    assert_eq!(p.data[..8], virtual_pool::DISCRIMINATOR);
    assert_eq!(address_at(&p.data, virtual_pool::CONFIG), *config, "VirtualPool.config offset");
    assert_eq!(address_at(&p.data, virtual_pool::CREATOR), hat_key, "VirtualPool.creator offset: the hat");
    assert_eq!(address_at(&p.data, virtual_pool::BASE_MINT), mint_key, "VirtualPool.base_mint offset");
    assert_eq!(address_at(&p.data, virtual_pool::BASE_VAULT), venue.base_vault, "VirtualPool.base_vault offset");
    assert_eq!(address_at(&p.data, virtual_pool::QUOTE_VAULT), venue.quote_vault, "VirtualPool.quote_vault offset");
    let swap_event = if first_buy.is_some() {
        let (_, _, reserve, _, v, _) = dbc_swap_event(&sent);
        assert_eq!(u64_le(&p.data, virtual_pool::QUOTE_RESERVE), reserve, "VirtualPool.quote_reserve offset equals EvtSwap2.quote_reserve_amount");
        v
    } else {
        assert_eq!(u64_le(&p.data, virtual_pool::QUOTE_RESERVE), 0, "a new pool holds no quote");
        Value::Null
    };
    w.role(mint_key, "new mint (browser key, this signature only)");
    w.role(pool, "DBC virtual pool");
    w.role(venue.base_vault, "DBC base vault");
    w.role(venue.quote_vault, "DBC quote vault");
    let details = json!({
        "money": { "function": "hybridCreateMoney", "creationLamports": creation, "relayerFee": relayer_fee, "firstBuy": first_buy.map(|q| json!({ "quoteIn": q, "coinAccountRent": coin_rent, "wsolAccountRent": w.wsol_rent })), "payHolder": { "amount": money.pay_holder.0, "relayerFee": money.pay_holder.1 }, "payWrapped": money.pay_wrapped.map(|(a, f)| json!({ "amount": a, "relayerFee": f })), "sweepRelayerFee": money.sweep_relayer_fee, "hold": money.hold },
        "minimumOut": if first_buy.is_some() { json!(min_out) } else { Value::Null },
        "swept": swept,
        "simulation": { "vaultDelta": sim.vault_delta.to_string(), "hatLamportsBefore": sim.hat_lamports_before, "hatLamportsAfter": sim.hat_lamports_after, "relayerDelta": sim.relayer_delta.to_string(), "operatorDelta": sim.operator_delta.to_string(), "coinDelta": sim.coin_delta.to_string() },
        "routerSimulationProblems": problems,
        "firstSwapWithoutTheInstructionsSysvar": if first_buy.is_some() { if without_sysvar_error.is_null() { json!("landed: the 15 accounts of DBC_SWAP2_ACCOUNTS suffice") } else { json!({ "refused": without_sysvar_error, "builtInstead": "the instructions sysvar as a 16th account (remaining account), as Meteora's SDK passes it" }) } } else { Value::Null },
        "swapEvent": swap_event,
        "fitsOneTransaction": { "signers": sent.signers.len(), "sizeBytes": sent.size, "v1Limit": 4096, "computeUnits": sent.meta().compute_units_consumed },
    });
    w.record(name, "hybrid_create", &sent, details);
    (mint_key, pool)
}

#[test]
fn the_router_runs_on_meteoras_mainnet_bytes_as_the_contracts_froze_it() {
    let mut w = World::new();
    let main = w.build_config("main", START_MCAP, GRADUATION_MCAP);
    let rehearsal = w.build_config("rehearsal", START_MCAP, REHEARSAL_GRADUATION_MCAP);
    let config = main.address;

    // hybrid_create with a first buy, and without.
    let creator = key("hat creator A");
    w.role(creator.pubkey(), "hat (creator, coin A)");
    let mint_a = key("mint A");
    let (mint, pool) = hybrid_create(&mut w, "hybrid_create with a first buy", &config, &creator, &mint_a, Some(LAMPORTS_PER_SOL));
    let creator_b = key("hat creator B");
    w.role(creator_b.pubkey(), "hat (creator, coin B)");
    let mint_b = key("mint B");
    hybrid_create(&mut w, "hybrid_create without a first buy", &config, &creator_b, &mint_b, None);

    let venue = Venue::Dbc(dbc_venue(&w, &pool));
    let h1 = key("hat 1");
    w.role(h1.pubkey(), "hat 1 (coin A)");
    let (got1, _) = router_buy(&mut w, "router_buy on the curve, new coin account", &h1, &mint, &venue, 2 * LAMPORTS_PER_SOL);
    let (got2, _) = router_buy(&mut w, "router_buy on the curve, existing coin account", &h1, &mint, &venue, LAMPORTS_PER_SOL / 2);
    let held = got1 + got2;
    router_sell(&mut w, "router_sell on the curve, partial", &h1, &mint, &venue, held / 3, false);
    let rest = token_balance(&w.h.svm, &ata(&h1.pubkey(), &mint, &token_2022_id()));
    router_sell(&mut w, "router_sell on the curve, full with the coin account closed", &h1, &mint, &venue, rest, true);

    // A buy larger than the curve has left: the curve fills, the unspent SOL returns in the sweep.
    let h2 = key("hat 2");
    w.role(h2.pubkey(), "hat 2 (coin A)");
    let reserve = u64_le(&w.h.svm.get_account(&pool).unwrap().data, virtual_pool::QUOTE_RESERVE);
    let need = main.terms.migration_quote_threshold - reserve;
    let (_, unspent) = router_buy(&mut w, "router_buy past the curve's cap, partial fill", &h2, &mint, &venue, need * 2);
    assert!(unspent > 0, "a partial fill returns what the curve could not take");
    let p = w.h.svm.get_account(&pool).unwrap();
    let quote_reserve = u64_le(&p.data, virtual_pool::QUOTE_RESERVE);
    assert!(quote_reserve >= main.terms.migration_quote_threshold, "the curve is full");
    let progress_full = p.data[virtual_pool::MIGRATION_PROGRESS];

    // A buy on the full curve before its pool exists is refused by DBC (the signer's `graduating`).
    let h4 = key("hat 4");
    w.role(h4.pubkey(), "hat 4 (coin A, refused while graduating)");
    let graduating_refusal = {
        let mut copy = w.h.svm.clone();
        let relayer = w.relayer();
        let operator = w.operator();
        let money = router_buy_money(LAMPORTS_PER_SOL, network_fee(3), coin_account_rent(&w, &mint).0, w.wsol_rent);
        let r = reference(9_999);
        let mut ixs = buy_steps(&relayer.pubkey(), &operator.pubkey(), &h4.pubkey(), &mint, &money, r, buy_swap(&venue, &h4.pubkey(), &mint, LAMPORTS_PER_SOL, 0));
        ixs.push(ix_vault_sweep(&h4.pubkey(), Some(relayer.pubkey()), money.sweep_relayer_fee, r));
        let sent = send_v1(&mut copy, &relayer, &ixs, &[&operator, &h4], budget());
        assert!(!sent.ok(), "a buy on a full curve must fail");
        sent.logs().iter().filter(|l| l.contains("Error") || l.contains("failed")).cloned().collect::<Vec<_>>()
    };

    // The migration into DAMM v2: sent by the relayer key (the graduate command), position keys made for it.
    let relayer = w.relayer();
    let venue_dbc = dbc_venue(&w, &pool);
    let nft1 = key("position nft 1");
    let nft2 = key("position nft 2");
    let damm = damm_pool(&addr(DAMM_V2_MIGRATION_CONFIG), &mint, &wsol_mint());
    w.role(damm, "DAMM v2 pool (graduated)");
    w.role(nft1.pubkey(), "position NFT mint 1 (made for the migration)");
    w.role(nft2.pubkey(), "position NFT mint 2 (made for the migration)");
    let ix = ix_dbc_migration_damm_v2(&pool, &config, &mint, &venue_dbc.base_vault, &venue_dbc.quote_vault, &relayer.pubkey(), &nft1.pubkey(), &nft2.pubkey());
    let sent = send_v1(&mut w.h.svm, &relayer, &[ix], &[&nft1, &nft2], budget());
    let migrated = sent.ok();
    let migration_logs = sent.logs().iter().rev().take(8).rev().cloned().collect::<Vec<_>>();
    w.record("migration of the full curve into its DAMM v2 pool", "graduate", &sent, json!({ "note": "sent by the graduate command (relayer key); moves no user's money and holds nothing" }));
    assert!(migrated, "migration: {migration_logs:#?}");
    let p = w.h.svm.get_account(&pool).unwrap();
    let is_migrated = p.data[virtual_pool::IS_MIGRATED];
    let progress_migrated = p.data[virtual_pool::MIGRATION_PROGRESS];
    assert_eq!(is_migrated, 1, "VirtualPool.is_migrated offset reads 1 after the migration");

    let dv = damm_venue(&w, &damm);
    assert_eq!((dv.token_a_mint, dv.token_b_mint), (mint, wsol_mint()), "token A is the coin, token B wrapped SOL");
    assert_eq!(dv.token_a_vault, damm_token_vault(&mint, &damm));
    assert_eq!(dv.token_b_vault, damm_token_vault(&wsol_mint(), &damm));
    w.role(dv.token_a_vault, "DAMM v2 token A vault");
    w.role(dv.token_b_vault, "DAMM v2 token B vault");
    let damm_venue_v = Venue::Damm(dv.clone());
    let h3 = key("hat 3");
    w.role(h3.pubkey(), "hat 3 (coin A, graduated)");
    let (got3, _) = router_buy(&mut w, "router_buy on the graduated DAMM v2 pool", &h3, &mint, &damm_venue_v, LAMPORTS_PER_SOL);
    assert!(got3 > 0);
    let h2_coins = token_balance(&w.h.svm, &ata(&h2.pubkey(), &mint, &token_2022_id()));
    router_sell(&mut w, "router_sell on the graduated DAMM v2 pool, partial", &h2, &mint, &damm_venue_v, h2_coins / 4, false);
    router_sell(&mut w, "router_sell on the graduated DAMM v2 pool, full with the coin account closed", &h3, &mint, &damm_venue_v, got3, true);

    // The vault's books: every lamport it moved in these transactions is a Paid or a Swept event.
    w.h.check_vault();

    // pinned.json
    let cfg = w.h.svm.get_account(&config).unwrap();
    let cd = &cfg.data;
    let dp = w.h.svm.get_account(&damm).unwrap();
    let wsol_len = TOKEN_ACCOUNT_SIZE;
    let (coin_rent, coin_len) = coin_account_rent(&w, &mint);
    let mint_len = w.h.svm.get_account(&mint).unwrap().data.len();
    let base_vault_len = w.h.svm.get_account(&venue_dbc.base_vault).unwrap().data.len();
    let quote_vault_len = w.h.svm.get_account(&venue_dbc.quote_vault).unwrap().data.len();
    let create_evidence = &w.evidence.iter().find(|(n, _)| n == "hybrid_create with a first buy").unwrap().1;
    let pinned = json!({
        "label": "local prototype (real components): read from accounts the dumped mainnet programs wrote in LiteSVM",
        "virtualPool": { "size": virtual_pool::SIZE, "discriminatorHex": hex(&virtual_pool::DISCRIMINATOR), "offsets": { "config": virtual_pool::CONFIG, "creator": virtual_pool::CREATOR, "base_mint": virtual_pool::BASE_MINT, "base_vault": virtual_pool::BASE_VAULT, "quote_vault": virtual_pool::QUOTE_VAULT, "base_reserve": virtual_pool::BASE_RESERVE, "quote_reserve": virtual_pool::QUOTE_RESERVE, "sqrt_price": virtual_pool::SQRT_PRICE, "activation_point": virtual_pool::ACTIVATION_POINT, "is_migrated": virtual_pool::IS_MIGRATED, "migration_progress": virtual_pool::MIGRATION_PROGRESS },
            "observed": { "migrationProgressWhenFull": progress_full, "migrationProgressAfterMigration": progress_migrated, "isMigratedAfterMigration": is_migrated, "quoteReserveWhenFull": quote_reserve },
            "checkedBy": "each address offset equals the account the creation passed; quote_reserve against EvtSwap2.quote_reserve_amount; is_migrated read 1 after the migration" },
        "poolConfig": {
            "size": pool_config::SIZE, "discriminatorHex": hex(&pool_config::DISCRIMINATOR),
            "offsetsAndValues": {
                "quote_mint": [pool_config::QUOTE_MINT, address_at(cd, pool_config::QUOTE_MINT).to_string()],
                "fee_claimer": [pool_config::FEE_CLAIMER, address_at(cd, pool_config::FEE_CLAIMER).to_string()],
                "leftover_receiver": [pool_config::LEFTOVER_RECEIVER, address_at(cd, pool_config::LEFTOVER_RECEIVER).to_string()],
                "pool_fees.base_fee.cliff_fee_numerator": [pool_config::POOL_FEES, u64_le(cd, pool_config::POOL_FEES)],
                "collect_fee_mode": [pool_config::COLLECT_FEE_MODE, cd[pool_config::COLLECT_FEE_MODE]],
                "migration_option": [pool_config::MIGRATION_OPTION, cd[pool_config::MIGRATION_OPTION]],
                "activation_type": [pool_config::ACTIVATION_TYPE, cd[pool_config::ACTIVATION_TYPE]],
                "token_decimal": [pool_config::TOKEN_DECIMAL, cd[pool_config::TOKEN_DECIMAL]],
                "version": [pool_config::VERSION, cd[pool_config::VERSION]],
                "token_type": [pool_config::TOKEN_TYPE, cd[pool_config::TOKEN_TYPE]],
                "quote_token_flag": [pool_config::QUOTE_TOKEN_FLAG, cd[pool_config::QUOTE_TOKEN_FLAG]],
                "partner_permanent_locked_liquidity_percentage": [pool_config::PARTNER_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE, cd[pool_config::PARTNER_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE]],
                "partner_liquidity_percentage": [pool_config::PARTNER_LIQUIDITY_PERCENTAGE, cd[pool_config::PARTNER_LIQUIDITY_PERCENTAGE]],
                "creator_permanent_locked_liquidity_percentage": [pool_config::CREATOR_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE, cd[pool_config::CREATOR_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE]],
                "creator_liquidity_percentage": [pool_config::CREATOR_LIQUIDITY_PERCENTAGE, cd[pool_config::CREATOR_LIQUIDITY_PERCENTAGE]],
                "migration_fee_option": [pool_config::MIGRATION_FEE_OPTION, cd[pool_config::MIGRATION_FEE_OPTION]],
                "fixed_token_supply_flag": [pool_config::FIXED_TOKEN_SUPPLY_FLAG, cd[pool_config::FIXED_TOKEN_SUPPLY_FLAG]],
                "creator_trading_fee_percentage": [pool_config::CREATOR_TRADING_FEE_PERCENTAGE, cd[pool_config::CREATOR_TRADING_FEE_PERCENTAGE]],
                "token_update_authority": [pool_config::TOKEN_UPDATE_AUTHORITY, cd[pool_config::TOKEN_UPDATE_AUTHORITY]],
                "migration_fee_percentage": [pool_config::MIGRATION_FEE_PERCENTAGE, cd[pool_config::MIGRATION_FEE_PERCENTAGE]],
                "creator_migration_fee_percentage": [pool_config::CREATOR_MIGRATION_FEE_PERCENTAGE, cd[pool_config::CREATOR_MIGRATION_FEE_PERCENTAGE]],
                "swap_base_amount": [pool_config::SWAP_BASE_AMOUNT, u64_le(cd, pool_config::SWAP_BASE_AMOUNT)],
                "migration_quote_threshold": [pool_config::MIGRATION_QUOTE_THRESHOLD, u64_le(cd, pool_config::MIGRATION_QUOTE_THRESHOLD)],
                "migration_base_threshold": [pool_config::MIGRATION_BASE_THRESHOLD, u64_le(cd, pool_config::MIGRATION_BASE_THRESHOLD)],
                "migration_sqrt_price": [pool_config::MIGRATION_SQRT_PRICE, u128_le(cd, pool_config::MIGRATION_SQRT_PRICE).to_string()],
                "pre_migration_token_supply": [pool_config::PRE_MIGRATION_TOKEN_SUPPLY, u64_le(cd, pool_config::PRE_MIGRATION_TOKEN_SUPPLY)],
                "post_migration_token_supply": [pool_config::POST_MIGRATION_TOKEN_SUPPLY, u64_le(cd, pool_config::POST_MIGRATION_TOKEN_SUPPLY)],
                "migrated_collect_fee_mode": [pool_config::MIGRATED_COLLECT_FEE_MODE, cd[pool_config::MIGRATED_COLLECT_FEE_MODE]],
                "migrated_dynamic_fee": [pool_config::MIGRATED_DYNAMIC_FEE, cd[pool_config::MIGRATED_DYNAMIC_FEE]],
                "migrated_pool_fee_bps": [pool_config::MIGRATED_POOL_FEE_BPS, u16::from_le_bytes([cd[pool_config::MIGRATED_POOL_FEE_BPS], cd[pool_config::MIGRATED_POOL_FEE_BPS + 1]])],
                "enable_first_swap_with_min_fee": [pool_config::ENABLE_FIRST_SWAP_WITH_MIN_FEE, cd[pool_config::ENABLE_FIRST_SWAP_WITH_MIN_FEE]],
                "pool_creation_fee": [pool_config::POOL_CREATION_FEE, u64_le(cd, pool_config::POOL_CREATION_FEE)],
                "sqrt_start_price": [pool_config::SQRT_START_PRICE, u128_le(cd, pool_config::SQRT_START_PRICE).to_string()],
                "curve[0].sqrt_price": [pool_config::CURVE, u128_le(cd, pool_config::CURVE).to_string()],
                "curve[0].liquidity": [pool_config::CURVE + 16, u128_le(cd, pool_config::CURVE + 16).to_string()],
            },
            "checkedBy": "each value is asserted equal to what create_config was given (the_config_the_program_stores_is_the_one_built)",
        },
        "curves": [config_summary("main", &main), config_summary("rehearsal", &rehearsal)],
        "dammV2PoolDerivation": {
            "rule": "PDA of the DAMM v2 program, seeds [\"pool\", DAMM v2 config, the larger of (coin mint, wrapped SOL), the smaller], the mints compared as 32-byte big-endian strings; the DAMM v2 config is METEORA_DAMM_V2_MIGRATION_CONFIG for migration fee option 6",
            "workedExample": { "dammConfig": DAMM_V2_MIGRATION_CONFIG, "coinMint": mint.to_string(), "wrappedSol": WRAPPED_SOL_MINT, "larger": if mint.as_ref() > wsol_mint().as_ref() { mint.to_string() } else { WRAPPED_SOL_MINT.to_string() }, "pool": damm.to_string(), "tokenAVault": dv.token_a_vault.to_string(), "tokenBVault": dv.token_b_vault.to_string(), "existsAfterMigration": true, "owner": dp.owner.to_string(), "size": dp.data.len() },
            "tokenVaults": "PDA of the DAMM v2 program, seeds [\"token_vault\", mint, pool]; token A is the coin, token B wrapped SOL",
            "poolOffsets": { "token_a_mint": damm_pool_layout::TOKEN_A_MINT, "token_b_mint": damm_pool_layout::TOKEN_B_MINT, "token_a_vault": damm_pool_layout::TOKEN_A_VAULT, "token_b_vault": damm_pool_layout::TOKEN_B_VAULT, "liquidity": damm_pool_layout::LIQUIDITY, "sqrt_price": damm_pool_layout::SQRT_PRICE },
        },
        "accountSizesAndRents": {
            "wrappedSolAccount": { "bytes": wsol_len, "rent": w.wsol_rent },
            "coinAccount (Token-2022 associated account for a coin of this config)": { "bytes": coin_len, "rent": coin_rent },
            "mint (Token-2022, with its metadata)": { "bytes": mint_len, "rent": w.h.rent(mint_len) },
            "virtualPool": { "bytes": virtual_pool::SIZE, "rent": w.h.rent(virtual_pool::SIZE) },
            "dbcBaseVault": { "bytes": base_vault_len, "rent": w.h.rent(base_vault_len) },
            "dbcQuoteVault": { "bytes": quote_vault_len, "rent": w.h.rent(quote_vault_len) },
            "creationLamports (what the hat pays to create a coin)": create_evidence["details"]["money"]["creationLamports"],
        },
        "HYBRID_CREATE_TRANSACTIONS": {
            "answer": 1,
            "statement": "hybrid_create with a first buy fits one version-1 transaction with four signers (relayer, operator, hat, mint) and no lookup table",
            "sizeBytes": create_evidence["sizeBytes"],
            "computeUnits": create_evidence["computeUnits"],
            "signers": create_evidence["signers"].as_array().unwrap().len(),
            "legacyLimit": 1232,
            "v1Limit": 4096,
        },
        "graduatingRefusal": graduating_refusal,
    });
    w.write_evidence(pinned);
}

fn config_summary(label: &str, c: &BuiltConfig) -> Value {
    let (_, liquidity) = c.terms.curve[0];
    json!({
        "label": label,
        "startMarketCapLamports": START_MCAP,
        "graduationMarketCapLamports": if label == "main" { GRADUATION_MCAP } else { REHEARSAL_GRADUATION_MCAP },
        "sqrtStartPrice": c.terms.sqrt_start_price.to_string(),
        "sqrtGraduationPrice": c.terms.curve[0].0.to_string(),
        "marketCapAtStartLamports": market_cap_from_sqrt_price(c.terms.sqrt_start_price, SUPPLY).to_string(),
        "marketCapAtGraduationLamports": market_cap_from_sqrt_price(c.terms.curve[0].0, SUPPLY).to_string(),
        "liquidity": liquidity.to_string(),
        "raiseLamports (migration_quote_threshold)": c.terms.migration_quote_threshold,
        "swapBaseAmount": c.swap_base_amount,
        "migrationBaseThreshold": c.migration_base_threshold,
        "dustBaseUnits": c.dust,
        "programSimulations": c.attempts,
        "refusalAboveTheLargestLiquidity": c.boundary_error,
        "method": "single segment from the start to the graduation square-root price; liquidity: doubling from 2^64, then bisection, each candidate a create_config simulated on the dumped DBC program; the largest accepted",
    })
}

/// Every field of the stored PoolConfig equals what create_config was given (HATDEX_DBC_CONFIG_TERMS).
fn the_config_the_program_stores_is_the_one_built(d: &[u8], t: &ConfigTerms, partner: &Address) {
    use pool_config::*;
    assert_eq!(address_at(d, QUOTE_MINT), wsol_mint(), "quote_mint");
    assert_eq!(address_at(d, FEE_CLAIMER), *partner, "fee_claimer");
    assert_eq!(address_at(d, LEFTOVER_RECEIVER), *partner, "leftover_receiver");
    assert_eq!(u64_le(d, POOL_FEES), t.trade_fee_numerator, "cliff_fee_numerator: a flat 1%");
    let bytes = [COLLECT_FEE_MODE, MIGRATION_OPTION, ACTIVATION_TYPE, TOKEN_DECIMAL, TOKEN_TYPE, QUOTE_TOKEN_FLAG, PARTNER_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE, PARTNER_LIQUIDITY_PERCENTAGE, CREATOR_PERMANENT_LOCKED_LIQUIDITY_PERCENTAGE, CREATOR_LIQUIDITY_PERCENTAGE, MIGRATION_FEE_OPTION, FIXED_TOKEN_SUPPLY_FLAG, CREATOR_TRADING_FEE_PERCENTAGE, TOKEN_UPDATE_AUTHORITY, MIGRATION_FEE_PERCENTAGE, CREATOR_MIGRATION_FEE_PERCENTAGE, MIGRATED_COLLECT_FEE_MODE, MIGRATED_DYNAMIC_FEE, ENABLE_FIRST_SWAP_WITH_MIN_FEE].map(|o| d[o]);
    assert_eq!(bytes, [0, 1, 1, 6, 1, 0, 100, 0, 0, 0, 6, 1, 0, 1, 0, 0, 0, 0, 1], "the one-byte terms");
    assert_eq!(u16::from_le_bytes([d[MIGRATED_POOL_FEE_BPS], d[MIGRATED_POOL_FEE_BPS + 1]]), t.migrated_pool_fee_bps, "migrated_pool_fee_bps");
    assert_eq!(u64_le(d, MIGRATION_QUOTE_THRESHOLD), t.migration_quote_threshold, "migration_quote_threshold");
    assert_eq!(u64_le(d, PRE_MIGRATION_TOKEN_SUPPLY), t.total_supply, "pre_migration_token_supply");
    assert_eq!(u64_le(d, POST_MIGRATION_TOKEN_SUPPLY), t.total_supply, "post_migration_token_supply");
    assert_eq!(u64_le(d, POOL_CREATION_FEE), 0, "pool_creation_fee");
    assert_eq!(u128_le(d, SQRT_START_PRICE), t.sqrt_start_price, "sqrt_start_price");
    assert_eq!((u128_le(d, CURVE), u128_le(d, CURVE + 16)), t.curve[0], "curve[0]");
    assert_eq!((u128_le(d, CURVE + 32), u128_le(d, CURVE + 48)), (0, 0), "curve[1] empty");
}

// ------------------------------------------------------------------ the constants of meteora.ts

/// The program ids, pool authorities and discriminators this proof uses are the ones
/// packages/contracts/src/meteora.ts freezes, and each address constant re-derives.
#[test]
fn meteora_constants_equal_the_contract_and_re_derive() {
    let path = format!("{}/../../packages/contracts/src/meteora.ts", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).expect("meteora.ts");
    for (name, value) in [
        ("METEORA_DBC_PROGRAM_ID", DBC_PROGRAM_ID),
        ("METEORA_DAMM_V2_PROGRAM_ID", DAMM_V2_PROGRAM_ID),
        ("METEORA_DBC_POOL_AUTHORITY", DBC_POOL_AUTHORITY),
        ("METEORA_DAMM_V2_POOL_AUTHORITY", DAMM_V2_POOL_AUTHORITY),
        ("METEORA_DAMM_V2_MIGRATION_CONFIG", DAMM_V2_MIGRATION_CONFIG),
        ("TOKEN_PROGRAM_ID", TOKEN_PROGRAM_ID),
        ("ASSOCIATED_TOKEN_PROGRAM_ID", ATA_PROGRAM_ID),
        ("WRAPPED_SOL_MINT", WRAPPED_SOL_MINT),
    ] {
        assert!(text.contains(&format!("export const {name}: Address = '{value}';")), "meteora.ts {name} = {value}");
    }
    for (name, bytes) in [("swap2", SWAP2), ("initializeVirtualPoolWithToken2022", INITIALIZE_VIRTUAL_POOL_WITH_TOKEN2022), ("createConfig", CREATE_CONFIG), ("migrationDammV2", MIGRATION_DAMM_V2), ("evtSwap2", EVT_SWAP2), ("evtInitializePool", EVT_INITIALIZE_POOL), ("evtCurveComplete", EVT_CURVE_COMPLETE)] {
        assert!(text.contains(&format!("{name}: hexDecode('{}')", hex(&bytes))), "meteora.ts {name} = {}", hex(&bytes));
    }
    // Anchor's discriminators for these names.
    assert_eq!(SWAP2, ix_discriminator("swap2"));
    assert_eq!(INITIALIZE_VIRTUAL_POOL_WITH_TOKEN2022, ix_discriminator("initialize_virtual_pool_with_token2022"));
    assert_eq!(CREATE_CONFIG, ix_discriminator("create_config"));
    assert_eq!(MIGRATION_DAMM_V2, ix_discriminator("migration_damm_v2"));
    assert_eq!(EVT_SWAP2, event_discriminator("EvtSwap2"));
    assert_eq!(EVT_INITIALIZE_POOL, event_discriminator("EvtInitializePool"));
    assert_eq!(EVT_CURVE_COMPLETE, event_discriminator("EvtCurveComplete"));
    assert_eq!(virtual_pool::DISCRIMINATOR, account_discriminator("VirtualPool"));
    assert_eq!(pool_config::DISCRIMINATOR, account_discriminator("PoolConfig"));
    assert_eq!(pool_authority_of(&dbc_id()), addr(DBC_POOL_AUTHORITY), "DBC pool authority re-derives");
    assert_eq!(pool_authority_of(&damm_id()), addr(DAMM_V2_POOL_AUTHORITY), "DAMM v2 pool authority re-derives");
    // The vault's two new byte values (vault.ts).
    assert_eq!(hex(&ix_discriminator("sweep")), "2817eaaf0e3d9ab1");
    assert_eq!(hex(&event_discriminator("Swept")), "fe8a09c6c03da587");
}

// ------------------------------------------------------------------ what the frozen shape cannot carry

/// ROUTER_SHAPES starts every router transaction with ComputeBudget instructions, while the
/// relayed format is version 1 (C-10), whose message config carries the budgets. This sends one
/// router buy three ways on the same chain state and records what the runtime does with each.
#[test]
fn compute_budget_instructions_in_a_version_1_router_transaction() {
    let mut w = World::new();
    let main = w.build_config("main", START_MCAP, GRADUATION_MCAP);
    let creator = key("hat creator A");
    w.role(creator.pubkey(), "hat (creator, coin A)");
    let (mint, pool) = hybrid_create(&mut w, "setup", &main.address, &creator, &key("mint A"), None);
    let venue = Venue::Dbc(dbc_venue(&w, &pool));
    let hat = key("hat budget");
    let relayer = w.relayer();
    let operator = w.operator();
    let money = router_buy_money(LAMPORTS_PER_SOL, network_fee(3), coin_account_rent(&w, &mint).0, w.wsol_rent);
    let r = reference(77);
    let mut ixs = buy_steps(&relayer.pubkey(), &operator.pubkey(), &hat.pubkey(), &mint, &money, r, buy_swap(&venue, &hat.pubkey(), &mint, LAMPORTS_PER_SOL, 0));
    ixs.push(ix_vault_sweep(&hat.pubkey(), Some(relayer.pubkey()), money.sweep_relayer_fee, r));
    let mut with_instructions = vec![ix_set_compute_unit_limit(CU_LIMIT), ix_set_compute_unit_price(1_000), ix_set_loaded_accounts_data_size_limit(LOADED_LIMIT)];
    with_instructions.extend(ixs.clone());

    let mut a = w.h.svm.clone();
    let config_only = send_v1(&mut a, &relayer, &ixs, &[&operator, &hat], budget());
    assert!(config_only.ok(), "budgets in the v1 config: {:#?}", config_only.logs());
    let mut b = w.h.svm.clone();
    let both = send_v1(&mut b, &relayer, &with_instructions, &[&operator, &hat], budget());
    let mut c = w.h.svm.clone();
    let instructions_only = send_v1(&mut c, &relayer, &with_instructions, &[&operator, &hat], TransactionConfig::empty());
    let outcome = |s: &V1Sent| match &s.result {
        Ok(m) => format!("landed, {} compute units, fee {}", m.compute_units_consumed, m.fee),
        Err(f) => format!("refused: {:?}", f.err),
    };
    let report = json!({
        "label": "local prototype (real components): LiteSVM 0.18.2 runtime, solana-message 4.6.0 v1 messages",
        "budgetsInTheV1MessageConfigOnly": outcome(&config_only),
        "computeBudgetInstructionsAndConfig": outcome(&both),
        "computeBudgetInstructionsOnly": outcome(&instructions_only),
    });
    println!("COMPUTE_BUDGET_IN_V1 {report}");
    let dir = format!("{}/../../docs/evidence/programs/router", env!("CARGO_MANIFEST_DIR"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(format!("{dir}/compute-budget-in-v1.json"), format!("{}\n", serde_json::to_string_pretty(&report).unwrap())).unwrap();
}

// ------------------------------------------------------------------ negative proofs

/// The sweep is what returns the hat's lamports: the same buy without it lands on chain and
/// leaves the wrapped-SOL rent on the hat, lent by the relayer. So the signer's rule that the
/// sweep is last, and the simulation's "hat ends with zero", are needed; the programs do not
/// enforce it.
#[test]
fn a_router_buy_without_its_sweep_leaves_lamports_on_the_hat() {
    let mut w = World::new();
    let main = w.build_config("main", START_MCAP, GRADUATION_MCAP);
    let creator = key("hat creator A");
    w.role(creator.pubkey(), "hat (creator, coin A)");
    let (mint, pool) = hybrid_create(&mut w, "setup", &main.address, &creator, &key("mint A"), None);
    let venue = Venue::Dbc(dbc_venue(&w, &pool));
    let hat = key("hat no sweep");
    let relayer = w.relayer();
    let operator = w.operator();
    let money = router_buy_money(LAMPORTS_PER_SOL, network_fee(3), coin_account_rent(&w, &mint).0, w.wsol_rent);
    let ixs = buy_steps(&relayer.pubkey(), &operator.pubkey(), &hat.pubkey(), &mint, &money, reference(5), buy_swap(&venue, &hat.pubkey(), &mint, LAMPORTS_PER_SOL, 0));
    let relayer_before = w.h.lamports(&relayer.pubkey());
    let sent = send_v1(&mut w.h.svm, &relayer, &ixs, &[&operator, &hat], budget());
    assert!(sent.ok(), "the programs accept a buy with no sweep: {:#?}", sent.logs());
    let kept = w.h.lamports(&hat.pubkey());
    assert_eq!(kept, w.wsol_rent, "the hat keeps the wrapped-SOL rent");
    let sim = RouterSimulation { vault_delta: 0, hat_lamports_before: 0, hat_lamports_after: kept, relayer_delta: w.h.lamports(&relayer.pubkey()) as i128 - relayer_before as i128, operator_delta: 0, coin_delta: 1, swept: 0 };
    let problems = router_simulation_problems("router_buy", &sim, money.hold, Some(0), None);
    assert!(problems.contains(&"hat_keeps_lamports") && problems.contains(&"relayer_loses"), "the simulation rule catches it: {problems:?}");
}

/// A pool under a config that is not HatDex's: the same router buy, the vault paying, executes on
/// chain. Neither the vault nor DBC knows which config is HatDex's, so the signer's
/// venue_is_hatdex_hybrid rule is what stops it.
#[test]
fn a_router_swap_on_a_pool_under_another_config_executes_so_the_signers_venue_rule_is_what_stops_it() {
    let mut w = World::new();
    // Another partner's config, built the same way, and a pool under it created by an ordinary wallet.
    let other_partner = key("other partner");
    w.h.set_lamports(&other_partner.pubkey(), 10 * LAMPORTS_PER_SOL);
    let ours = std::mem::replace(&mut w.partner, other_partner.insecure_clone());
    let theirs = w.build_config("another partner", START_MCAP, GRADUATION_MCAP);
    w.partner = ours;
    let stranger = key("stranger creator");
    w.h.set_lamports(&stranger.pubkey(), LAMPORTS_PER_SOL);
    let mint = key("stranger mint");
    let relayer = w.relayer();
    let init = ix_dbc_initialize_pool(&theirs.address, &stranger.pubkey(), &mint.pubkey(), &stranger.pubkey(), "Not Ours", "NO", "https://example.invalid/x.json");
    assert!(send_v1(&mut w.h.svm, &relayer, &[init], &[&stranger, &mint], budget()).ok());
    let pool = dbc_pool(&theirs.address, &mint.pubkey(), &wsol_mint());
    let venue = dbc_venue(&w, &pool);
    assert_ne!(venue.config, key("config main").pubkey());
    let hat = key("hat foreign venue");
    w.role(hat.pubkey(), "hat (foreign venue)");
    let (got, _) = router_buy(&mut w, "router_buy on a pool under another config", &hat, &mint.pubkey(), &Venue::Dbc(venue), LAMPORTS_PER_SOL);
    assert!(got > 0, "the swap executed: only the signer's venue rule refuses it");
}
