//! RFP-014: one collateral auction of the liquidation program, from the liquidation to the owner's
//! claim, on the real guests. What a bid should buy is computed here from the percentages, not
//! with the program's own arithmetic, and no price is 1.0.
//!
//! [`assert_refused`] sees only an exit code, so each refusal is paired with the same transaction
//! passing once the one thing under test changes; the handlers' unit tests pin the messages.
//!
//! With the check of the compute limit, which is ignored by default:
//!
//! ```sh
//! RISC0_DEV_MODE=1 cargo test -p integration_tests --test stablecoin_auction -- --include-ignored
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
#[path = "stablecoin/liquidation_harness.rs"]
mod liquidation_harness;

use borsh::BorshSerialize;
use clock_core::{clock_account_id, clock_actor};
use fee_core::market::MAX_GAS_EXEC;
use harness::*;
use integration_test_methods::RELAY_ELF;
use integration_tests::{
    account, assert_refused, key,
    private::{Pending, PrivateAccount, PrivateCall},
    submit, tick, TestSigner,
};
use lee::{error::LeeError, program::Program, V03State, ValidatedStateDiff};
use lee_core::{
    account::{AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{
    compute_proceeds_pda, Auction, Bid, Internal, Message as LiquidationMessage,
};
use liquidation_harness::*;
use liquidation_methods::LIQUIDATION_ELF;
use program_revert::{INSUFFICIENT_BALANCE, INVALID_INPUT};
use stablecoin_core::{
    math::{mul_div, mul_div_ceil, oracle_price_to_fixed_point},
    LiquidationReply, FIXED_POINT_ONE,
};
use stablecoin_methods::STABLECOIN_ELF;
use token_core::{TokenHolding, TokenState};
use token_methods::TOKEN_ELF;
use twap_oracle_core::{
    compute_price_observations_pda, tick_to_oracle_price, OraclePrice, OracleState, PriceReply,
};

/// A holding of each token.
struct Bidder {
    stable: TestSigner,
    collateral: TestSigner,
}

impl Bidder {
    fn stable_id(&self) -> AccountId {
        account(&self.stable)
    }

    fn collateral_id(&self) -> AccountId {
        account(&self.collateral)
    }
}

const FUNDS: u128 = 100_000_000;

/// Two bidders with [`FUNDS`] each, borrowed by a third party from the same stablecoin.
fn bidders(world: &mut World) -> [Bidder; 2] {
    let lender = user(world, 40, 450_000_000);
    open_position(world, &lender, 450_000_000).expect("the lender's position opens");
    generate(world, &lender, 2 * FUNDS).expect("the lender borrows");
    [90_u8, 95].map(|byte| {
        let bidder = Bidder {
            stable: key(byte),
            collateral: key(byte + 1),
        };
        initialize_holding(world, &bidder.stable, definition_id(world));
        initialize_holding(world, &bidder.collateral, world.collateral_definition);
        transfer(world, &lender.stable, bidder.stable_id(), FUNDS).expect("the lender lends");
        bidder
    })
}

/// A position six days past the borrowing limit, and two bidders.
fn auction_world(feed: impl FnOnce(&World) -> Actor) -> (World, User, [Bidder; 2]) {
    let (mut world, user) = world_at_the_ratio_with(feed);
    let bidders = bidders(&mut world);
    tick(&mut world.state, T0 + SIX_DAYS);
    (world, user, bidders)
}

/// The same, liquidated at [`QUOTE`].
fn open_auction() -> (World, User, [Bidder; 2]) {
    let (mut world, user, bidders) = auction_world(|_| source_actor());
    liquidate(&mut world, user.id(), 0).expect("the position is liquidated");
    (world, user, bidders)
}

fn lot_id(user: &User) -> AccountId {
    auction_id(liquidation_id(), user.id(), 0)
}

fn auction_of(world: &World, user: &User) -> Auction {
    auction(world, liquidation_id(), user.id(), 0).expect("the auction exists")
}

fn proceeds_id(auction: AccountId) -> AccountId {
    compute_proceeds_pda(liquidation_id(), auction)
}

fn wait(world: &mut World, seconds: u64) {
    let time = now(world) + seconds * 1_000;
    tick(&mut world.state, time);
}

fn bid_message(
    world: &World,
    auction: AccountId,
    pay: u128,
    minimum_collateral: u128,
    collateral_to: AccountId,
    change_to: AccountId,
) -> LiquidationMessage {
    LiquidationMessage::Bid {
        auction,
        token_program_id: world.token,
        pay,
        minimum_collateral,
        collateral_to,
        change_to,
    }
}

/// Every actor a bid on `auction` reaches past the bidder's own account.
fn bid_actors(world: &World, auction: AccountId) -> Vec<Actor> {
    vec![
        token(world, proceeds_id(auction)),
        Actor::new(auction, liquidation_id()),
        clock_actor(),
        token(world, definition_id(world)),
        token(world, auction),
        // Reached only by a bid that ends the auction with a shortfall.
        ledger(liquidation_id()),
    ]
}

/// A bid from `bidder`, whose stablecoin holding signs, with the change back to it.
fn bid(
    world: &mut World,
    user: &User,
    bidder: &Bidder,
    pay: u128,
    minimum_collateral: u128,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let auction = lot_id(user);
    let root = Actor::new(bidder.stable_id(), liquidation_id());
    let mut past_root = vec![
        token(world, bidder.stable_id()),
        token(world, bidder.collateral_id()),
    ];
    past_root.extend(bid_actors(world, auction));
    let message = bid_message(
        world,
        auction,
        pay,
        minimum_collateral,
        bidder.collateral_id(),
        bidder.stable_id(),
    );
    send(world, root, &past_root, &[&bidder.stable], &message)
}

fn claim(
    world: &mut World,
    user: &User,
    seat: &TestSigner,
    to: AccountId,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let auction = lot_id(user);
    let root = Actor::new(account(seat), liquidation_id());
    let past_root = [
        Actor::new(auction, liquidation_id()),
        token(world, auction),
        token(world, to),
    ];
    let message = LiquidationMessage::Claim { auction, to };
    send(world, root, &past_root, &[seat], &message)
}

/// The collateral `pay` buys at `price` (collateral per stablecoin, 27 decimals) and
/// `per_mille` of discount, rounded down.
fn bought(pay: u128, price: u128, per_mille: u128) -> u128 {
    mul_div(pay, price, FIXED_POINT_ONE / 1_000 * (1_000 - per_mille))
}

/// What `pay` stablecoin, no more than the debt left, costs and buys in `auction` at `time`: the
/// test's discount grows by a line from 2 % to 10 %. Collateral rounds down and a cost rounds up.
fn expected_fill(auction: &Auction, pay: u128, time: u64) -> (u128, u128) {
    let age = u128::from(time - auction.opened_at);
    let kept =
        FIXED_POINT_ONE - (INITIAL_DISCOUNT + DISCOUNT_PER_MILLISECOND * age).min(MAXIMUM_DISCOUNT);
    let left = auction.remaining_collateral();
    let collateral = mul_div(pay, auction.starting_price, kept);
    if collateral <= left {
        (pay, collateral)
    } else {
        (mul_div_ceil(left, kept, auction.starting_price), left)
    }
}

/// The collateral is all accounted for, in the record and in the holding, and no payment stays in
/// the proceeds holding.
#[track_caller]
fn assert_accounted(world: &World, user: &User) -> Auction {
    let auction = auction_of(world, user);
    let left = holding_balance(world, lot_id(user));
    assert_eq!(auction.collateral_seized, COLLATERAL);
    assert_eq!(
        auction.collateral_seized,
        auction.collateral_sold + auction.reward + left + auction.collateral_claimed
    );
    assert_eq!(auction.remaining_collateral(), left);
    assert_eq!(auction.pending, None);
    assert_eq!(holding_balance(world, proceeds_id(lot_id(user))), 0);
    auction
}

/// Every stablecoin holding there is, with one auction, of `seized`.
fn circulating(world: &World, seized: &User, users: &[&User], bidders: &[Bidder]) -> u128 {
    let stables = users.iter().map(|user| user.stable_id());
    let bidders = bidders.iter().map(Bidder::stable_id);
    [
        world.stablecoin,
        surplus_id(world),
        proceeds_id(lot_id(seized)),
    ]
    .into_iter()
    .chain(stables)
    .chain(bidders)
    .map(|id| holding_balance(world, id))
    .sum()
}

/// What positions still owe, rounded up.
fn owed(world: &World) -> u128 {
    let engine = engine(world);
    mul_div_ceil(
        engine.fee.total_normalized_debt,
        engine.fee.accumulated_rate_at_last_accrual,
        FIXED_POINT_ONE,
    )
}

/// The TWAP oracle's own price: two partial bids at different discounts, a last one cut at the
/// debt, and the owner takes the rest.
#[test]
fn an_auction_covers_the_debt_and_the_owner_claims_the_rest() {
    let (mut world, user, [alice, bob]) = auction_world(price_actor);
    publish_price(&mut world, QUOTE);
    let price = oracle_price_to_fixed_point(oracle_price(&world).price);
    assert!(
        price.abs_diff(FIXED_POINT_ONE / 4 * 5) < FIXED_POINT_ONE / 1_000,
        "1.25, rounded to an oracle tick"
    );
    let feed = price_actor(&world);
    liquidate_at(&mut world, liquidation_id(), feed, user.id(), 0).expect("it is liquidated");

    let opened = assert_accounted(&world, &user);
    assert_eq!(opened.starting_price, price);
    assert_eq!(opened.reward, COLLATERAL / 20);
    assert_eq!(holding_balance(&world, keeper_id()), opened.reward);
    let debt = opened.debt_to_cover;
    assert!(debt > DEBT && debt < 2 * DEBT);
    let supply = total_supply(&world, definition_id(&world));

    // 3 % after 10 seconds, 6 % after 40.
    wait(&mut world, 10);
    let first = bought(40_000_000, price, 30);
    bid(&mut world, &user, &alice, 40_000_000, first).expect("alice bids");
    assert_accounted(&world, &user);
    assert_eq!(holding_balance(&world, alice.collateral_id()), first);
    assert_eq!(
        total_supply(&world, definition_id(&world)),
        supply - 40_000_000
    );

    wait(&mut world, 30);
    let second = bought(40_000_000, price, 60);
    assert!(second > first);
    bid(&mut world, &user, &bob, 40_000_000, second).expect("bob bids");
    assert_accounted(&world, &user);
    assert_eq!(holding_balance(&world, bob.collateral_id()), second);

    // 8 % after 60: alice offers more than what is left of the debt, and gets the rest back. Her
    // minimum is for the whole offer, and holds at its rate. Two units are room for rounding.
    wait(&mut world, 20);
    let last = debt - 80_000_000;
    assert!(last < 40_000_000);
    let third = bought(last, price, 80);
    let minimum = bought(40_000_000, price, 80) - 2;
    bid(&mut world, &user, &alice, 40_000_000, minimum).expect("alice covers the debt");
    let ended = assert_accounted(&world, &user);
    assert_eq!(
        holding_balance(&world, alice.collateral_id()),
        first + third
    );
    assert_eq!(
        holding_balance(&world, alice.stable_id()),
        FUNDS - 40_000_000 - last
    );
    assert_eq!(holding_balance(&world, bob.stable_id()), FUNDS - 40_000_000);
    assert_eq!((ended.debt_covered, ended.shortfall), (debt, 0));

    // The debt is burned, no more and no less: what is left in circulation is what positions owe,
    // up to a unit of rounding per debt.
    let left = total_supply(&world, definition_id(&world));
    assert_eq!(left, supply - debt);
    let lender = User {
        owner: key(40),
        collateral: key(41),
        stable: key(42),
    };
    assert_eq!(
        left,
        circulating(&world, &user, &[&user, &lender], &[alice, bob])
    );
    assert!(
        owed(&world).abs_diff(left) <= 4,
        "{} and {left}",
        owed(&world)
    );

    let rest = COLLATERAL - opened.reward - first - second - third;
    assert!(rest > 0);
    let before = holding_balance(&world, user.collateral_id());
    claim(&mut world, &user, &user.owner, user.collateral_id()).expect("the owner claims");
    let claimed = assert_accounted(&world, &user);
    assert_eq!(claimed.collateral_claimed, rest);
    assert_eq!(holding_balance(&world, user.collateral_id()), before + rest);
    assert_eq!(holding_balance(&world, lot_id(&user)), 0);
}

/// The feed quotes the pair the other way round, and the collateral is not worth the debt: 0.625
/// stablecoin per collateral is 1.6 collateral per stablecoin.
#[test]
fn an_auction_that_sells_everything_records_the_shortfall() {
    let (mut world, user, [alice, bob]) = auction_world(|_| source_actor());
    let reciprocal = OraclePrice {
        base_asset: world.collateral_definition,
        quote_asset: definition_id(&world),
        ..quote(&world, ORACLE_ONE / 8 * 5)
    };
    set_quote(&mut world, reciprocal);
    liquidate_at(&mut world, liquidation_id(), source_actor(), user.id(), 0)
        .expect("it is liquidated");
    let price = FIXED_POINT_ONE / 5 * 8;
    let opened = assert_accounted(&world, &user);
    assert_eq!(opened.starting_price, price);
    let supply = total_supply(&world, definition_id(&world));
    let lot = COLLATERAL - opened.reward;

    let first = bought(50_000_000, price, 20);
    bid(&mut world, &user, &alice, 50_000_000, first).expect("alice bids");
    assert_eq!(holding_balance(&world, alice.collateral_id()), first);

    // 5 % after 30 seconds: bob offers more than the collateral left costs, and pays its cost.
    wait(&mut world, 30);
    let rest = lot - first;
    assert!(bought(60_000_000, price, 50) > rest);
    let cost = mul_div_ceil(rest, FIXED_POINT_ONE / 1_000 * 950, price);
    bid(&mut world, &user, &bob, 60_000_000, 0).expect("bob takes the rest");
    let ended = assert_accounted(&world, &user);
    assert_eq!(holding_balance(&world, bob.collateral_id()), rest);
    assert_eq!(holding_balance(&world, bob.stable_id()), FUNDS - cost);
    assert_eq!(holding_balance(&world, lot_id(&user)), 0);

    // What nobody paid for stays in circulation, and the auction says how much that is.
    let covered = 50_000_000 + cost;
    assert_eq!(ended.debt_covered, covered);
    assert_eq!(ended.shortfall, opened.debt_to_cover - covered);
    assert!(ended.shortfall > 10_000_000);
    let left = total_supply(&world, definition_id(&world));
    assert_eq!(left, supply - covered);
    assert!((owed(&world) + ended.shortfall).abs_diff(left) <= 4);

    // It is over, for good.
    assert_refused(
        &bid(&mut world, &user, &alice, 1_000, 0),
        INVALID_INPUT,
        "this auction is over",
    );
    assert_refused(
        &claim(&mut world, &user, &user.owner, user.collateral_id()),
        INVALID_INPUT,
        "nothing is left to claim",
    );
}

/// The pause: a feed that cannot be used stops liquidations, and nothing else.
#[test]
fn a_price_that_cannot_be_used_opens_no_auction() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let good = quote(&world, QUOTE);
    let other_token = AccountId::new([0x77; 32]);
    let before = snapshot(&world, user.id(), 0);
    let attempt = |world: &mut World, price: OraclePrice| {
        set_quote(world, price);
        liquidate_at(world, liquidation_id(), source_actor(), user.id(), 0)
    };
    let time = now(&world);
    for (reason, price) in [
        (
            "stale",
            OraclePrice {
                timestamp: time - MAXIMUM_PRICE_AGE - 1,
                ..good.clone()
            },
        ),
        (
            "from the future",
            OraclePrice {
                timestamp: time + 1,
                ..good.clone()
            },
        ),
        (
            "zero",
            OraclePrice {
                price: 0,
                ..good.clone()
            },
        ),
        (
            "another base",
            OraclePrice {
                base_asset: other_token,
                ..good.clone()
            },
        ),
        (
            "another quote",
            OraclePrice {
                quote_asset: other_token,
                ..good.clone()
            },
        ),
    ] {
        assert_refused(&attempt(&mut world, price), INVALID_INPUT, reason);
        assert_eq!(snapshot(&world, user.id(), 0), before, "{reason}");
    }
    // The owner is not paused with it.
    deposit(&mut world, &user, 1).expect("the owner deposits");
    repay(&mut world, &user, 1_000).expect("and repays");

    let oldest = OraclePrice {
        timestamp: time - MAXIMUM_PRICE_AGE,
        ..good
    };
    attempt(&mut world, oldest).expect("a price just young enough opens the auction");
}

/// A feed that takes the question and never answers cannot leave a half-open auction behind.
#[test]
fn a_silent_feed_opens_no_auction() {
    let (mut world, user) = world_with_an_unhealthy_position();
    make_silent_oracle(&mut world);
    let before = snapshot(&world, user.id(), 0);
    assert_refused(
        &liquidate_at(&mut world, liquidation_id(), source_actor(), user.id(), 0),
        INVALID_INPUT,
        "the host or the price feed did not reply",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);
    liquidate(&mut world, user.id(), 0).expect("once it answers, the auction opens");
}

#[test]
fn a_bid_needs_its_minimum_its_signature_and_its_money() {
    let (mut world, user, [alice, bob]) = open_auction();
    let lot = lot_id(&user);
    let price = FIXED_POINT_ONE / 4 * 5;
    let pay = 1_000_000;
    let worth = bought(pay, price, 20);
    let before = auction_of(&world, &user);

    assert_refused(
        &bid(&mut world, &user, &alice, pay, worth + 1),
        INVALID_INPUT,
        "less collateral than its minimum",
    );
    assert_refused(
        &bid(&mut world, &user, &alice, 0, 0),
        INVALID_INPUT,
        "the bid offers nothing",
    );
    assert_refused(
        &bid(&mut world, &user, &alice, FUNDS + 1, 0),
        INSUFFICIENT_BALANCE,
        "the bidder holds less",
    );

    // Bob bids with alice's money: his signature is not hers.
    let root = Actor::new(alice.stable_id(), liquidation_id());
    let mut past_root = vec![
        token(&world, alice.stable_id()),
        token(&world, bob.collateral_id()),
    ];
    past_root.extend(bid_actors(&world, lot));
    let message = bid_message(&world, lot, pay, 0, bob.collateral_id(), bob.stable_id());
    assert_refused(
        &send(&mut world, root, &past_root, &[], &message),
        INVALID_INPUT,
        "the bidder must authorize the bid",
    );

    // A bid straight to the auction, as if a seat had sent it and paid.
    let forged = Internal::Bid {
        token_program_id: world.token,
        bid: Bid {
            pay,
            minimum_collateral: 0,
            collateral_to: bob.collateral_id(),
            change_to: bob.stable_id(),
        },
    };
    let mut actors = bid_actors(&world, lot);
    let auction_actor = actors.remove(1);
    actors.push(token(&world, bob.collateral_id()));
    assert_refused(
        &send(&mut world, auction_actor, &actors, &[], &forged),
        INVALID_INPUT,
        "liquidation message must decode",
    );

    // Paid in collateral: the proceeds holding takes only the stablecoin.
    let collateral_bidder = Bidder {
        stable: user.collateral.clone(),
        collateral: bob.collateral.clone(),
    };
    assert_refused(
        &bid(&mut world, &user, &collateral_bidder, pay, 0),
        INVALID_INPUT,
        "recipient holds another token",
    );

    // Paid through a token program that swallows the transfer.
    assert_refused(
        &bid_through(&mut world, SOURCE, lot, &bob, pay),
        INVALID_INPUT,
        "the bid must be paid through the auction's token program",
    );

    assert_eq!(auction_of(&world, &user), before);
    assert_eq!(holding_balance(&world, bob.collateral_id()), 0);
    bid(&mut world, &user, &alice, pay, worth).expect("the exact minimum passes");
    assert_eq!(holding_balance(&world, alice.collateral_id()), worth);
    assert_accounted(&world, &user);
}

/// A bid on `lot` that names `token_program` for its payment.
fn bid_through(
    world: &mut World,
    token_program: AccountId,
    lot: AccountId,
    bidder: &Bidder,
    pay: u128,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let message = LiquidationMessage::Bid {
        auction: lot,
        token_program_id: token_program,
        pay,
        minimum_collateral: 0,
        collateral_to: bidder.collateral_id(),
        change_to: bidder.stable_id(),
    };
    let root = Actor::new(bidder.stable_id(), liquidation_id());
    let mut past_root = bid_actors(world, lot);
    past_root.push(token(world, bidder.collateral_id()));
    past_root.push(token(world, bidder.stable_id()));
    if token_program != world.token {
        past_root.push(Actor::new(bidder.stable_id(), token_program));
    }
    send(world, root, &past_root, &[&bidder.stable], &message)
}

/// Stablecoin a stranger left in the proceeds holding pays for nobody's bid and is nobody's change:
/// not when a bid pays through a program that moves nothing, nor when an honest one gets change.
#[test]
fn stray_stablecoin_in_the_proceeds_holding_stays_there() {
    let (mut world, user, [alice, bob]) = open_auction();
    let lot = lot_id(&user);
    let debt = auction_of(&world, &user).remaining_debt();
    // 1,000 units of debt are left: less than what the stranger sends.
    bid(&mut world, &user, &alice, 60_000_000, 0).expect("alice bids");
    bid(&mut world, &user, &bob, debt - 60_000_000 - 1_000, 0).expect("bob bids");
    transfer(&mut world, &user.stable, proceeds_id(lot), 5_000).expect("a stranger's 5,000");
    let supply = total_supply(&world, definition_id(&world));
    let before = whole_auction(&world, &user);
    let balance = holding_balance(&world, bob.stable_id());

    assert_refused(
        &bid_through(&mut world, SOURCE, lot, &bob, 5_000),
        INVALID_INPUT,
        "the bid must be paid through the auction's token program",
    );
    assert_eq!(whole_auction(&world, &user), before);
    assert_eq!(holding_balance(&world, bob.stable_id()), balance);

    // The same bid, really paid: 1,000 of the 5,000 are taken, and the stray 5,000 stay.
    let token_program = world.token;
    bid_through(&mut world, token_program, lot, &bob, 5_000).expect("the real token pays");
    assert_eq!(holding_balance(&world, bob.stable_id()), balance - 1_000);
    assert_eq!(whole_auction(&world, &user).2, 5_000);
    assert_eq!(total_supply(&world, definition_id(&world)), supply - 1_000);
}

/// Collateral or change sent back into the auction would be counted as gone, or lost.
#[test]
fn an_auction_never_pays_itself() {
    let (mut world, user, [alice, _]) = auction_world(|_| source_actor());
    let lot = lot_id(&user);
    let price = quote(&world, QUOTE);
    set_quote(&mut world, price);
    let mut actors = liquidate_actors_but_feed(&world, liquidation_id(), user.id(), 0);
    actors.push(source_actor());
    let to_itself = LiquidationMessage::Liquidate {
        position: user.id(),
        nonce: 0,
        reward_to: lot,
    };
    let before = snapshot(&world, user.id(), 0);
    assert_refused(
        &send(
            &mut world,
            house(liquidation_id()),
            &actors,
            &[],
            &to_itself,
        ),
        INVALID_INPUT,
        "the reward cannot go to the auction itself",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);
    liquidate(&mut world, user.id(), 0).expect("with the keeper's holding it opens");

    let opened = whole_auction(&world, &user);
    let root = Actor::new(alice.stable_id(), liquidation_id());
    let mut past_root = vec![
        token(&world, alice.stable_id()),
        token(&world, alice.collateral_id()),
    ];
    past_root.extend(bid_actors(&world, lot));
    for (collateral_to, change_to, reason) in [
        (
            lot,
            alice.stable_id(),
            "the collateral cannot go to the auction itself",
        ),
        (
            alice.collateral_id(),
            proceeds_id(lot),
            "the change cannot go to the proceeds holding",
        ),
    ] {
        let message = bid_message(&world, lot, 1_000_000, 0, collateral_to, change_to);
        assert_refused(
            &send(&mut world, root, &past_root, &[&alice.stable], &message),
            INVALID_INPUT,
            reason,
        );
        assert_eq!(whole_auction(&world, &user), opened);
    }
    bid(&mut world, &user, &alice, 1_000_000, 0).expect("with her own holdings it passes");
}

/// The house's terms are set once, even for the program's own key.
#[test]
fn a_second_initialize_is_refused() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let id = liquidation_id();
    let host = stablecoin(&world, engine_id(&world));
    let house_before = world.state.get_account_by_id(house(id).account_id);
    let definition = definition_id(&world);
    let other_feed = price_actor(&world);
    for feed in [source_actor(), other_feed] {
        let message = initialize_message(&world, host, feed, definition);
        assert_refused(
            &initialize_liquidation(&mut world, &liquidation_key(), &message),
            INVALID_INPUT,
            "the house is already initialized",
        );
    }
    assert_eq!(
        world.state.get_account_by_id(house(id).account_id),
        house_before
    );
    liquidate(&mut world, user.id(), 0).expect("the first terms still hold");
}

/// A house told of another stablecoin, with a feed that quotes that one: everything but the host's
/// own word fits. The auction would raise and burn the wrong token.
#[test]
fn a_house_for_another_stablecoin_opens_no_auction() {
    let mut world = world();
    initialize(&mut world);
    let other = account(&key(85));
    create_token(&mut world, &key(85), "OTHER", 1_000, &key(86));
    let host = stablecoin(&world, engine_id(&world));
    deploy_liquidation_with(&mut world, &liquidation_key(), host, source_actor(), other);
    configure(&mut world, liquidation_id());
    let user = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("the position opens");
    generate(&mut world, &user, DEBT).expect("the debt is generated");
    tick(&mut world.state, T0 + SIX_DAYS);
    let price = OraclePrice {
        base_asset: other,
        ..quote(&world, QUOTE)
    };
    set_quote(&mut world, price);
    let mut actors = liquidate_actors_but_feed(&world, liquidation_id(), user.id(), 0);
    actors.extend([source_actor(), token(&world, other)]);
    let before = snapshot(&world, user.id(), 0);
    let result = send(
        &mut world,
        house(liquidation_id()),
        &actors,
        &[],
        &liquidate_message(user.id(), 0),
    );
    assert_refused(
        &result,
        INVALID_INPUT,
        "the host uses other tokens than this program was initialized with",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);
}

/// The price source moves its live price; returns the tick it is stored as.
fn update_live_price(world: &mut World, price: u128) -> i32 {
    let current_tick = oracle_actor(world, current_tick_id());
    forward(
        world,
        current_tick,
        &twap_oracle_core::Message::UpdateCurrentTick { price },
        vec![],
        &[current_tick, clock_actor()],
    )
    .expect("the live price moves");
    let account = world.state.get_account_by_id(current_tick.account_id);
    match OracleState::decode(account.data.actor_state(world.oracle)) {
        Some(OracleState::CurrentTick(state)) => state.tick,
        other => panic!("expected a current tick, got {other:?}"),
    }
}

/// Anyone records the live price as an observation, for the time since the last one.
fn record_live_price(world: &mut World) {
    let current_tick = oracle_actor(world, current_tick_id());
    let observations = compute_price_observations_pda(world.oracle, current_tick_id(), WINDOW);
    let declared = [
        current_tick,
        clock_actor(),
        oracle_actor(world, observations),
    ];
    let message = twap_oracle_core::Message::RecordTick {
        window_duration: WINDOW,
    };
    submit(&mut world.state, current_tick, &declared, &[], &message)
        .expect("the observation is recorded");
}

/// Anyone publishes the window's average to the price actor.
fn publish_average(world: &mut World) {
    let current_tick = oracle_actor(world, current_tick_id());
    let observations = compute_price_observations_pda(world.oracle, current_tick_id(), WINDOW);
    let declared = [
        current_tick,
        clock_actor(),
        oracle_actor(world, observations),
        price_actor(world),
    ];
    let message = twap_oracle_core::Message::PublishPrice {
        window_duration: WINDOW,
    };
    submit(&mut world.state, current_tick, &declared, &[], &message)
        .expect("the average is published");
}

/// A price nobody ever quoted: three observations of different lengths, averaged by the oracle.
/// Neither the window's first price, nor the live one.
#[test]
fn a_liquidation_opens_at_the_time_weighted_average() {
    let (mut world, user, [alice, _]) = auction_world(price_actor);
    publish_price(&mut world, QUOTE);
    let mut weighted = 0;
    let mut total = 0;
    for (seconds, percent) in [(10, 130), (30, 150), (20, 120)] {
        wait(&mut world, seconds);
        let tick = update_live_price(&mut world, ORACLE_ONE / 100 * percent);
        record_live_price(&mut world);
        weighted += i64::from(tick) * i64::try_from(seconds).unwrap();
        total += i64::try_from(seconds).unwrap();
    }
    // Until somebody publishes, the feed holds the window's first price, by now a minute old.
    let feed = price_actor(&world);
    assert_refused(
        &liquidate_at(&mut world, liquidation_id(), feed, user.id(), 0),
        INVALID_INPUT,
        "the feed's price is stale",
    );
    publish_average(&mut world);
    liquidate_at(&mut world, liquidation_id(), feed, user.id(), 0).expect("it is liquidated");

    let opened = assert_accounted(&world, &user);
    let average = i32::try_from(weighted.div_euclid(total)).unwrap();
    assert_eq!(
        opened.starting_price,
        oracle_price_to_fixed_point(tick_to_oracle_price(average))
    );
    // (1.3^10 × 1.5^30 × 1.2^20)^(1/60) = 1.3597, by hand.
    let by_hand = FIXED_POINT_ONE / 10_000 * 13_597;
    assert!(
        opened.starting_price.abs_diff(by_hand) < FIXED_POINT_ONE / 2_000,
        "{}",
        opened.starting_price
    );
    let pay = 10_000_000;
    bid(&mut world, &user, &alice, pay, 0).expect("alice bids");
    assert_eq!(
        holding_balance(&world, alice.collateral_id()),
        bought(pay, opened.starting_price, 20)
    );
}

/// One borrower and no other debt. The fees it owes were minted to the protocol's surplus holding,
/// which nobody can spend, so all the stablecoin anybody holds is less than the debt: the auction
/// cannot end, and the owner's collateral waits. A new loan, anybody's, ends it.
#[test]
fn accrued_fees_can_leave_too_little_stablecoin_to_finish_an_auction() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let bidder = Bidder {
        stable: key(90),
        collateral: key(91),
    };
    let stable = definition_id(&world);
    initialize_holding(&mut world, &bidder.stable, stable);
    let collateral = world.collateral_definition;
    initialize_holding(&mut world, &bidder.collateral, collateral);
    transfer(&mut world, &user.stable, bidder.stable_id(), DEBT).expect("all the stablecoin");
    liquidate(&mut world, user.id(), 0).expect("it is liquidated");

    bid(&mut world, &user, &bidder, DEBT, 0).expect("the bidder pays all there is");
    let short = assert_accounted(&world, &user);
    assert!(short.remaining_debt() > 0 && short.remaining_collateral() > 0);
    assert_eq!(
        total_supply(&world, stable),
        holding_balance(&world, surplus_id(&world)),
        "what is left in circulation is the surplus"
    );
    let to = user.collateral_id();
    assert_refused(
        &claim(&mut world, &user, &user.owner, to),
        INVALID_INPUT,
        "this auction is still running",
    );

    let lender = harness::user(&mut world, 50, 150_000_000);
    open_position(&mut world, &lender, 150_000_000).expect("a new position opens");
    let missing = short.remaining_debt();
    generate(&mut world, &lender, missing).expect("it borrows what is missing");
    transfer(&mut world, &lender.stable, bidder.stable_id(), missing).expect("and lends it");
    bid(&mut world, &user, &bidder, missing, 0).expect("the bidder covers the rest");
    claim(&mut world, &user, &user.owner, to).expect("the owner claims");
    assert!(assert_accounted(&world, &user).collateral_claimed > 0);
}

/// Random prices, waits, bidders and amounts, with a fixed seed: the same auctions every run. After
/// every step, the collateral is all accounted for, the stablecoin burned is the debt cleared and
/// what the bidders paid, and the bid got exactly the price of its moment.
#[test]
fn random_auctions_keep_their_books() {
    const SEED: u64 = 0x0014_2026_1227_0002;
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
    let (mut world, user, bidders) = auction_world(|_| source_actor());
    let fresh = world.state.clone();
    let stable = definition_id(&world);
    let (mut covered, mut sold_out) = (0, 0);
    for case in 0..6 {
        world.state = fresh.clone();
        // 0.80 to 1.80 collateral per stablecoin: some lots cover the debt and some do not.
        let quoted = ORACLE_ONE / 100 * random(80, 180);
        let price = quote(&world, quoted);
        set_quote(&mut world, price);
        liquidate_at(&mut world, liquidation_id(), source_actor(), user.id(), 0)
            .expect("it is liquidated");
        let supply = total_supply(&world, stable);
        let mut bids = 0;
        while auction_of(&world, &user).lot().is_open() {
            wait(&mut world, u64::try_from(random(0, 40)).unwrap());
            let bidder = &bidders[usize::try_from(random(0, 1)).unwrap()];
            let pay =
                random(1_000_000, 60_000_000).min(holding_balance(&world, bidder.stable_id()));
            if pay == 0 {
                continue;
            }
            let before = auction_of(&world, &user);
            bid(&mut world, &user, bidder, pay, 0).expect("the bid passes");
            bids += 1;
            let auction = assert_accounted(&world, &user);
            assert_eq!(before.starting_price, oracle_price_to_fixed_point(quoted));
            let paid = pay.min(before.remaining_debt());
            assert_eq!(
                (
                    auction.debt_covered - before.debt_covered,
                    auction.collateral_sold - before.collateral_sold,
                ),
                expected_fill(&before, paid, now(&world))
            );
            let sum = |balance: &dyn Fn(&Bidder) -> u128| bidders.iter().map(balance).sum::<u128>();
            let spent = 2 * FUNDS - sum(&|b| holding_balance(&world, b.stable_id()));
            assert_eq!(auction.debt_covered, spent);
            assert_eq!(supply - total_supply(&world, stable), spent);
            assert_eq!(
                auction.collateral_sold,
                sum(&|b| holding_balance(&world, b.collateral_id()))
            );
        }
        let ended = auction_of(&world, &user);
        if ended.remaining_debt() == 0 {
            covered += 1;
            assert_eq!(ended.shortfall, 0);
        } else {
            sold_out += 1;
            assert_eq!(ended.shortfall, ended.remaining_debt());
        }
        if ended.remaining_collateral() > 0 {
            claim(&mut world, &user, &user.owner, user.collateral_id()).expect("the owner claims");
            assert_eq!(assert_accounted(&world, &user).remaining_collateral(), 0);
        }
        println!("case {case}: {bids} bids, shortfall {}", ended.shortfall);
    }
    assert!(
        covered > 0 && sold_out > 0,
        "{covered} covered, {sold_out} sold out"
    );
}

#[test]
fn only_the_owner_claims_once_the_debt_is_covered() {
    let (mut world, user, [alice, bob]) = open_auction();
    let to = user.collateral_id();
    assert_refused(
        &claim(&mut world, &user, &user.owner, to),
        INVALID_INPUT,
        "this auction is still running",
    );
    bid(&mut world, &user, &alice, FUNDS, 0).expect("alice covers most of it");
    assert_refused(
        &claim(&mut world, &user, &user.owner, to),
        INVALID_INPUT,
        "this auction is still running",
    );
    bid(&mut world, &user, &bob, FUNDS, 0).expect("bob covers the rest");
    let rest = assert_accounted(&world, &user).remaining_collateral();
    assert!(rest > 0);

    assert_refused(
        &claim(&mut world, &user, &bob.stable, bob.collateral_id()),
        INVALID_INPUT,
        "only the position's owner may claim",
    );
    let vault = vault_id(&world, user.id());
    assert_refused(
        &claim(&mut world, &user, &user.owner, vault),
        INVALID_INPUT,
        "the collateral cannot go to the position's vault",
    );
    assert_refused(
        &bid(&mut world, &user, &bob, 1, 0),
        INVALID_INPUT,
        "this auction is over",
    );

    // The owner already uses the position again: the claim does not touch it.
    deposit(&mut world, &user, 1_000).expect("the owner deposits");
    let position_before = position(&world, user.id());
    let before = holding_balance(&world, to);
    claim(&mut world, &user, &user.owner, to).expect("the owner claims");
    assert_eq!(holding_balance(&world, to), before + rest);
    assert_eq!(position(&world, user.id()), position_before);
    assert_accounted(&world, &user);
    assert_refused(
        &claim(&mut world, &user, &user.owner, to),
        INVALID_INPUT,
        "nothing is left to claim",
    );
}

/// Two positions at the same ratio, six days past the borrowing limit, and two bidders.
fn world_with_two_positions() -> (World, [User; 2], [Bidder; 2]) {
    let (mut world, user) = world_at_the_ratio();
    let other = harness::user(&mut world, 50, 150_000_000);
    open_position(&mut world, &other, COLLATERAL).expect("the other position opens");
    generate(&mut world, &other, DEBT).expect("the other debt is generated");
    let bidders = bidders(&mut world);
    tick(&mut world.state, T0 + SIX_DAYS);
    (world, [user, other], bidders)
}

/// All of an auction: its record, its lot and its proceeds holding.
fn whole_auction(world: &World, user: &User) -> (Auction, u128, u128) {
    let id = lot_id(user);
    (
        auction_of(world, user),
        holding_balance(world, id),
        holding_balance(world, proceeds_id(id)),
    )
}

/// Two auctions run at the same time, 10 seconds apart and at different prices, with bids that
/// alternate between them. One covers its debt and one ends in a shortfall. Each step leaves the
/// other auction exactly as it was, and each adds up by itself.
#[test]
fn two_auctions_at_once_do_not_touch_each_other() {
    let (mut world, [first, second], [alice, bob]) = world_with_two_positions();
    let price = FIXED_POINT_ONE / 4 * 5;
    let high = FIXED_POINT_ONE / 5 * 8;
    liquidate(&mut world, first.id(), 0).expect("the first is liquidated at 1.25");
    wait(&mut world, 10);
    let higher = quote(&world, ORACLE_ONE / 5 * 8);
    set_quote(&mut world, higher);
    liquidate_at(&mut world, liquidation_id(), source_actor(), second.id(), 0)
        .expect("the second is liquidated at 1.6");
    let high_price = auction_of(&world, &second).starting_price;
    assert!(high - high_price < FIXED_POINT_ONE / 1_000_000);
    assert_ne!(proceeds_id(lot_id(&first)), proceeds_id(lot_id(&second)));
    let supply = total_supply(&world, definition_id(&world));

    // A stranger's money in the first auction's proceeds holding stays there.
    transfer(&mut world, &first.stable, proceeds_id(lot_id(&first)), 777)
        .expect("a stranger sends stablecoin");

    // The discounts are 1 % apart: the second auction is 10 seconds younger.
    let mut sold = [0, 0];
    let mut paid = [0, 0];
    let steps = [
        (0, &alice, 30_000_000, 30),
        (1, &bob, 30_000_000, 20),
        (0, &bob, 20_000_000, 40),
        (1, &alice, 30_000_000, 30),
    ];
    for (step, (which, bidder, pay, per_mille)) in steps.into_iter().enumerate() {
        if step == 2 {
            wait(&mut world, 10);
        }
        let (user, other, price) = if which == 0 {
            (&first, &second, price)
        } else {
            (&second, &first, high_price)
        };
        let untouched = whole_auction(&world, other);
        let collateral = bought(pay, price, per_mille);
        let before = holding_balance(&world, bidder.collateral_id());
        bid(&mut world, user, bidder, pay, collateral).expect("the bid passes");
        assert_eq!(
            holding_balance(&world, bidder.collateral_id()),
            before + collateral
        );
        sold[which] += collateral;
        paid[which] += pay;
        let (auction, lot, _) = whole_auction(&world, user);
        assert_eq!(
            (auction.collateral_sold, auction.debt_covered),
            (sold[which], paid[which])
        );
        assert_eq!(lot, COLLATERAL - auction.reward - sold[which]);
        assert_eq!(whole_auction(&world, other), untouched);
    }

    // The second sells out and records its shortfall; the first is still open.
    let untouched = whole_auction(&world, &first);
    let left = holding_balance(&world, lot_id(&second));
    let cost = mul_div_ceil(left, FIXED_POINT_ONE / 1_000 * 970, high_price);
    bid(&mut world, &second, &bob, 50_000_000, 0).expect("bob takes the rest of the second");
    let ended = assert_accounted(&world, &second);
    assert_eq!(ended.debt_covered, paid[1] + cost);
    assert_eq!(ended.shortfall, ended.debt_to_cover - paid[1] - cost);
    assert!(ended.shortfall > 0);
    assert_eq!(whole_auction(&world, &first), untouched);
    assert_eq!((untouched.0.shortfall, untouched.2), (0, 777));

    // The first covers its debt, and its owner claims. The second's owner has nothing to claim.
    let untouched = whole_auction(&world, &second);
    let debt = auction_of(&world, &first).remaining_debt();
    bid(&mut world, &first, &alice, 40_000_000, 0).expect("alice bids on the first");
    let last = debt - 40_000_000;
    bid(&mut world, &first, &bob, last, 0).expect("bob covers the first");
    let covered = auction_of(&world, &first);
    assert_eq!(
        (covered.debt_covered, covered.shortfall),
        (covered.debt_to_cover, 0)
    );
    let rest = covered.remaining_collateral();
    assert_eq!(holding_balance(&world, lot_id(&first)), rest);
    assert_refused(
        &claim(&mut world, &second, &second.owner, second.collateral_id()),
        INVALID_INPUT,
        "nothing is left to claim",
    );
    let before = holding_balance(&world, first.collateral_id());
    claim(&mut world, &first, &first.owner, first.collateral_id()).expect("its owner claims");
    assert_eq!(
        holding_balance(&world, first.collateral_id()),
        before + rest
    );
    assert_eq!(whole_auction(&world, &second), untouched);

    // Each auction burned what it raised, and the stranger's money is where it was sent.
    let (closed, lot, proceeds) = whole_auction(&world, &first);
    assert_eq!((closed.collateral_claimed, lot, proceeds), (rest, 0, 777));
    assert_eq!(
        total_supply(&world, definition_id(&world)),
        supply - covered.debt_to_cover - ended.debt_covered
    );
}

/// Freezing stops new liquidations. An auction that is already open goes on to its end: the
/// bidders and the owner do not wait for the freeze authority.
#[test]
fn a_freeze_stops_liquidations_and_not_the_open_auction() {
    let (mut world, [user, other], [alice, bob]) = world_with_two_positions();
    liquidate(&mut world, user.id(), 0).expect("the first is liquidated before the freeze");
    freeze(&mut world);
    assert_refused(
        &liquidate(&mut world, other.id(), 0),
        INVALID_INPUT,
        "Protocol is frozen",
    );

    bid(&mut world, &user, &alice, 60_000_000, 0).expect("a bid while frozen");
    bid(&mut world, &user, &bob, FUNDS, 0).expect("the last bid while frozen");
    let ended = assert_accounted(&world, &user);
    assert_eq!((ended.remaining_debt(), ended.shortfall), (0, 0));
    let before = holding_balance(&world, user.collateral_id());
    claim(&mut world, &user, &user.owner, user.collateral_id()).expect("a claim while frozen");
    let claimed = assert_accounted(&world, &user).collateral_claimed;
    assert!(claimed > 0);
    assert_eq!(
        holding_balance(&world, user.collateral_id()),
        before + claimed
    );

    assert_refused(
        &liquidate(&mut world, other.id(), 0),
        INVALID_INPUT,
        "Protocol is frozen",
    );
    unfreeze(&mut world);
    liquidate(&mut world, other.id(), 0).expect("unfrozen, the other is liquidated");
}

// ── Forged replies ───────────────────────────────────────────────────────────────

/// The program the forged replies come from: the same code as the trusted one, on the same
/// account, at another program id.
const TRUSTED: AccountId = AccountId::new([0xE1; 32]);
const FORGER: AccountId = AccountId::new([0xE2; 32]);

fn relay_key() -> TestSigner {
    key(85)
}

fn relay(program: AccountId) -> Actor {
    Actor::new(account(&relay_key()), program)
}

fn deploy_relays(world: &mut World) {
    let state = std::mem::replace(&mut world.state, V03State::new());
    world.state = state.with_programs_at([TRUSTED, FORGER].map(|id| {
        let program = Program::new(RELAY_ELF.into()).expect("the guest loads");
        (id, program, true)
    }));
}

/// Makes the relay at `program` say `message` to `to` when it is next spoken to.
fn set_relay<M: BorshSerialize>(world: &mut World, program: AccountId, to: Actor, message: &M) {
    let encoded = borsh::to_vec(message).expect("the message encodes");
    let actor = relay(program);
    submit(
        &mut world.state,
        actor,
        &[actor],
        &[&relay_key()],
        &(to, encoded),
    )
    .expect("the relay stores its message");
}

/// The auction waits for a price when the reply comes. The same bytes, sent by the feed and by
/// another program: only the feed's open the auction.
#[test]
fn a_forged_price_reply_is_refused() {
    let (mut world, user) = world_at_the_ratio_with(|_| relay(TRUSTED));
    deploy_relays(&mut world);
    tick(&mut world.state, T0 + SIX_DAYS);
    let auction = Actor::new(lot_id(&user), liquidation_id());
    let reply = PriceReply {
        price: quote(&world, QUOTE),
    };
    // The feed hands the question to another program, which answers in the feed's place.
    set_relay(&mut world, TRUSTED, relay(FORGER), &());
    set_relay(&mut world, FORGER, auction, &reply);
    let before = snapshot(&world, user.id(), 0);
    let mut actors = liquidate_actors_but_feed(&world, liquidation_id(), user.id(), 0);
    actors.extend([relay(TRUSTED), relay(FORGER)]);
    let attempt = |world: &mut World| {
        send(
            world,
            house(liquidation_id()),
            &actors,
            &[],
            &liquidate_message(user.id(), 0),
        )
    };
    assert_refused(
        &attempt(&mut world),
        INVALID_INPUT,
        "liquidation message must decode",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);

    set_relay(&mut world, TRUSTED, auction, &reply);
    attempt(&mut world).expect("the feed's own reply opens the auction");
    assert_eq!(
        auction_of(&world, &user).starting_price,
        FIXED_POINT_ONE / 4 * 5
    );
}

/// The house waits for the host when the reply comes. The host here is the relay, so that the same
/// bytes can come from it and from another program. It reports 19 units, whose reward rounds to
/// nothing: no collateral has moved, and none has to.
#[test]
fn a_forged_host_reply_is_refused() {
    let mut world = world();
    initialize(&mut world);
    publish_price(&mut world, QUOTE);
    let feed = price_actor(&world);
    deploy_relays(&mut world);
    deploy_liquidation_for(&mut world, &liquidation_key(), relay(TRUSTED), feed);
    let position = account(&key(30));
    let id = auction_id(liquidation_id(), position, 0);
    let reply = LiquidationReply {
        position,
        collateral_to: id,
        collateral_seized: 19,
        debt_to_cover: 10,
        normalized_debt_removed: 10,
        redemption_price: FIXED_POINT_ONE,
        now: now(&world),
        token_program_id: world.token,
        collateral_definition_id: world.collateral_definition,
        stablecoin_definition_id: definition_id(&world),
    };
    set_relay(&mut world, TRUSTED, relay(FORGER), &());
    set_relay(&mut world, FORGER, house(liquidation_id()), &reply);
    let actors = [
        token(&world, id),
        token(&world, proceeds_id(id)),
        token(&world, world.collateral_definition),
        token(&world, definition_id(&world)),
        Actor::new(id, liquidation_id()),
        relay(TRUSTED),
        relay(FORGER),
        feed,
    ];
    let attempt = |world: &mut World| {
        send(
            world,
            house(liquidation_id()),
            &actors,
            &[],
            &liquidate_message(position, 0),
        )
    };
    assert_refused(
        &attempt(&mut world),
        INVALID_INPUT,
        "liquidation message must decode",
    );
    assert_eq!(auction(&world, liquidation_id(), position, 0), None);

    set_relay(&mut world, TRUSTED, house(liquidation_id()), &reply);
    attempt(&mut world).expect("the host's own reply opens the auction");
    let opened = auction(&world, liquidation_id(), position, 0).expect("it is open");
    assert_eq!((opened.collateral_seized, opened.debt_to_cover), (19, 10));
}

// ── Private bidders ──────────────────────────────────────────────────────────────

/// Every program a private bid can reach.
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

/// Nothing tells a private bidder that its credit can't land: the bid settles, the payment is
/// burned, and the message waits for ever. So the program refuses the two cases it can see.
#[test]
fn a_private_payout_cannot_go_where_it_would_be_lost() {
    let (mut world, user, [alice, _]) = open_auction();
    let stable = definition_id(&world);
    let collateral = world.collateral_definition;
    let programs = catalog(&world);
    let mut bidder = private_holder(&mut world, 100, stable);
    PrivateCall::to(
        token(&world, alice.stable_id()),
        &token_core::Message::Transfer {
            to: bidder.id(),
            amount: 50_000_000,
        },
    )
    .signer(&alice.stable)
    .public(token(&world, alice.stable_id()))
    .recover(&bidder)
    .submit(&mut world.state, &programs)
    .expect("alice funds the private bidder");
    receive(&mut world, &mut bidder, stable, 50_000_000);
    let good = private_holder(&mut world, 110, collateral);
    let bad = private_holder(&mut world, 120, stable);
    let lot = lot_id(&user);

    for (what, recipient, change_to, passes) in [
        ("its own paying account", &bidder, alice.stable_id(), false),
        ("the account of the change", &good, good.id(), false),
        (
            "another account with stablecoin",
            &bad,
            alice.stable_id(),
            true,
        ),
        (
            "a holding of the collateral",
            &good,
            alice.stable_id(),
            true,
        ),
    ] {
        let state = world.state.clone();
        let supply = total_supply(&world, stable);
        let message = bid_message(&world, lot, 40_000_000, 0, recipient.id(), change_to);
        let mut call = PrivateCall::to(Actor::new(bidder.id(), liquidation_id()), &message)
            .authorized(&bidder)
            .recover(recipient);
        for actor in bid_actors(&world, lot) {
            call = call.public(actor);
        }
        let result = call.submit(&mut world.state, &programs);
        println!("to {what}: {result:?}");
        let burned = supply - total_supply(&world, stable);
        println!("burned {burned}");
        let waiting = Pending::from(&world.state, 0)
            .into_iter()
            .rev()
            .find(|message| message.is_for(recipient) && result.is_ok());
        if let Some(waiting) = waiting {
            let received = waiting
                .receive(&world.state, recipient)
                .submit(&mut world.state, &programs);
            println!("received: {received:?}");
            assert_eq!(received.is_ok(), what.starts_with("a holding"));
        }
        assert_eq!(result.is_ok(), passes, "to {what}");
        assert_eq!(burned, if passes { 40_000_000 } else { 0 });
        world.state = state;
    }
}

/// A private bidder pays from a private holding, and the collateral goes to a private holding. No
/// public actor answers it, so its proof predicts nothing the clock could change: it settles 0, 12
/// and 60 seconds after it is proven, at the discount of the moment it settles.
#[test]
fn a_private_bid_settles_whenever_it_lands() {
    let (mut world, user, [alice, _]) = open_auction();
    let stable = definition_id(&world);
    let collateral = world.collateral_definition;
    let programs = catalog(&world);
    let price = FIXED_POINT_ONE / 4 * 5;
    let pay = 40_000_000;

    let mut bidder = private_holder(&mut world, 100, stable);
    PrivateCall::to(
        token(&world, alice.stable_id()),
        &token_core::Message::Transfer {
            to: bidder.id(),
            amount: 50_000_000,
        },
    )
    .signer(&alice.stable)
    .public(token(&world, alice.stable_id()))
    .recover(&bidder)
    .submit(&mut world.state, &programs)
    .expect("alice funds the private bidder");
    receive(&mut world, &mut bidder, stable, 50_000_000);

    wait(&mut world, 5);
    let lot = lot_id(&user);
    let proven_at = now(&world);
    let supply = total_supply(&world, stable);
    let mut payouts = vec![];
    for (byte, seconds, blinded) in [
        (110, 0, false),
        (120, 12, false),
        (130, 60, false),
        (140, 60, true),
    ] {
        let state = world.state.clone();
        let mut recipient = private_holder(&mut world, byte, collateral);
        // The minimum holds at the discount of the proof, the worst the bid can meet.
        let minimum = bought(pay, price, 25);
        let message = bid_message(&world, lot, pay, minimum, recipient.id(), alice.stable_id());
        let mut call = PrivateCall::to(Actor::new(bidder.id(), liquidation_id()), &message)
            .authorized(&bidder)
            .recover(&recipient);
        if blinded {
            call = call.blinded();
        }
        for actor in bid_actors(&world, lot) {
            call = call.public(actor);
        }
        call.settle_at = Some(proven_at + seconds * 1_000);
        let result = call.submit(&mut world.state, &programs);
        println!(
            "private bid settled {seconds} s after its proof (blinded: {blinded}): {result:?}"
        );
        result.expect("the private bid settles");

        // 2 % at the start and 0.1 % a second: 2.5 % at the proof.
        let expected = bought(pay, price, 25 + u128::from(seconds));
        let auction = assert_accounted(&world, &user);
        assert_eq!(
            (auction.debt_covered, auction.collateral_sold),
            (pay, expected)
        );
        assert_eq!(total_supply(&world, stable), supply - pay);
        receive(&mut world, &mut recipient, collateral, expected);
        payouts.push(expected);
        world.state = state;
    }
    assert!(payouts[0] < payouts[1] && payouts[1] < payouts[2]);
    assert_eq!(payouts[2], payouts[3]);
}

/// A private bid for more than the debt left: the change goes to a public holding it names.
#[test]
fn a_private_bid_can_be_the_last_one() {
    let (mut world, user, [alice, bob]) = open_auction();
    let stable = definition_id(&world);
    let programs = catalog(&world);
    let mut bidder = private_holder(&mut world, 100, stable);
    PrivateCall::to(
        token(&world, alice.stable_id()),
        &token_core::Message::Transfer {
            to: bidder.id(),
            amount: 50_000_000,
        },
    )
    .signer(&alice.stable)
    .public(token(&world, alice.stable_id()))
    .recover(&bidder)
    .submit(&mut world.state, &programs)
    .expect("alice funds the private bidder");
    receive(&mut world, &mut bidder, stable, 50_000_000);
    bid(&mut world, &user, &bob, 90_000_000, 0).expect("bob covers most of the debt");

    let left = auction_of(&world, &user).remaining_debt();
    let lot = lot_id(&user);
    let message = bid_message(
        &world,
        lot,
        50_000_000,
        0,
        bob.collateral_id(),
        alice.stable_id(),
    );
    let before = holding_balance(&world, alice.stable_id());
    let mut call = PrivateCall::to(Actor::new(bidder.id(), liquidation_id()), &message)
        .authorized(&bidder)
        .public(token(&world, bob.collateral_id()))
        .public(token(&world, alice.stable_id()));
    for actor in bid_actors(&world, lot) {
        call = call.public(actor);
    }
    call.submit(&mut world.state, &programs)
        .expect("the private bid ends the auction");
    bidder.settle(&world.state, world.token, private_holding(stable, 0));
    let ended = assert_accounted(&world, &user);
    assert_eq!((ended.remaining_debt(), ended.shortfall), (0, 0));
    assert_eq!(
        holding_balance(&world, alice.stable_id()),
        before + 50_000_000 - left
    );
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

#[test]
#[ignore = "cycle measurement; run with --include-ignored, and --nocapture for the figures"]
fn every_step_fits_a_block_many_times() {
    let (mut world, user, [alice, bob]) = auction_world(price_actor);
    publish_price(&mut world, QUOTE);
    let feed = price_actor(&world);
    let mut actors = liquidate_actors_but_feed(&world, liquidation_id(), user.id(), 0);
    actors.push(feed);
    let liquidation = charge(
        &world,
        house(liquidation_id()),
        &actors,
        &[],
        &liquidate_message(user.id(), 0),
    );
    liquidate_at(&mut world, liquidation_id(), feed, user.id(), 0).expect("it is liquidated");

    wait(&mut world, 10);
    let lot = lot_id(&user);
    let of_bid = |world: &World, bidder: &Bidder, pay| {
        let mut actors = vec![
            token(world, bidder.stable_id()),
            token(world, bidder.collateral_id()),
        ];
        actors.extend(bid_actors(world, lot));
        let message = bid_message(
            world,
            lot,
            pay,
            1,
            bidder.collateral_id(),
            bidder.stable_id(),
        );
        let root = Actor::new(bidder.stable_id(), liquidation_id());
        charge(world, root, &actors, &[&bidder.stable], &message)
    };
    let partial = of_bid(&world, &alice, 90_000_000);
    bid(&mut world, &user, &alice, 90_000_000, 1).expect("alice bids");
    let last = of_bid(&world, &bob, FUNDS);
    bid(&mut world, &user, &bob, FUNDS, 1).expect("bob covers the rest");

    let to = user.collateral_id();
    let actors = [
        Actor::new(lot, liquidation_id()),
        token(&world, lot),
        token(&world, to),
    ];
    let claimed = charge(
        &world,
        Actor::new(user.id(), liquidation_id()),
        &actors,
        &[&user.owner],
        &LiquidationMessage::Claim { auction: lot, to },
    );
    claim(&mut world, &user, &user.owner, to).expect("the owner claims");

    for (name, cycles) in [
        ("Liquidate (TWAP price, 6 days, reward)", liquidation),
        ("Bid (partial)", partial),
        ("Bid (last, with change)", last),
        ("Claim", claimed),
    ] {
        println!(
            "| {name:<40} | {cycles:>8} | {:>4} in a block of {MAX_GAS_EXEC} |",
            MAX_GAS_EXEC / cycles
        );
        assert!(cycles < MAX_GAS_EXEC / 10);
    }
}
