//! RFP-014 items 03, 04, 05, 07 and 10: bad debt, `Settle` and the debt auction, on the real
//! guests, and the books of the whole system after every step.
//!
//! [`assert_refused`] sees only an exit code, so each refusal is paired with the same transaction
//! passing once the one thing under test changes; the handlers' unit tests pin the messages.
//!
//! With the check of the compute limit, which is ignored by default:
//!
//! ```sh
//! RISC0_DEV_MODE=1 cargo test -p integration_tests --test system_auctions -- --include-ignored
//! ```

#![expect(
    clippy::arithmetic_side_effects,
    reason = "the expected amounts are small, and written as the sums they are"
)]

#[expect(
    dead_code,
    reason = "the harness is shared with tests/stablecoin.rs; this target uses part of it"
)]
#[path = "stablecoin/harness.rs"]
mod harness;
#[expect(
    dead_code,
    reason = "the harness is shared with tests/stablecoin_auction.rs; this target uses part of it"
)]
#[path = "stablecoin/liquidation_harness.rs"]
mod liquidation_harness;
#[path = "stablecoin/system_harness.rs"]
mod system_harness;

use clock_core::clock_account_id;
use fee_core::market::MAX_GAS_EXEC;
use harness::*;
use integration_tests::{
    account, assert_refused,
    private::{Pending, PrivateAccount, PrivateCall},
    submit, tick, TestSigner,
};
use lee::ValidatedStateDiff;
use lee_core::account::{AccountId, Actor};
use liquidation_core::{
    auction::ONE, compute_proceeds_pda, LiquidationState, Message as LiquidationMessage,
};
use liquidation_harness::*;
use liquidation_methods::LIQUIDATION_ELF;
use program_revert::INVALID_INPUT;
use stablecoin_core::{math::mul_div, Message};
use stablecoin_methods::STABLECOIN_ELF;
use system_harness::*;
use token_core::{TokenHolding, TokenState};
use token_methods::TOKEN_ELF;

/// A price at which the collateral of a loan at the ratio is worth about 80 % of its debt.
const LOW_QUOTE: u128 = ORACLE_ONE / 10 * 18;

/// A loan six days past its limit, two traders, and the lender who funded them.
fn indebted_world() -> (World, User, User, [Trader; 2]) {
    let mut world = system_world();
    let user = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("the position opens");
    generate(&mut world, &user, DEBT).expect("the debt is generated");
    let lender = lender(&mut world);
    let traders = traders(&mut world, &lender);
    tick(&mut world.state, T0 + SIX_DAYS);
    (world, user, lender, traders)
}

fn liquidate_at_quote(world: &mut World, user: &User, quoted: u128) -> AccountId {
    let price = quote(world, quoted);
    set_quote(world, price);
    liquidate_at(world, liquidation_id(), source_actor(), user.id(), 0)
        .expect("the loan is liquidated");
    auction_id(liquidation_id(), user.id(), 0)
}

/// The same with the loan liquidated and its collateral sold: the rest of the debt is bad debt.
fn world_with_bad_debt() -> (World, [Trader; 2], AccountId) {
    let (mut world, user, _, traders) = indebted_world();
    let lot = liquidate_at_quote(&mut world, &user, LOW_QUOTE);
    bid_for_collateral(&mut world, lot, &traders[0], FUNDS).expect("all the collateral is sold");
    (world, traders, lot)
}

/// What a debt auction offers for a stablecoin after `seconds`, a step at a time.
fn offer(seconds: u64) -> u128 {
    let mut price = DEBT_PRICE;
    for _ in 0..seconds / STEP_SECONDS {
        price = mul_div(price, DEBT_STEP_RATIO, ONE).min(DEBT_CAP);
    }
    price
}

/// From a loan that goes under water to a covered debt: the shortfall reaches the ledger with the
/// last bid, fees are burned against it, and three bids at three rates raise a lot of the rest.
#[test]
fn a_shortfall_is_paid_by_the_surplus_and_then_by_a_debt_auction() {
    let (mut world, user, _, [alice, bob]) = indebted_world();
    let stable = definition_id(&world);
    let lot = liquidate_at_quote(&mut world, &user, LOW_QUOTE);
    assert_eq!(ledger_of(&world).bad_debt, 0);
    bid_for_collateral(&mut world, lot, &bob, 30_000_000).expect("a part is sold");
    assert_eq!(
        ledger_of(&world).bad_debt,
        0,
        "an open auction reports nothing"
    );
    bid_for_collateral(&mut world, lot, &alice, FUNDS).expect("the rest is sold");
    let ended = auction(&world, liquidation_id(), user.id(), 0).expect("the auction exists");
    assert!(ended.shortfall > 2 * DEBT_LOT, "{}", ended.shortfall);
    assert_eq!(ledger_of(&world).bad_debt, ended.shortfall);
    assert_balanced(&world, &[lot], 10, 0);
    assert_refused(
        &bid_for_collateral(&mut world, lot, &bob, 1_000_000),
        INVALID_INPUT,
        "an ended auction takes no bid and reports nothing twice",
    );

    let surplus = holding_balance(&world, surplus_id(&world));
    assert!(surplus > 0);
    let supply = total_supply(&world, stable);
    settle(&mut world).expect("the surplus is burned");
    assert_eq!(holding_balance(&world, surplus_id(&world)), 0);
    assert_eq!(total_supply(&world, stable), supply - surplus);
    let left = ended.shortfall - surplus;
    assert_eq!(ledger_of(&world).bad_debt, left);
    assert_balanced(&world, &[lot], 11, 0);
    assert_refused(
        &settle(&mut world),
        INVALID_INPUT,
        "there is no surplus to settle with",
    );

    start_debt_auction(&mut world).expect("anybody starts the debt auction");
    let ledger = ledger_of(&world);
    assert_eq!(
        (ledger.bad_debt, ledger.debt_on_auction),
        (left - DEBT_LOT, DEBT_LOT)
    );
    assert_balanced(&world, &[lot], 12, 0);

    let protocol_supply = total_supply(&world, protocol_token());
    let (mut minted, mut paid) = (0, 0);
    for (seconds, trader, pay) in [
        (0, &bob, 2_000_000),
        (35, &alice, 3_000_000),
        (60, &bob, 50_000_000),
    ] {
        wait(&mut world, seconds);
        let age = (now(&world) - debt_auction(&world, 0).opened_at) / 1_000;
        let had = holding_balance(&world, trader.stable_id());
        let held = holding_balance(&world, trader.protocol_id());
        let spent = pay.min(DEBT_LOT - paid);
        let bought = mul_div(spent, offer(age), ONE);
        let whole = mul_div(pay, offer(age), ONE);
        assert_refused(
            &bid_for_debt(&mut world, 0, trader, pay, whole + whole / 1_000),
            INVALID_INPUT,
            "a minimum above the rate",
        );
        // The last bid is cut short, and then a minimum without any room is refused for rounding.
        let minimum = whole - whole / 1_000;
        bid_for_debt(&mut world, 0, trader, pay, minimum).expect("the bid passes");
        paid += spent;
        minted += bought;
        assert_eq!(holding_balance(&world, trader.stable_id()), had - spent);
        assert_eq!(holding_balance(&world, trader.protocol_id()), held + bought);
        assert_eq!(
            total_supply(&world, protocol_token()),
            protocol_supply + minted
        );
        let auction = debt_auction(&world, 0);
        assert_eq!((auction.debt_covered, auction.minted), (paid, minted));
        assert_balanced(&world, &[lot], 13, 0);
    }
    assert_eq!(debt_auction(&world, 0).remaining(), 0);
    let ledger = ledger_of(&world);
    assert_eq!(
        (ledger.bad_debt, ledger.debt_on_auction),
        (left - DEBT_LOT, 0)
    );
    assert_refused(
        &bid_for_debt(&mut world, 0, &bob, 1_000, 0),
        INVALID_INPUT,
        "this auction is over",
    );
    start_debt_auction(&mut world).expect("the next lot gets its own auction");
    assert_eq!(ledger_of(&world).next_debt_auction, 2);
}

/// A known limit: the ledger hears of a shortfall when the collateral is gone. Until somebody buys
/// the last few units, surplus above the threshold can be sold, although it will be missing later.
#[test]
fn a_few_unsold_units_hide_a_shortfall_until_somebody_buys_them() {
    let (mut world, user, _, [alice, bob]) = indebted_world();
    accrue(&mut world).expect("fees are minted");
    let surplus = surplus_id(&world);
    transfer(
        &mut world,
        &bob.stable,
        surplus,
        SURPLUS_THRESHOLD + SURPLUS_LOT,
    )
    .expect("a gift");
    let lot = liquidate_at_quote(&mut world, &user, LOW_QUOTE);
    let Some(LiquidationState::Auction(opened)) = liquidation_state(&world, lot) else {
        panic!("an auction is open");
    };
    let rate = mul_div(opened.starting_price, ONE, ONE / 100 * 98);
    let pay = mul_div(opened.remaining_collateral() - 3, ONE, rate);
    bid_for_collateral(&mut world, lot, &bob, pay).expect("almost everything is sold");
    let Some(LiquidationState::Auction(left)) = liquidation_state(&world, lot) else {
        panic!("the auction is still open");
    };
    assert!((1..=5).contains(&left.remaining_collateral()));
    assert_eq!(ledger_of(&world).bad_debt, 0);

    // A lot of surplus leaves, and no more than what is above the threshold ever can.
    start_surplus_auction(&mut world).expect("the ledger knows of no bad debt");
    let had = holding_balance(&world, alice.stable_id());
    bid_for_collateral(&mut world, lot, &alice, 1_000).expect("anybody ends it");
    let cost = had - holding_balance(&world, alice.stable_id());
    let hidden = ledger_of(&world).bad_debt;
    println!("{cost} paid for the rest, {hidden} of bad debt was hidden");
    assert!(cost <= 5 && hidden > DEBT_LOT);
    assert_refused(
        &start_surplus_auction(&mut world),
        INVALID_INPUT,
        "bad debt comes first",
    );
    settle(&mut world).expect("what is left of the surplus is burned");
    assert!(ledger_of(&world).bad_debt < hidden);
}

/// At the cap a unit buys 4 tokens and no more, the auction still sells, and a step later anybody
/// may end it. What it did not raise is bad debt again.
#[test]
fn a_debt_auction_nobody_wants_ends_at_its_cap() {
    let (mut world, [alice, _], lot) = world_with_bad_debt();
    start_debt_auction(&mut world).expect("it starts");
    let before = ledger_of(&world);
    assert_refused(
        &start_debt_auction(&mut world),
        INVALID_INPUT,
        "one debt auction at a time",
    );
    wait(&mut world, STEPS_TO_CAP * STEP_SECONDS);
    assert_refused(
        &close_debt_auction(&mut world, 0),
        INVALID_INPUT,
        "the cap has just been reached",
    );
    bid_for_debt(&mut world, 0, &alice, 1, 0).expect("one unit");
    assert_eq!(holding_balance(&world, alice.protocol_id()), 4);
    wait(&mut world, 24 * 60 * 60);
    bid_for_debt(&mut world, 0, &alice, 1_000_000, 0).expect("a day later, at the same rate");
    assert_eq!(holding_balance(&world, alice.protocol_id()), 4_000_004);
    close_debt_auction(&mut world, 0).expect("anybody ends it");

    let returned = DEBT_LOT - 1_000_001;
    assert_eq!(debt_auction(&world, 0).debt_returned, returned);
    let ledger = ledger_of(&world);
    assert_eq!(
        (ledger.bad_debt, ledger.debt_on_auction),
        (before.bad_debt + returned, 0)
    );
    assert_balanced(&world, &[lot], 20, 0);
    let closed_again = close_debt_auction(&mut world, 0);
    assert_refused(&closed_again, INVALID_INPUT, "this auction is over");
    let late = bid_for_debt(&mut world, 0, &alice, 1_000, 0);
    assert_refused(&late, INVALID_INPUT, "this auction is over");

    start_debt_auction(&mut world).expect("the next one starts");
    bid_for_debt(&mut world, 1, &alice, 1_000, 0).expect("it sells");
    assert_eq!(
        debt_auction(&world, 1).minted,
        250,
        "from the first price again"
    );
}

/// Fees that accrue, and a unit from a stranger, are burned on the way and keep nobody from
/// starting. `Settle` leaves the open auction alone.
#[test]
fn neither_fees_nor_a_strangers_unit_stop_a_debt_auction() {
    let (mut world, [_, bob], lot) = world_with_bad_debt();
    settle(&mut world).expect("the surplus is burned");
    wait(&mut world, 60 * 60);
    let surplus = surplus_id(&world);
    transfer(&mut world, &bob.stable, surplus, 1).expect("a stranger sends one unit");
    let before = ledger_of(&world).bad_debt;
    start_debt_auction(&mut world).expect("it starts");
    assert_eq!(holding_balance(&world, surplus), 0);
    let ledger = ledger_of(&world);
    assert!(ledger.bad_debt + ledger.debt_on_auction < before);
    assert_eq!(ledger.debt_on_auction, DEBT_LOT);
    assert_balanced(&world, &[lot], 12, 0);

    wait(&mut world, 60 * 60);
    let bad_debt = ledger.bad_debt;
    settle(&mut world).expect("an hour of fees");
    let ledger = ledger_of(&world);
    assert!(ledger.bad_debt < bad_debt);
    assert_eq!(ledger.debt_on_auction, DEBT_LOT);
    assert_eq!(debt_auction(&world, 0).remaining(), DEBT_LOT);
    bid_for_debt(&mut world, 0, &bob, DEBT_LOT, 0).expect("one bid ends it");
    assert_balanced(&world, &[lot], 14, 0);
}

/// Without bad debt there is nothing to settle and nothing to raise.
#[test]
fn a_healthy_system_has_no_debt_auction() {
    let (mut world, user, _, [alice, _]) = indebted_world();
    accrue(&mut world).expect("fees are minted");
    assert!(holding_balance(&world, surplus_id(&world)) > 0);
    assert_refused(&settle(&mut world), INVALID_INPUT, "no bad debt");
    assert_refused(
        &start_debt_auction(&mut world),
        INVALID_INPUT,
        "below a lot",
    );

    let lot = liquidate_at_quote(&mut world, &user, LOW_QUOTE);
    assert_refused(
        &settle(&mut world),
        INVALID_INPUT,
        "debt in an open collateral auction is not bad debt yet",
    );
    bid_for_collateral(&mut world, lot, &alice, FUNDS).expect("all the collateral is sold");
    settle(&mut world).expect("now there is");
}

/// A freeze stops new loans and liquidations. Burning bad debt goes on.
#[test]
fn a_freeze_does_not_stop_paying_bad_debt() {
    let (mut world, [_, bob], lot) = world_with_bad_debt();
    freeze(&mut world);
    settle(&mut world).expect("settled while frozen");
    start_debt_auction(&mut world).expect("started while frozen");
    bid_for_debt(&mut world, 0, &bob, 2 * DEBT_LOT, 0).expect("bought while frozen");
    assert_eq!(debt_auction(&world, 0).remaining(), 0);
    assert_balanced(&world, &[lot], 14, 0);
}

/// The stablecoin gives its surplus to nobody but the house.
#[test]
fn nobody_else_moves_the_surplus() {
    let (mut world, [alice, _], _) = world_with_bad_debt();
    let surplus = surplus_id(&world);
    let before = holding_balance(&world, surplus);
    assert!(before > 0);
    let engine = stablecoin(&world, engine_id(&world));
    let actors = [
        token(&world, surplus),
        token(&world, definition_id(&world)),
        token(&world, alice.stable_id()),
    ];
    for message in [
        Message::CancelBadDebt { amount: 1 },
        Message::ReleaseSurplus {
            to: alice.stable_id(),
            amount: 1,
        },
    ] {
        let root = send(&mut world, engine, &actors, &[], &message);
        assert_refused(&root, INVALID_INPUT, "from nobody");
        let admin = world.admin.clone();
        let signed = send(&mut world, engine, &actors, &[&admin], &message);
        assert_refused(&signed, INVALID_INPUT, "signed by the admin");
        let mut declared = vec![engine];
        declared.extend_from_slice(&actors);
        let program = forward(&mut world, engine, &message, vec![], &declared);
        assert_refused(&program, INVALID_INPUT, "from another program");
    }
    assert_eq!(holding_balance(&world, surplus), before);
}

// ── Configuration ────────────────────────────────────────────────────────────────

/// The program itself checks that only the house can mint the protocol token.
#[test]
fn the_house_must_be_the_mint_authority() {
    let house_id = house(liquidation_id()).account_id;
    for (authority, is_right) in [
        (None, false),
        (Some(account(&treasury())), false),
        (Some(protocol_token()), false),
        (Some(house_id), true),
    ] {
        let mut world = world();
        initialize(&mut world);
        create_protocol_token(&mut world, authority);
        deploy_only(&mut world);
        let message = message_with_auctions(&world);
        let result = initialize_system(&mut world, &message);
        if is_right {
            result.expect("the house may mint");
            assert_eq!(ledger_of(&world).pending, None);
            assert_refused(
                &initialize_system(&mut world, &message),
                INVALID_INPUT,
                "the settings are written once",
            );
        } else {
            assert_refused(&result, INVALID_INPUT, "somebody else may mint, or nobody");
            assert_eq!(liquidation_state(&world, house_id), None);
        }
    }
}

/// Without a protocol token, fees still pay bad debt, and there are no auctions for the rest.
#[test]
fn without_a_protocol_token_fees_still_pay_bad_debt() {
    let (mut world, user) = world_at_the_ratio();
    let lender = lender(&mut world);
    create_protocol_token(&mut world, None);
    let [alice, _] = traders(&mut world, &lender);
    tick(&mut world.state, T0 + SIX_DAYS);
    let lot = liquidate_at_quote(&mut world, &user, LOW_QUOTE);
    bid_for_collateral(&mut world, lot, &alice, FUNDS).expect("all the collateral is sold");
    let before = ledger_of(&world);
    assert!(before.terms.auctions.is_none() && before.bad_debt > DEBT_LOT);
    assert_refused(
        &start_debt_auction(&mut world),
        INVALID_INPUT,
        "no protocol token",
    );
    settle(&mut world).expect("fees pay");
    assert!(ledger_of(&world).bad_debt < before.bad_debt);
    assert_balanced(&world, &[lot], 12, 0);
}

// ── The books, at random ─────────────────────────────────────────────────────────

/// Random loans, repayments, liquidations, bids, settlements, both system auctions, gifts and
/// burns, with a fixed seed. Two cases start with fees to sell and two with bad debt to raise.
/// After every transaction, refused ones included, the stablecoin in existence is the debt behind
/// it ([`assert_balanced`]) and is all in known holdings.
#[test]
fn random_histories_keep_the_books() {
    const SEED: u64 = 0x0014_2027_0101_0003;
    const ACTIONS: [&str; 15] = [
        "liquidate",
        "bid for collateral",
        "settle",
        "start a debt auction",
        "bid for debt",
        "close a debt auction",
        "accrue",
        "gift to the surplus",
        "borrow",
        "repay",
        "burn",
        "gift to the proceeds",
        "start a surplus auction",
        "bid for surplus",
        "close a surplus auction",
    ];
    println!("seed {SEED:#x}");
    let mut seed = SEED;
    // SplitMix64: a number from `low` to `high`, both included.
    let mut random = |low: u128, high: u128| {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        low + u128::from(z ^ (z >> 31)) % (high - low + 1)
    };
    let mut world = system_world();
    let users = [30_u8, 50].map(|byte| {
        let user = user(&mut world, byte, COLLATERAL);
        open_position(&mut world, &user, COLLATERAL).expect("a loan");
        generate(&mut world, &user, DEBT).expect("a loan");
        user
    });
    let lender = lender(&mut world);
    let traders = traders(&mut world, &lender);
    tick(&mut world.state, T0 + SIX_DAYS);
    let lots = [&users[0], &users[1]].map(|user| auction_id(liquidation_id(), user.id(), 0));
    for trader in &traders {
        transfer(&mut world, &treasury(), trader.protocol_id(), FUNDS).expect("a trader buys");
    }
    accrue(&mut world).expect("fees are minted");
    let healthy = world.state.clone();
    let first = liquidate_at_quote(&mut world, &users[0], LOW_QUOTE);
    bid_for_collateral(&mut world, first, &traders[0], FUNDS).expect("all the collateral is sold");
    let indebted = world.state.clone();
    let mut done = [0_u32; 15];
    let (mut covered, mut returned, mut sold, mut unsold) = (0, 0, 0, 0);
    for case in 0..4 {
        let is_healthy = case % 2 == 0;
        world.state = if is_healthy {
            healthy.clone()
        } else {
            indebted.clone()
        };
        let (mut transactions, mut burned) = (18, 0);
        for step in 0..50 {
            wait(&mut world, u64::try_from(random(0, 45)).unwrap());
            let trader = &traders[usize::try_from(random(0, 1)).unwrap()];
            let which = usize::try_from(random(0, 1)).unwrap();
            let pay = random(1, 60_000_000);
            let started = ledger_of(&world).next_debt_auction;
            let sale = ledger_of(&world).next_surplus_auction.checked_sub(1);
            // The first step starts the auction that the case is about.
            let action = match step {
                0 if is_healthy => 12,
                0 => 3,
                _ => usize::try_from(random(0, 14)).unwrap(),
            };
            let result = match (action, started.checked_sub(1)) {
                (0, _) => {
                    let price = quote(&world, ORACLE_ONE / 100 * random(120, 220));
                    set_quote(&mut world, price);
                    let id = users[which].id();
                    liquidate_at(&mut world, liquidation_id(), source_actor(), id, 0)
                }
                (1, _) if liquidation_state(&world, lots[which]).is_some() => {
                    bid_for_collateral(&mut world, lots[which], trader, pay)
                }
                (2, _) => settle(&mut world),
                (3, _) => start_debt_auction(&mut world),
                (4, Some(id)) => bid_for_debt(&mut world, id, trader, pay / 4 + 1, 0),
                (5, Some(id)) => {
                    if random(0, 2) == 0 {
                        wait(&mut world, (STEPS_TO_CAP + 1) * STEP_SECONDS);
                    }
                    close_debt_auction(&mut world, id)
                }
                (6, _) => accrue(&mut world),
                (7, _) => {
                    let to = surplus_id(&world);
                    transfer(&mut world, &trader.stable, to, pay / 1_000 + 1)
                }
                (8, _) => generate(&mut world, &lender, pay / 4 + 1),
                (9, _) => repay(&mut world, &lender, pay / 4 + 1),
                (10, _) => {
                    let amount = pay / 50 + 1;
                    let root = token(&world, trader.stable_id());
                    let declared = [root, token(&world, definition_id(&world))];
                    let burn = submit(
                        &mut world.state,
                        root,
                        &declared,
                        &[&trader.stable],
                        &token_core::Message::Burn { amount },
                    );
                    if burn.is_ok() {
                        burned += amount;
                    }
                    burn
                }
                (11, Some(id)) => {
                    let to = compute_proceeds_pda(liquidation_id(), debt_auction_id(id));
                    transfer(&mut world, &trader.stable, to, pay / 1_000 + 1)
                }
                (12, _) => start_surplus_auction(&mut world),
                (13, _) if sale.is_some() => {
                    bid_for_surplus(&mut world, sale.unwrap(), trader, pay / 10 + 1, 0)
                }
                (14, _) if sale.is_some() => {
                    if random(0, 2) == 0 {
                        wait(&mut world, (STEPS_TO_CAP + 1) * STEP_SECONDS);
                    }
                    close_surplus_auction(&mut world, sale.unwrap())
                }
                // Nothing to act on yet.
                _ => continue,
            };
            transactions += 1;
            done[action] += u32::from(result.is_ok());
            assert_balanced(&world, &lots, transactions, burned);
            let mut holdings = vec![
                world.stablecoin,
                surplus_id(&world),
                users[0].stable_id(),
                users[1].stable_id(),
                lender.stable_id(),
                traders[0].stable_id(),
                traders[1].stable_id(),
            ];
            holdings.extend(lots.map(|lot| compute_proceeds_pda(liquidation_id(), lot)));
            holdings.extend(
                (0..ledger_of(&world).next_debt_auction)
                    .map(|id| compute_proceeds_pda(liquidation_id(), debt_auction_id(id))),
            );
            holdings.extend((0..ledger_of(&world).next_surplus_auction).map(surplus_lot_id));
            assert_held(&world, &holdings);
        }
        let ledger = ledger_of(&world);
        let started = if is_healthy {
            ledger.next_surplus_auction
        } else {
            ledger.next_debt_auction
        };
        assert!(started > 0, "case {case} proves nothing");
        for id in 0..ledger.next_surplus_auction {
            let auction = surplus_auction(&world, id);
            assert!(auction.raised >= mul_div(auction.sold, SURPLUS_FLOOR, ONE));
            sold += u32::from(auction.sold == auction.lot);
            unsold += u32::from(auction.returned > 0);
        }
        for id in 0..ledger.next_debt_auction {
            let auction = debt_auction(&world, id);
            assert!(auction.minted <= mul_div(auction.debt_covered, DEBT_CAP, ONE));
            covered += u32::from(auction.debt_covered == auction.debt_to_cover);
            returned += u32::from(auction.debt_returned > 0);
        }
        println!(
            "case {case}: {transactions} transactions, {} surplus and {} debt auctions, bad debt {}, \
             rounding {}",
            ledger.next_surplus_auction,
            ledger.next_debt_auction,
            ledger.bad_debt,
            all_debt(&world, &lots) - total_supply(&world, definition_id(&world)) - burned
        );
    }
    for (name, count) in ACTIONS.iter().zip(done) {
        println!("{count:>4} {name}");
    }
    println!("debt auctions: {covered} covered, {returned} closed at the cap");
    println!("surplus auctions: {sold} sold out, {unsold} closed at the floor");
    assert!(done.iter().all(|count| *count > 0), "every action happened");
    assert!(covered > 0 && returned > 0 && sold > 0 && unsold > 0);
}

// ── Private bidders ──────────────────────────────────────────────────────────────

fn catalog(world: &World) -> Vec<(AccountId, &'static [u8])> {
    let clock: &'static [u8] = Box::leak(programs::clock().elf().to_vec().into_boxed_slice());
    vec![
        (world.stablecoin, STABLECOIN_ELF),
        (world.token, TOKEN_ELF),
        (liquidation_id(), LIQUIDATION_ELF),
        (clock_account_id(), clock),
    ]
}

fn private_holding(definition_id: AccountId, balance: u128) -> Vec<u8> {
    TokenState::Holding(TokenHolding {
        definition_id,
        balance,
    })
    .encode()
}

/// A private account with an empty holding of `definition`.
fn private_holder(world: &mut World, byte: u8, definition: AccountId) -> PrivateAccount {
    let mut holder = PrivateAccount::new(byte);
    let programs = catalog(world);
    PrivateCall::to(
        token(world, holder.id()),
        &token_core::Message::InitializeHolding { definition },
    )
    .authorized(&holder)
    .public(token(world, definition))
    .submit(&mut world.state, &programs)
    .expect("the private holding is initialized");
    holder.settle(&world.state, world.token, private_holding(definition, 0));
    holder
}

/// Receives the one message waiting for `holder`, which then holds `balance`.
fn receive(world: &mut World, holder: &mut PrivateAccount, definition: AccountId, balance: u128) {
    let programs = catalog(world);
    let waiting = Pending::from(&world.state, 0)
        .into_iter()
        .rev()
        .find(|message| message.is_for(holder))
        .expect("a credit waits for the private holder");
    waiting
        .receive(&world.state, holder)
        .submit(&mut world.state, &programs)
        .expect("the private holder receives it");
    holder.settle(
        &world.state,
        world.token,
        private_holding(definition, balance),
    );
}

/// Paid from a private holding, minted to another. Nothing public answers the bidder, so the proof
/// settles 0, 12 and 60 seconds after it is made, at the rate of that moment. The last one is for
/// more than is left, and ends the auction.
#[test]
fn a_private_bid_for_debt_settles_whenever_it_lands() {
    let (mut world, [alice, bob], lot) = world_with_bad_debt();
    let stable = definition_id(&world);
    let programs = catalog(&world);
    let mut bidder = private_holder(&mut world, 100, stable);
    PrivateCall::to(
        token(&world, bob.stable_id()),
        &token_core::Message::Transfer {
            to: bidder.id(),
            amount: 50_000_000,
        },
    )
    .signer(&bob.stable)
    .public(token(&world, bob.stable_id()))
    .recover(&bidder)
    .submit(&mut world.state, &programs)
    .expect("bob funds the private bidder");
    receive(&mut world, &mut bidder, stable, 50_000_000);

    start_debt_auction(&mut world).expect("it starts");
    wait(&mut world, 5);
    let id = debt_auction_id(0);
    let proven_at = now(&world);
    for (byte, seconds, pay) in [
        (110, 0, 4_000_000),
        (120, 12, 4_000_000),
        (130, 60, 4_000_000),
        (140, 60, 20_000_000),
    ] {
        let state = world.state.clone();
        let mut recipient = private_holder(&mut world, byte, protocol_token());
        let minimum = mul_div(pay, offer(5), ONE);
        let message = bid_message(&world, id, pay, minimum, recipient.id(), alice.stable_id());
        let mut call = PrivateCall::to(Actor::new(bidder.id(), liquidation_id()), &message)
            .authorized(&bidder)
            .recover(&recipient)
            .public(token(&world, alice.stable_id()));
        for actor in debt_bid_actors(&world, id) {
            call = call.public(actor);
        }
        call.settle_at = Some(proven_at + seconds * 1_000);
        call.submit(&mut world.state, &programs)
            .unwrap_or_else(|error| panic!("{seconds} s after its proof: {error:?}"));
        let paid = pay.min(DEBT_LOT);
        let bought = mul_div(paid, offer(5 + seconds), ONE);
        let auction = debt_auction(&world, 0);
        assert_eq!((auction.debt_covered, auction.minted), (paid, bought));
        assert_balanced(&world, &[lot], 20, 0);
        receive(&mut world, &mut recipient, protocol_token(), bought);
        world.state = state;
    }
}

// ── Cycles ───────────────────────────────────────────────────────────────────────

/// What a transaction is charged, metered as in `stablecoin_cycles.rs`.
fn charge(
    world: &World,
    root: Actor,
    past_root: &[Actor],
    signers: &[&TestSigner],
    message: &LiquidationMessage,
) -> u64 {
    let mut declared = vec![root];
    declared.extend_from_slice(past_root);
    let tx = transaction(&world.state, root, &declared, signers, message);
    ValidatedStateDiff::from_public_transaction_with_cycle_budget(&tx, &world.state, 1, 0, 1 << 36)
        .map(|(_, charge)| charge.cycles)
        .unwrap_or_else(|error| panic!("the metered dry run fails: {error:?}"))
}

fn charge_of_bid(
    world: &World,
    auction: AccountId,
    trader: &Trader,
    bought_to: AccountId,
    actors: Vec<Actor>,
    pay: u128,
) -> u64 {
    let mut past_root = vec![token(world, trader.stable_id()), token(world, bought_to)];
    past_root.extend(actors);
    let message = bid_message(world, auction, pay, 1, bought_to, trader.stable_id());
    let root = Actor::new(trader.stable_id(), liquidation_id());
    charge(world, root, &past_root, &[&trader.stable], &message)
}

#[test]
#[ignore = "cycle measurement; run with --include-ignored, and --nocapture for the figures"]
fn every_step_fits_the_compute_limit() {
    let (mut world, user, _, [alice, bob]) = indebted_world();
    let id = liquidation_id();
    let lot = liquidate_at_quote(&mut world, &user, LOW_QUOTE);
    let last_collateral = charge_of_bid(
        &world,
        lot,
        &alice,
        alice.collateral_id(),
        collateral_bid_actors(&world, lot),
        FUNDS,
    );
    bid_for_collateral(&mut world, lot, &alice, FUNDS).expect("all the collateral is sold");
    wait(&mut world, 60 * 60);
    let settling = charge(
        &world,
        ledger(id),
        &settle_actors(&world),
        &[],
        &LiquidationMessage::Settle,
    );
    let starting = charge(
        &world,
        ledger(id),
        &start_debt_actors(&world, 0),
        &[],
        &LiquidationMessage::StartDebtAuction,
    );
    start_debt_auction(&mut world).expect("it starts");
    // Long after the cap, where the price takes the most arithmetic.
    wait(&mut world, 30 * 24 * 60 * 60);
    let auction = debt_auction_id(0);
    let bid = |pay| {
        charge_of_bid(
            &world,
            auction,
            &bob,
            bob.protocol_id(),
            debt_bid_actors(&world, auction),
            pay,
        )
    };
    let (partial, last) = (bid(1_000), bid(FUNDS));
    let closing = charge(
        &world,
        Actor::new(auction, id),
        &[clock_core::clock_actor(), ledger(id)],
        &[],
        &LiquidationMessage::Close,
    );
    for (name, cycles) in [
        ("Collateral bid (last, with a shortfall)", last_collateral),
        ("Settle", settling),
        ("StartDebtAuction (settles first)", starting),
        ("Debt bid (partial)", partial),
        ("Debt bid (last, with change)", last),
        ("Close (debt auction)", closing),
    ] {
        println!(
            "| {name:<40} | {cycles:>8} | {:>4} in a block of {MAX_GAS_EXEC} |",
            MAX_GAS_EXEC / cycles
        );
        assert!(
            cycles < 2_000_000,
            "{name} is over the default compute limit"
        );
    }
}
