//! RFP-014 item 03: the surplus auction on the real guests, from the fees to the burned protocol
//! tokens. What a bid should buy is computed here a step at a time, not with the program's own
//! arithmetic.
//!
//! [`assert_refused`] sees only an exit code, so each refusal is paired with the same transaction
//! passing once the one thing under test changes; the handlers' unit tests pin the messages.
//!
//! With the check of the compute limit, which is ignored by default:
//!
//! ```sh
//! RISC0_DEV_MODE=1 cargo test -p integration_tests --test surplus_auction -- --include-ignored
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
#[expect(
    dead_code,
    reason = "the harness is shared with tests/system_auctions.rs; this target uses part of it"
)]
#[path = "stablecoin/system_harness.rs"]
mod system_harness;

use clock_core::{clock_account_id, clock_actor};
use harness::*;
use integration_tests::{
    account, assert_refused, key,
    private::{Pending, PrivateAccount, PrivateCall},
    tick,
};
use lee::{error::LeeError, ValidatedStateDiff};
use lee_core::{
    account::{AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{
    auction::ONE, compute_proceeds_pda, compute_surplus_auction_pda, Bid, Internal,
    LiquidationState, Message, SurplusAuction,
};
use liquidation_harness::*;
use liquidation_methods::LIQUIDATION_ELF;
use program_revert::INVALID_INPUT;
use stablecoin_core::math::{mul_div, mul_div_ceil};
use stablecoin_methods::STABLECOIN_ELF;
use system_harness::*;
use token_core::{TokenHolding, TokenState};
use token_methods::TOKEN_ELF;

/// 8 × 0.8 ^ 13 is the first price below the floor.
const STEPS_TO_FLOOR: u64 = 13;
/// Protocol tokens each trader has.
const TOKENS: u128 = 100_000_000;

/// Surplus for more than two lots, and two traders with protocol tokens.
fn surplus_world() -> (World, [Trader; 2]) {
    let mut world = system_world();
    let lender = lender(&mut world);
    let traders = traders(&mut world, &lender);
    for trader in &traders {
        transfer(&mut world, &treasury(), trader.protocol_id(), TOKENS).expect("a trader buys");
    }
    tick(&mut world.state, T0 + SIX_DAYS);
    accrue(&mut world).expect("fees are minted");
    let fees = holding_balance(&world, surplus_id(&world));
    assert!(fees > SURPLUS_THRESHOLD + 2 * SURPLUS_LOT, "{fees}");
    (world, traders)
}

/// The same with the first auction open.
fn open_auction() -> (World, [Trader; 2]) {
    let (mut world, traders) = surplus_world();
    start(&mut world).expect("anybody starts the auction");
    (world, traders)
}

fn lot_id(id: u64) -> AccountId {
    compute_surplus_auction_pda(liquidation_id(), id)
}

fn proceeds_id(id: u64) -> AccountId {
    compute_proceeds_pda(liquidation_id(), lot_id(id))
}

fn auction_of(world: &World, id: u64) -> SurplusAuction {
    match liquidation_state(world, lot_id(id)) {
        Some(LiquidationState::SurplusAuction(auction)) => auction,
        other => panic!("expected a surplus auction, got {other:?}"),
    }
}

/// Every actor `StartSurplusAuction` reaches past the ledger, for the auction `id`.
fn start_actors(world: &World, id: u64) -> Vec<Actor> {
    let mut actors = settle_actors(world);
    actors.extend([
        token(world, lot_id(id)),
        token(world, proceeds_id(id)),
        token(world, protocol_token()),
        Actor::new(lot_id(id), liquidation_id()),
    ]);
    actors
}

fn start(world: &mut World) -> Result<Vec<TransactionEvent>, LeeError> {
    let actors = start_actors(world, ledger_of(world).next_surplus_auction);
    let root = ledger(liquidation_id());
    send(world, root, &actors, &[], &Message::StartSurplusAuction)
}

/// Every actor a bid reaches past the bidder's own account and the two holdings it names. The
/// ledger is reached only by the bid that ends the auction.
fn bid_actors(world: &World, id: u64) -> Vec<Actor> {
    vec![
        token(world, proceeds_id(id)),
        Actor::new(lot_id(id), liquidation_id()),
        clock_actor(),
        token(world, protocol_token()),
        token(world, lot_id(id)),
        ledger(liquidation_id()),
    ]
}

/// A bid from `trader`, whose holding of protocol tokens signs, with the change back to it.
fn bid(
    world: &mut World,
    id: u64,
    trader: &Trader,
    pay: u128,
    minimum: u128,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let (bought, change) = (trader.stable_id(), trader.protocol_id());
    let message = bid_message(world, lot_id(id), pay, minimum, bought, change);
    send_bid(world, id, trader, &message)
}

fn send_bid(
    world: &mut World,
    id: u64,
    trader: &Trader,
    message: &Message,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let mut actors = vec![
        token(world, trader.protocol_id()),
        token(world, trader.stable_id()),
    ];
    actors.extend(bid_actors(world, id));
    let root = Actor::new(trader.protocol_id(), liquidation_id());
    send(world, root, &actors, &[&trader.protocol], message)
}

fn close_actors(world: &World, id: u64) -> Vec<Actor> {
    vec![
        clock_actor(),
        token(world, lot_id(id)),
        token(world, surplus_id(world)),
        ledger(liquidation_id()),
    ]
}

fn close_auction(world: &mut World, id: u64) -> Result<Vec<TransactionEvent>, LeeError> {
    let actors = close_actors(world, id);
    let root = Actor::new(lot_id(id), liquidation_id());
    send(world, root, &actors, &[], &Message::Close)
}

/// What a stablecoin costs after `seconds`, a step at a time.
fn price_after(seconds: u64) -> u128 {
    let mut price = SURPLUS_PRICE;
    for _ in 0..seconds / STEP_SECONDS {
        price = mul_div(price, SURPLUS_STEP_RATIO, ONE).max(SURPLUS_FLOOR);
    }
    price
}

/// What `pay` costs and buys of the `left` stablecoin at `price`.
fn expected_fill(left: u128, pay: u128, price: u128) -> (u128, u128) {
    let bought = mul_div(pay, ONE, price);
    if bought <= left {
        (pay, bought)
    } else {
        (mul_div_ceil(left, price, ONE), left)
    }
}

/// The record, both holdings and the ledger agree. `strangers` is what strangers sent to the lot's
/// and to the proceeds holding.
#[track_caller]
fn assert_accounted(world: &World, id: u64, strangers: [u128; 2]) -> SurplusAuction {
    let auction = auction_of(world, id);
    assert_eq!(auction.pending, None);
    assert_eq!(
        auction.lot,
        auction.sold + auction.returned + auction.remaining()
    );
    assert_eq!(
        holding_balance(world, lot_id(id)),
        auction.remaining() + strangers[0]
    );
    assert_eq!(holding_balance(world, proceeds_id(id)), strangers[1]);
    let ledger = ledger_of(world);
    assert_eq!(ledger.pending, None);
    if ledger.next_surplus_auction == id + 1 {
        let open = auction.remaining() > 0;
        assert_eq!(
            ledger.surplus_on_auction,
            if open { auction.lot } else { 0 }
        );
    }
    auction
}

/// Nothing but what a refused transaction may not change.
fn snapshot_of(world: &World, id: u64, trader: &Trader) -> Vec<lee_core::account::Account> {
    [
        lot_id(id),
        proceeds_id(id),
        ledger(liquidation_id()).account_id,
        surplus_id(world),
        protocol_token(),
        trader.stable_id(),
    ]
    .map(|id| world.state.get_account_by_id(id))
    .into()
}

/// Three bids at three prices: the last one offers more than the rest costs.
#[test]
fn a_lot_of_fees_is_sold_and_the_payment_is_burned() {
    let (mut world, [alice, bob]) = surplus_world();
    let stable = definition_id(&world);
    let supply = total_supply(&world, stable);
    let fees = holding_balance(&world, surplus_id(&world));
    start(&mut world).expect("anybody starts the auction");
    let opened = assert_accounted(&world, 0, [0, 0]);
    assert_eq!((opened.lot, opened.opened_at), (SURPLUS_LOT, now(&world)));
    assert_eq!(ledger_of(&world).surplus_on_auction, SURPLUS_LOT);
    assert_eq!(
        holding_balance(&world, surplus_id(&world)),
        fees - SURPLUS_LOT
    );
    assert_refused(
        &start(&mut world),
        INVALID_INPUT,
        "one surplus auction at a time",
    );

    let tokens = total_supply(&world, protocol_token());
    let (mut burned, mut sold) = (0, 0);
    let mut age = 0;
    for (seconds, trader, pay) in [
        (0, &alice, 1_000_003),
        (25, &bob, 700_000),
        (30, &alice, 5_000_000),
    ] {
        wait(&mut world, seconds);
        age += seconds;
        let price = price_after(age);
        let (paid, bought) = expected_fill(SURPLUS_LOT - sold, pay, price);
        let whole = mul_div(pay, ONE, price);
        let had = holding_balance(&world, trader.protocol_id());
        let held = holding_balance(&world, trader.stable_id());
        assert_refused(
            &bid(&mut world, 0, trader, pay, whole + whole / 1_000),
            INVALID_INPUT,
            "a minimum above the price",
        );
        bid(&mut world, 0, trader, pay, whole).expect("the bid passes");
        burned += paid;
        sold += bought;
        assert_eq!(holding_balance(&world, trader.protocol_id()), had - paid);
        assert_eq!(holding_balance(&world, trader.stable_id()), held + bought);
        assert_eq!(total_supply(&world, protocol_token()), tokens - burned);
        let auction = assert_accounted(&world, 0, [0, 0]);
        assert_eq!((auction.sold, auction.raised), (sold, burned));
    }
    assert_eq!(sold, SURPLUS_LOT);
    assert_eq!(total_supply(&world, stable), supply, "only hands changed");
    assert_eq!(ledger_of(&world).surplus_on_auction, 0);

    // It is over, for good, and the next lot gets its own auction at the first price.
    let late = bid(&mut world, 0, &bob, 1_000, 0);
    assert_refused(&late, INVALID_INPUT, "this auction is over");
    wait(&mut world, (STEPS_TO_FLOOR + 1) * STEP_SECONDS);
    let closed = close_auction(&mut world, 0);
    assert_refused(&closed, INVALID_INPUT, "this auction is over");
    start(&mut world).expect("the next auction starts");
    bid(&mut world, 1, &bob, 80, 0).expect("it sells");
    assert_eq!(assert_accounted(&world, 1, [0, 0]).sold, 10);
}

/// A step at the floor: not earlier, not twice, and until then a single unit still buys.
#[test]
fn an_auction_nobody_wants_returns_its_lot_at_the_floor() {
    let (mut world, [alice, _]) = open_auction();
    let surplus = surplus_id(&world);
    let before = holding_balance(&world, surplus);
    assert_refused(
        &close_auction(&mut world, 0),
        INVALID_INPUT,
        "it has just opened",
    );
    wait(&mut world, STEPS_TO_FLOOR * STEP_SECONDS);
    assert_refused(
        &close_auction(&mut world, 0),
        INVALID_INPUT,
        "the floor has just been reached",
    );
    wait(&mut world, STEP_SECONDS - 1);
    assert_refused(
        &close_auction(&mut world, 0),
        INVALID_INPUT,
        "a second too early",
    );
    bid(&mut world, 0, &alice, 1, 2).expect("one token buys two at the floor");
    wait(&mut world, 1);
    close_auction(&mut world, 0).expect("anybody ends it");

    let ended = assert_accounted(&world, 0, [0, 0]);
    assert_eq!((ended.sold, ended.returned), (2, SURPLUS_LOT - 2));
    assert_eq!(
        holding_balance(&world, surplus),
        before + SURPLUS_LOT - 2,
        "nothing accrues in this transaction"
    );
    let again = close_auction(&mut world, 0);
    assert_refused(&again, INVALID_INPUT, "this auction is over");
    let late = bid(&mut world, 0, &alice, 1_000, 0);
    assert_refused(&late, INVALID_INPUT, "this auction is over");

    start(&mut world).expect("what came back can be sold again");
    assert_eq!(assert_accounted(&world, 1, [0, 0]).lot, SURPLUS_LOT);
}

/// An auction that is ready to be closed still sells until somebody does.
#[test]
fn a_bid_can_still_take_the_lot_after_the_floor() {
    let (mut world, [alice, _]) = open_auction();
    wait(&mut world, 24 * 60 * 60);
    bid(&mut world, 0, &alice, TOKENS, 2 * TOKENS).expect("the floor price stands");
    let ended = assert_accounted(&world, 0, [0, 0]);
    assert_eq!((ended.sold, ended.raised), (SURPLUS_LOT, SURPLUS_LOT / 2));
}

/// The return and the last message can't be left out by whoever closes or buys last: LEZ refuses a
/// transaction that doesn't declare where they go.
#[test]
fn nobody_can_end_an_auction_and_hide_it() {
    let (mut world, [alice, _]) = open_auction();
    wait(&mut world, (STEPS_TO_FLOOR + 1) * STEP_SECONDS);
    let before = snapshot_of(&world, 0, &alice);
    let root = Actor::new(lot_id(0), liquidation_id());
    for hidden in [token(&world, surplus_id(&world)), ledger(liquidation_id())] {
        let mut actors = close_actors(&world, 0);
        actors.retain(|actor| *actor != hidden);
        let result = send(&mut world, root, &actors, &[], &Message::Close);
        println!("without {hidden:?}: {result:?}");
        assert!(result.is_err());
        assert_eq!(snapshot_of(&world, 0, &alice), before);
    }

    let id = lot_id(0);
    let (stable, tokens) = (alice.stable_id(), alice.protocol_id());
    let message = bid_message(&world, id, SURPLUS_LOT, 0, stable, tokens);
    let mut actors = vec![token(&world, tokens), token(&world, stable)];
    actors.extend(bid_actors(&world, 0));
    actors.retain(|actor| *actor != ledger(liquidation_id()));
    let seat = Actor::new(tokens, liquidation_id());
    let result = send(&mut world, seat, &actors, &[&alice.protocol], &message);
    println!("the last bid without the ledger: {result:?}");
    assert!(result.is_err());
    assert_eq!(snapshot_of(&world, 0, &alice), before);

    close_auction(&mut world, 0).expect("with all of them it passes");
}

/// Tokens that strangers leave in the two holdings buy nothing, and stay.
#[test]
fn strangers_tokens_change_nothing() {
    let (mut world, [alice, bob]) = open_auction();
    transfer(&mut world, &bob.stable, lot_id(0), 700).expect("into the lot's holding");
    transfer(&mut world, &bob.protocol, proceeds_id(0), 9_000).expect("into the proceeds");
    assert_accounted(&world, 0, [700, 9_000]);
    let tokens = total_supply(&world, protocol_token());

    // More than the lot costs: the change is alice's own, and no more.
    let had = holding_balance(&world, alice.protocol_id());
    let held = holding_balance(&world, alice.stable_id());
    bid(&mut world, 0, &alice, 1_000, 0).expect("a part");
    bid(&mut world, 0, &alice, 20_000_000, 0).expect("the rest");
    let cost = 1_000 + (SURPLUS_LOT - 125) * 8;
    assert_eq!(holding_balance(&world, alice.protocol_id()), had - cost);
    assert_eq!(
        holding_balance(&world, alice.stable_id()),
        held + SURPLUS_LOT
    );
    assert_eq!(total_supply(&world, protocol_token()), tokens - cost);
    assert_accounted(&world, 0, [700, 9_000]);

    // The same when it is closed: only the lot goes back.
    start(&mut world).expect("the next auction");
    transfer(&mut world, &bob.stable, lot_id(1), 700).expect("into the lot's holding");
    wait(&mut world, (STEPS_TO_FLOOR + 1) * STEP_SECONDS);
    let before = holding_balance(&world, surplus_id(&world));
    close_auction(&mut world, 1).expect("it is closed");
    assert_eq!(
        holding_balance(&world, surplus_id(&world)),
        before + SURPLUS_LOT
    );
    assert_accounted(&world, 1, [700, 0]);
}

/// Every wrong account a bid can name.
#[test]
fn a_bid_has_to_pay_with_the_protocol_token_and_take_the_stablecoin() {
    let (mut world, [alice, _]) = open_auction();
    let (stable, tokens) = (alice.stable_id(), alice.protocol_id());
    let before = snapshot_of(&world, 0, &alice);
    let lot = lot_id(0);
    for (bought_to, change_to, reason) in [
        (lot, tokens, "the stablecoin cannot go to the auction"),
        (stable, proceeds_id(0), "the change cannot stay there"),
        (tokens, tokens, "a holding of another token"),
    ] {
        let message = bid_message(&world, lot, 8_000, 0, bought_to, change_to);
        let result = send_bid(&mut world, 0, &alice, &message);
        assert_refused(&result, INVALID_INPUT, reason);
        assert_eq!(snapshot_of(&world, 0, &alice), before);
    }

    // Paid in stablecoin, which the proceeds holding does not take.
    let message = bid_message(&world, lot, 8_000, 0, stable, stable);
    let mut actors = vec![token(&world, stable)];
    actors.extend(bid_actors(&world, 0));
    let seat = Actor::new(stable, liquidation_id());
    let result = send(&mut world, seat, &actors, &[&alice.stable], &message);
    assert_refused(&result, INVALID_INPUT, "recipient holds another token");

    // Paid through a program that moves nothing.
    let mut elsewhere = bid_message(&world, lot, 8_000, 0, stable, tokens);
    if let Message::Bid {
        token_program_id, ..
    } = &mut elsewhere
    {
        *token_program_id = SOURCE;
    }
    let mut actors = vec![
        Actor::new(tokens, SOURCE),
        token(&world, tokens),
        token(&world, stable),
    ];
    actors.extend(bid_actors(&world, 0));
    let seat = Actor::new(tokens, liquidation_id());
    let result = send(&mut world, seat, &actors, &[&alice.protocol], &elsewhere);
    assert_refused(&result, INVALID_INPUT, "another token program");
    assert_eq!(snapshot_of(&world, 0, &alice), before);

    // Nobody signs for alice.
    let message = bid_message(&world, lot, 8_000, 1_000, stable, tokens);
    let result = send(&mut world, seat, &actors, &[], &message);
    assert_refused(&result, INVALID_INPUT, "the bidder must authorize the bid");
    assert_eq!(snapshot_of(&world, 0, &alice), before);

    send_bid(&mut world, 0, &alice, &message).expect("with the right ones it passes");
    assert_accounted(&world, 0, [0, 0]);
}

/// The same program's own messages, from the outside: as a root and from another program.
#[test]
fn outsiders_cannot_speak_for_the_program() {
    let (mut world, [alice, _]) = open_auction();
    let before = snapshot_of(&world, 0, &alice);
    let id = liquidation_id();
    let auction = Actor::new(lot_id(0), id);
    let forged = SurplusAuction {
        lot: SURPLUS_LOT,
        ..auction_of(&world, 0)
    };
    let free = Bid {
        pay: 4_000_000,
        minimum_collateral: 0,
        collateral_to: alice.stable_id(),
        change_to: alice.protocol_id(),
    };
    let mut declared = bid_actors(&world, 0);
    declared.extend([
        house(id),
        stablecoin(&world, engine_id(&world)),
        token(&world, surplus_id(&world)),
        token(&world, alice.stable_id()),
        token(&world, alice.protocol_id()),
        token(&world, definition_id(&world)),
    ]);
    for (to, message) in [
        (auction, Internal::OpenSurplusAuction(forged)),
        (
            auction,
            Internal::Bid {
                token_program_id: world.token,
                bid: free,
            },
        ),
        (ledger(id), Internal::SurplusAuctionEnded { id: 0 }),
        (
            house(id),
            Internal::ReleaseSurplus {
                to: alice.stable_id(),
                amount: 1,
            },
        ),
    ] {
        let root = send(&mut world, to, &declared, &[], &message);
        assert_refused(&root, INVALID_INPUT, "as a root message");
        let program = forward(&mut world, to, &message, vec![], &declared);
        assert_refused(&program, INVALID_INPUT, "from another program");
        assert_eq!(snapshot_of(&world, 0, &alice), before);
    }
    // The next auction's account does not exist yet, and LEZ lets nobody but the program reach it.
    let next = Actor::new(lot_id(1), id);
    let opening = Internal::OpenSurplusAuction(auction_of(&world, 0));
    let result = send(&mut world, next, &declared, &[], &opening);
    assert!(result.is_err(), "{result:?}");
    assert_eq!(liquidation_state(&world, lot_id(1)), None);
    // The same clock reply that settles a step, from somebody who is not the clock.
    let time = clock_core::Reply::Timestamp(u64::MAX);
    let program = forward(&mut world, auction, &time, vec![], &declared);
    assert_refused(&program, INVALID_INPUT, "not the clock");
    bid(&mut world, 0, &alice, 4_000_000, 0).expect("a paid bid takes the lot");
}

/// What the ledger checks before it starts one.
#[test]
fn surplus_is_sold_only_above_the_threshold_and_without_bad_debt() {
    let mut world = system_world();
    let lender = lender(&mut world);
    let [alice, _] = traders(&mut world, &lender);
    let surplus = surplus_id(&world);
    let enough = SURPLUS_THRESHOLD + SURPLUS_LOT;
    let fees = holding_balance(&world, surplus);
    transfer(&mut world, &alice.stable, surplus, enough - fees - 1).expect("a gift");
    assert_refused(
        &start(&mut world),
        INVALID_INPUT,
        "a unit below the threshold and a lot",
    );
    transfer(&mut world, &alice.stable, surplus, 1).expect("one unit more");
    let fresh = world.state.clone();
    start(&mut world).expect("the lot is there");
    assert_eq!(holding_balance(&world, surplus), SURPLUS_THRESHOLD);

    world.state = fresh;
    let borrower = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &borrower, COLLATERAL).expect("the position opens");
    generate(&mut world, &borrower, DEBT).expect("the debt is generated");
    tick(&mut world.state, T0 + SIX_DAYS);
    let price = quote(&world, ORACLE_ONE / 10 * 18);
    set_quote(&mut world, price);
    liquidate_at(
        &mut world,
        liquidation_id(),
        source_actor(),
        borrower.id(),
        0,
    )
    .expect("the loan is liquidated");
    let lot = auction_id(liquidation_id(), borrower.id(), 0);
    bid_for_collateral(&mut world, lot, &alice, 90_000_000).expect("the collateral is sold");
    assert!(ledger_of(&world).bad_debt > 0);
    assert_refused(&start(&mut world), INVALID_INPUT, "bad debt comes first");
}

/// A freeze keeps the surplus in. An auction that is open goes on to its end.
#[test]
fn a_freeze_stops_new_auctions_and_no_open_one() {
    let (mut world, [alice, _]) = surplus_world();
    freeze(&mut world);
    assert_refused(&start(&mut world), INVALID_INPUT, "frozen");
    unfreeze(&mut world);
    start(&mut world).expect("the same start passes");
    freeze(&mut world);
    bid(&mut world, 0, &alice, 8_000, 1_000).expect("a bid while frozen");
    wait(&mut world, (STEPS_TO_FLOOR + 1) * STEP_SECONDS);
    close_auction(&mut world, 0).expect("closed while frozen");
    assert_accounted(&world, 0, [0, 0]);
}

/// Fees accrue and a lot of them goes on sale; while it is, a loan goes under water. The open
/// auction ends undisturbed, no other starts before the bad debt is paid by a debt auction and by
/// later fees, and then surplus is sold again.
#[test]
fn from_fees_through_bad_debt_and_back() {
    let mut world = system_world();
    let borrower = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &borrower, COLLATERAL).expect("the position opens");
    generate(&mut world, &borrower, DEBT).expect("the debt is generated");
    let lender = lender(&mut world);
    let [alice, bob] = traders(&mut world, &lender);
    for trader in [&alice, &bob] {
        transfer(&mut world, &treasury(), trader.protocol_id(), TOKENS).expect("a trader buys");
    }
    tick(&mut world.state, T0 + SIX_DAYS);
    start(&mut world).expect("the fees are enough for a lot");
    bid(&mut world, 0, &alice, 800_000, 100_000).expect("a part is sold");
    let lot = auction_id(liquidation_id(), borrower.id(), 0);
    let lots = [lot];
    assert_balanced(&world, &lots, 10, 0);

    let price = quote(&world, ORACLE_ONE / 10 * 18);
    set_quote(&mut world, price);
    liquidate_at(
        &mut world,
        liquidation_id(),
        source_actor(),
        borrower.id(),
        0,
    )
    .expect("the loan is liquidated");
    bid_for_collateral(&mut world, lot, &alice, FUNDS).expect("all the collateral is sold");
    let ledger = ledger_of(&world);
    assert!(ledger.bad_debt > 2 * DEBT_LOT, "{}", ledger.bad_debt);
    assert_eq!(ledger.surplus_on_auction, SURPLUS_LOT);
    assert_balanced(&world, &lots, 12, 0);

    // The lot on sale is not surplus any more: settling takes only what is in the holding.
    settle(&mut world).expect("the rest of the fees are burned");
    assert_eq!(assert_accounted(&world, 0, [0, 0]).remaining(), 400_000);
    bid(&mut world, 0, &bob, 5_000_000, 0).expect("the last bid ends it");
    assert_eq!(assert_accounted(&world, 0, [0, 0]).sold, SURPLUS_LOT);
    assert_refused(&start(&mut world), INVALID_INPUT, "bad debt comes first");

    let mut raised = 0;
    while ledger_of(&world).bad_debt >= DEBT_LOT {
        start_debt_auction(&mut world).expect("it starts");
        assert_refused(&start(&mut world), INVALID_INPUT, "a debt auction is open");
        bid_for_debt(&mut world, raised, &bob, DEBT_LOT, 0).expect("one bid covers it");
        raised += 1;
        assert!(raised < 10, "a debt auction takes a lot off the bad debt");
    }
    assert!(raised > 0);
    assert_balanced(&world, &lots, 30, 0);
    let mut days = 0;
    while ledger_of(&world).bad_debt > 0 {
        wait(&mut world, 24 * 60 * 60);
        settle(&mut world).expect("a day of fees");
        days += 1;
        assert!(days < 100, "fees pay the rest");
    }
    println!("{raised} debt auctions, then {days} days of fees");
    assert_balanced(&world, &lots, 30 + days, 0);
    wait(&mut world, 6 * 24 * 60 * 60);
    start(&mut world).expect("surplus is sold again");
    bid(&mut world, 1, &alice, 5_000_000, 0).expect("and bought");
    assert_eq!(assert_accounted(&world, 1, [0, 0]).sold, SURPLUS_LOT);
    assert_balanced(&world, &lots, 40 + days, 0);
}

/// Random starts, bids, closes and gifts, with a fixed seed. After every transaction, refused ones
/// included, every auction's record agrees with its holdings, the stablecoin and the burned
/// protocol tokens are all accounted for.
#[test]
fn random_histories_keep_the_books() {
    const SEED: u64 = 0x0014_2027_0101_0004;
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
    let (mut world, traders) = surplus_world();
    let tokens = total_supply(&world, protocol_token());
    let mut strangers: Vec<[u128; 2]> = vec![];
    let (mut done, mut refused) = ([0_u32; 5], 0);
    for _ in 0..200 {
        wait(&mut world, u64::try_from(random(0, 30)).unwrap());
        let trader = &traders[usize::try_from(random(0, 1)).unwrap()];
        let id = ledger_of(&world).next_surplus_auction.checked_sub(1);
        let action = usize::try_from(random(0, 6)).unwrap().min(4);
        let result = match (action, id) {
            (0, _) | (_, None) => {
                // The fees of these minutes are too few for every lot of a long history.
                let gift = random(0, SURPLUS_LOT);
                let to = surplus_id(&world);
                transfer(&mut world, &trader.stable, to, gift).expect("a gift");
                let result = start(&mut world);
                if result.is_ok() {
                    strangers.push([0, 0]);
                }
                done[0] += u32::from(result.is_ok());
                result
            }
            (1, Some(id)) => {
                let amount = random(1, 1_000);
                transfer(&mut world, &trader.stable, lot_id(id), amount).expect("a gift");
                strangers.last_mut().expect("one is open")[0] += amount;
                done[1] += 1;
                continue;
            }
            (2, Some(id)) => {
                let amount = random(1, 1_000);
                transfer(&mut world, &trader.protocol, proceeds_id(id), amount).expect("a gift");
                strangers.last_mut().expect("one is open")[1] += amount;
                done[2] += 1;
                continue;
            }
            (3, Some(id)) => {
                if random(0, 1) == 0 {
                    wait(&mut world, (STEPS_TO_FLOOR + 1) * STEP_SECONDS);
                }
                let result = close_auction(&mut world, id);
                done[3] += u32::from(result.is_ok());
                result
            }
            (_, Some(id)) => {
                let before = auction_of(&world, id);
                let price = price_after((now(&world) - before.opened_at) / 1_000);
                let pay = random(1, 1_500_000);
                let result = bid(&mut world, id, trader, pay, 0);
                if result.is_ok() {
                    let (paid, bought) = expected_fill(before.remaining(), pay, price);
                    let after = auction_of(&world, id);
                    assert_eq!(after.sold - before.sold, bought);
                    assert_eq!(after.raised - before.raised, paid);
                }
                done[4] += u32::from(result.is_ok());
                result
            }
        };
        refused += u32::from(result.is_err());
        let mut raised = 0;
        let mut holdings = vec![
            world.stablecoin,
            surplus_id(&world),
            account(&key(42)),
            traders[0].stable_id(),
            traders[1].stable_id(),
        ];
        for (id, strangers) in (0..).zip(&strangers) {
            raised += assert_accounted(&world, id, *strangers).raised;
            holdings.push(lot_id(id));
        }
        assert_held(&world, &holdings);
        assert_eq!(total_supply(&world, protocol_token()), tokens - raised);
    }
    println!("starts, gifts to lots and proceeds, closes, bids: {done:?}, {refused} refused");
    assert!(done.iter().all(|count| *count > 0) && refused > 0);
    let ends = |is_closed: bool| {
        (0..)
            .zip(&strangers)
            .map(|(id, _)| auction_of(&world, id))
            .filter(|auction| auction.remaining() == 0 && (auction.returned > 0) == is_closed)
            .count()
    };
    assert!(ends(true) > 0 && ends(false) > 0, "both ends are reached");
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

/// Paid from a private holding, and the stablecoin goes to another. Nothing public answers the
/// bidder, so a proof settles 0, 12 and 60 seconds after it is made, at the price of that moment.
/// The last one was for a part of the lot when it was made; when it lands it buys all of it, gets
/// change and ends the auction.
#[test]
fn a_private_bid_settles_whenever_it_lands() {
    let (mut world, [alice, bob]) = surplus_world();
    let stable = definition_id(&world);
    let programs = catalog(&world);
    let mut bidder = private_holder(&mut world, 100, protocol_token());
    PrivateCall::to(
        token(&world, bob.protocol_id()),
        &token_core::Message::Transfer {
            to: bidder.id(),
            amount: 5_000_000,
        },
    )
    .signer(&bob.protocol)
    .public(token(&world, bob.protocol_id()))
    .recover(&bidder)
    .submit(&mut world.state, &programs)
    .expect("bob funds the private bidder");
    receive(&mut world, &mut bidder, protocol_token(), 5_000_000);

    start(&mut world).expect("it starts");
    wait(&mut world, 5);
    let proven_at = now(&world);
    let tokens = total_supply(&world, protocol_token());
    let change_before = holding_balance(&world, alice.protocol_id());
    for (byte, seconds, pay, sells_out) in [
        (110, 0, 800_000, false),
        (120, 12, 800_000, false),
        (130, 60, 800_000, false),
        (140, 60, 3_000_000, true),
    ] {
        let state = world.state.clone();
        let mut recipient = private_holder(&mut world, byte, stable);
        let minimum = mul_div(pay, ONE, price_after(5));
        assert!(minimum < SURPLUS_LOT, "a part of the lot when it is proven");
        let (bought_to, change_to) = (recipient.id(), alice.protocol_id());
        let message = bid_message(&world, lot_id(0), pay, minimum, bought_to, change_to);
        let mut call = PrivateCall::to(Actor::new(bidder.id(), liquidation_id()), &message)
            .authorized(&bidder)
            .recover(&recipient)
            .public(token(&world, change_to));
        for actor in bid_actors(&world, 0) {
            call = call.public(actor);
        }
        call.settle_at = Some(proven_at + seconds * 1_000);
        call.submit(&mut world.state, &programs)
            .unwrap_or_else(|error| panic!("{seconds} s after its proof: {error:?}"));
        let (paid, bought) = expected_fill(SURPLUS_LOT, pay, price_after(5 + seconds));
        let auction = assert_accounted(&world, 0, [0, 0]);
        assert_eq!((auction.raised, auction.sold), (paid, bought));
        assert_eq!(auction.remaining() == 0, sells_out);
        assert_eq!(total_supply(&world, protocol_token()), tokens - paid);
        assert_eq!(
            holding_balance(&world, change_to),
            change_before + pay - paid
        );
        receive(&mut world, &mut recipient, stable, bought);
        world.state = state;
    }
}

// ── Cycles ───────────────────────────────────────────────────────────────────────

/// What a transaction is charged, metered as in `stablecoin_cycles.rs`.
fn charge(
    world: &World,
    root: Actor,
    past_root: &[Actor],
    signers: &[&integration_tests::TestSigner],
    message: &Message,
) -> u64 {
    let mut declared = vec![root];
    declared.extend_from_slice(past_root);
    let tx = transaction(&world.state, root, &declared, signers, message);
    ValidatedStateDiff::from_public_transaction_with_cycle_budget(&tx, &world.state, 1, 0, 1 << 36)
        .map(|(_, charge)| charge.cycles)
        .unwrap_or_else(|error| panic!("the metered dry run fails: {error:?}"))
}

#[test]
#[ignore = "cycle measurement; run with --include-ignored, and --nocapture for the figures"]
fn every_step_fits_the_compute_limit() {
    let (mut world, [alice, _]) = surplus_world();
    wait(&mut world, 60 * 60);
    let id = liquidation_id();
    let mut figures = vec![(
        "start",
        charge(
            &world,
            ledger(id),
            &start_actors(&world, 0),
            &[],
            &Message::StartSurplusAuction,
        ),
    )];
    start(&mut world).expect("it starts");
    // An age whose number of steps has many bits costs the price the most.
    wait(&mut world, 65_535 * STEP_SECONDS);
    let (stable, tokens) = (alice.stable_id(), alice.protocol_id());
    let mut actors = vec![token(&world, tokens), token(&world, stable)];
    actors.extend(bid_actors(&world, 0));
    for (name, pay) in [("bid", 8_001), ("last bid", 5_000_001)] {
        let message = bid_message(&world, lot_id(0), pay, 1, stable, tokens);
        let seat = Actor::new(tokens, id);
        let cycles = charge(&world, seat, &actors, &[&alice.protocol], &message);
        figures.push((name, cycles));
    }
    let closing = charge(
        &world,
        Actor::new(lot_id(0), id),
        &close_actors(&world, 0),
        &[],
        &Message::Close,
    );
    figures.push(("close", closing));
    for (name, cycles) in figures {
        println!("{name:>10}: {cycles:>9}");
        assert!(
            cycles < 2_000_000,
            "{name} is over the default compute limit"
        );
    }
}
