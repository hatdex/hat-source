//! The HatDex exchange program on its built bytes, in LiteSVM with the mainnet feature set,
//! plus the shared vectors of both programs. What each test pins is named in its title;
//! refusals are asserted by program and error with a positive control and the target shown
//! unchanged.

use hatdex_program_tests::*;
use solana_account::Account;
use solana_address::Address;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::collections::BTreeMap;

fn s(v: &serde_json::Value) -> &str {
    v.as_str().expect("string")
}
fn n(v: &serde_json::Value) -> u64 {
    s(v).parse().expect("decimal string")
}
fn bytes16(v: &serde_json::Value) -> [u8; 16] {
    unhex(s(v)).try_into().expect("16 bytes")
}
fn bytes32(v: &serde_json::Value) -> [u8; 32] {
    unhex(s(v)).try_into().expect("32 bytes")
}

// ------------------------------------------------------------ vectors

#[test]
fn addresses_equal_the_contract_vectors() {
    let v = vectors("pda.json");
    assert_eq!(s(&v["hatdexProgram"]), HATDEX_PROGRAM_ID);
    assert_eq!(s(&v["vaultProgram"]), VAULT_PROGRAM_ID);
    let check = |found: (Address, u8), key: &str| {
        assert_eq!(found.0.to_string(), s(&v[key]["address"]), "{key} address");
        assert_eq!(found.1 as u64, v[key]["bump"].as_u64().unwrap(), "{key} bump");
    };
    check(pda(&[b"config"], &hatdex_id()), "config");
    check(pda(&[b"__event_authority"], &hatdex_id()), "eventAuthority");
    let coin_id = unhex(s(&v["coinId"]));
    let mint = pda(&[b"mint", &coin_id], &hatdex_id());
    check(mint, "mint");
    check(pda(&[b"market", mint.0.as_ref()], &hatdex_id()), "market");
    check(pda(&[b"base_vault", mint.0.as_ref()], &hatdex_id()), "baseVault");
    let hat = addr(s(&v["hat"]));
    check(pda(&[b"position", mint.0.as_ref(), hat.as_ref()], &hatdex_id()), "position");
    check(pda(&[b"vault"], &vault_id()), "vault");
    check(pda(&[b"reserves"], &vault_id()), "reserves");
    check(pda(&[b"__event_authority"], &vault_id()), "vaultEventAuthority");
    // The harness's own derivations agree with the vectors.
    assert_eq!(vault_pda().to_string(), s(&v["vault"]["address"]));
    assert_eq!(reserves_pda().to_string(), s(&v["reserves"]["address"]));
    assert_eq!(vault_event_authority().to_string(), s(&v["vaultEventAuthority"]["address"]));
    assert_eq!(hat, sample_address("hat"), "the vectors' hat is the sample address 'hat'");
}

#[test]
fn instruction_bytes_equal_the_contract_vectors() {
    let v = vectors("instructions.json");
    let some = Address::new_unique();
    let mut seen = 0;
    for case in v["hatdex"].as_array().unwrap() {
        let name = s(&case["name"]);
        let a = &case["args"];
        let data = match name {
            "initialize_config" => ix_initialize_config(&some, &some, &addr(s(&a["admin"])), &addr(s(&a["feeRecipient"])), a["tradeFeeBps"].as_u64().unwrap() as u16, n(&a["defaultVirtualQuote"])).data,
            n if n.starts_with("update_config") => ix_update_config(
                &some,
                &ConfigUpdate {
                    admin: a["admin"].as_str().map(addr),
                    fee_recipient: a["feeRecipient"].as_str().map(addr),
                    trade_fee_bps: a["tradeFeeBps"].as_u64().map(|x| x as u16),
                    default_virtual_quote: a["defaultVirtualQuote"].as_str().map(|x| x.parse().unwrap()),
                },
            )
            .data,
            "create_coin" => {
                let coin_id = bytes16(&a["coinId"]);
                let metadata_hash = bytes32(&a["metadataHash"]);
                ix_create_coin(&some, None, &CoinArgs { coin_id, name: s(&a["name"]), symbol: s(&a["symbol"]), uri: s(&a["uri"]), metadata_hash, relayer_fee: n(&a["relayerFee"]) }).data
            }
            "buy" => ix_buy(&some, None, &some, n(&a["quoteIn"]), n(&a["minBaseOut"]), n(&a["relayerFee"])).data,
            "sell" => ix_sell(&some, None, &some, n(&a["baseIn"]), n(&a["minQuoteOut"]), n(&a["relayerFee"])).data,
            "withdraw_quote" => ix_withdraw_quote(&some, None, &some, &some, n(&a["amount"]), n(&a["relayerFee"])).data,
            "collect_fees" => ix_collect_fees(&some, &some).data,
            n if n.starts_with("withdraw_quote_all") => ix_withdraw_quote_all(&some, None, &some, &some, n_of(&a["relayerFee"])).data,
            other => panic!("unexpected vector {other}"),
        };
        assert_eq!(hex(&data), s(&case["data"]), "{name}");
        seen += 1;
    }
    assert_eq!(seen, 10, "every exchange instruction vector, withdraw_quote_all included");
    let mut seen = 0;
    for case in v["vault"].as_array().unwrap() {
        let name = s(&case["name"]);
        let a = &case["args"];
        let data = match name {
            "initialize" => ix_vault_initialize(&some, &some, &addr(s(&a["admin"])), &addr(s(&a["operator"]))).data,
            n if n.starts_with("update_authorities") => ix_vault_update_authorities(&some, a["admin"].as_str().map(addr), a["operator"].as_str().map(addr)).data,
            "deposit" => ix_vault_deposit(&some, &addr(s(&a["account"])), n(&a["amount"])).data,
            "return_funds" => ix_vault_return_funds(&some, None, n(&a["amount"]), n(&a["relayerFee"])).data,
            "sweep" => {
                let reference = bytes16(&a["reference"]);
                assert_eq!(hex(&reference), s(&a["clientRef"]).replace('-', ""), "sweep: the reference is the clientRef's 16 bytes");
                ix_vault_sweep(&some, None, n(&a["relayerFee"]), reference).data
            }
            n if n.starts_with("pay") => {
                let reference = bytes16(&a["reference"]);
                assert_eq!(hex(&reference), s(&a["clientRef"]).replace('-', ""), "{n}: the reference is the clientRef's 16 bytes");
                ix_vault_pay(&some, None, &some, a["kind"].as_u64().unwrap() as u8, n_of(&a["amount"]), n_of(&a["relayerFee"]), reference).data
            }
            "publish_reserves" => ix_vault_publish_reserves(
                &some,
                &Statement {
                    seq: n(&a["seq"]),
                    as_of_slot: n(&a["asOfSlot"]),
                    liabilities_total: n(&a["liabilitiesTotal"]),
                    leaf_count: a["leafCount"].as_u64().unwrap() as u32,
                    root: bytes32(&a["root"]),
                    treasury_claimed: n(&a["treasuryClaimed"]),
                },
            )
            .data,
            other => panic!("unexpected vault vector {other}"),
        };
        assert_eq!(hex(&data), s(&case["data"]), "vault {name}");
        seen += 1;
    }
    assert_eq!(seen, 9, "every vault instruction vector, sweep and pay (fund_wrapped) included");
}

fn n_of(v: &serde_json::Value) -> u64 {
    n(v)
}

#[test]
fn account_and_event_layouts_equal_the_contract_vectors() {
    let v = vectors("accounts.json");
    let sizes = &v["sizes"];
    assert_eq!(
        [sizes["config"].as_u64(), sizes["market"].as_u64(), sizes["position"].as_u64(), sizes["vault"].as_u64(), sizes["reserves"].as_u64()],
        [Some(CONFIG_SIZE as u64), Some(MARKET_SIZE as u64), Some(POSITION_SIZE as u64), Some(VAULT_SIZE as u64), Some(RESERVES_SIZE as u64)]
    );
    let c = read_config(&unhex(s(&v["config"]["data"])));
    assert_eq!(c.admin.to_string(), s(&v["config"]["fields"]["admin"]));
    assert_eq!(c.coin_count, v["config"]["fields"]["coinCount"].as_str().unwrap().parse::<u64>().unwrap());
    let m = read_market(&unhex(s(&v["market"]["data"])));
    let mf = &v["market"]["fields"];
    assert_eq!(m.mint.to_string(), s(&mf["mint"]));
    assert_eq!(m.creator_hat.to_string(), s(&mf["creatorHat"]));
    assert_eq!(m.base_reserve, n(&mf["baseReserve"]));
    assert_eq!(m.volume_quote.to_string(), s(&mf["volumeQuote"]));
    assert_eq!(hex(&m.coin_id), s(&mf["coinId"]));
    let p = read_position(&unhex(s(&v["position"]["data"])));
    assert_eq!(p.base_amount, n(&v["position"]["fields"]["baseAmount"]));
    assert_eq!(p.hat.to_string(), s(&v["position"]["fields"]["hat"]));

    // Vault and Reserves: read at the contract offsets and written back to the same bytes.
    let vd = unhex(s(&v["vault"]["data"]));
    let vf = &v["vault"]["fields"];
    let vault = read_vault(&vd);
    assert_eq!(
        vault,
        VaultView { version: 1, bump: vf["bump"].as_u64().unwrap() as u8, admin: addr(s(&vf["admin"])), operator: addr(s(&vf["operator"])) }
    );
    assert_eq!(hex(&encode_vault(&vault)), hex(&vd), "Vault re-encodes byte for byte");
    let rd = unhex(s(&v["reserves"]["data"]));
    let rf = &v["reserves"]["fields"];
    let reserves = read_reserves(&rd);
    assert_eq!(
        reserves,
        ReservesView {
            version: 1,
            bump: rf["bump"].as_u64().unwrap() as u8,
            seq: n(&rf["seq"]),
            as_of_slot: n(&rf["asOfSlot"]),
            liabilities_total: n(&rf["liabilitiesTotal"]),
            leaf_count: rf["leafCount"].as_u64().unwrap() as u32,
            root: bytes32(&rf["root"]),
            treasury_claimed: n(&rf["treasuryClaimed"]),
            vault_lamports: n(&rf["vaultLamports"]),
            published_slot: n(&rf["publishedSlot"]),
            published_at: s(&rf["publishedAt"]).parse().unwrap(),
        }
    );
    assert_eq!(hex(&encode_reserves(&reserves)), hex(&rd), "Reserves re-encodes byte for byte");

    let e = vectors("events.json");
    let mut names = vec![];
    for case in e["events"].as_array().unwrap() {
        let data = unhex(s(&case["data"]));
        let event = decode_event(&data).unwrap_or_else(|| panic!("{} decodes", s(&case["name"])));
        names.push(match event {
            Event::CoinCreated { .. } => "CoinCreated",
            Event::Trade(_) => "Trade",
            Event::QuoteWithdrawn { .. } => "QuoteWithdrawn",
            Event::FeesCollected { .. } => "FeesCollected",
            Event::ConfigUpdated { .. } => "ConfigUpdated",
        });
        if s(&case["name"]).contains("to the vault") {
            assert!(
                matches!(event, Event::QuoteWithdrawn { destination, relayer_fee: 0, position_closed: true, .. } if destination == sample_address("vault")),
                "sale proceeds to the vault: {event:?}"
            );
        }
    }
    assert_eq!(names, ["CoinCreated", "Trade", "QuoteWithdrawn", "FeesCollected", "ConfigUpdated", "QuoteWithdrawn"]);

    let mut names = vec![];
    for case in e["vaultEvents"].as_array().unwrap() {
        let data = unhex(s(&case["data"]));
        let event = decode_vault_event(&data).unwrap_or_else(|| panic!("{} decodes", s(&case["name"])));
        assert_eq!(hex(&encode_vault_event(&event)), hex(&data), "{} re-encodes byte for byte", s(&case["name"]));
        names.push(match &event {
            VaultEvent::Deposited { .. } => "Deposited",
            VaultEvent::FundsReturned { .. } => "FundsReturned",
            VaultEvent::Paid { .. } => "Paid",
            VaultEvent::ReservesPublished { .. } => "ReservesPublished",
            VaultEvent::AuthoritiesUpdated { .. } => "AuthoritiesUpdated",
            VaultEvent::Swept { .. } => "Swept",
        });
    }
    assert_eq!(names, ["Deposited", "FundsReturned", "Swept", "Paid", "ReservesPublished", "AuthoritiesUpdated"]);
}

#[test]
fn error_numbers_equal_the_contract_sources() {
    let exchange = contract_error_table("errors.ts", "HATDEX_ERROR");
    let expected: Vec<(String, u32)> = HATDEX_ERRORS.iter().map(|(n, c)| (n.to_string(), *c)).collect();
    assert_eq!(exchange, expected, "exchange errors: errors.ts HATDEX_ERROR, in order");
    let vault = contract_error_table("vault.ts", "VAULT_ERROR");
    let expected: Vec<(String, u32)> = VAULT_ERRORS.iter().map(|(n, c)| (n.to_string(), *c)).collect();
    assert_eq!(vault, expected, "vault errors: vault.ts VAULT_ERROR, in order");
    // The named constants the older tests use agree with the table.
    for (name, code) in [
        ("Unauthorized", hatdex_err::UNAUTHORIZED),
        ("ZeroAmount", hatdex_err::ZERO_AMOUNT),
        ("InsufficientCredit", hatdex_err::INSUFFICIENT_CREDIT),
        ("AccountMismatch", hatdex_err::ACCOUNT_MISMATCH),
        ("UnsupportedVersion", hatdex_err::UNSUPPORTED_VERSION),
    ] {
        assert_eq!(hatdex_code(name), code, "{name}");
    }
}

// ------------------------------------------------------------ create

/// Parses the Token-2022 TLV extensions after the 166-byte base of a mint.
fn mint_extensions(data: &[u8]) -> Vec<(u16, Vec<u8>)> {
    assert_eq!(data[165], 1, "account type is Mint");
    let mut out = vec![];
    let mut at = 166;
    while at + 4 <= data.len() {
        let kind = u16::from_le_bytes([data[at], data[at + 1]]);
        let len = u16::from_le_bytes([data[at + 2], data[at + 3]]) as usize;
        if kind == 0 {
            break;
        }
        out.push((kind, data[at + 4..at + 4 + len].to_vec()));
        at += 4 + len;
    }
    out
}

#[test]
fn create_coin_makes_a_confined_mint_vault_and_market() {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let args = coin_args("confined");
    let need = h.create_cost(&args);
    h.set_lamports(&creator.pubkey(), need);
    let sent = h.relay(&[ix_create_coin(&creator.pubkey(), None, &args)], &[&creator]).expect("create");
    let mint = mint_pda(&args.coin_id);
    let market_key = market_pda(&mint);

    let mint_account = h.svm.get_account(&mint).unwrap();
    assert_eq!(mint_account.owner, token_2022_id());
    let d = &mint_account.data;
    assert_eq!(d[..4], [0, 0, 0, 0], "no mint authority");
    assert_eq!(u64::from_le_bytes(d[36..44].try_into().unwrap()), BASE_SUPPLY, "supply");
    assert_eq!(d[44], 6, "decimals");
    assert_eq!(d[45], 1, "initialised");
    assert_eq!(d[46..50], [0, 0, 0, 0], "no freeze authority");
    let extensions = mint_extensions(d);
    let kinds: Vec<u16> = extensions.iter().map(|(k, _)| *k).collect();
    assert_eq!(kinds, [18, 19], "MetadataPointer and TokenMetadata only");
    let pointer = &extensions[0].1;
    assert!(pointer[..32].iter().all(|b| *b == 0), "metadata pointer has no authority");
    assert_eq!(&pointer[32..64], mint.as_ref(), "metadata pointer points at the mint");
    let metadata = &extensions[1].1;
    assert!(metadata[..32].iter().all(|b| *b == 0), "metadata has no update authority");
    assert_eq!(&metadata[32..64], mint.as_ref());
    let name_len = u32::from_le_bytes(metadata[64..68].try_into().unwrap()) as usize;
    assert_eq!(&metadata[68..68 + name_len], b"Top Hat");
    assert_eq!(d.len(), 234 + 4 + 80 + args.name.len() + args.symbol.len() + args.uri.len());
    assert_eq!(mint_account.lamports, h.rent(d.len()), "mint rent-exempt at its final size");

    let vault = h.svm.get_account(&base_vault_pda(&mint)).unwrap();
    assert_eq!(vault.owner, token_2022_id());
    assert_eq!(&vault.data[..32], mint.as_ref());
    assert_eq!(&vault.data[32..64], market_key.as_ref(), "vault owner is the market");
    assert_eq!(h.token_amount(&base_vault_pda(&mint)), BASE_SUPPLY);

    let m = h.market(&mint);
    assert_eq!((m.version, m.decimals, m.trade_fee_bps), (1, 6, 100));
    assert_eq!(m.creator_hat, creator.pubkey());
    assert_eq!((m.base_reserve, m.quote_reserve, m.fees_unclaimed, m.positions_count), (BASE_SUPPLY, 0, 0, 0));
    assert_eq!(m.virtual_quote, DEFAULT_VIRTUAL_QUOTE);
    assert_eq!(m.coin_id, args.coin_id);
    assert_eq!(m.metadata_hash, args.metadata_hash);
    assert_eq!(h.config().coin_count, 1);
    assert_eq!(h.lamports(&creator.pubkey()), 0, "the creating hat spent exactly the rents");
    assert!(matches!(&sent.events[..], [Event::CoinCreated { name, base_supply, .. }] if name == "Top Hat" && *base_supply == BASE_SUPPLY));
    h.check_invariants(&mint);
}

// ------------------------------------------------------------ curve vectors

fn expected_error(code: &str, side: &str) -> u32 {
    match (code, side) {
        ("zero_amount", _) => hatdex_err::ZERO_AMOUNT,
        ("trade_too_small", _) => hatdex_err::TRADE_TOO_SMALL,
        ("insufficient_reserve", _) => hatdex_err::MATH_OVERFLOW,
        ("invalid_state", "sell") => hatdex_err::INSUFFICIENT_POSITION,
        other => panic!("no program error for curve error {other:?}"),
    }
}

/// Runs one curve case on the program and compares it with the vector.
fn run_curve_case(h: &mut Harness, hat: &Keypair, mint: &Address, case: &serde_json::Value) {
    let name = s(&case["name"]);
    let state = &case["state"];
    let before = h.market(mint);
    assert_eq!(before.quote_reserve, n(&state["quoteReserve"]), "{name}: state quoteReserve");
    assert_eq!(before.base_reserve, n(&state["baseReserve"]), "{name}: state baseReserve");
    assert_eq!(before.trade_fee_bps as u64, state["tradeFeeBps"].as_u64().unwrap(), "{name}: state fee");
    let side = s(&case["side"]);
    let result = if side == "buy" {
        let quote_in = n(&case["quoteIn"]);
        h.buy(hat, mint, quote_in)
    } else {
        h.sell(hat, mint, n(&case["baseIn"]))
    };
    if case["ok"].as_bool().unwrap() {
        let sent = result.unwrap_or_else(|e| panic!("{name}: {:?} {:#?}", e.err, e.meta.logs));
        let trade = match &sent.events[..] {
            [Event::Trade(t)] => t.clone(),
            other => panic!("{name}: events {other:?}"),
        };
        if side == "buy" {
            assert_eq!(trade.base_amount, n(&case["baseOut"]), "{name}: baseOut");
            assert_eq!(trade.fee, n(&case["fee"]), "{name}: fee");
            assert_eq!(trade.quote_net, n(&case["quoteNet"]), "{name}: quoteNet");
        } else {
            assert_eq!(trade.quote_gross, n(&case["quoteGross"]), "{name}: quoteGross");
            assert_eq!(trade.fee, n(&case["fee"]), "{name}: fee");
            assert_eq!(trade.quote_net, n(&case["quoteAfterFee"]), "{name}: quoteAfterFee");
        }
        let after = h.market(mint);
        assert_eq!(after.quote_reserve, n(&case["after"]["quoteReserve"]), "{name}: after quoteReserve");
        assert_eq!(after.base_reserve, n(&case["after"]["baseReserve"]), "{name}: after baseReserve");
    } else {
        let code = expected_error(s(&case["error"]), side);
        expect_refusal(result, 0, code, name);
        assert_eq!(h.market(mint), before, "{name}: market unchanged by the refusal");
    }
    h.check_invariants(mint);
}

#[test]
fn every_named_curve_case_holds_through_the_program() {
    let v = vectors("curve.json");
    for case in v["named"].as_array().unwrap() {
        let mut h = Harness::new();
        let fee = case["state"]["tradeFeeBps"].as_u64().unwrap() as u16;
        if fee != DEFAULT_FEE_BPS {
            let admin = h.admin.insecure_clone();
            let update = ConfigUpdate { admin: None, fee_recipient: None, trade_fee_bps: Some(fee), default_virtual_quote: None };
            h.send(&admin, &[ix_update_config(&admin.pubkey(), &update)], &[]).expect("update fee");
        }
        let creator = Keypair::new();
        let mint = h.create_coin(&creator, s(&case["name"]));
        let trader = Keypair::new();
        if n(&case["state"]["quoteReserve"]) > 0 {
            // The named sells start from the state after one buy of 1 SOL.
            h.buy(&trader, &mint, LAMPORTS_PER_SOL).expect("buy of 1 SOL");
        }
        run_curve_case(&mut h, &trader, &mint, case);
    }
}

#[test]
fn the_seeded_curve_walk_replays_step_by_step() {
    let v = vectors("curve.json");
    let mut h = Harness::new();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "walk");
    let trader = Keypair::new();
    let mut ok = 0;
    let mut refused = 0;
    for case in v["walk"].as_array().unwrap() {
        run_curve_case(&mut h, &trader, &mint, case);
        if case["ok"].as_bool().unwrap() {
            ok += 1
        } else {
            refused += 1
        }
    }
    let end = h.market(&mint);
    assert_eq!(end.quote_reserve, n(&v["walkEnd"]["quoteReserve"]));
    assert_eq!(end.base_reserve, n(&v["walkEnd"]["baseReserve"]));
    assert!(ok > 200 && refused > 0, "walk reached trades and refusals: {ok} ok, {refused} refused");
}

// ------------------------------------------------------------ invariants walk

/// Credit and rent a withdrawal moved into the vault, by the account.
fn vault_gain(h: &Harness, before: u64) -> u64 {
    h.lamports(&vault_pda()) - before
}

#[test]
fn money_invariants_hold_after_every_instruction_of_a_multi_hat_walk() {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "multi");
    let hats: Vec<Keypair> = (0..4).map(|_| Keypair::new()).collect();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    let vault = vault_pda();
    let rent_position = h.rent(POSITION_SIZE);
    let mut rng = Rng::new(0x48617444);
    let mut seen: BTreeMap<&str, u32> = BTreeMap::new();
    let mut closed_once = [false; 4];
    for step in 0..500 {
        let i = rng.below(4) as usize;
        let hat = hats[i].insecure_clone();
        let key = hat.pubkey();
        let position = h.position(&mint, &key);
        let before = (h.market(&mint), position.clone());
        let vault_before = h.lamports(&vault);
        let roll = rng.below(100);
        let sweep = rng.below(2) == 0;
        let (label, result) = match (&position, roll) {
            (_, 0..=4) => ("dust_refusal", h.buy(&hat, &mint, 1)),
            (None, _) => {
                let quote_in = 10u64.pow(4 + rng.below(7) as u32) * (1 + rng.below(9));
                (if closed_once[i] { "reentry_after_close" } else { "first_buy" }, h.buy(&hat, &mint, quote_in))
            }
            (Some(p), 5..=44) => {
                let quote_in = 10u64.pow(4 + rng.below(7) as u32) * (1 + rng.below(9));
                (if p.base_amount > 0 { "repeat_buy" } else { "buy_on_credit_only_position" }, h.buy(&hat, &mint, quote_in))
            }
            (Some(p), 45..=69) if p.base_amount > 1 => {
                let base_in = 1 + rng.below(p.base_amount - 1);
                if sweep {
                    // The SELL sequence: the sale and its proceeds to the vault, one transaction.
                    let ixs = [ix_sell(&key, None, &mint, base_in, 0, 0), ix_withdraw_quote_all(&key, None, &mint, &vault, 0)];
                    ("sale_and_sweep_partial", h.relay(&ixs, &[&hat]))
                } else {
                    ("partial_sell", h.sell(&hat, &mint, base_in))
                }
            }
            (Some(p), 70..=84) if p.base_amount > 0 => {
                if sweep {
                    let ixs = [ix_sell(&key, None, &mint, p.base_amount, 0, 0), ix_withdraw_quote_all(&key, None, &mint, &vault, 0)];
                    let r = h.relay(&ixs, &[&hat]);
                    if r.is_ok() {
                        closed_once[i] = true;
                    }
                    ("sale_and_sweep_full_with_close", r)
                } else {
                    ("full_sell", h.sell(&hat, &mint, p.base_amount))
                }
            }
            (Some(p), _) if p.quote_credit > 0 || p.base_amount == 0 => {
                let closes = p.base_amount == 0;
                let r = if sweep {
                    h.relay(&[ix_withdraw_quote_all(&key, None, &mint, &vault, 0)], &[&hat])
                } else {
                    h.relay(&[ix_withdraw_quote(&key, None, &mint, &sink, p.quote_credit, 0)], &[&hat])
                };
                if closes && r.is_ok() {
                    closed_once[i] = true;
                }
                let label = match (sweep, closes) {
                    (true, true) => "withdraw_all_with_close",
                    (true, false) => "withdraw_all_keeping_coins",
                    (false, true) => "settle_with_close",
                    (false, false) => "settle_keeping_coins",
                };
                (label, r)
            }
            (Some(_), _) => ("dust_refusal", h.buy(&hat, &mint, 2)),
        };
        match &result {
            Ok(sent) => {
                *seen.entry(label).or_default() += 1;
                if label.starts_with("sale_and_sweep") || label.starts_with("withdraw_all") {
                    // Whatever the position held as credit went to the vault, rent too when it closed.
                    let after = h.position(&mint, &key);
                    assert!(after.as_ref().map_or(true, |p| p.quote_credit == 0), "step {step} {label}: no credit left");
                    let credited = match sent.events.iter().find(|e| matches!(e, Event::Trade(_))) {
                        Some(Event::Trade(t)) => t.quote_net,
                        _ => 0,
                    };
                    let expected = before.1.as_ref().map_or(0, |p| p.quote_credit) + credited + if after.is_none() { rent_position } else { 0 };
                    assert_eq!(vault_gain(&h, vault_before), expected, "step {step} {label}: the vault gained the credit");
                    assert_eq!(sent.vault_delta_by_events(), expected as i128, "step {step} {label}: and its events say so");
                } else {
                    assert_eq!(h.lamports(&vault), vault_before, "step {step} {label}: the vault is untouched");
                }
            }
            Err(_) => {
                let code = custom_error(&result);
                assert_eq!(code.map(|c| c.1), Some(hatdex_err::TRADE_TOO_SMALL), "step {step} {label}: {:?}", result.as_ref().err().map(|e| &e.meta.logs));
                assert_eq!((h.market(&mint), h.position(&mint, &key)), before, "step {step}: a refusal changes nothing");
                *seen.entry("dust_refusal").or_default() += 1;
            }
        }
        h.check_invariants(&mint);
        h.check_vault();
        if result.is_ok() {
            assert_eq!(h.lamports(&key), 0, "step {step} {label}: the hat ends at zero");
        } else {
            // A refused buy moved nothing; undo the harness's funding of the hat, as a
            // refused relayed transaction never lands its vault payment either.
            h.set_lamports(&key, 0);
        }
    }
    for regime in [
        "first_buy",
        "repeat_buy",
        "partial_sell",
        "full_sell",
        "settle_with_close",
        "reentry_after_close",
        "dust_refusal",
        "sale_and_sweep_partial",
        "sale_and_sweep_full_with_close",
        "withdraw_all_with_close",
    ] {
        assert!(seen.get(regime).copied().unwrap_or(0) > 0, "walk never reached {regime}: {seen:?}");
    }
}

// ------------------------------------------------------------ withdraw_quote_all

/// Every account a withdrawal can touch, and the events it emitted.
fn withdrawal_outcome(h: &Harness, result: &Result<Sent, litesvm::types::FailedTransactionMetadata>, keys: &[Address]) -> (Result<Vec<Vec<u8>>, Option<(u8, u32)>>, Vec<Option<Account>>) {
    let outcome = match result {
        Ok(sent) => Ok(sent.raw_events.clone()),
        Err(_) => Err(custom_error(result)),
    };
    (outcome, keys.iter().map(|k| h.account(k)).collect())
}

#[test]
fn withdraw_quote_all_equals_withdraw_quote_of_the_whole_credit_case_by_case() {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "equal");
    let relayer = h.relayer.pubkey();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    // Positions in each state the rule distinguishes.
    let coins_and_credit = Keypair::new();
    h.buy(&coins_and_credit, &mint, 2 * LAMPORTS_PER_SOL).unwrap();
    let half = h.position(&mint, &coins_and_credit.pubkey()).unwrap().base_amount / 2;
    h.sell(&coins_and_credit, &mint, half).unwrap();
    let credit_only = Keypair::new();
    h.buy(&credit_only, &mint, LAMPORTS_PER_SOL).unwrap();
    let all = h.position(&mint, &credit_only.pubkey()).unwrap().base_amount;
    h.sell(&credit_only, &mint, all).unwrap();
    let coins_only = Keypair::new();
    h.buy(&coins_only, &mint, LAMPORTS_PER_SOL).unwrap();
    // No coins and no credit: a state no instruction leaves open, installed directly.
    let empty = Keypair::new();
    let empty_position = position_pda(&mint, &empty.pubkey());
    let mut data = h.svm.get_account(&position_pda(&mint, &coins_only.pubkey())).unwrap().data;
    data[42..74].copy_from_slice(empty.pubkey().as_ref());
    data[9] = pda(&[b"position", mint.as_ref(), empty.pubkey().as_ref()], &hatdex_id()).1;
    data[74..90].fill(0);
    let rent_position = h.rent(POSITION_SIZE);
    h.svm.set_account(empty_position, Account { lamports: rent_position, data, owner: hatdex_id(), executable: false, rent_epoch: 0 }).unwrap();
    let mut market = h.svm.get_account(&market_pda(&mint)).unwrap();
    let count = u64::from_le_bytes(market.data[152..160].try_into().unwrap()) + 1;
    market.data[152..160].copy_from_slice(&count.to_le_bytes());
    h.svm.set_account(market_pda(&mint), market).unwrap();
    h.check_invariants(&mint);

    let mut compared = 0;
    let mut accepted = 0;
    let mut closed = 0;
    for hat in [&coins_and_credit, &credit_only, &coins_only, &empty] {
        let key = hat.pubkey();
        let credit = h.position(&mint, &key).unwrap().quote_credit;
        let mut fees = vec![0, 1, credit / 2, credit, credit + 1];
        fees.sort();
        fees.dedup();
        for fee in fees {
            for destination in [vault_pda(), sink, key, relayer] {
                let relayer_slot = if fee > 0 || destination == relayer { Some(relayer) } else { None };
                let amount = credit.saturating_sub(fee);
                let watch = [position_pda(&mint, &key), market_pda(&mint), destination, relayer, key];
                let mut exact = h.fork();
                let r_exact = exact.relay(&[ix_withdraw_quote(&key, relayer_slot, &mint, &destination, amount, fee)], &[hat]);
                let mut all = h.fork();
                let r_all = all.relay(&[ix_withdraw_quote_all(&key, relayer_slot, &mint, &destination, fee)], &[hat]);
                let what = format!("credit {credit}, fee {fee}, destination {destination}");
                let a = withdrawal_outcome(&exact, &r_exact, &watch);
                let b = withdrawal_outcome(&all, &r_all, &watch);
                assert_eq!(a, b, "{what}: withdraw_quote_all differs from withdraw_quote of the whole credit");
                if r_all.is_ok() {
                    accepted += 1;
                    assert!(all.position(&mint, &key).map_or(true, |p| p.quote_credit == 0), "{what}: no credit left");
                    if all.position(&mint, &key).is_none() {
                        closed += 1;
                    }
                    all.check_invariants(&mint);
                }
                compared += 1;
            }
        }
    }
    assert!(compared >= 50 && accepted >= 20 && closed >= 8, "cases: {compared} compared, {accepted} accepted, {closed} closed");
}

#[test]
fn a_sale_and_withdraw_quote_all_in_one_transaction_leave_no_credit_at_any_fill_price() {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "any price");
    let relayer = h.relayer.pubkey();
    let vault = vault_pda();
    let rent_position = h.rent(POSITION_SIZE);
    let traders: Vec<Keypair> = (0..5).map(|_| Keypair::new()).collect();
    let mover = Keypair::new();
    let mut rng = Rng::new(0x53414c45);
    let mut prices: Vec<u128> = vec![];
    let (mut closes, mut partials, mut moved_up, mut moved_down) = (0, 0, 0, 0);
    for step in 0..160 {
        let hat = traders[rng.below(5) as usize].insecure_clone();
        let key = hat.pubkey();
        let held = h.position(&mint, &key).map_or(0, |p| p.base_amount);
        if held == 0 || rng.below(3) == 0 {
            let quote_in = 10u64.pow(7 + rng.below(4) as u32) * (1 + rng.below(9));
            h.buy(&hat, &mint, quote_in).unwrap_or_else(|e| panic!("step {step} buy: {:?}", e.meta.logs));
            h.set_lamports(&key, 0);
            continue;
        }
        let base_in = if rng.below(3) == 0 { held } else { 1 + rng.below(held) };
        // What the client quoted from the state it read.
        let m = h.market(&mint);
        let quoted = ((m.virtual_quote + m.quote_reserve) as u128 * base_in as u128 / (m.base_reserve as u128 + base_in as u128)) as u64;
        // Another trade lands first, so the sale fills at a price the client did not see.
        match rng.below(3) {
            0 => {
                h.buy(&mover, &mint, 10u64.pow(8 + rng.below(2) as u32)).unwrap();
                h.set_lamports(&mover.pubkey(), 0);
            }
            1 => {
                if let Some(p) = h.position(&mint, &mover.pubkey()) {
                    if p.base_amount > 1 {
                        h.sell(&mover, &mint, p.base_amount / 2).unwrap();
                    }
                }
            }
            _ => {}
        }
        let relayer_fee = if rng.below(2) == 0 { 10_000 } else { 0 };
        let credit_before = h.position(&mint, &key).unwrap().quote_credit;
        let vault_before = h.lamports(&vault);
        let ixs = [
            ix_sell(&key, if relayer_fee > 0 { Some(relayer) } else { None }, &mint, base_in, 0, relayer_fee),
            ix_withdraw_quote_all(&key, None, &mint, &vault, 0),
        ];
        let sent = match h.relay(&ixs, &[&hat]) {
            Ok(sent) => sent,
            Err(e) => {
                // Dust: the sale rounds to nothing. Nothing moved; the walk goes on.
                assert_eq!(custom_error(&Err(e)).map(|c| c.1), Some(hatdex_err::TRADE_TOO_SMALL), "step {step}");
                continue;
            }
        };
        let trade = match sent.events.first() {
            Some(Event::Trade(t)) => t.clone(),
            other => panic!("step {step}: {other:?}"),
        };
        let after = h.position(&mint, &key);
        let closed = after.is_none();
        assert!(after.as_ref().map_or(true, |p| p.quote_credit == 0), "step {step}: credit left after the sweep");
        assert_eq!(closed, base_in == held, "step {step}: the position closes exactly when the sale empties it");
        let expected = credit_before + trade.quote_net + if closed { rent_position } else { 0 };
        assert_eq!(h.lamports(&vault) - vault_before, expected, "step {step}: the vault received what the sale credited");
        assert!(
            matches!(sent.events.last(), Some(Event::QuoteWithdrawn { destination, amount, position_credit_after: 0, .. }) if *destination == vault && *amount == credit_before + trade.quote_net),
            "step {step}: {:?}",
            sent.events
        );
        let filled_gross = trade.quote_gross;
        if filled_gross > quoted {
            moved_up += 1;
        } else if filled_gross < quoted {
            moved_down += 1;
        }
        prices.push(filled_gross as u128 * 1_000_000 / base_in as u128);
        if closed {
            closes += 1;
        } else {
            partials += 1;
        }
        h.check_invariants(&mint);
        h.check_vault();
    }
    let lo = *prices.iter().min().unwrap();
    let hi = *prices.iter().max().unwrap();
    assert!(hi >= 2 * lo, "fills spanned prices from {lo} to {hi} lamports per coin");
    assert!(closes > 5 && partials > 5 && moved_up > 5 && moved_down > 5, "closes {closes}, partials {partials}, price moved up {moved_up}, down {moved_down}");
}

#[test]
fn withdraw_quote_all_refusals_name_their_error_and_change_nothing() {
    let Market1 { mut h, mint, hat } = market_with_a_holder();
    let key = hat.pubkey();
    let relayer = h.relayer.pubkey();
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    let held = h.position(&mint, &key).unwrap().base_amount;
    let watch = [market_pda(&mint), position_pda(&mint, &key), sink, relayer];

    // Coins held, no credit yet: nothing to withdraw, and nothing to close. (A refused
    // transaction still costs its fee payer, the relayer, the network fee: it is left out.)
    let before = snapshot_lamports_and_data(&h, &watch);
    expect_hatdex_refusal(h.relay(&[ix_withdraw_quote_all(&key, None, &mint, &sink, 0)], &[&hat]), 0, "ZeroAmount", "no credit while coins are held");
    assert_eq!(snapshot_lamports_and_data(&h, &watch), before);

    h.sell(&hat, &mint, held / 2).unwrap();
    let credit = h.position(&mint, &key).unwrap().quote_credit;
    let other = Keypair::new();
    h.buy(&other, &mint, LAMPORTS_PER_SOL).unwrap();
    let mut another = ix_withdraw_quote_all(&key, None, &mint, &sink, 0);
    another.accounts[3].pubkey = position_pda(&mint, &other.pubkey());
    let cases: Vec<(&str, Instruction, &str)> = vec![
        ("relayer fee one lamport above the credit", ix_withdraw_quote_all(&key, Some(relayer), &mint, &sink, credit + 1), "InsufficientCredit"),
        ("relayer fee with no relayer", ix_withdraw_quote_all(&key, None, &mint, &sink, 1), "RelayerAccountRequired"),
        ("the market as destination", ix_withdraw_quote_all(&key, None, &mint, &market_pda(&mint), 0), "AccountMismatch"),
        ("the position as destination", ix_withdraw_quote_all(&key, None, &mint, &position_pda(&mint, &key), 0), "AccountMismatch"),
        ("the relayer as destination", ix_withdraw_quote_all(&key, Some(relayer), &mint, &relayer, 1), "AccountMismatch"),
        ("the market in the relayer slot", ix_withdraw_quote_all(&key, Some(market_pda(&mint)), &mint, &sink, 1), "AccountMismatch"),
    ];
    let watch = [market_pda(&mint), position_pda(&mint, &key), position_pda(&mint, &other.pubkey()), sink, relayer];
    for (what, ix, name) in cases {
        let before = snapshot_lamports_and_data(&h, &watch);
        expect_hatdex_refusal(h.relay(&[ix], &[&hat]), 0, name, what);
        assert_eq!(snapshot_lamports_and_data(&h, &watch), before, "{what}: unchanged");
    }
    let before = snapshot_lamports_and_data(&h, &watch);
    expect_named_refusal(h.relay(&[another], &[&hat]), 0, &hatdex_id(), "ConstraintSeeds", anchor_code("ConstraintSeeds"), "another hat's position");
    assert_eq!(snapshot_lamports_and_data(&h, &watch), before, "another hat's position: unchanged");

    // Positive controls: the whole credit, the relayer paid from it, the position kept while it holds coins.
    let relayer_before = h.lamports(&relayer);
    let sent = h.relay(&[ix_withdraw_quote_all(&key, Some(relayer), &mint, &sink, 10_000)], &[&hat]).expect("control");
    assert_eq!(h.lamports(&sink), rent0 + credit - 10_000);
    assert_eq!(h.lamports(&relayer), relayer_before + 10_000 - sent.meta.fee);
    assert!(matches!(&sent.events[..], [Event::QuoteWithdrawn { amount, relayer_fee: 10_000, rent_returned: 0, position_closed: false, position_credit_after: 0, .. }] if *amount == credit - 10_000));
    assert_eq!(h.position(&mint, &key).unwrap().quote_credit, 0);
    h.check_invariants(&mint);
    // A fee equal to the whole credit sends nothing to the destination but still closes an empty position.
    let rest = h.position(&mint, &key).unwrap().base_amount;
    h.sell(&hat, &mint, rest).unwrap();
    let credit = h.position(&mint, &key).unwrap().quote_credit;
    let sink_before = h.lamports(&sink);
    let sent = h.relay(&[ix_withdraw_quote_all(&key, Some(relayer), &mint, &sink, credit)], &[&hat]).expect("fee equal to the credit");
    let rent_position = h.rent(POSITION_SIZE);
    assert_eq!(h.lamports(&sink), sink_before + rent_position, "only the rent reached the destination");
    assert!(matches!(&sent.events[..], [Event::QuoteWithdrawn { amount: 0, position_closed: true, rent_returned, .. }] if *rent_returned == rent_position));
    assert!(h.position(&mint, &key).is_none());
    h.check_invariants(&mint);
}

// ------------------------------------------------------------ refusals

struct Market1 {
    h: Harness,
    mint: Address,
    hat: Keypair,
}

fn market_with_a_holder() -> Market1 {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "refusals");
    let hat = Keypair::new();
    h.buy(&hat, &mint, LAMPORTS_PER_SOL).expect("buy");
    Market1 { h, mint, hat }
}

fn snapshot(h: &Harness, keys: &[Address]) -> Vec<Option<Account>> {
    keys.iter().map(|k| h.account(k)).collect()
}

/// Lamports and data only: the relayer's balance is excluded where it pays a refused transaction's fee.
fn snapshot_lamports_and_data(h: &Harness, keys: &[Address]) -> Vec<(u64, Vec<u8>)> {
    let relayer = h.relayer.pubkey();
    keys.iter()
        .filter(|k| **k != relayer)
        .map(|k| h.account(k).map(|a| (a.lamports, a.data)).unwrap_or_default())
        .collect()
}

#[test]
fn buy_refusals_name_their_error_and_change_nothing() {
    let Market1 { mut h, mint, hat } = market_with_a_holder();
    let key = hat.pubkey();
    let relayer = h.relayer.pubkey();
    let watch = [market_pda(&mint), position_pda(&mint, &key)];
    h.set_lamports(&key, LAMPORTS_PER_SOL);

    let cases: Vec<(&str, Instruction, u32)> = vec![
        ("zero quote_in", ix_buy(&key, None, &mint, 0, 0, 0), hatdex_err::ZERO_AMOUNT),
        ("1 lamport: the fee consumes it", ix_buy(&key, None, &mint, 1, 0, 0), hatdex_err::TRADE_TOO_SMALL),
        ("min_base_out above the result", ix_buy(&key, None, &mint, 100_000_000, u64::MAX, 0), hatdex_err::SLIPPAGE_EXCEEDED),
        ("relayer fee with no relayer", ix_buy(&key, None, &mint, 100_000_000, 0, 5_000), hatdex_err::RELAYER_ACCOUNT_REQUIRED),
        ("the market in the relayer slot", ix_buy(&key, Some(market_pda(&mint)), &mint, 100_000_000, 0, 5_000), hatdex_err::ACCOUNT_MISMATCH),
    ];
    for (what, ix, code) in cases {
        let before = snapshot(&h, &watch);
        expect_refusal(h.relay(&[ix], &[&hat]), 0, code, what);
        assert_eq!(snapshot(&h, &watch), before, "{what}: unchanged");
        h.check_invariants(&mint);
    }
    // Positive control: the same buy with a relayer, at exactly the quoted minimum.
    let m = h.market(&mint);
    let fee = (100_000_000u128 * 100).div_ceil(10_000) as u64;
    let net = 100_000_000 - fee;
    let expected = ((m.base_reserve as u128 * net as u128) / ((m.virtual_quote + m.quote_reserve) as u128 + net as u128)) as u64;
    h.set_lamports(&key, 100_000_000 + 5_000);
    let relayer_before = h.lamports(&relayer);
    let sent = h.relay(&[ix_buy(&key, Some(relayer), &mint, 100_000_000, expected, 5_000)], &[&hat]).expect("control buy");
    assert!(matches!(&sent.events[..], [Event::Trade(t)] if t.base_amount == expected && t.relayer_fee == 5_000));
    assert_eq!(h.lamports(&relayer), relayer_before + 5_000 - sent.meta.fee, "relayer got its fee, paid the network fee");
    assert_eq!(h.lamports(&key), 0, "the hat ends at zero");
    h.check_invariants(&mint);
}

#[test]
fn sell_and_withdraw_refusals_name_their_error_and_change_nothing() {
    let Market1 { mut h, mint, hat } = market_with_a_holder();
    let key = hat.pubkey();
    let relayer = h.relayer.pubkey();
    let held = h.position(&mint, &key).unwrap().base_amount;
    let watch = [market_pda(&mint), position_pda(&mint, &key)];
    let m = h.market(&mint);
    let half = held / 2;
    let gross = ((m.virtual_quote + m.quote_reserve) as u128 * half as u128 / (m.base_reserve + half) as u128) as u64;
    let proceeds = gross - (gross as u128 * 100).div_ceil(10_000) as u64;

    let cases: Vec<(&str, Instruction, u32)> = vec![
        ("zero base_in", ix_sell(&key, None, &mint, 0, 0, 0), hatdex_err::ZERO_AMOUNT),
        ("more than the position holds", ix_sell(&key, None, &mint, held + 1, 0, 0), hatdex_err::INSUFFICIENT_POSITION),
        ("relayer fee above the proceeds", ix_sell(&key, Some(relayer), &mint, half, 0, proceeds + 1), hatdex_err::RELAYER_FEE_EXCEEDS_PROCEEDS),
        ("min_quote_out above the proceeds", ix_sell(&key, None, &mint, half, proceeds + 1, 0), hatdex_err::SLIPPAGE_EXCEEDED),
        ("relayer fee with no relayer", ix_sell(&key, None, &mint, half, 0, 1), hatdex_err::RELAYER_ACCOUNT_REQUIRED),
        ("the position in the relayer slot", ix_sell(&key, Some(position_pda(&mint, &key)), &mint, half, 0, 1), hatdex_err::ACCOUNT_MISMATCH),
        ("credit that is not there", ix_withdraw_quote(&key, None, &mint, &key, 1, 0), hatdex_err::INSUFFICIENT_CREDIT),
        ("zero withdrawal while coins are held", ix_withdraw_quote(&key, None, &mint, &key, 0, 0), hatdex_err::ZERO_AMOUNT),
        ("the market as destination", ix_withdraw_quote(&key, None, &mint, &market_pda(&mint), 0, 0), hatdex_err::ACCOUNT_MISMATCH),
        ("the position as destination", ix_withdraw_quote(&key, None, &mint, &position_pda(&mint, &key), 0, 0), hatdex_err::ACCOUNT_MISMATCH),
    ];
    for (what, ix, code) in cases {
        let before = snapshot(&h, &watch);
        expect_refusal(h.relay(&[ix], &[&hat]), 0, code, what);
        assert_eq!(snapshot(&h, &watch), before, "{what}: unchanged");
    }
    // Positive controls: sell half at the exact floor, then withdraw exactly the credit.
    let relayer_fee = 10_000;
    let sent = h.relay(&[ix_sell(&key, Some(relayer), &mint, half, proceeds - relayer_fee, relayer_fee)], &[&hat]).expect("control sell");
    assert!(matches!(&sent.events[..], [Event::Trade(t)] if t.quote_net == proceeds - relayer_fee));
    let credit = h.position(&mint, &key).unwrap().quote_credit;
    assert_eq!(credit, proceeds - relayer_fee);
    h.check_invariants(&mint);
    expect_refusal(h.relay(&[ix_withdraw_quote(&key, None, &mint, &key, credit + 1, 0)], &[&hat]), 0, hatdex_err::INSUFFICIENT_CREDIT, "one lamport over");
    let sink = Address::new_unique();
    let rent0 = h.rent(0);
    h.set_lamports(&sink, rent0);
    h.relay(&[ix_withdraw_quote(&key, None, &mint, &sink, credit, 0)], &[&hat]).expect("control withdraw");
    assert_eq!(h.lamports(&sink), rent0 + credit);
    assert_eq!(h.position(&mint, &key).unwrap().quote_credit, 0, "position stays open while it holds coins");
    h.check_invariants(&mint);
}

#[test]
fn fee_collection_pays_only_the_configured_recipient() {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let mint = h.create_coin(&creator, "fees");
    let stranger = Keypair::new();
    let payer = h.relayer.insecure_clone();
    expect_refusal(h.send(&payer, &[ix_collect_fees(&mint, &h.fee_recipient.clone())], &[]), 0, hatdex_err::NOTHING_TO_COLLECT, "fresh market");
    let hat = Keypair::new();
    h.buy(&hat, &mint, LAMPORTS_PER_SOL).unwrap();
    let fees = h.market(&mint).fees_unclaimed;
    assert_eq!(fees, 10_000_000);
    let before = snapshot(&h, &[market_pda(&mint)]);
    expect_refusal(h.send(&payer, &[ix_collect_fees(&mint, &stranger.pubkey())], &[]), 0, hatdex_err::INVALID_FEE_RECIPIENT, "another recipient");
    assert_eq!(snapshot(&h, &[market_pda(&mint)]), before);
    let recipient = h.fee_recipient;
    let start = h.lamports(&recipient);
    // Anyone may call it; the caller here is a stranger paying its own fee.
    h.set_lamports(&stranger.pubkey(), LAMPORTS_PER_SOL);
    let sent = h.send(&stranger, &[ix_collect_fees(&mint, &recipient)], &[]).expect("collect");
    assert_eq!(h.lamports(&recipient), start + fees);
    assert_eq!(h.market(&mint).fees_unclaimed, 0);
    assert!(matches!(&sent.events[..], [Event::FeesCollected { amount, .. }] if *amount == fees));
    h.check_invariants(&mint);
}

#[test]
fn create_coin_refuses_bad_metadata() {
    let mut h = Harness::new();
    let creator = Keypair::new();
    let long_name = "n".repeat(33);
    let long_symbol = "S".repeat(11);
    let long_uri = format!("http://x/{}", "u".repeat(192));
    let base = coin_args("metadata");
    let cases: Vec<(&str, CoinArgs, u32)> = vec![
        ("empty name", CoinArgs { name: "", ..coin_args("metadata") }, hatdex_err::INVALID_NAME),
        ("33-byte name", CoinArgs { name: &long_name, ..coin_args("metadata") }, hatdex_err::INVALID_NAME),
        ("empty symbol", CoinArgs { symbol: "", ..coin_args("metadata") }, hatdex_err::INVALID_SYMBOL),
        ("11-byte symbol", CoinArgs { symbol: &long_symbol, ..coin_args("metadata") }, hatdex_err::INVALID_SYMBOL),
        ("empty uri", CoinArgs { uri: "", ..coin_args("metadata") }, hatdex_err::INVALID_URI),
        ("201-byte uri", CoinArgs { uri: &long_uri, ..coin_args("metadata") }, hatdex_err::INVALID_URI),
        ("relayer fee with no relayer", CoinArgs { relayer_fee: 5_000, ..coin_args("metadata") }, hatdex_err::RELAYER_ACCOUNT_REQUIRED),
    ];
    let mint = mint_pda(&base.coin_id);
    for (what, args, code) in cases {
        h.set_lamports(&creator.pubkey(), 10 * LAMPORTS_PER_SOL);
        expect_refusal(h.relay(&[ix_create_coin(&creator.pubkey(), None, &args)], &[&creator]), 0, code, what);
        assert!(h.account(&mint).is_none() && h.account(&market_pda(&mint)).is_none(), "{what}: nothing created");
    }
    // Positive control at the limits: 32-byte name, 10-byte symbol, 200-byte uri, relayer paid.
    let name = "n".repeat(32);
    let symbol = "S".repeat(10);
    let uri = format!("http://x/{}", "u".repeat(191));
    let args = CoinArgs { name: &name, symbol: &symbol, uri: &uri, relayer_fee: 5_000, ..coin_args("metadata") };
    let need = h.create_cost(&args) + 5_000;
    h.set_lamports(&creator.pubkey(), need);
    let relayer = h.relayer.pubkey();
    h.relay(&[ix_create_coin(&creator.pubkey(), Some(relayer), &args)], &[&creator]).expect("limits accepted");
    assert_eq!(h.lamports(&creator.pubkey()), 0);
    h.check_invariants(&mint);
}

// ------------------------------------------------------------ authority

#[test]
fn only_the_upgrade_authority_initialises_config_once() {
    let mut h = Harness::uninitialized();
    let stranger = Keypair::new();
    h.set_lamports(&stranger.pubkey(), LAMPORTS_PER_SOL);
    let admin = h.admin.insecure_clone();
    let pd = h.program_data;
    let fr = h.fee_recipient;
    let bad_pd = Address::new_unique();
    let cases: Vec<(&str, Keypair, Instruction, u32)> = vec![
        ("a stranger", stranger.insecure_clone(), ix_initialize_config(&stranger.pubkey(), &pd, &stranger.pubkey(), &fr, 100, DEFAULT_VIRTUAL_QUOTE), hatdex_err::UNAUTHORIZED),
        ("another ProgramData", admin.insecure_clone(), ix_initialize_config(&admin.pubkey(), &bad_pd, &admin.pubkey(), &fr, 100, DEFAULT_VIRTUAL_QUOTE), hatdex_err::INVALID_PROGRAM_DATA),
        ("fee above the ceiling", admin.insecure_clone(), ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 201, DEFAULT_VIRTUAL_QUOTE), hatdex_err::FEE_BPS_TOO_HIGH),
        ("virtual reserve under 1 SOL", admin.insecure_clone(), ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 100, LAMPORTS_PER_SOL - 1), hatdex_err::VIRTUAL_QUOTE_OUT_OF_RANGE),
        ("virtual reserve over 1,000 SOL", admin.insecure_clone(), ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 100, 1_000 * LAMPORTS_PER_SOL + 1), hatdex_err::VIRTUAL_QUOTE_OUT_OF_RANGE),
    ];
    for (what, payer, ix, code) in cases {
        expect_refusal(h.send(&payer, &[ix], &[]), 0, code, what);
        assert!(h.account(&config_pda()).is_none(), "{what}: no config");
    }
    // A program whose upgrade authority is gone cannot be initialised by anyone.
    h.set_upgrade_authority(None);
    expect_refusal(h.send(&admin, &[ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 100, DEFAULT_VIRTUAL_QUOTE)], &[]), 0, hatdex_err::UNAUTHORIZED, "no authority");
    h.set_upgrade_authority(Some(admin.pubkey()));
    // Positive control at the bounds, then a second call is refused by the account's existence.
    h.send(&admin, &[ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 200, 1_000 * LAMPORTS_PER_SOL)], &[]).expect("init at the bounds");
    let c = h.config();
    assert_eq!((c.version, c.trade_fee_bps, c.default_virtual_quote, c.coin_count), (1, 200, 1_000 * LAMPORTS_PER_SOL, 0));
    assert!(h.send(&admin, &[ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 100, DEFAULT_VIRTUAL_QUOTE)], &[]).is_err(), "second init refused");
    assert_eq!(h.config(), c);
}

#[test]
fn admin_powers_stop_at_their_bounds_and_never_reach_funds() {
    let Market1 { mut h, mint, hat } = market_with_a_holder();
    let admin = h.admin.insecure_clone();
    let stranger = Keypair::new();
    h.set_lamports(&stranger.pubkey(), LAMPORTS_PER_SOL);
    let none = ConfigUpdate { admin: None, fee_recipient: None, trade_fee_bps: None, default_virtual_quote: None };
    let config_before = h.config();
    expect_refusal(h.send(&stranger, &[ix_update_config(&stranger.pubkey(), &ConfigUpdate { trade_fee_bps: Some(1), ..none })], &[]), 0, hatdex_err::UNAUTHORIZED, "stranger");
    expect_refusal(h.send(&admin, &[ix_update_config(&admin.pubkey(), &ConfigUpdate { trade_fee_bps: Some(201), ..none })], &[]), 0, hatdex_err::FEE_BPS_TOO_HIGH, "fee ceiling");
    expect_refusal(h.send(&admin, &[ix_update_config(&admin.pubkey(), &ConfigUpdate { default_virtual_quote: Some(0), ..none })], &[]), 0, hatdex_err::VIRTUAL_QUOTE_OUT_OF_RANGE, "reserve floor");
    expect_refusal(h.send(&admin, &[ix_update_config(&admin.pubkey(), &ConfigUpdate { default_virtual_quote: Some(1_000 * LAMPORTS_PER_SOL + 1), ..none })], &[]), 0, hatdex_err::VIRTUAL_QUOTE_OUT_OF_RANGE, "reserve ceiling");
    assert_eq!(h.config(), config_before);

    let funds = [market_pda(&mint), position_pda(&mint, &hat.pubkey()), base_vault_pda(&mint)];
    let before = snapshot(&h, &funds);
    let new_admin = Keypair::new();
    let new_recipient = Address::new_unique();
    let everything = ConfigUpdate { admin: Some(new_admin.pubkey()), fee_recipient: Some(new_recipient), trade_fee_bps: Some(50), default_virtual_quote: Some(60 * LAMPORTS_PER_SOL) };
    let sent = h.send(&admin, &[ix_update_config(&admin.pubkey(), &everything)], &[]).expect("update everything");
    assert!(matches!(&sent.events[..], [Event::ConfigUpdated { trade_fee_bps: 50, .. }]));
    assert_eq!(snapshot(&h, &funds), before, "a config change moves no market, position or vault byte or lamport");
    let m = h.market(&mint);
    assert_eq!((m.trade_fee_bps, m.virtual_quote), (100, DEFAULT_VIRTUAL_QUOTE), "existing market keeps its terms");
    let creator = Keypair::new();
    let mint2 = h.create_coin(&creator, "after the change");
    let m2 = h.market(&mint2);
    assert_eq!((m2.trade_fee_bps, m2.virtual_quote), (50, 60 * LAMPORTS_PER_SOL), "new market takes the new terms");
    expect_refusal(h.send(&admin, &[ix_update_config(&admin.pubkey(), &ConfigUpdate { trade_fee_bps: Some(1), ..none })], &[]), 0, hatdex_err::UNAUTHORIZED, "old admin after hand-over");
    h.check_invariants(&mint);
    h.check_invariants(&mint2);
}

// ------------------------------------------------------------ spoofing

#[test]
fn spoofed_accounts_are_refused_and_the_victim_is_untouched() {
    let Market1 { mut h, mint, hat } = market_with_a_holder();
    let creator = Keypair::new();
    let mint_b = h.create_coin(&creator, "second");
    let other = Keypair::new();
    h.buy(&other, &mint, LAMPORTS_PER_SOL).unwrap();
    h.buy(&hat, &mint_b, LAMPORTS_PER_SOL).unwrap();
    let key = hat.pubkey();
    let victims = [market_pda(&mint), market_pda(&mint_b), position_pda(&mint, &other.pubkey()), position_pda(&mint_b, &key), position_pda(&mint, &key)];
    let before = snapshot(&h, &victims);
    let held = h.position(&mint, &key).unwrap().base_amount;

    // Another hat's position: the hat signs, the position belongs to someone else.
    let mut ix = ix_sell(&key, None, &mint, 1_000, 0, 0);
    ix.accounts[3].pubkey = position_pda(&mint, &other.pubkey());
    expect_refusal(h.relay(&[ix], &[&hat]), 0, anchor_err::CONSTRAINT_SEEDS, "another hat's position");
    // A position of another market.
    let mut ix = ix_sell(&key, None, &mint, 1_000, 0, 0);
    ix.accounts[3].pubkey = position_pda(&mint_b, &key);
    expect_refusal(h.relay(&[ix], &[&hat]), 0, anchor_err::CONSTRAINT_SEEDS, "a position of another market");
    // A fake market: market bytes copied into an account the program does not own.
    let fake = Address::new_unique();
    let mut copy = h.svm.get_account(&market_pda(&mint)).unwrap();
    copy.owner = Address::new_unique();
    h.svm.set_account(fake, copy).unwrap();
    let mut ix = ix_sell(&key, None, &mint, 1_000, 0, 0);
    ix.accounts[2].pubkey = fake;
    expect_refusal(h.relay(&[ix], &[&hat]), 0, anchor_err::ACCOUNT_OWNED_BY_WRONG_PROGRAM, "fake market, wrong owner");
    // The Config account in the market slot: right owner, wrong discriminator.
    let mut ix = ix_sell(&key, None, &mint, 1_000, 0, 0);
    ix.accounts[2].pubkey = config_pda();
    expect_refusal(h.relay(&[ix], &[&hat]), 0, anchor_err::ACCOUNT_DISCRIMINATOR_MISMATCH, "config as market");
    // The vault program's Vault in the market slot: another program's account.
    let mut ix = ix_sell(&key, None, &mint, 1_000, 0, 0);
    ix.accounts[2].pubkey = vault_pda();
    expect_refusal(h.relay(&[ix], &[&hat]), 0, anchor_err::ACCOUNT_OWNED_BY_WRONG_PROGRAM, "the vault as market");
    // The same account in two slots.
    expect_refusal(h.relay(&[ix_sell(&key, Some(market_pda(&mint)), &mint, 1_000, 0, 1)], &[&hat]), 0, hatdex_err::ACCOUNT_MISMATCH, "market as relayer");
    // A mint that is not at ["mint", coin_id].
    let args = coin_args("spoof mint");
    let mut ix = ix_create_coin(&creator.pubkey(), None, &args);
    ix.accounts[3].pubkey = Address::new_unique();
    h.set_lamports(&creator.pubkey(), 10 * LAMPORTS_PER_SOL);
    expect_refusal(h.relay(&[ix], &[&creator]), 0, anchor_err::CONSTRAINT_SEEDS, "mint off its seeds");
    // The legacy token program in the Token-2022 slot.
    let mut ix = ix_create_coin(&creator.pubkey(), None, &args);
    ix.accounts[6].pubkey = addr("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
    expect_refusal(h.relay(&[ix], &[&creator]), 0, hatdex_err::ACCOUNT_MISMATCH, "legacy token program");
    assert_eq!(snapshot(&h, &victims), before, "every victim account is unchanged");

    // A market account at its own address but one byte longer, then with layout version 2.
    let real = h.svm.get_account(&market_pda(&mint)).unwrap();
    let mut longer = real.clone();
    longer.data.push(0);
    longer.lamports = h.rent(MARKET_SIZE + 1) + h.market(&mint).quote_reserve + h.market(&mint).fees_unclaimed;
    h.svm.set_account(market_pda(&mint), longer).unwrap();
    expect_refusal(h.sell(&hat, &mint, 1_000), 0, hatdex_err::ACCOUNT_MISMATCH, "market of the wrong size");
    let mut v2 = real.clone();
    v2.data[8] = 2;
    h.svm.set_account(market_pda(&mint), v2).unwrap();
    expect_refusal(h.sell(&hat, &mint, 1_000), 0, hatdex_err::UNSUPPORTED_VERSION, "market layout version 2");
    h.svm.set_account(market_pda(&mint), real).unwrap();
    // Positive control: the honest sell from the real accounts.
    h.sell(&hat, &mint, held / 3).expect("honest sell");
    h.check_invariants(&mint);
    h.check_invariants(&mint_b);
}

#[test]
fn both_programs_refuse_to_run_at_another_address() {
    let mut h = Harness::new();
    let payer = h.relayer.insecure_clone();
    // The exchange's bytes at another address.
    let elsewhere = Address::new_unique();
    h.svm.add_program_from_file(elsewhere, std::env::var("HATDEX_SO").unwrap()).unwrap();
    let mut ix = ix_collect_fees(&Address::new_unique(), &Address::new_unique());
    ix.program_id = elsewhere;
    expect_refusal(h.send(&payer, &[ix], &[]), 0, anchor_err::DECLARED_PROGRAM_ID_MISMATCH, "hatdex declare_id");
    // The vault's bytes at another address.
    let elsewhere = Address::new_unique();
    h.svm.add_program_from_file(elsewhere, std::env::var("HATDEX_VAULT_SO").unwrap()).unwrap();
    let mut ix = ix_vault_deposit(&payer.pubkey(), &Address::new_unique(), 1_000);
    ix.program_id = elsewhere;
    expect_refusal(h.send(&payer, &[ix], &[]), 0, anchor_err::DECLARED_PROGRAM_ID_MISMATCH, "hatdex_vault declare_id");
    // Positive controls at the contract ids.
    let mint = h.create_coin(&Keypair::new(), "declare");
    expect_refusal(h.send(&payer, &[ix_collect_fees(&mint, &h.fee_recipient.clone())], &[]), 0, hatdex_err::NOTHING_TO_COLLECT, "hatdex runs at its id");
    h.send(&payer, &[ix_vault_deposit(&payer.pubkey(), &Address::new_unique(), 1_000)], &[]).expect("the vault runs at its id");
}

// ------------------------------------------------------------ pre-funding

#[test]
fn prefunded_addresses_still_create() {
    let mut h = Harness::uninitialized();
    let griefer = 1_000_000u64; // anyone can send lamports to an address before it exists
    h.set_lamports(&config_pda(), griefer);
    let admin = h.admin.insecure_clone();
    let (pd, fr) = (h.program_data, h.fee_recipient);
    h.send(&admin, &[ix_initialize_config(&admin.pubkey(), &pd, &admin.pubkey(), &fr, 100, DEFAULT_VIRTUAL_QUOTE)], &[]).expect("config over a pre-funded address");
    assert_eq!(h.lamports(&config_pda()), h.rent(CONFIG_SIZE), "topped up to exactly rent-exempt");

    let creator = Keypair::new();
    let args = coin_args("prefunded");
    let mint = mint_pda(&args.coin_id);
    for key in [mint, market_pda(&mint), base_vault_pda(&mint)] {
        h.set_lamports(&key, griefer);
    }
    let need = h.create_cost(&args) - 3 * griefer;
    h.set_lamports(&creator.pubkey(), need);
    h.relay(&[ix_create_coin(&creator.pubkey(), None, &args)], &[&creator]).expect("create over pre-funded addresses");
    assert_eq!(h.lamports(&creator.pubkey()), 0, "the griefer's lamports reduced what the creator paid");

    let hat = Keypair::new();
    h.set_lamports(&position_pda(&mint, &hat.pubkey()), griefer);
    h.set_lamports(&hat.pubkey(), LAMPORTS_PER_SOL + h.rent(POSITION_SIZE) - griefer);
    h.relay(&[ix_buy(&hat.pubkey(), None, &mint, LAMPORTS_PER_SOL, 0, 0)], &[&hat]).expect("buy over a pre-funded position");
    assert_eq!(h.lamports(&hat.pubkey()), 0);
    h.check_invariants(&mint);
}
