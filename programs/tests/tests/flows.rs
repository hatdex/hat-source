//! Both programs together: the design's transaction sequences (design.md section 7) to the
//! lamport, the exchange's guarantees against the vault operator, and compute and
//! loaded-account budgets per instruction and per sequence.

use hatdex_program_tests::*;
use solana_account::Account;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::BTreeMap;

/// Limits for measuring and for the sequences: generous, so a measurement is never capped.
const CU_LIMIT: u32 = 400_000;
const LOADED_LIMIT: u32 = 64 * 1024 * 1024;
const FEE2: u64 = 2 * LAMPORTS_PER_SIGNATURE;
const FEE3: u64 = 3 * LAMPORTS_PER_SIGNATURE;

struct User {
    wallet: Keypair,
    /// The HatDex account key: named by deposits, never on chain again.
    account: Address,
    /// The user's hat for the coin.
    hat: Keypair,
}

impl User {
    fn new(h: &mut Harness) -> Self {
        let user = User { wallet: Keypair::new(), account: Address::new_unique(), hat: Keypair::new() };
        h.set_lamports(&user.wallet.pubkey(), 50 * LAMPORTS_PER_SOL);
        user
    }
}

/// What the test watches across the sequences: the parties, the ledger's view of each balance,
/// and every network fee paid.
struct World {
    wallets: Vec<Address>,
    hats: Vec<Address>,
    books: BTreeMap<Address, i128>,
    fees_paid: u128,
    sequences: Vec<String>,
}

impl World {
    /// No transaction holds a wallet and a hat together.
    fn check_separation(&self, label: &str, sent: &Sent) {
        let wallet = sent.account_keys.iter().any(|k| self.wallets.contains(k));
        let hat = sent.account_keys.iter().any(|k| self.hats.contains(k));
        assert!(!(wallet && hat), "{label}: a wallet and a hat in one transaction: {:?}", sent.account_keys);
    }
}

/// The checks every relayed sequence shares: the hat ends with the lamports it started with
/// (when one is named), the relayer's balance moves by exactly `relayer_change`, the vault's
/// change equals the sum of its events, each vault event's figure equals the account, and no
/// wallet sits beside a hat.
#[allow(clippy::too_many_arguments)]
fn relayed(h: &mut Harness, w: &mut World, label: &str, ixs: &[Instruction], signers: &[&Keypair], hat: Option<&Address>, relayer_change: i128) -> Sent {
    let relayer = h.relayer.pubkey();
    let hat_before = hat.map(|k| h.lamports(k));
    let relayer_before = h.lamports(&relayer);
    let vault_before = h.lamports(&vault_pda());
    let sent = h.relay_v1(ixs, signers, CU_LIMIT, LOADED_LIMIT).unwrap_or_else(|e| panic!("{label}: {:?} {:#?}", e.err, e.meta.logs));
    w.fees_paid += sent.meta.fee as u128;
    if let (Some(k), Some(before)) = (hat, hat_before) {
        assert_eq!(h.lamports(k), before, "{label}: the hat ends with the lamports it started with");
    }
    assert_eq!(h.lamports(&relayer) as i128 - relayer_before as i128, relayer_change, "{label}: the relayer's balance");
    let vault_change = h.lamports(&vault_pda()) as i128 - vault_before as i128;
    assert_eq!(vault_change, sent.vault_delta_by_events(), "{label}: the vault's change equals the sum of its events");
    for event in &sent.vault_events {
        if let Some(after) = event.vault_lamports_after() {
            assert_eq!(after, h.vault_lamports(), "{label}: the event's vault figure equals the account");
        }
    }
    w.check_separation(label, &sent);
    w.sequences.push(label.to_string());
    sent
}

/// The `fund_holder` payment of a BUY or CREATE pays the trading hat, under the request's reference.
fn assert_funds_the_hat(sent: &Sent, hat: &Address, amount: u64, reference: [u8; 16], label: &str) {
    assert!(
        matches!(&sent.vault_events[..], [VaultEvent::Paid { kind: 0, recipient, amount: a, relayer_fee: 0, reference: r, .. }] if recipient == hat && *a == amount && *r == reference),
        "{label}: {:?}",
        sent.vault_events
    );
}

/// The ledger's sale_proceeds row: QuoteWithdrawn to the vault, amount plus returned rent.
fn proceeds_to_vault(sent: &Sent) -> i128 {
    sent.events
        .iter()
        .map(|e| match e {
            Event::QuoteWithdrawn { destination, amount, rent_returned, .. } if *destination == vault_pda() => (*amount + *rent_returned) as i128,
            _ => 0,
        })
        .sum()
}

fn quote_buy(h: &Harness, mint: &Address, quote_in: u64) -> u64 {
    let m = h.market(mint);
    let fee = (quote_in as u128 * m.trade_fee_bps as u128).div_ceil(10_000) as u64;
    let net = quote_in - fee;
    ((m.base_reserve as u128 * net as u128) / ((m.virtual_quote + m.quote_reserve) as u128 + net as u128)) as u64
}

fn quote_sell(h: &Harness, mint: &Address, base_in: u64) -> u64 {
    let m = h.market(mint);
    let gross = ((m.virtual_quote + m.quote_reserve) as u128 * base_in as u128 / (m.base_reserve as u128 + base_in as u128)) as u64;
    gross - (gross as u128 * m.trade_fee_bps as u128).div_ceil(10_000) as u64
}

#[test]
fn the_design_sequences_on_both_programs_balance_to_the_lamport() {
    let mut h = Harness::new();
    let relayer = h.relayer.pubkey();
    let op = h.operator.insecure_clone();
    let vault = vault_pda();
    let rent_position = h.rent(POSITION_SIZE);
    let alice = User::new(&mut h);
    let bob = User::new(&mut h);
    let stranger = Keypair::new();
    h.set_lamports(&stranger.pubkey(), LAMPORTS_PER_SOL);
    let args = CoinArgs { relayer_fee: FEE3, ..coin_args("sequences") };
    let mint = mint_pda(&args.coin_id);
    let alice_destination = Address::new_unique();
    let mut w = World {
        wallets: vec![alice.wallet.pubkey(), bob.wallet.pubkey()],
        hats: vec![alice.hat.pubkey(), bob.hat.pubkey()],
        books: BTreeMap::new(),
        fees_paid: 0,
        sequences: vec![],
    };
    // Every address the sequences can touch, for the count of every lamport.
    let everyone: Vec<Address> = vec![
        alice.wallet.pubkey(),
        bob.wallet.pubkey(),
        alice.hat.pubkey(),
        bob.hat.pubkey(),
        relayer,
        op.pubkey(),
        vault,
        reserves_pda(),
        h.fee_recipient,
        config_pda(),
        mint,
        market_pda(&mint),
        base_vault_pda(&mint),
        position_pda(&mint, &alice.hat.pubkey()),
        position_pda(&mint, &bob.hat.pubkey()),
        alice_destination,
        stranger.pubkey(),
    ];
    let total_before: u128 = everyone.iter().map(|k| h.lamports(k) as u128).sum();

    // DEP: each wallet deposits, naming its account key; the wallet pays its own fee.
    for (user, amount) in [(&alice, 3 * LAMPORTS_PER_SOL), (&bob, 4 * LAMPORTS_PER_SOL)] {
        let vault_before = h.lamports(&vault);
        let sent = h.deposit(&user.wallet, &user.account, amount).expect("DEP");
        w.fees_paid += sent.meta.fee as u128;
        assert_eq!(sent.meta.fee, LAMPORTS_PER_SIGNATURE, "DEP: one signature, the wallet's");
        assert!(matches!(&sent.vault_events[..], [VaultEvent::Deposited { account, amount: a, .. }] if *account == user.account && *a == amount));
        assert_eq!(h.lamports(&vault) - vault_before, amount);
        assert_eq!(sent.vault_delta_by_events(), amount as i128);
        w.check_separation("DEP", &sent);
        *w.books.entry(user.account).or_default() += amount as i128;
        w.sequences.push("DEP".into());
    }

    // CREATE with a first buy: the vault pays the creator hat every rent, the relayer fee and the buy.
    let first_buy = 200_000_000;
    let pay_create = h.create_cost(&args) + FEE3 + first_buy + rent_position;
    let r = reference(1);
    let sent = relayed(
        &mut h,
        &mut w,
        "CREATE",
        &[
            ix_vault_pay(&op.pubkey(), None, &alice.hat.pubkey(), pay_kind::FUND_HOLDER, pay_create, 0, r),
            ix_create_coin(&alice.hat.pubkey(), Some(relayer), &args),
            ix_buy(&alice.hat.pubkey(), None, &mint, first_buy, 0, 0),
        ],
        &[&op, &alice.hat],
        Some(&alice.hat.pubkey()),
        0,
    );
    assert_funds_the_hat(&sent, &alice.hat.pubkey(), pay_create, r, "CREATE");
    *w.books.entry(alice.account).or_default() -= pay_create as i128;
    assert_eq!(h.market(&mint).creator_hat, alice.hat.pubkey());
    assert!(h.position(&mint, &alice.hat.pubkey()).unwrap().base_amount > 0, "the creator bought first");
    h.check_invariants(&mint);

    // BUY, first and repeat: the vault pays the hat exactly what the buy spends.
    for (label, quote_in) in [("BUY (first)", 500_000_000u64), ("BUY (repeat)", 250_000_000)] {
        let pay = h.buy_cost(&mint, &bob.hat.pubkey(), quote_in, FEE3);
        let expected = quote_buy(&h, &mint, quote_in);
        let r = reference(quote_in);
        let sent = relayed(
            &mut h,
            &mut w,
            label,
            &[
                ix_vault_pay(&op.pubkey(), None, &bob.hat.pubkey(), pay_kind::FUND_HOLDER, pay, 0, r),
                ix_buy(&bob.hat.pubkey(), Some(relayer), &mint, quote_in, expected, FEE3),
            ],
            &[&op, &bob.hat],
            Some(&bob.hat.pubkey()),
            0,
        );
        assert_funds_the_hat(&sent, &bob.hat.pubkey(), pay, r, label);
        assert!(sent.events.iter().any(|e| matches!(e, Event::Trade(t) if t.base_amount == expected)), "{label}: filled at the quote");
        *w.books.entry(bob.account).or_default() -= pay as i128;
        h.check_invariants(&mint);
    }

    // SELL, partial then full: the sale and its proceeds to the vault in one transaction.
    let held = h.position(&mint, &bob.hat.pubkey()).unwrap().base_amount;
    for (label, base_in, closes) in [("SELL (partial)", held / 2, false), ("SELL (full, closing)", held - held / 2, true)] {
        let min = quote_sell(&h, &mint, base_in) - FEE2;
        let sent = relayed(
            &mut h,
            &mut w,
            label,
            &[ix_sell(&bob.hat.pubkey(), Some(relayer), &mint, base_in, min, FEE2), ix_withdraw_quote_all(&bob.hat.pubkey(), None, &mint, &vault, 0)],
            &[&bob.hat],
            Some(&bob.hat.pubkey()),
            0,
        );
        assert!(sent.vault_events.is_empty(), "{label}: no vault instruction runs");
        let proceeds = proceeds_to_vault(&sent);
        assert!(proceeds >= min as i128, "{label}: proceeds {proceeds}");
        assert_eq!(h.position(&mint, &bob.hat.pubkey()).is_none(), closes, "{label}: closed");
        if let Some(p) = h.position(&mint, &bob.hat.pubkey()) {
            assert_eq!(p.quote_credit, 0, "{label}: nothing left on the position");
        }
        *w.books.entry(bob.account).or_default() += proceeds;
        h.check_invariants(&mint);
    }
    let all = h.position(&mint, &alice.hat.pubkey()).unwrap().base_amount;
    let sent = relayed(
        &mut h,
        &mut w,
        "SELL (creator, full)",
        &[ix_sell(&alice.hat.pubkey(), Some(relayer), &mint, all, 0, FEE2), ix_withdraw_quote_all(&alice.hat.pubkey(), None, &mint, &vault, 0)],
        &[&alice.hat],
        Some(&alice.hat.pubkey()),
        0,
    );
    *w.books.entry(alice.account).or_default() += proceeds_to_vault(&sent);
    assert!(h.position(&mint, &alice.hat.pubkey()).is_none());

    // MOVE with withdraw_quote_all: credit left on a position by an interrupted sale.
    let quote_in = 300_000_000;
    let pay = h.buy_cost(&mint, &alice.hat.pubkey(), quote_in, FEE3);
    let r = reference(77);
    relayed(
        &mut h,
        &mut w,
        "BUY (re-entry)",
        &[ix_vault_pay(&op.pubkey(), None, &alice.hat.pubkey(), pay_kind::FUND_HOLDER, pay, 0, r), ix_buy(&alice.hat.pubkey(), Some(relayer), &mint, quote_in, 0, FEE3)],
        &[&op, &alice.hat],
        Some(&alice.hat.pubkey()),
        0,
    );
    *w.books.entry(alice.account).or_default() -= pay as i128;
    let part = h.position(&mint, &alice.hat.pubkey()).unwrap().base_amount / 3;
    relayed(&mut h, &mut w, "an interrupted sale (sell alone)", &[ix_sell(&alice.hat.pubkey(), Some(relayer), &mint, part, 0, FEE2)], &[&alice.hat], Some(&alice.hat.pubkey()), 0);
    let credit = h.position(&mint, &alice.hat.pubkey()).unwrap().quote_credit;
    assert!(credit > FEE2);
    let sent = relayed(
        &mut h,
        &mut w,
        "MOVE (withdraw_quote_all)",
        &[ix_withdraw_quote_all(&alice.hat.pubkey(), Some(relayer), &mint, &vault, FEE2)],
        &[&alice.hat],
        Some(&alice.hat.pubkey()),
        0,
    );
    assert_eq!(proceeds_to_vault(&sent), (credit - FEE2) as i128, "MOVE: the credit less the relayer's fee reached the vault");
    *w.books.entry(alice.account).or_default() += proceeds_to_vault(&sent);
    assert_eq!(h.position(&mint, &alice.hat.pubkey()).unwrap().quote_credit, 0);

    // MOVE with return_funds: lamports someone sent to a hat go back to the vault, and the hat repays
    // the relayer inside the instruction, as the exchange's instructions do (NOTES.md, request 1, settled).
    let stray = 10_000_000;
    let setup = h.send(&stranger, &[ix_system_transfer(&stranger.pubkey(), &bob.hat.pubkey(), stray)], &[]).unwrap();
    w.fees_paid += setup.meta.fee as u128;
    let sent = relayed(&mut h, &mut w, "MOVE (return_funds)", &[ix_vault_return_funds(&bob.hat.pubkey(), Some(relayer), stray - FEE2, FEE2)], &[&bob.hat], None, 0);
    assert_eq!(h.lamports(&bob.hat.pubkey()), 0, "MOVE: the hat moved all it held");
    assert!(matches!(&sent.vault_events[..], [VaultEvent::FundsReturned { payer, amount, .. }] if *payer == bob.hat.pubkey() && *amount == stray - FEE2));
    *w.books.entry(bob.account).or_default() += (stray - FEE2) as i128;

    // WD: the vault pays a withdrawal and repays the relayer inside it.
    for (label, user, destination, amount) in [
        ("WD (to the wallet)", &bob, bob.wallet.pubkey(), LAMPORTS_PER_SOL),
        ("WD (to another address)", &alice, alice_destination, 500_000_000),
    ] {
        let r = reference(amount);
        let before = h.lamports(&destination);
        let sent = relayed(
            &mut h,
            &mut w,
            label,
            &[ix_vault_pay(&op.pubkey(), Some(relayer), &destination, pay_kind::WITHDRAWAL, amount, FEE2, r)],
            &[&op],
            None,
            0,
        );
        assert_eq!(h.lamports(&destination) - before, amount);
        assert!(matches!(&sent.vault_events[..], [VaultEvent::Paid { kind: 1, relayer_fee: FEE2, reference, .. }] if *reference == r));
        *w.books.entry(user.account).or_default() -= (amount + FEE2) as i128;
    }

    // POR: the statement the books produce, and the vault measured beside it.
    let owed: i128 = w.books.values().sum();
    let slot = h.clock().slot;
    let statement = Statement { seq: 1, as_of_slot: slot, liabilities_total: owed as u64, leaf_count: w.books.len() as u32, root: sha256(b"sequences"), treasury_claimed: 0 };
    // The statement's network fee is HatDex's own cost (design.md 6.3): the relayer pays it.
    let sent = relayed(&mut h, &mut w, "POR", &[ix_vault_publish_reserves(&op.pubkey(), &statement)], &[&op], None, -(FEE2 as i128));
    assert!(matches!(&sent.vault_events[..], [VaultEvent::ReservesPublished { liabilities_total, vault_lamports, .. }] if *liabilities_total as i128 == owed && *vault_lamports as i128 == owed));

    // Held equals owed to the lamport: every balance the books keep is in the vault, and nothing else is.
    assert!(w.books.values().all(|b| *b >= 0), "no balance below zero: {:?}", w.books);
    assert_eq!(h.vault_lamports() as i128, owed, "vault lamports == the sum of HatDex balances");
    assert_eq!(h.reserves().vault_lamports as i128, owed);
    // Every lamport: what left the parties is exactly the network fees.
    let total_after: u128 = everyone.iter().map(|k| h.lamports(k) as u128).sum();
    assert_eq!(total_before - total_after, w.fees_paid, "every lamport accounted for: only network fees left");
    h.check_invariants(&mint);
    h.check_vault();
    for label in ["DEP", "CREATE", "BUY (first)", "BUY (repeat)", "SELL (partial)", "SELL (full, closing)", "MOVE (withdraw_quote_all)", "MOVE (return_funds)", "WD (to the wallet)", "POR"] {
        assert!(w.sequences.iter().any(|s| s == label), "{label} ran");
    }
}

// ------------------------------------------------------------ the operator and the exchange

#[test]
fn the_vault_operator_can_move_no_position_and_no_market() {
    let mut h = Harness::new();
    let op = h.operator.insecure_clone();
    let relayer = h.relayer.insecure_clone();
    let wallet = Keypair::new();
    h.set_lamports(&wallet.pubkey(), 20 * LAMPORTS_PER_SOL);
    h.deposit(&wallet, &Address::new_unique(), 10 * LAMPORTS_PER_SOL).unwrap();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "operator");
    let holder = Keypair::new();
    h.buy(&holder, &mint, 2 * LAMPORTS_PER_SOL).unwrap();
    let held = h.position(&mint, &holder.pubkey()).unwrap().base_amount;
    h.sell(&holder, &mint, held / 2).unwrap();
    let victim = position_pda(&mint, &holder.pubkey());
    assert!(h.position(&mint, &holder.pubkey()).unwrap().quote_credit > 0, "the victim holds coins and credit");
    let exchange = [market_pda(&mint), victim, base_vault_pda(&mint), mint, config_pda()];
    let before: Vec<Option<Account>> = exchange.iter().map(|k| h.account(k)).collect();
    let unchanged = |h: &Harness, what: &str| {
        let now: Vec<Option<Account>> = exchange.iter().map(|k| h.account(k)).collect();
        assert_eq!(now, before, "{what}: no exchange account changed");
    };
    let in_slot = |mut ix: Instruction, slot: usize, key: Address| {
        ix.accounts[slot].pubkey = key;
        ix
    };
    let o = op.pubkey();
    let seeds = anchor_code("ConstraintSeeds");
    let wrong_owner = anchor_code("AccountOwnedByWrongProgram");
    // (what, instruction, whether the operator signs it, refusing program, error name, number)
    let cases: Vec<(&str, Instruction, bool, Address, &str, u32)> = vec![
        ("the operator sells the victim's coins", in_slot(ix_sell(&o, None, &mint, 1_000, 0, 0), 3, victim), true, hatdex_id(), "ConstraintSeeds", seeds),
        ("the operator withdraws the victim's credit", in_slot(ix_withdraw_quote(&o, None, &mint, &o, 1, 0), 3, victim), true, hatdex_id(), "ConstraintSeeds", seeds),
        ("the operator sweeps the victim's credit", in_slot(ix_withdraw_quote_all(&o, None, &mint, &o, 0), 3, victim), true, hatdex_id(), "ConstraintSeeds", seeds),
        ("the operator sells from a position it does not have", ix_sell(&o, None, &mint, 1_000, 0, 0), true, hatdex_id(), "AccountNotInitialized", anchor_code("AccountNotInitialized")),
        ("the operator changes the exchange's config", ix_update_config(&o, &ConfigUpdate { admin: Some(o), fee_recipient: Some(o), trade_fee_bps: None, default_virtual_quote: None }), true, hatdex_id(), "Unauthorized", hatdex_code("Unauthorized")),
        ("the operator collects fees to itself", ix_collect_fees(&mint, &o), false, hatdex_id(), "InvalidFeeRecipient", hatdex_code("InvalidFeeRecipient")),
        ("the operator pays from a market", in_slot(ix_vault_pay(&o, None, &o, pay_kind::OPERATOR, 1, 0, reference(1)), 2, market_pda(&mint)), true, vault_id(), "AccountOwnedByWrongProgram", wrong_owner),
        ("the operator pays from a position", in_slot(ix_vault_pay(&o, None, &o, pay_kind::OPERATOR, 1, 0, reference(2)), 2, victim), true, vault_id(), "AccountOwnedByWrongProgram", wrong_owner),
        ("the operator pays from a coin's vault", in_slot(ix_vault_pay(&o, None, &o, pay_kind::OPERATOR, 1, 0, reference(3)), 2, base_vault_pda(&mint)), true, vault_id(), "AccountOwnedByWrongProgram", wrong_owner),
        ("the operator replaces the vault's authorities", ix_vault_update_authorities(&o, Some(o), Some(o)), true, vault_id(), "Unauthorized", vault_code("Unauthorized")),
    ];
    for (what, ix, signs, program, name, code) in cases {
        let vault_before = h.account(&vault_pda());
        let signers: Vec<&Keypair> = if signs { vec![&op] } else { vec![] };
        expect_named_refusal(h.send(&relayer, &[ix], &signers), 0, &program, name, code, what);
        unchanged(&h, what);
        assert_eq!(h.account(&vault_pda()), vault_before, "{what}: the vault is unchanged");
    }
    // Positive control: the operator's real power works, and still reaches no exchange account.
    let o_before = h.lamports(&o);
    let rent0 = h.rent(0);
    h.send(&relayer, &[ix_vault_pay(&o, None, &o, pay_kind::OPERATOR, rent0 + 1_000, 0, reference(4))], &[&op]).expect("the operator pays itself from the vault");
    assert_eq!(h.lamports(&o), o_before + rent0 + 1_000);
    unchanged(&h, "after a vault payment");
    // And the victim's position still answers to its own hat only.
    let vault = vault_pda();
    let sent = h.relay(&[ix_sell(&holder.pubkey(), None, &mint, held - held / 2, 0, 0), ix_withdraw_quote_all(&holder.pubkey(), None, &mint, &vault, 0)], &[&holder]).expect("the holder sells");
    assert!(matches!(sent.events.last(), Some(Event::QuoteWithdrawn { position_closed: true, .. })));
    h.check_invariants(&mint);
}

// ------------------------------------------------------------ budgets

fn record_instruction(out: &mut BTreeMap<String, serde_json::Value>, name: &str, sent: &Sent) {
    out.insert(
        name.to_string(),
        serde_json::json!({ "computeUnits": sent.meta.compute_units_consumed, "loadedAccountsBytes": sent.meta.loaded_accounts_data_size }),
    );
}

fn record_transaction(out: &mut BTreeMap<String, serde_json::Value>, name: &str, format: &str, instructions: &str, sent: &Sent) {
    out.insert(
        name.to_string(),
        serde_json::json!({
            "format": format,
            "instructions": instructions,
            "signatures": sent.meta.fee / LAMPORTS_PER_SIGNATURE,
            "networkFeeLamports": sent.meta.fee,
            "computeUnits": sent.meta.compute_units_consumed,
            "loadedAccountsBytes": sent.meta.loaded_accounts_data_size,
        }),
    );
}

/// A deterministic hat whose position address in `mint` is found at `bump` (256 - bump tries).
fn hat_with_position_bump(mint: &Address, bump: u8, label: &str) -> Keypair {
    (0u32..)
        .map(|i| Keypair::new_from_array(sha256(format!("hatdex budget hat {label} {i}").as_bytes())))
        .find(|k| pda(&[b"position", mint.as_ref(), k.pubkey().as_ref()], &hatdex_id()).1 == bump)
        .unwrap()
}

/// A deterministic coin whose mint, market and base vault addresses are each found on the first try.
fn coin_found_first_try(label: &str, relayer_fee: u64) -> CoinArgs<'static> {
    (0u32..)
        .map(|i| CoinArgs { relayer_fee, ..coin_args(&format!("{label} {i}")) })
        .find(|args| {
            let (mint, mint_bump) = pda(&[b"mint", &args.coin_id], &hatdex_id());
            mint_bump == 255 && pda(&[b"market", mint.as_ref()], &hatdex_id()).1 == 255 && pda(&[b"base_vault", mint.as_ref()], &hatdex_id()).1 == 255
        })
        .unwrap()
}

/// Compute and loaded-accounts bytes per instruction (each alone in a legacy transaction) and
/// per sequence (version 1 with both limits set, as relayed; DEP as the wallet signs it), for
/// programs/README.md, the SDK's budgets and the operator service. Deterministic: every address
/// the programs search for (a buy's position; a new coin's mint, market and base vault) is found
/// on the first try, and the cost of each further try is measured on its own.
#[test]
fn budgets_per_instruction_and_per_sequence() {
    let mut ixs: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut txs: BTreeMap<String, serde_json::Value> = BTreeMap::new();

    // vault.initialize, on a fresh chain.
    let mut fresh = Harness::uninitialized();
    let admin = fresh.admin.insecure_clone();
    let pd = fresh.vault_program_data;
    let sent = fresh.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &Address::new_unique())], &[]).unwrap();
    record_instruction(&mut ixs, "vault.initialize", &sent);

    let mut h = Harness::new();
    let relayer_kp = h.relayer.insecure_clone();
    let relayer = relayer_kp.pubkey();
    let op = h.operator.insecure_clone();
    let vault = vault_pda();
    let wallet = Keypair::new();
    h.set_lamports(&wallet.pubkey(), 100 * LAMPORTS_PER_SOL);
    let account = Address::new_unique();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);

    // ---- each instruction alone
    let sent = h.deposit(&wallet, &account, 40 * LAMPORTS_PER_SOL).unwrap();
    record_instruction(&mut ixs, "vault.deposit", &sent);
    record_transaction(&mut txs, "DEP: direct deposit", "legacy, wallet-signed", "vault.deposit", &sent);
    let hat = Keypair::new();
    h.set_lamports(&hat.pubkey(), 2_000_000);
    record_instruction(&mut ixs, "vault.return_funds", &h.relay(&[ix_vault_return_funds(&hat.pubkey(), Some(relayer), 2_000_000 - FEE2, FEE2)], &[&hat]).unwrap());
    // sweep (2026-11-28): a hat sends every lamport back, with and without a relayer fee.
    let sweeper = Keypair::new_from_array(sha256(b"hatdex budget sweeper"));
    h.set_lamports(&sweeper.pubkey(), 2_000_000);
    record_instruction(&mut ixs, "vault.sweep (with a relayer fee)", &h.relay(&[ix_vault_sweep(&sweeper.pubkey(), Some(relayer), FEE2, reference(3))], &[&sweeper]).unwrap());
    h.set_lamports(&sweeper.pubkey(), 2_000_000);
    record_instruction(&mut ixs, "vault.sweep (no relayer fee)", &h.relay(&[ix_vault_sweep(&sweeper.pubkey(), None, 0, reference(4))], &[&sweeper]).unwrap());
    record_instruction(&mut ixs, "vault.sweep (nothing to move)", &h.relay(&[ix_vault_sweep(&sweeper.pubkey(), None, 0, reference(5))], &[&sweeper]).unwrap());
    record_instruction(&mut ixs, "vault.pay (fund_wrapped, with a relayer fee)", &h.pay(pay_kind::FUND_WRAPPED, &sink, 1_000_000, FEE2, reference(6)).unwrap());
    record_instruction(&mut ixs, "vault.pay (no relayer fee)", &h.pay(pay_kind::WITHDRAWAL, &sink, 1_000_000, 0, reference(1)).unwrap());
    record_instruction(&mut ixs, "vault.pay (with a relayer fee)", &h.pay(pay_kind::WITHDRAWAL, &sink, 1_000_000, FEE2, reference(2)).unwrap());
    let slot = h.clock().slot;
    let statement = |seq: u64| Statement { seq, as_of_slot: slot, liabilities_total: 1, leaf_count: 1, root: [7; 32], treasury_claimed: 0 };
    record_instruction(&mut ixs, "vault.publish_reserves", &h.publish(&statement(1)).unwrap());
    let admin = h.admin.insecure_clone();
    record_instruction(&mut ixs, "vault.update_authorities", &h.send(&relayer_kp, &[ix_vault_update_authorities(&admin.pubkey(), None, Some(op.pubkey()))], &[&admin]).unwrap());

    let creator = Keypair::new_from_array(sha256(b"hatdex budget creator"));
    let args = coin_found_first_try("budget", 0);
    let need = h.create_cost(&args);
    h.set_lamports(&creator.pubkey(), need);
    record_instruction(&mut ixs, "hatdex.create_coin", &h.relay(&[ix_create_coin(&creator.pubkey(), None, &args)], &[&creator]).unwrap());
    let mint = mint_pda(&args.coin_id);
    let a = hat_with_position_bump(&mint, 255, "a");
    // The same buy from the same state, for a hat whose position address takes one more try to find.
    let a2 = hat_with_position_bump(&mint, 254, "a2");
    let mut twin = h.fork();
    let second_try = twin.buy(&a2, &mint, LAMPORTS_PER_SOL).unwrap();
    let first_try = h.buy(&a, &mint, LAMPORTS_PER_SOL).unwrap();
    let per_try = second_try.meta.compute_units_consumed - first_try.meta.compute_units_consumed;
    assert_eq!(per_try, 1_500, "one more address try costs one create_program_address");
    record_instruction(&mut ixs, "hatdex.buy (creates the position)", &first_try);
    record_instruction(&mut ixs, "hatdex.buy (existing position)", &h.buy(&a, &mint, LAMPORTS_PER_SOL).unwrap());
    let held = h.position(&mint, &a.pubkey()).unwrap().base_amount;
    record_instruction(&mut ixs, "hatdex.sell (partial)", &h.sell(&a, &mint, held / 4).unwrap());
    let credit = h.position(&mint, &a.pubkey()).unwrap().quote_credit;
    record_instruction(&mut ixs, "hatdex.withdraw_quote (keeps the position)", &h.relay(&[ix_withdraw_quote(&a.pubkey(), None, &mint, &sink, credit, 0)], &[&a]).unwrap());
    h.sell(&a, &mint, held / 4).unwrap();
    record_instruction(&mut ixs, "hatdex.withdraw_quote_all (keeps the position)", &h.relay(&[ix_withdraw_quote_all(&a.pubkey(), None, &mint, &vault, 0)], &[&a]).unwrap());
    let rest = h.position(&mint, &a.pubkey()).unwrap().base_amount;
    record_instruction(&mut ixs, "hatdex.sell (all)", &h.sell(&a, &mint, rest).unwrap());
    record_instruction(&mut ixs, "hatdex.withdraw_quote_all (closes the position)", &h.relay(&[ix_withdraw_quote_all(&a.pubkey(), None, &mint, &vault, 0)], &[&a]).unwrap());
    let b = hat_with_position_bump(&mint, 255, "b");
    h.buy(&b, &mint, LAMPORTS_PER_SOL).unwrap();
    let all = h.position(&mint, &b.pubkey()).unwrap().base_amount;
    h.sell(&b, &mint, all).unwrap();
    let credit = h.position(&mint, &b.pubkey()).unwrap().quote_credit;
    record_instruction(&mut ixs, "hatdex.withdraw_quote (closes the position)", &h.relay(&[ix_withdraw_quote(&b.pubkey(), None, &mint, &sink, credit, 0)], &[&b]).unwrap());
    let fr = h.fee_recipient;
    record_instruction(&mut ixs, "hatdex.collect_fees", &h.send(&relayer_kp, &[ix_collect_fees(&mint, &fr)], &[]).unwrap());
    let update = ConfigUpdate { admin: None, fee_recipient: None, trade_fee_bps: Some(100), default_virtual_quote: None };
    record_instruction(&mut ixs, "hatdex.update_config", &h.send(&admin, &[ix_update_config(&admin.pubkey(), &update)], &[]).unwrap());

    // ---- the sequences, as the operator service relays them
    let rent_position = h.rent(POSITION_SIZE);
    let hat = hat_with_position_bump(&mint, 255, "sequence");
    let hk = hat.pubkey();
    let pay = 500_000_000 + FEE3 + rent_position;
    let sent = h
        .relay_v1(&[ix_vault_pay(&op.pubkey(), None, &hk, pay_kind::FUND_HOLDER, pay, 0, reference(10)), ix_buy(&hk, Some(relayer), &mint, 500_000_000, 0, FEE3)], &[&op, &hat], CU_LIMIT, LOADED_LIMIT)
        .unwrap();
    record_transaction(&mut txs, "BUY: first buy of a hat", "v1, relayed", "vault.pay(fund_holder) + hatdex.buy, creating the position", &sent);
    let pay = 200_000_000 + FEE3;
    let sent = h
        .relay_v1(&[ix_vault_pay(&op.pubkey(), None, &hk, pay_kind::FUND_HOLDER, pay, 0, reference(11)), ix_buy(&hk, Some(relayer), &mint, 200_000_000, 0, FEE3)], &[&op, &hat], CU_LIMIT, LOADED_LIMIT)
        .unwrap();
    record_transaction(&mut txs, "BUY: repeat buy", "v1, relayed", "vault.pay(fund_holder) + hatdex.buy", &sent);
    let held = h.position(&mint, &hk).unwrap().base_amount;
    let sent = h
        .relay_v1(&[ix_sell(&hk, Some(relayer), &mint, held / 2, 0, FEE2), ix_withdraw_quote_all(&hk, None, &mint, &vault, 0)], &[&hat], CU_LIMIT, LOADED_LIMIT)
        .unwrap();
    record_transaction(&mut txs, "SELL: partial", "v1, relayed", "hatdex.sell + hatdex.withdraw_quote_all to the vault", &sent);
    let rest = h.position(&mint, &hk).unwrap().base_amount;
    let sent = h
        .relay_v1(&[ix_sell(&hk, Some(relayer), &mint, rest, 0, FEE2), ix_withdraw_quote_all(&hk, None, &mint, &vault, 0)], &[&hat], CU_LIMIT, LOADED_LIMIT)
        .unwrap();
    record_transaction(&mut txs, "SELL: all, closing the position", "v1, relayed", "hatdex.sell + hatdex.withdraw_quote_all to the vault, closing", &sent);
    let cargs = coin_found_first_try("budget create", FEE3);
    let new_mint = mint_pda(&cargs.coin_id);
    let creator_hat = hat_with_position_bump(&new_mint, 255, "creator");
    let pay = h.create_cost(&cargs) + FEE3 + 100_000_000 + rent_position;
    let sent = h
        .relay_v1(
            &[
                ix_vault_pay(&op.pubkey(), None, &creator_hat.pubkey(), pay_kind::FUND_HOLDER, pay, 0, reference(12)),
                ix_create_coin(&creator_hat.pubkey(), Some(relayer), &cargs),
                ix_buy(&creator_hat.pubkey(), None, &new_mint, 100_000_000, 0, 0),
            ],
            &[&op, &creator_hat],
            CU_LIMIT,
            LOADED_LIMIT,
        )
        .unwrap();
    record_transaction(&mut txs, "CREATE: with the creator's first buy", "v1, relayed", "vault.pay(fund_holder) + hatdex.create_coin + hatdex.buy", &sent);
    let destination = Address::new_unique();
    let sent = h
        .relay_v1(&[ix_vault_pay(&op.pubkey(), Some(relayer), &destination, pay_kind::WITHDRAWAL, 200_000_000, FEE2, reference(13))], &[&op], CU_LIMIT, LOADED_LIMIT)
        .unwrap();
    record_transaction(&mut txs, "WD: direct withdrawal", "v1, relayed", "vault.pay(withdrawal)", &sent);
    let m = hat_with_position_bump(&new_mint, 255, "move");
    h.buy(&m, &new_mint, LAMPORTS_PER_SOL).unwrap();
    let part = h.position(&new_mint, &m.pubkey()).unwrap().base_amount / 2;
    h.sell(&m, &new_mint, part).unwrap();
    let sent = h.relay_v1(&[ix_withdraw_quote_all(&m.pubkey(), Some(relayer), &new_mint, &vault, FEE2)], &[&m], CU_LIMIT, LOADED_LIMIT).unwrap();
    record_transaction(&mut txs, "MOVE: credit to the vault", "v1, relayed", "hatdex.withdraw_quote_all to the vault", &sent);
    h.set_lamports(&m.pubkey(), 3_000_000);
    let sent = h.relay_v1(&[ix_vault_return_funds(&m.pubkey(), Some(relayer), 3_000_000 - FEE2, FEE2)], &[&m], CU_LIMIT, LOADED_LIMIT).unwrap();
    record_transaction(&mut txs, "MOVE: lamports on a hat to the vault", "v1, relayed", "vault.return_funds", &sent);
    let sent = h.relay_v1(&[ix_vault_publish_reserves(&op.pubkey(), &statement(2))], &[&op], CU_LIMIT, LOADED_LIMIT).unwrap();
    record_transaction(&mut txs, "POR: reserves statement", "v1, relayed", "vault.publish_reserves", &sent);
    h.check_invariants(&mint);
    h.check_invariants(&new_mint);
    h.check_vault();

    for (name, v) in &ixs {
        let cu = v["computeUnits"].as_u64().unwrap();
        let loaded = v["loadedAccountsBytes"].as_u64().unwrap();
        assert!(cu > 0 && cu < 200_000, "{name}: {cu} CU");
        assert!(loaded > 0 && loaded < LOADED_LIMIT as u64, "{name}: {loaded} bytes");
    }
    for (name, v) in &txs {
        let cu = v["computeUnits"].as_u64().unwrap();
        assert!(cu > 0 && cu < CU_LIMIT as u64, "{name}: {cu} CU");
    }
    assert_eq!(ixs.len(), 22, "every instruction measured, the four sweep and fund_wrapped cases included");
    assert_eq!(txs.len(), 10, "every sequence measured");
    let json = serde_json::json!({
        "source": "programs/tests/tests/flows.rs budgets_per_instruction_and_per_sequence: LiteSVM 0.18.2, mainnet feature set and rent, the built .so files",
        "addressSearch": {
            "computeUnitsPerExtraTry": per_try,
            "note": "Figures are for addresses found on the first try (bump 255). Add this per extra try (255 - bump) for each address searched: hatdex.buy searches the position [\"position\", mint, hat]; hatdex.create_coin searches the mint [\"mint\", coin_id], the market and the base vault [\"market\"|\"base_vault\", mint]. The client derives these addresses, so it knows each bump before it sends."
        },
        "instructions": ixs,
        "transactions": txs,
    });
    let text = serde_json::to_string_pretty(&json).unwrap();
    println!("BUDGETS {text}");
    if let Ok(path) = std::env::var("HATDEX_BUDGETS_OUT") {
        std::fs::write(path, format!("{text}\n")).unwrap();
    }
}
