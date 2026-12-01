//! The HatDex vault program on its built bytes, in LiteSVM with the mainnet feature set and
//! mainnet rent. Refusals are asserted by program, error name and number, each with a
//! positive control and the vault shown unchanged.

use hatdex_program_tests::*;
use solana_account::Account;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::{BTreeMap, BTreeSet};

fn s(v: &serde_json::Value) -> &str {
    v.as_str().expect("string")
}
fn n(v: &serde_json::Value) -> u64 {
    s(v).parse().expect("decimal string")
}

fn snapshot(h: &Harness, keys: &[Address]) -> Vec<Option<Account>> {
    keys.iter().map(|k| h.account(k)).collect()
}

fn vault_and_reserves(h: &Harness) -> Vec<Option<Account>> {
    snapshot(h, &[vault_pda(), reserves_pda()])
}

/// The vector of `name` in a list of vectors.
fn named<'a>(list: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    list.as_array().unwrap().iter().find(|c| s(&c["name"]) == name).unwrap_or_else(|| panic!("no vector named {name}"))
}

/// An instruction built by the harness, carrying the vector's exact bytes.
fn with_vector_data(mut ix: Instruction, vector: &serde_json::Value) -> Instruction {
    let data = unhex(s(&vector["data"]));
    assert_eq!(hex(&ix.data), hex(&data), "{}: the builder agrees with the vector", s(&vector["name"]));
    ix.data = data;
    ix
}

/// The one vault event a transaction emitted, as raw bytes.
fn only_vault_event(sent: &Sent) -> String {
    assert_eq!(sent.raw_vault_events.len(), 1, "one vault event: {:?}", sent.vault_events);
    hex(&sent.raw_vault_events[0])
}

const VECTOR_TIMESTAMP: i64 = 1_795_000_000;

// ------------------------------------------------------------ vectors through the program

/// The program, run on the exact instruction bytes of vectors/instructions.json, emits the exact
/// event bytes of vectors/events.json and writes the account bytes of vectors/accounts.json. The
/// sample signers have no keys, so this harness runs with signature checks off.
#[test]
fn the_program_run_on_the_vector_instructions_emits_the_vector_events_and_accounts() {
    let iv = vectors("instructions.json");
    let iv = &iv["vault"];
    let ev = vectors("events.json");
    let ev = &ev["vaultEvents"];
    let av = vectors("accounts.json");
    let pv = vectors("pda.json");
    let admin_s = sample_address("admin");
    let operator_s = sample_address("operator");
    let account_s = sample_address("account");
    let hat_s = sample_address("hat");

    let mut h = Harness::uninitialized_without_sigverify();
    let payer = h.relayer.pubkey();
    let slot = h.clock().slot;
    h.set_clock(slot, VECTOR_TIMESTAMP);

    // initialize: the Vault holds the vector's admin and operator.
    let authority = h.admin.pubkey();
    let pd = h.vault_program_data;
    let ix = with_vector_data(ix_vault_initialize(&authority, &pd, &admin_s, &operator_s), named(iv, "initialize"));
    h.send_unsigned(&payer, &[ix]).expect("initialize from the vector");
    let mut expected_vault = unhex(s(&av["vault"]["data"]));
    let canonical_vault_bump = pv["vault"]["bump"].as_u64().unwrap() as u8;
    assert_ne!(expected_vault[9], canonical_vault_bump, "the vector's bump is a sample value");
    expected_vault[9] = canonical_vault_bump;
    let vault_account = h.svm.get_account(&vault_pda()).unwrap();
    assert_eq!(hex(&vault_account.data), hex(&expected_vault), "Vault equals accounts.json byte for byte, bump at its canonical value");
    assert_eq!(vault_account.lamports, h.rent(VAULT_SIZE));
    let reserves = h.reserves();
    assert_eq!(reserves.bump, pv["reserves"]["bump"].as_u64().unwrap() as u8);
    assert_eq!(encode_reserves(&reserves), encode_reserves(&ReservesView { version: 1, bump: reserves.bump, seq: 0, as_of_slot: 0, liabilities_total: 0, leaf_count: 0, root: [0; 32], treasury_claimed: 0, vault_lamports: 0, published_slot: 0, published_at: 0 }));

    // Bring the vault to the vectors' starting figure, then the vector deposit.
    let funder = Keypair::new();
    h.set_lamports(&funder.pubkey(), 1_000_000 * LAMPORTS_PER_SOL);
    h.deposit(&funder, &account_s, 990_000_000_000).unwrap();
    let ix = with_vector_data(ix_vault_deposit(&funder.pubkey(), &account_s, 1_000_000_000), named(iv, "deposit"));
    let sent = h.send_unsigned(&funder.pubkey(), &[ix]).expect("deposit from the vector");
    assert_eq!(only_vault_event(&sent), s(&named(ev, "Deposited")["data"]), "Deposited byte for byte");

    // return_funds, signed by the vectors' hat, repaying the relayer its fee beside the amount.
    h.set_lamports(&hat_s, 1_280_000);
    let relayer_before = h.lamports(&payer);
    let ix = with_vector_data(ix_vault_return_funds(&hat_s, Some(payer), 1_270_000, 10_000), named(iv, "return_funds"));
    let sent = h.send_unsigned(&payer, &[ix]).expect("return_funds from the vector");
    assert_eq!(only_vault_event(&sent), s(&named(ev, "FundsReturned")["data"]), "FundsReturned byte for byte");
    assert_eq!(h.lamports(&hat_s), 0);
    assert_eq!(h.lamports(&payer) + sent.meta.fee, relayer_before + 10_000, "the relayer got its fee");

    // pay (fund_holder) to the vectors' hat, signed by the vectors' operator.
    let reference: [u8; 16] = unhex(s(&named(iv, "pay (fund_holder)")["args"]["reference"])).try_into().unwrap();
    let ix = with_vector_data(ix_vault_pay(&operator_s, None, &hat_s, pay_kind::FUND_HOLDER, 501_280_000, 0, reference), named(iv, "pay (fund_holder)"));
    let sent = h.send_unsigned(&payer, &[ix]).expect("pay from the vector");
    assert_eq!(only_vault_event(&sent), s(&named(ev, "Paid (fund_holder)")["data"]), "Paid byte for byte");

    // sweep and pay (fund_wrapped), on a copy of the chain at this point so the later vectors keep
    // their vault figures. The hat holds what the Swept vector moved plus the relayer fee.
    {
        let mut f = h.fork();
        let relayer = Keypair::new().pubkey();
        let rent0 = f.rent(0);
        f.set_lamports(&relayer, rent0);
        let sv = named(iv, "sweep");
        let fee = n(&sv["args"]["relayerFee"]);
        let sweep_ref: [u8; 16] = unhex(s(&sv["args"]["reference"])).try_into().unwrap();
        f.set_lamports(&hat_s, 493_100_000 + fee);
        let before = f.vault_lamports();
        let ix = with_vector_data(ix_vault_sweep(&hat_s, Some(relayer), fee, sweep_ref), sv);
        let sent = f.send_unsigned(&payer, &[ix]).expect("sweep from the vector");
        assert_eq!(only_vault_event(&sent), s(&named(ev, "Swept")["data"]), "Swept byte for byte");
        assert_eq!(f.lamports(&hat_s), 0, "the payer ends with no lamports");
        assert_eq!(f.lamports(&relayer), rent0 + fee, "the relayer got exactly relayer_fee");
        assert_eq!(f.vault_lamports(), before + 493_100_000, "the vault got the measured amount");

        // pay (fund_wrapped): kind 4 is accepted like the other kinds, to any recipient.
        let pv = named(iv, "pay (fund_wrapped)");
        let wrapped = Address::new_unique();
        f.set_lamports(&wrapped, rent0);
        let fee = n(&pv["args"]["relayerFee"]);
        let amount = n(&pv["args"]["amount"]);
        let pay_ref: [u8; 16] = unhex(s(&pv["args"]["reference"])).try_into().unwrap();
        let before = f.vault_lamports();
        let ix = with_vector_data(ix_vault_pay(&operator_s, Some(relayer), &wrapped, pay_kind::FUND_WRAPPED, amount, fee, pay_ref), pv);
        let sent = f.send_unsigned(&payer, &[ix]).expect("pay (fund_wrapped) from the vector");
        assert_eq!(
            sent.vault_events,
            [VaultEvent::Paid { kind: 4, recipient: wrapped, amount, relayer_fee: fee, reference: pay_ref, vault_lamports_after: before - amount - fee, timestamp: VECTOR_TIMESTAMP }]
        );
        assert_eq!((f.lamports(&wrapped), f.lamports(&relayer)), (rent0 + amount, rent0 + 2 * fee));
    }

    // publish_reserves seq 7 over six earlier statements, the vault at the vectors' figure.
    h.deposit(&funder, &account_s, 10_000).unwrap();
    assert_eq!(h.vault_lamports(), 990_500_000_000);
    for seq in 1..=6 {
        let statement = Statement { seq, as_of_slot: 123_456_000 + seq, liabilities_total: seq, leaf_count: 1, root: [seq as u8; 32], treasury_claimed: 0 };
        h.send_unsigned(&payer, &[ix_vault_publish_reserves(&operator_s, &statement)]).expect("an earlier statement");
    }
    let pr = named(iv, "publish_reserves");
    let a = &pr["args"];
    let statement = Statement {
        seq: n(&a["seq"]),
        as_of_slot: n(&a["asOfSlot"]),
        liabilities_total: n(&a["liabilitiesTotal"]),
        leaf_count: a["leafCount"].as_u64().unwrap() as u32,
        root: unhex(s(&a["root"])).try_into().unwrap(),
        treasury_claimed: n(&a["treasuryClaimed"]),
    };
    let ix = with_vector_data(ix_vault_publish_reserves(&operator_s, &statement), pr);
    let sent = h.send_unsigned(&payer, &[ix]).expect("publish_reserves from the vector");
    assert_eq!(only_vault_event(&sent), s(&named(ev, "ReservesPublished")["data"]), "ReservesPublished byte for byte");

    // update_authorities changing nothing reports the vault's authorities; then the vector's change.
    let sent = h.send_unsigned(&payer, &[ix_vault_update_authorities(&admin_s, None, None)]).expect("update_authorities, no change");
    assert_eq!(only_vault_event(&sent), s(&named(ev, "AuthoritiesUpdated")["data"]), "AuthoritiesUpdated byte for byte");
    let ix = with_vector_data(ix_vault_update_authorities(&admin_s, None, Some(admin_s)), named(iv, "update_authorities (operator only)"));
    h.send_unsigned(&payer, &[ix]).expect("update_authorities from the vector");
    assert_eq!(h.vault().operator, admin_s, "the vector made the admin the operator");

    // pay (withdrawal), with its relayer fee, signed by the operator the vector set.
    let relayer = Keypair::new().pubkey();
    let destination = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&relayer, rent0);
    h.set_lamports(&destination, rent0);
    let before = h.vault_lamports();
    let ix = with_vector_data(ix_vault_pay(&admin_s, Some(relayer), &destination, pay_kind::WITHDRAWAL, 1_200_000_000, 10_000, reference), named(iv, "pay (withdrawal)"));
    let sent = h.send_unsigned(&payer, &[ix]).expect("pay (withdrawal) from the vector");
    assert_eq!(
        sent.vault_events,
        [VaultEvent::Paid { kind: 1, recipient: destination, amount: 1_200_000_000, relayer_fee: 10_000, reference, vault_lamports_after: before - 1_200_010_000, timestamp: VECTOR_TIMESTAMP }]
    );
    assert_eq!((h.lamports(&destination), h.lamports(&relayer)), (rent0 + 1_200_000_000, rent0 + 10_000));

    // The Reserves account of accounts.json: the same statement stored at slot 123456812, time 1795000600.
    let mut h = Harness::uninitialized_without_sigverify();
    let payer = h.relayer.pubkey();
    let authority = h.admin.pubkey();
    let pd = h.vault_program_data;
    h.send_unsigned(&payer, &[ix_vault_initialize(&authority, &pd, &admin_s, &operator_s)]).unwrap();
    let funder = Keypair::new();
    h.set_lamports(&funder.pubkey(), 1_000_000 * LAMPORTS_PER_SOL);
    h.deposit(&funder, &account_s, 990_500_000_000).unwrap();
    for seq in 1..=6 {
        let earlier = Statement { seq, as_of_slot: 123_456_000 + seq, liabilities_total: seq, leaf_count: 1, root: [seq as u8; 32], treasury_claimed: 0 };
        h.send_unsigned(&payer, &[ix_vault_publish_reserves(&operator_s, &earlier)]).unwrap();
    }
    let rf = &av["reserves"]["fields"];
    h.set_clock(n(&rf["publishedSlot"]), s(&rf["publishedAt"]).parse().unwrap());
    h.send_unsigned(&payer, &[with_vector_data(ix_vault_publish_reserves(&operator_s, &statement), pr)]).unwrap();
    let mut expected_reserves = unhex(s(&av["reserves"]["data"]));
    let canonical_reserves_bump = pv["reserves"]["bump"].as_u64().unwrap() as u8;
    assert_ne!(expected_reserves[9], canonical_reserves_bump, "the vector's bump is a sample value");
    expected_reserves[9] = canonical_reserves_bump;
    let reserves_account = h.svm.get_account(&reserves_pda()).unwrap();
    assert_eq!(hex(&reserves_account.data), hex(&expected_reserves), "Reserves equals accounts.json byte for byte, bump at its canonical value");
}

// ------------------------------------------------------------ initialize and authorities

#[test]
fn only_the_upgrade_authority_initialises_the_vault_once() {
    let mut h = Harness::uninitialized();
    let admin = h.admin.insecure_clone();
    let operator = h.operator.pubkey();
    let stranger = Keypair::new();
    h.set_lamports(&stranger.pubkey(), LAMPORTS_PER_SOL);
    let pd = h.vault_program_data;
    let exchange_pd = h.program_data;
    let mut wrong_program = ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &operator);
    wrong_program.accounts[3].pubkey = hatdex_id();
    let cases: Vec<(&str, Keypair, Instruction, &str)> = vec![
        ("a stranger", stranger.insecure_clone(), ix_vault_initialize(&stranger.pubkey(), &pd, &stranger.pubkey(), &stranger.pubkey()), "Unauthorized"),
        ("another ProgramData", admin.insecure_clone(), ix_vault_initialize(&admin.pubkey(), &Address::new_unique(), &admin.pubkey(), &operator), "InvalidProgramData"),
        ("the exchange's ProgramData", admin.insecure_clone(), ix_vault_initialize(&admin.pubkey(), &exchange_pd, &admin.pubkey(), &operator), "InvalidProgramData"),
        ("the exchange program in the program slot", admin.insecure_clone(), wrong_program, "InvalidProgramData"),
    ];
    for (what, payer, ix, name) in cases {
        expect_vault_refusal(h.send(&payer, &[ix], &[]), 0, name, what);
        assert!(h.account(&vault_pda()).is_none() && h.account(&reserves_pda()).is_none(), "{what}: nothing created");
    }
    // Once the upgrade authority is gone, nobody can initialise it.
    h.set_vault_upgrade_authority(None);
    expect_vault_refusal(h.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &operator)], &[]), 0, "Unauthorized", "no upgrade authority");
    // The exchange's upgrade authority is not the vault's.
    h.set_vault_upgrade_authority(Some(stranger.pubkey()));
    expect_vault_refusal(h.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &operator)], &[]), 0, "Unauthorized", "another program's authority");
    h.set_vault_upgrade_authority(Some(admin.pubkey()));

    // Positive control: both accounts created, rent-exempt, at version 1, nothing above rent.
    let sent = h.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &operator)], &[]).expect("initialize");
    assert!(sent.vault_events.is_empty(), "initialize emits no event");
    assert_eq!(h.vault(), VaultView { version: 1, bump: pda(&[b"vault"], &vault_id()).1, admin: admin.pubkey(), operator });
    let r = h.reserves();
    assert_eq!((r.version, r.bump, r.seq, r.as_of_slot, r.liabilities_total, r.vault_lamports), (1, pda(&[b"reserves"], &vault_id()).1, 0, 0, 0, 0));
    assert_eq!(h.lamports(&vault_pda()), h.rent(VAULT_SIZE));
    assert_eq!(h.lamports(&reserves_pda()), h.rent(RESERVES_SIZE));
    assert_eq!(h.vault_lamports(), 0);
    // A second call finds the Vault already there.
    let before = vault_and_reserves(&h);
    let other = Keypair::new().pubkey();
    expect_vault_refusal(h.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &other, &other)], &[]), 0, "AccountMismatch", "second initialize");
    assert_eq!(vault_and_reserves(&h), before, "the second call changed nothing");
}

#[test]
fn prefunded_vault_and_reserves_addresses_still_create() {
    // Below the rent-exempt minimum: initialize tops both up to exactly the minimum.
    let mut h = Harness::uninitialized();
    let griefer = 1_000u64;
    h.set_lamports(&vault_pda(), griefer);
    h.set_lamports(&reserves_pda(), griefer);
    let admin = h.admin.insecure_clone();
    let before = h.lamports(&admin.pubkey());
    let pd = h.vault_program_data;
    let operator = h.operator.pubkey();
    let sent = h.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &operator)], &[]).expect("initialize over pre-funded addresses");
    assert_eq!(h.lamports(&vault_pda()), h.rent(VAULT_SIZE));
    assert_eq!(h.lamports(&reserves_pda()), h.rent(RESERVES_SIZE));
    assert_eq!(before - h.lamports(&admin.pubkey()), h.rent(VAULT_SIZE) + h.rent(RESERVES_SIZE) - 2 * griefer + sent.meta.fee, "the authority paid only the difference");
    assert_eq!(h.vault_lamports(), 0);

    // Above it: the vault keeps what was sent, lamports no instruction credited to anyone.
    let mut h = Harness::uninitialized();
    let extra = 5u64;
    let rent = h.rent(VAULT_SIZE);
    h.set_lamports(&vault_pda(), rent + extra);
    let admin = h.admin.insecure_clone();
    let pd = h.vault_program_data;
    let operator = h.operator.pubkey();
    h.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &pd, &admin.pubkey(), &operator)], &[]).expect("initialize over a richer address");
    assert_eq!(h.vault_lamports(), extra, "the sender's lamports sit in the vault, credited to nobody");
    assert_eq!(h.vault().version, 1);
}

#[test]
fn only_the_admin_replaces_the_operator_and_the_old_operator_is_refused_at_once() {
    let mut h = Harness::new();
    let admin = h.admin.insecure_clone();
    let old_operator = h.operator.insecure_clone();
    let stranger = Keypair::new();
    let relayer = h.relayer.insecure_clone();
    let wallet = Keypair::new();
    h.set_lamports(&wallet.pubkey(), 10 * LAMPORTS_PER_SOL);
    h.deposit(&wallet, &Address::new_unique(), 5 * LAMPORTS_PER_SOL).unwrap();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    let new_operator = Keypair::new();

    for (what, signer) in [("a stranger", &stranger), ("the operator", &old_operator)] {
        let before = vault_and_reserves(&h);
        expect_vault_refusal(h.send(&relayer, &[ix_vault_update_authorities(&signer.pubkey(), None, Some(signer.pubkey()))], &[signer]), 0, "Unauthorized", what);
        assert_eq!(vault_and_reserves(&h), before, "{what}: unchanged");
    }
    // Nothing to change: the event reports the authorities as they are.
    let sent = h.send(&relayer, &[ix_vault_update_authorities(&admin.pubkey(), None, None)], &[&admin]).unwrap();
    assert!(matches!(&sent.vault_events[..], [VaultEvent::AuthoritiesUpdated { admin: a, operator: o, .. }] if *a == admin.pubkey() && *o == old_operator.pubkey()));
    // The admin replaces the operator; the vault's lamports do not move.
    let lamports = h.lamports(&vault_pda());
    let sent = h.send(&relayer, &[ix_vault_update_authorities(&admin.pubkey(), None, Some(new_operator.pubkey()))], &[&admin]).unwrap();
    assert!(matches!(&sent.vault_events[..], [VaultEvent::AuthoritiesUpdated { operator, .. }] if *operator == new_operator.pubkey()));
    assert_eq!(h.lamports(&vault_pda()), lamports);
    assert_eq!(h.vault().operator, new_operator.pubkey());
    let before = vault_and_reserves(&h);
    expect_vault_refusal(
        h.send(&relayer, &[ix_vault_pay(&old_operator.pubkey(), None, &sink, pay_kind::WITHDRAWAL, 1_000, 0, reference(1))], &[&old_operator]),
        0,
        "Unauthorized",
        "the old operator after update_authorities",
    );
    let statement = Statement { seq: 1, as_of_slot: 0, liabilities_total: 0, leaf_count: 0, root: [0; 32], treasury_claimed: 0 };
    expect_vault_refusal(h.send(&relayer, &[ix_vault_publish_reserves(&old_operator.pubkey(), &statement)], &[&old_operator]), 0, "Unauthorized", "the old operator publishing");
    assert_eq!(vault_and_reserves(&h), before);
    h.send(&relayer, &[ix_vault_pay(&new_operator.pubkey(), None, &sink, pay_kind::WITHDRAWAL, 1_000, 0, reference(1))], &[&new_operator]).expect("the new operator pays");
    assert_eq!(h.lamports(&sink), rent0 + 1_000);
    // The admin hands over the admin role; the old admin is refused, the new one is not.
    let new_admin = Keypair::new();
    h.send(&relayer, &[ix_vault_update_authorities(&admin.pubkey(), Some(new_admin.pubkey()), None)], &[&admin]).unwrap();
    assert_eq!(h.vault(), VaultView { version: 1, bump: h.vault().bump, admin: new_admin.pubkey(), operator: new_operator.pubkey() });
    expect_vault_refusal(h.send(&relayer, &[ix_vault_update_authorities(&admin.pubkey(), None, None)], &[&admin]), 0, "Unauthorized", "the old admin after hand-over");
    h.send(&relayer, &[ix_vault_update_authorities(&new_admin.pubkey(), None, Some(old_operator.pubkey()))], &[&new_admin]).expect("the new admin");
    assert_eq!(h.vault().operator, old_operator.pubkey());
}

// ------------------------------------------------------------ refusals

struct Vaulted {
    h: Harness,
    wallet: Keypair,
    sink: Address,
}

fn vault_with_funds(lamports: u64) -> Vaulted {
    let mut h = Harness::new();
    let wallet = Keypair::new();
    h.set_lamports(&wallet.pubkey(), lamports + 100 * LAMPORTS_PER_SOL);
    h.deposit(&wallet, &Address::new_unique(), lamports).unwrap();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    Vaulted { h, wallet, sink }
}

/// The bad instruction is refused by name with the vault and reserves unchanged; the good one
/// lands, and its event's figure equals the account.
fn refused_then_accepted(h: &mut Harness, what: &str, payer: &Keypair, bad: (Instruction, &Keypair), good: (Instruction, &Keypair), error: &str, seen: &mut BTreeSet<String>) -> Sent {
    let before = vault_and_reserves(h);
    expect_vault_refusal(h.send(payer, &[bad.0], &[bad.1]), 0, error, what);
    assert_eq!(vault_and_reserves(h), before, "{what}: the vault and the reserves are unchanged");
    seen.insert(error.to_string());
    let vault_before = h.lamports(&vault_pda());
    let sent = h.send(payer, &[good.0], &[good.1]).unwrap_or_else(|e| panic!("{what}: positive control: {:?} {:#?}", e.err, e.meta.logs));
    let change = h.lamports(&vault_pda()) as i128 - vault_before as i128;
    assert_eq!(change, sent.vault_delta_by_events(), "{what}: the control moved what its event says");
    for event in &sent.vault_events {
        if let Some(after) = event.vault_lamports_after() {
            assert_eq!(after, h.vault_lamports(), "{what}: the event's vault figure equals the account");
        }
    }
    sent
}

#[test]
fn vault_refusals_name_their_error_and_leave_the_vault_unchanged() {
    let Vaulted { mut h, wallet, sink } = vault_with_funds(10 * LAMPORTS_PER_SOL);
    let relayer_kp = h.relayer.insecure_clone();
    let relayer = relayer_kp.pubkey();
    let op = h.operator.insecure_clone();
    let admin = h.admin.insecure_clone();
    let stranger = Keypair::new();
    let vault = vault_pda();
    let mut seen = BTreeSet::new();
    let pay = |signer: &Keypair, relayer: Option<Address>, recipient: &Address, kind: u8, amount: u64, fee: u64| ix_vault_pay(&signer.pubkey(), relayer, recipient, kind, amount, fee, reference(amount));

    refused_then_accepted(&mut h, "a stranger signs pay", &relayer_kp, (pay(&stranger, None, &sink, 1, 1_000, 0), &stranger), (pay(&op, None, &sink, 1, 1_000, 0), &op), "Unauthorized", &mut seen);
    refused_then_accepted(&mut h, "the admin signs pay", &relayer_kp, (pay(&admin, None, &sink, 1, 1_000, 0), &admin), (pay(&op, None, &sink, 1, 1_000, 0), &op), "Unauthorized", &mut seen);
    refused_then_accepted(&mut h, "kind 5", &relayer_kp, (pay(&op, None, &sink, 5, 1_000, 0), &op), (pay(&op, None, &sink, pay_kind::FUND_WRAPPED, 1_000, 0), &op), "InvalidPayKind", &mut seen);
    refused_then_accepted(&mut h, "kind 255", &relayer_kp, (pay(&op, None, &sink, 255, 1_000, 0), &op), (pay(&op, None, &sink, pay_kind::TREASURY, 1_000, 0), &op), "InvalidPayKind", &mut seen);
    refused_then_accepted(&mut h, "a zero amount", &relayer_kp, (pay(&op, None, &sink, 0, 0, 0), &op), (pay(&op, None, &sink, pay_kind::FUND_HOLDER, 1, 0), &op), "ZeroAmount", &mut seen);
    refused_then_accepted(&mut h, "a zero amount with only a relayer fee", &relayer_kp, (pay(&op, Some(relayer), &sink, 1, 0, 5_000), &op), (pay(&op, Some(relayer), &sink, 1, 1, 5_000), &op), "ZeroAmount", &mut seen);
    refused_then_accepted(&mut h, "a relayer fee with no relayer", &relayer_kp, (pay(&op, None, &sink, 1, 1_000, 1), &op), (pay(&op, Some(relayer), &sink, 1, 1_000, 1), &op), "RelayerAccountRequired", &mut seen);
    refused_then_accepted(&mut h, "the vault as recipient", &relayer_kp, (pay(&op, None, &vault, 1, 1_000, 0), &op), (pay(&op, None, &sink, 1, 1_000, 0), &op), "AccountMismatch", &mut seen);
    refused_then_accepted(&mut h, "the vault as relayer", &relayer_kp, (pay(&op, Some(vault), &sink, 1, 1_000, 1), &op), (pay(&op, Some(relayer), &sink, 1, 1_000, 1), &op), "AccountMismatch", &mut seen);
    let available = h.vault_lamports();
    refused_then_accepted(&mut h, "one lamport above the vault", &relayer_kp, (pay(&op, None, &sink, 1, available + 1, 0), &op), (pay(&op, None, &sink, 1, available / 2, 0), &op), "InsufficientVault", &mut seen);
    refused_then_accepted(&mut h, "u64::MAX plus a fee", &relayer_kp, (pay(&op, Some(relayer), &sink, 1, u64::MAX, 1), &op), (pay(&op, Some(relayer), &sink, 1, 1, 1), &op), "InsufficientVault", &mut seen);
    // amount + relayer_fee one above the vault; then exactly the vault, which leaves it at its rent.
    let available = h.vault_lamports();
    refused_then_accepted(&mut h, "amount plus fee one above the vault", &relayer_kp, (pay(&op, Some(relayer), &sink, 1, available, 1), &op), (pay(&op, Some(relayer), &sink, 1, available - 1, 1), &op), "InsufficientVault", &mut seen);
    assert_eq!(h.vault_lamports(), 0, "drained to exactly its rent-exempt minimum");
    assert_eq!(h.lamports(&vault), h.rent(VAULT_SIZE));
    // At zero, one lamport is refused; a deposit restores it.
    refused_then_accepted(
        &mut h,
        "a payment from an empty vault",
        &relayer_kp,
        (pay(&op, None, &sink, 1, 1, 0), &op),
        (ix_vault_deposit(&wallet.pubkey(), &Address::new_unique(), 3 * LAMPORTS_PER_SOL), &wallet),
        "InsufficientVault",
        &mut seen,
    );
    // Deposits and returns of zero.
    refused_then_accepted(&mut h, "a zero deposit", &relayer_kp, (ix_vault_deposit(&wallet.pubkey(), &Address::new_unique(), 0), &wallet), (ix_vault_deposit(&wallet.pubkey(), &Address::new_unique(), 1), &wallet), "ZeroAmount", &mut seen);
    let hat = Keypair::new();
    h.set_lamports(&hat.pubkey(), 2_000_000);
    refused_then_accepted(&mut h, "a zero return", &relayer_kp, (ix_vault_return_funds(&hat.pubkey(), Some(relayer), 0, 10_000), &hat), (ix_vault_return_funds(&hat.pubkey(), Some(relayer), 1_990_000, 10_000), &hat), "ZeroAmount", &mut seen);
    assert_eq!(h.lamports(&hat.pubkey()), 0);
    h.set_lamports(&hat.pubkey(), 2_000_000);
    refused_then_accepted(&mut h, "a return's relayer fee with no relayer", &relayer_kp, (ix_vault_return_funds(&hat.pubkey(), None, 1_990_000, 10_000), &hat), (ix_vault_return_funds(&hat.pubkey(), Some(relayer), 1_990_000, 10_000), &hat), "RelayerAccountRequired", &mut seen);
    h.set_lamports(&hat.pubkey(), 2_000_000);
    refused_then_accepted(&mut h, "the vault as a return's relayer", &relayer_kp, (ix_vault_return_funds(&hat.pubkey(), Some(vault), 1_990_000, 10_000), &hat), (ix_vault_return_funds(&hat.pubkey(), None, 2_000_000, 0), &hat), "AccountMismatch", &mut seen);
    assert_eq!(h.lamports(&hat.pubkey()), 0);
    // sweep: a fee above what the payer holds, a fee with no relayer, the vault as the relayer.
    let sweep = |payer: &Keypair, relayer: Option<Address>, fee: u64| ix_vault_sweep(&payer.pubkey(), relayer, fee, reference(fee));
    h.set_lamports(&hat.pubkey(), 2_000_000);
    refused_then_accepted(&mut h, "a sweep's fee one above the payer", &relayer_kp, (sweep(&hat, Some(relayer), 2_000_001), &hat), (sweep(&hat, Some(relayer), 10_000), &hat), "InsufficientPayer", &mut seen);
    assert_eq!(h.lamports(&hat.pubkey()), 0, "the control left the payer with nothing");
    h.set_lamports(&hat.pubkey(), 2_000_000);
    refused_then_accepted(&mut h, "a sweep's relayer fee with no relayer", &relayer_kp, (sweep(&hat, None, 10_000), &hat), (sweep(&hat, None, 0), &hat), "RelayerAccountRequired", &mut seen);
    assert_eq!(h.lamports(&hat.pubkey()), 0);
    h.set_lamports(&hat.pubkey(), 2_000_000);
    refused_then_accepted(&mut h, "the vault as a sweep's relayer", &relayer_kp, (sweep(&hat, Some(vault), 10_000), &hat), (sweep(&hat, Some(relayer), 2_000_000), &hat), "AccountMismatch", &mut seen);
    assert_eq!(h.lamports(&hat.pubkey()), 0, "a sweep of exactly the fee leaves nothing");
    // update_authorities by anyone but the admin.
    refused_then_accepted(&mut h, "a stranger calls update_authorities", &relayer_kp, (ix_vault_update_authorities(&stranger.pubkey(), None, Some(stranger.pubkey())), &stranger), (ix_vault_update_authorities(&admin.pubkey(), None, None), &admin), "Unauthorized", &mut seen);

    // publish_reserves: signer, sequence, slots.
    let slot = h.clock().slot;
    let st = |seq: u64, as_of_slot: u64, liabilities_total: u64| Statement { seq, as_of_slot, liabilities_total, leaf_count: 3, root: sha256(&seq.to_le_bytes()), treasury_claimed: 7 };
    let publish = |signer: &Keypair, s: Statement| ix_vault_publish_reserves(&signer.pubkey(), &s);
    refused_then_accepted(&mut h, "a stranger publishes", &relayer_kp, (publish(&stranger, st(1, slot - 10, 5)), &stranger), (publish(&op, st(1, slot - 10, 5)), &op), "Unauthorized", &mut seen);
    refused_then_accepted(&mut h, "a repeated seq", &relayer_kp, (publish(&op, st(1, slot - 9, 5)), &op), (publish(&op, st(2, slot - 9, 5)), &op), "SeqOutOfOrder", &mut seen);
    refused_then_accepted(&mut h, "a skipped seq", &relayer_kp, (publish(&op, st(4, slot - 8, 5)), &op), (publish(&op, st(3, slot - 8, 5)), &op), "SeqOutOfOrder", &mut seen);
    refused_then_accepted(&mut h, "seq 0 again", &relayer_kp, (publish(&op, st(0, slot - 8, 5)), &op), (publish(&op, st(4, slot - 8, 5)), &op), "SeqOutOfOrder", &mut seen);
    refused_then_accepted(&mut h, "a slot in the future", &relayer_kp, (publish(&op, st(5, slot + 1, 5)), &op), (publish(&op, st(5, slot, 5)), &op), "SlotOutOfRange", &mut seen);
    h.svm.warp_to_slot(slot + 50);
    refused_then_accepted(&mut h, "a slot before the last", &relayer_kp, (publish(&op, st(6, slot - 1, 5)), &op), (publish(&op, st(6, slot, 5)), &op), "SlotOutOfRange", &mut seen);
    assert_eq!(h.reserves().seq, 6);
    assert_eq!(h.reserves().as_of_slot, slot);
    for name in ["Unauthorized", "ZeroAmount", "InsufficientVault", "InvalidPayKind", "RelayerAccountRequired", "AccountMismatch", "SeqOutOfOrder", "SlotOutOfRange", "InsufficientPayer"] {
        assert!(seen.contains(name), "{name} was asserted");
    }
    h.check_vault();
}

#[test]
fn every_vault_error_is_raised_under_its_name_and_number() {
    let mut raised: BTreeSet<&str> = BTreeSet::new();
    let Vaulted { mut h, .. } = vault_with_funds(LAMPORTS_PER_SOL);
    let relayer = h.relayer.insecure_clone();
    let op = h.operator.insecure_clone();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    let pay = |kind: u8, amount: u64, fee: u64, relayer: Option<Address>, recipient: &Address| ix_vault_pay(&op.pubkey(), relayer, recipient, kind, amount, fee, reference(9));
    let hat = Keypair::new();
    h.set_lamports(&hat.pubkey(), 4_999);
    let cases: Vec<(&str, Instruction, &Keypair)> = vec![
        ("InsufficientPayer", ix_vault_sweep(&hat.pubkey(), Some(relayer.pubkey()), 5_000, reference(9)), &hat),
        ("Unauthorized", ix_vault_update_authorities(&op.pubkey(), None, None), &op),
        ("ZeroAmount", pay(1, 0, 0, None, &sink), &op),
        ("InsufficientVault", pay(1, 2 * LAMPORTS_PER_SOL, 0, None, &sink), &op),
        ("InvalidPayKind", pay(9, 1, 0, None, &sink), &op),
        ("RelayerAccountRequired", pay(1, 1, 1, None, &sink), &op),
        ("AccountMismatch", pay(1, 1, 0, None, &vault_pda()), &op),
        ("SeqOutOfOrder", ix_vault_publish_reserves(&op.pubkey(), &Statement { seq: 2, as_of_slot: 0, liabilities_total: 0, leaf_count: 0, root: [0; 32], treasury_claimed: 0 }), &op),
        ("SlotOutOfRange", ix_vault_publish_reserves(&op.pubkey(), &Statement { seq: 1, as_of_slot: u64::MAX, liabilities_total: 0, leaf_count: 0, root: [0; 32], treasury_claimed: 0 }), &op),
    ];
    for (name, ix, signer) in cases {
        let before = vault_and_reserves(&h);
        expect_vault_refusal(h.send(&relayer, &[ix], &[signer]), 0, name, name);
        assert_eq!(vault_and_reserves(&h), before, "{name}: unchanged");
        raised.insert(name);
    }
    // MathOverflow: a stored seq at u64::MAX, installed directly (no instruction reaches it).
    let mut reserves = h.svm.get_account(&reserves_pda()).unwrap();
    reserves.data[10..18].copy_from_slice(&u64::MAX.to_le_bytes());
    h.svm.set_account(reserves_pda(), reserves).unwrap();
    let before = vault_and_reserves(&h);
    let statement = Statement { seq: 0, as_of_slot: 0, liabilities_total: 0, leaf_count: 0, root: [0; 32], treasury_claimed: 0 };
    expect_vault_refusal(h.send(&relayer, &[ix_vault_publish_reserves(&op.pubkey(), &statement)], &[&op]), 0, "MathOverflow", "seq + 1 overflows");
    assert_eq!(vault_and_reserves(&h), before);
    raised.insert("MathOverflow");
    // UnsupportedVersion: a Vault at layout version 2.
    let real = h.svm.get_account(&vault_pda()).unwrap();
    let mut v2 = real.clone();
    v2.data[8] = 2;
    h.svm.set_account(vault_pda(), v2).unwrap();
    expect_vault_refusal(h.send(&relayer, &[pay(1, 1, 0, None, &sink)], &[&op]), 0, "UnsupportedVersion", "vault version 2");
    h.svm.set_account(vault_pda(), real).unwrap();
    raised.insert("UnsupportedVersion");
    // InvalidProgramData: initialize naming another ProgramData.
    let mut fresh = Harness::uninitialized();
    let admin = fresh.admin.insecure_clone();
    expect_vault_refusal(fresh.send(&admin, &[ix_vault_initialize(&admin.pubkey(), &Address::new_unique(), &admin.pubkey(), &admin.pubkey())], &[]), 0, "InvalidProgramData", "InvalidProgramData");
    raised.insert("InvalidProgramData");
    let all: BTreeSet<&str> = VAULT_ERRORS.iter().map(|(n, _)| *n).collect();
    assert_eq!(raised, all, "every vault error was raised and named");
    // Positive control: the same payment from the restored accounts.
    h.send(&relayer, &[pay(1, 1, 0, None, &sink)], &[&op]).expect("restored vault pays");
}

#[test]
fn vault_spoofs_are_refused_and_the_vault_is_untouched() {
    let Vaulted { mut h, wallet, sink } = vault_with_funds(5 * LAMPORTS_PER_SOL);
    let relayer = h.relayer.insecure_clone();
    let op = h.operator.insecure_clone();
    let pay = ix_vault_pay(&op.pubkey(), None, &sink, pay_kind::WITHDRAWAL, 1_000, 0, reference(3));
    let real_vault = h.svm.get_account(&vault_pda()).unwrap();
    let real_reserves = h.svm.get_account(&reserves_pda()).unwrap();
    let before = vault_and_reserves(&h);
    let in_slot = |ix: &Instruction, slot: usize, key: Address| {
        let mut ix = ix.clone();
        ix.accounts[slot].pubkey = key;
        ix
    };

    // The vault's bytes at another address, owned by another program.
    let fake = Address::new_unique();
    let mut copy = real_vault.clone();
    copy.owner = Address::new_unique();
    h.svm.set_account(fake, copy).unwrap();
    expect_named_refusal(h.send(&relayer, &[in_slot(&pay, 2, fake)], &[&op]), 0, &vault_id(), "AccountOwnedByWrongProgram", anchor_code("AccountOwnedByWrongProgram"), "a fake vault, wrong owner");
    // The vault's bytes at another address, owned by the vault program: off its seeds.
    let fake = Address::new_unique();
    h.svm.set_account(fake, real_vault.clone()).unwrap();
    expect_named_refusal(h.send(&relayer, &[in_slot(&pay, 2, fake)], &[&op]), 0, &vault_id(), "ConstraintSeeds", anchor_code("ConstraintSeeds"), "a vault off its seeds");
    // Reserves in the vault slot: right owner, wrong discriminator. Then the vault in the reserves slot.
    expect_named_refusal(h.send(&relayer, &[in_slot(&pay, 2, reserves_pda())], &[&op]), 0, &vault_id(), "AccountDiscriminatorMismatch", anchor_code("AccountDiscriminatorMismatch"), "reserves as the vault");
    let statement = Statement { seq: 1, as_of_slot: 0, liabilities_total: 1, leaf_count: 1, root: [1; 32], treasury_claimed: 0 };
    let publish = ix_vault_publish_reserves(&op.pubkey(), &statement);
    expect_named_refusal(h.send(&relayer, &[in_slot(&publish, 2, vault_pda())], &[&op]), 0, &vault_id(), "AccountDiscriminatorMismatch", anchor_code("AccountDiscriminatorMismatch"), "the vault as reserves");
    // A deposit into a system account posing as the vault.
    let posing = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&posing, rent0);
    let deposit = ix_vault_deposit(&wallet.pubkey(), &Address::new_unique(), 1_000);
    expect_named_refusal(h.send(&wallet, &[in_slot(&deposit, 1, posing)], &[]), 0, &vault_id(), "AccountOwnedByWrongProgram", anchor_code("AccountOwnedByWrongProgram"), "a system account as the vault");
    assert_eq!(h.lamports(&posing), rent0);
    assert_eq!(vault_and_reserves(&h), before, "no spoof touched the vault or the reserves");

    // The real vault, one byte longer; at version 2; with a bump that is not its own.
    let mut longer = real_vault.clone();
    longer.data.push(0);
    longer.lamports = h.rent(VAULT_SIZE + 1) + 5 * LAMPORTS_PER_SOL;
    h.svm.set_account(vault_pda(), longer).unwrap();
    expect_vault_refusal(h.send(&relayer, &[pay.clone()], &[&op]), 0, "AccountMismatch", "a vault of the wrong size");
    let mut v2 = real_vault.clone();
    v2.data[8] = 2;
    h.svm.set_account(vault_pda(), v2).unwrap();
    expect_vault_refusal(h.send(&relayer, &[pay.clone()], &[&op]), 0, "UnsupportedVersion", "a vault at version 2");
    let mut bumped = real_vault.clone();
    bumped.data[9] = bumped.data[9].wrapping_sub(1);
    h.svm.set_account(vault_pda(), bumped).unwrap();
    expect_named_refusal(h.send(&relayer, &[pay.clone()], &[&op]), 0, &vault_id(), "ConstraintSeeds", anchor_code("ConstraintSeeds"), "a vault with another bump");
    h.svm.set_account(vault_pda(), real_vault.clone()).unwrap();
    // The real reserves, one byte longer; at version 2.
    let mut longer = real_reserves.clone();
    longer.data.push(0);
    longer.lamports = h.rent(RESERVES_SIZE + 1);
    h.svm.set_account(reserves_pda(), longer).unwrap();
    expect_vault_refusal(h.send(&relayer, &[publish.clone()], &[&op]), 0, "AccountMismatch", "reserves of the wrong size");
    let mut v2 = real_reserves.clone();
    v2.data[8] = 2;
    h.svm.set_account(reserves_pda(), v2).unwrap();
    expect_vault_refusal(h.send(&relayer, &[publish.clone()], &[&op]), 0, "UnsupportedVersion", "reserves at version 2");
    h.svm.set_account(reserves_pda(), real_reserves).unwrap();
    assert_eq!(vault_and_reserves(&h), before, "restored");

    // Positive controls from the real accounts.
    h.send(&relayer, &[pay], &[&op]).expect("honest payment");
    h.send(&relayer, &[publish], &[&op]).expect("honest statement");
    h.check_vault();
}

// ------------------------------------------------------------ reserves

#[test]
fn publish_reserves_stores_the_vault_as_measured_also_when_the_total_exceeds_it() {
    let Vaulted { mut h, wallet, sink } = vault_with_funds(7 * LAMPORTS_PER_SOL);
    let relayer = h.relayer.insecure_clone();
    let op = h.operator.insecure_clone();
    let slot = h.clock().slot;
    h.set_clock(slot, 1_800_000_000);
    let mut seq = 0;
    let mut publish = |h: &mut Harness, liabilities_total: u64, as_of_slot: u64| -> (Sent, Statement) {
        seq += 1;
        let statement = Statement { seq, as_of_slot, liabilities_total, leaf_count: seq as u32, root: sha256(&seq.to_le_bytes()), treasury_claimed: 250_000_000 };
        let vault_before = h.svm.get_account(&vault_pda()).unwrap();
        let sent = h.send(&relayer, &[ix_vault_publish_reserves(&op.pubkey(), &statement)], &[&op]).expect("publish");
        assert_eq!(h.svm.get_account(&vault_pda()).unwrap(), vault_before, "publishing writes nothing to the vault");
        (sent, statement)
    };
    let check = |h: &Harness, sent: &Sent, statement: &Statement, what: &str| {
        let independent = h.lamports(&vault_pda()) - h.rent(VAULT_SIZE);
        let r = h.reserves();
        let clock = h.clock();
        assert_eq!(r.vault_lamports, independent, "{what}: stored vault_lamports equals an independent read");
        assert_eq!(
            (r.seq, r.as_of_slot, r.liabilities_total, r.leaf_count, r.root, r.treasury_claimed, r.published_slot, r.published_at),
            (statement.seq, statement.as_of_slot, statement.liabilities_total, statement.leaf_count, statement.root, statement.treasury_claimed, clock.slot, clock.unix_timestamp),
            "{what}: the statement is stored as given"
        );
        assert_eq!(
            sent.vault_events,
            [VaultEvent::ReservesPublished {
                seq: statement.seq,
                as_of_slot: statement.as_of_slot,
                liabilities_total: statement.liabilities_total,
                leaf_count: statement.leaf_count,
                root: statement.root,
                treasury_claimed: statement.treasury_claimed,
                vault_lamports: independent,
                timestamp: clock.unix_timestamp,
            }],
            "{what}: the event carries the same statement"
        );
    };

    // Covered: the books owe less than the vault holds.
    let (sent, st) = publish(&mut h, 6 * LAMPORTS_PER_SOL, slot - 100);
    check(&h, &sent, &st, "covered");
    // A shortfall: the stated total exceeds the vault, and is recorded as it is.
    let (sent, st) = publish(&mut h, 9 * LAMPORTS_PER_SOL, slot - 100);
    check(&h, &sent, &st, "shortfall");
    assert!(h.reserves().liabilities_total > h.reserves().vault_lamports, "the shortfall is on chain");
    // After a payment the next statement measures the smaller vault.
    let op2 = op.insecure_clone();
    h.send(&relayer, &[ix_vault_pay(&op2.pubkey(), None, &sink, pay_kind::WITHDRAWAL, 2 * LAMPORTS_PER_SOL, 0, reference(5))], &[&op2]).unwrap();
    let (sent, st) = publish(&mut h, 5 * LAMPORTS_PER_SOL, slot);
    check(&h, &sent, &st, "after a payment");
    // Lamports sent straight to the vault are measured too (they belong to nobody in the books).
    h.send(&wallet, &[ix_system_transfer(&wallet.pubkey(), &vault_pda(), 12_345)], &[]).unwrap();
    let (sent, st) = publish(&mut h, 5 * LAMPORTS_PER_SOL, slot);
    check(&h, &sent, &st, "after an outside transfer");
    assert_eq!(h.reserves().vault_lamports, 5 * LAMPORTS_PER_SOL + 12_345);
    // An empty vault, a zero total: still a statement.
    let all = h.vault_lamports();
    h.send(&relayer, &[ix_vault_pay(&op2.pubkey(), None, &sink, pay_kind::WITHDRAWAL, all, 0, reference(6))], &[&op2]).unwrap();
    let (sent, st) = publish(&mut h, 0, slot);
    check(&h, &sent, &st, "empty vault");
    assert_eq!(h.reserves().vault_lamports, 0);
}

// ------------------------------------------------------------ the vault walk

#[test]
fn the_vault_moves_only_by_its_own_instructions_in_a_seeded_walk() {
    let mut h = Harness::new();
    let rent = h.rent(VAULT_SIZE);
    let rent0 = h.rent(0);
    let relayer = h.relayer.insecure_clone();
    let op = h.operator.insecure_clone();
    let wallets: Vec<Keypair> = (0..3).map(|_| Keypair::new()).collect();
    for w in &wallets {
        h.set_lamports(&w.pubkey(), 100_000 * LAMPORTS_PER_SOL);
    }
    let hats: Vec<Keypair> = (0..3).map(|_| Keypair::new()).collect();
    let sinks: Vec<Address> = (0..3).map(|_| Address::new_unique()).collect();
    for k in &sinks {
        h.set_lamports(k, rent0);
    }
    let mut model: u64 = 0; // vault lamports above rent, by this test's own bookkeeping
    let mut seq = 0u64;
    let mut last_as_of = 0u64;
    let mut seen: BTreeMap<&str, u32> = BTreeMap::new();
    let mut rng = Rng::new(0x5641554c54);
    for step in 0..400u64 {
        assert_eq!(h.vault_lamports(), model, "step {step}: the books and the account agree before");
        let slot = h.clock().slot + 1;
        h.svm.warp_to_slot(slot);
        let roll = rng.below(100);
        let (label, result, delta, emits): (&str, _, i128, bool) = match roll {
            0..=29 => {
                let amount = 10u64.pow(3 + rng.below(9) as u32) * (1 + rng.below(9));
                let wallet = wallets[rng.below(3) as usize].insecure_clone();
                ("deposit", h.deposit(&wallet, &Address::new_unique(), amount), amount as i128, true)
            }
            35..=39 => {
                // sweep: the hat's every lamport leaves; the relayer gets its fee, the vault the rest.
                let hat = hats[rng.below(3) as usize].insecure_clone();
                let fee = [0, 5_000, 10_000][rng.below(3) as usize];
                let mode = rng.below(4);
                let stray = if mode == 0 { fee } else { fee + 10u64.pow(3 + rng.below(6) as u32) * (1 + rng.below(9)) };
                h.set_lamports(&hat.pubkey(), stray);
                let relayer_slot = if fee > 0 { Some(relayer.pubkey()) } else { None };
                let relayer_before = h.lamports(&relayer.pubkey());
                let r = h.relay(&[ix_vault_sweep(&hat.pubkey(), relayer_slot, fee, reference(step))], &[&hat]);
                if let Ok(sent) = &r {
                    assert_eq!(h.lamports(&hat.pubkey()), 0, "step {step}: a swept hat holds nothing");
                    assert_eq!(h.lamports(&relayer.pubkey()) + sent.meta.fee, relayer_before + fee, "step {step}: the relayer got exactly its fee");
                    assert!(matches!(&sent.vault_events[..], [VaultEvent::Swept { payer, amount, relayer_fee, .. }] if *payer == hat.pubkey() && *amount == stray - fee && *relayer_fee == fee), "step {step}: Swept as measured");
                    if fee > 0 {
                        *seen.entry("sweep_with_relayer_fee").or_default() += 1;
                    }
                    if stray == fee {
                        *seen.entry("sweep_of_exactly_the_fee").or_default() += 1;
                    }
                }
                ("sweep", r, (stray - fee) as i128, true)
            }
            30..=34 => {
                let hat = hats[rng.below(3) as usize].insecure_clone();
                let stray = 10u64.pow(4 + rng.below(5) as u32) * (1 + rng.below(9));
                h.set_lamports(&hat.pubkey(), stray);
                // The relayer's fee varies with the amount (stray is at least 10,000 per unit of its last
                // factor, so the vault's share is never zero); the vault gets stray less the fee.
                let fee = [0, 5_000, 10_000][(stray % 3) as usize];
                let relayer_slot = if fee > 0 { Some(relayer.pubkey()) } else { None };
                let r = h.relay(&[ix_vault_return_funds(&hat.pubkey(), relayer_slot, stray - fee, fee)], &[&hat]);
                if r.is_ok() && fee > 0 {
                    *seen.entry("return_funds_with_relayer_fee").or_default() += 1;
                }
                ("return_funds", r, (stray - fee) as i128, true)
            }
            40..=44 => {
                let wallet = wallets[rng.below(3) as usize].insecure_clone();
                let amount = 1 + rng.below(LAMPORTS_PER_SOL);
                ("outside_transfer", h.send(&wallet, &[ix_system_transfer(&wallet.pubkey(), &vault_pda(), amount)], &[]), amount as i128, false)
            }
            45..=89 => {
                let kind = pay_kind::ALL[rng.below(5) as usize];
                let fee = [0, 5_000, 10_000][rng.below(3) as usize];
                let recipient = sinks[rng.below(3) as usize];
                let mode = rng.below(10);
                let (label, amount) = if model == 0 || mode == 0 {
                    ("refused_insufficient", model + 1)
                } else if mode == 1 && model > fee {
                    ("drained_to_rent", model - fee)
                } else {
                    let amount = 1 + rng.below(std::cmp::max(1, model / 2));
                    (["pay_fund_holder", "pay_withdrawal", "pay_treasury", "pay_operator", "pay_fund_wrapped"][kind as usize], amount)
                };
                let fee = if label == "refused_insufficient" { 0 } else if amount + fee > model { 0 } else { fee };
                let relayer_slot = if fee > 0 { Some(relayer.pubkey()) } else { None };
                let ix = ix_vault_pay(&op.pubkey(), relayer_slot, &recipient, kind, amount, fee, reference(step));
                let r = h.relay(&[ix], &[&op]);
                if r.is_ok() && fee > 0 {
                    *seen.entry("pay_with_relayer_fee").or_default() += 1;
                }
                (label, r, -((amount + fee) as i128), true)
            }
            _ => {
                let as_of = last_as_of + rng.below(slot - last_as_of + 1);
                let liabilities_total = rng.below(2 * model + 2);
                let label = if liabilities_total > model { "shortfall_published" } else { "publish" };
                let statement = Statement { seq: seq + 1, as_of_slot: as_of, liabilities_total, leaf_count: rng.below(1_000) as u32, root: sha256(&step.to_le_bytes()), treasury_claimed: rng.below(LAMPORTS_PER_SOL) };
                let r = h.publish(&statement);
                if r.is_ok() {
                    seq += 1;
                    last_as_of = as_of;
                    assert_eq!(h.reserves().vault_lamports, model, "step {step}: the statement measured the vault");
                }
                (label, r, 0, true)
            }
        };
        match &result {
            Ok(sent) => {
                model = (model as i128 + delta) as u64;
                assert_eq!(sent.vault_events.len(), usize::from(emits), "step {step} {label}: vault events");
                if emits {
                    assert_eq!(sent.vault_delta_by_events(), delta, "step {step} {label}: the event accounts for the change");
                    let after = sent.vault_events[0].vault_lamports_after().expect("a figure");
                    assert_eq!(after, h.vault_lamports(), "step {step} {label}: the event's vault figure equals the account");
                }
                if label == "drained_to_rent" {
                    assert_eq!(h.lamports(&vault_pda()), rent, "step {step}: drained to exactly the rent-exempt minimum");
                }
            }
            Err(failed) => {
                assert_eq!(label, "refused_insufficient", "step {step}: unexpected refusal {:?} {:#?}", failed.err, failed.meta.logs);
                assert_eq!(custom_error(&result), Some((0, vault_code("InsufficientVault"))), "step {step}");
            }
        }
        assert!(h.lamports(&vault_pda()) >= rent, "step {step}: never below rent");
        assert_eq!(h.vault_lamports(), model, "step {step} {label}: vault lamports == before + deposits + returns + sweeps - payments - relayer fees");
        *seen.entry(label).or_default() += 1;
        h.check_vault();
    }
    for regime in [
        "deposit",
        "return_funds",
        "return_funds_with_relayer_fee",
        "sweep",
        "sweep_with_relayer_fee",
        "sweep_of_exactly_the_fee",
        "outside_transfer",
        "pay_fund_holder",
        "pay_withdrawal",
        "pay_treasury",
        "pay_operator",
        "pay_fund_wrapped",
        "pay_with_relayer_fee",
        "drained_to_rent",
        "refused_insufficient",
        "publish",
        "shortfall_published",
    ] {
        assert!(seen.get(regime).copied().unwrap_or(0) > 0, "walk never reached {regime}: {seen:?}");
    }
}

// ------------------------------------------------------------ sweep

/// The vault as a sweep's payer. The vault is a PDA and cannot sign a transaction, so this runs
/// with signature checks off, where the message can mark it as a signer: the program still refuses
/// it by name before moving anything, and the same sweep by a real hat lands.
#[test]
fn sweep_refuses_the_vault_as_its_payer_even_when_it_is_marked_as_a_signer() {
    let mut h = Harness::uninitialized_without_sigverify();
    let payer = h.relayer.pubkey();
    let authority = h.admin.pubkey();
    let pd = h.vault_program_data;
    let operator = h.operator.pubkey();
    h.send_unsigned(&payer, &[ix_vault_initialize(&authority, &pd, &authority, &operator)]).unwrap();
    let funder = Keypair::new();
    h.set_lamports(&funder.pubkey(), 10 * LAMPORTS_PER_SOL);
    h.deposit(&funder, &Address::new_unique(), LAMPORTS_PER_SOL).unwrap();
    let before = vault_and_reserves(&h);
    expect_vault_refusal(h.send_unsigned(&payer, &[ix_vault_sweep(&vault_pda(), None, 0, reference(1))]), 0, "AccountMismatch", "the vault as the payer");
    assert_eq!(vault_and_reserves(&h), before, "the vault is unchanged");
    let hat = Address::new_unique();
    h.set_lamports(&hat, 1_000_000);
    let sent = h.send_unsigned(&payer, &[ix_vault_sweep(&hat, None, 0, reference(1))]).expect("a hat's sweep");
    assert!(matches!(&sent.vault_events[..], [VaultEvent::Swept { amount: 1_000_000, relayer_fee: 0, .. }]));
    assert_eq!(h.vault_lamports(), LAMPORTS_PER_SOL + 1_000_000);
}

/// A sweep by a payer that holds nothing and owes no fee moves nothing and still emits Swept with
/// amount zero (a router buy that spent every lamport it was paid). The ledger writes no row for it.
#[test]
fn a_sweep_of_nothing_emits_a_zero_amount_and_moves_nothing() {
    let mut h = Harness::new();
    let hat = Keypair::new();
    let before = h.vault_lamports();
    let sent = h.relay(&[ix_vault_sweep(&hat.pubkey(), None, 0, reference(2))], &[&hat]).expect("an empty sweep");
    assert!(matches!(&sent.vault_events[..], [VaultEvent::Swept { payer, amount: 0, relayer_fee: 0, .. }] if *payer == hat.pubkey()));
    assert_eq!(h.vault_lamports(), before);
    assert_eq!(h.lamports(&hat.pubkey()), 0);
}
