//! The liquidation module's FFI against the real guests: what it lists, what its previews promise,
//! and what the chain then does with the plans it builds.
//!
//! Each plan is submitted the way the wallet sends it. A preview's refusal is checked against the
//! same transaction being refused, and its amounts against the state afterwards, so the parts of
//! the programs that the module composes itself can't drift from them unseen.

#![expect(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    reason = "small test amounts, and JSON fields that the test expects"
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

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
};

use borsh::{BorshDeserialize, BorshSerialize};
use clock_core::clock_account_id;
use harness::*;
use integration_tests::{
    account, assert_refused, key,
    private::{PrivateAccount, PrivateCall},
    tick, TestSigner,
};
use lee::{error::LeeError, PublicExecutionContext};
use lee_core::{
    account::{Account, AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{LiquidationState, Message as LiquidationMessage};
use liquidation_ffi::{
    advance, bid, chain::Chain, check, claim, ids::parse_id, liquidate, move_tokens, prepare,
    read_holdings, read_own_auctions, update_price, Asset, Bid, Cursor, LiquidationResult,
    PriceStep, PrivateAccount as WalletAccount, PrivateState, WithPrivate, SURE_AFTER,
};
use liquidation_harness::{
    auction, auction_id, configure, deploy_liquidation, house, keeper_id, liquidate_at,
    liquidation_id, liquidation_key, now, quote, world_at_the_ratio_with, COLLATERAL, DEBT,
    MAXIMUM_PRICE_AGE, QUOTE, SIX_DAYS,
};
use program_revert::{INSUFFICIENT_BALANCE, INVALID_INPUT};
use serde_json::Value;
use stablecoin_core::StablecoinState;
use token_core::{TokenHolding, TokenState};
use twap_oracle_core::{Message as OracleMessage, OraclePrice, OracleState};

/// The world as the sequencer would show it, with one block for each entry of `declared`.
struct Shown<'a> {
    world: &'a World,
    blocks: Vec<Vec<u8>>,
}

impl<'a> Shown<'a> {
    fn new(world: &'a World, declared: &[&[Actor]]) -> Self {
        let mut previous = [0; 32];
        let blocks = (1_u64..)
            .zip(declared)
            .map(|(id, actors)| {
                let hash = [u8::try_from(id).expect("few blocks"); 32];
                // The context every transaction carries, public or private.
                let context = PublicExecutionContext::new(
                    actors.iter().map(|actor| (*actor, lee::Authority::None)),
                    [],
                );
                let mut block = borsh::to_vec(&(id, previous, hash, 0_u64)).expect("encodes");
                block.extend(borsh::to_vec(&context).expect("encodes"));
                previous = hash;
                block
            })
            .collect();
        Self { world, blocks }
    }
}

impl Chain for Shown<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        Ok(u64::try_from(self.blocks.len()).expect("few blocks"))
    }

    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        let index = |id: u64| usize::try_from(id - 1).expect("few blocks");
        Ok(self.blocks[index(first)..=index(last)].to_vec())
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        Ok(ids
            .iter()
            .map(|id| self.world.state.get_account_by_id(*id))
            .collect())
    }
}

/// The accounts alone, for the previews.
fn shown(world: &World) -> Shown<'_> {
    Shown::new(world, &[&[]])
}

fn read_overview(chain: &dyn Chain, cursor: Cursor) -> LiquidationResult {
    liquidation_ffi::read_overview(chain, cursor, &BTreeSet::new())
}

fn overview(world: &World, declared: &[&[Actor]]) -> Value {
    let chain = Shown::new(world, declared);
    let mut cursor = Cursor::new(liquidation_id(), world.stablecoin, 1);
    advance(&chain, &mut cursor, || true).expect("the scan runs");
    read_overview(&chain, cursor).expect("the overview reads")
}

fn amount(value: &Value) -> u128 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(|| panic!("{value} is not an amount"))
}

fn codes(preview: &Value) -> Vec<&str> {
    preview["refusals"]
        .as_array()
        .expect("refusals")
        .iter()
        .map(|refusal| refusal["code"].as_str().expect("a code"))
        .collect()
}

/// Submits a preview's plan, whether or not the preview accepts it, signing where it asks for it.
fn send_plan(
    world: &mut World,
    preview: &Value,
    keys: &[&TestSigner],
) -> Result<Vec<TransactionEvent>, LeeError> {
    send_plan_of::<LiquidationMessage>(world, preview, keys)
}

/// The same with a message of another program.
fn send_plan_of<Message: BorshSerialize + BorshDeserialize>(
    world: &mut World,
    preview: &Value,
    keys: &[&TestSigner],
) -> Result<Vec<TransactionEvent>, LeeError> {
    let plan = &preview["plan"];
    let ids = |key: &str| -> Vec<AccountId> {
        plan[key]
            .as_array()
            .expect("ids")
            .iter()
            .map(|id| parse_id(id.as_str().expect("text")).expect("an id"))
            .collect()
    };
    let actors: Vec<Actor> = ids("accountIds")
        .into_iter()
        .zip(ids("actorProgramIds"))
        .map(|(id, program)| Actor::new(id, program))
        .collect();
    let signs: Vec<bool> =
        serde_json::from_value(plan["signingRequirements"].clone()).expect("signers");
    assert_eq!(signs.len(), actors.len());
    let mut signers: Vec<&TestSigner> = Vec::new();
    for (actor, _) in actors.iter().zip(&signs).filter(|(_, signs)| **signs) {
        let signer = keys
            .iter()
            .find(|key| account(key) == actor.account_id)
            .expect("a key for every signer");
        if !signers
            .iter()
            .any(|known| account(known) == actor.account_id)
        {
            signers.push(signer);
        }
    }
    let bytes: Vec<u8> = serde_json::from_value(plan["message"].clone()).expect("a message");
    let message: Message = borsh::from_slice(&bytes).expect("it decodes");
    assert_eq!(plan["rootMention"], 0);
    send(world, actors[0], &actors[1..], &signers, &message)
}

fn preview_liquidate(world: &World, position: AccountId, reward_to: AccountId) -> Value {
    liquidate(&shown(world), liquidation_id(), position, reward_to).expect("the preview reads")
}

/// The preview says `code` and nothing else, and the chain refuses the same transaction.
#[track_caller]
fn assert_liquidation_refused(world: &mut World, position: AccountId, code: &str) {
    let preview = preview_liquidate(world, position, keeper_id());
    assert_eq!(codes(&preview), [code]);
    assert_eq!(preview["accepted"], false);
    let message = preview["refusals"][0]["message"]
        .as_str()
        .expect("text")
        .to_owned();
    let result = send_plan(world, &preview, &[]);
    assert_refused(&result, INVALID_INPUT, &message);
}

struct Bidder {
    stable: TestSigner,
    collateral: TestSigner,
}

const FUNDS: u128 = 120_000_000;

/// A position at the borrowing limit, a safer one, and a bidder with [`FUNDS`] borrowed from it.
fn scene() -> (World, User, User, Bidder) {
    let (mut world, user) = world_at_the_ratio_with(price_actor);
    let lender = harness::user(&mut world, 40, 450_000_000);
    open_position(&mut world, &lender, 450_000_000).expect("it opens");
    generate(&mut world, &lender, 2 * FUNDS).expect("the lender borrows");
    let bidder = Bidder {
        stable: key(90),
        collateral: key(91),
    };
    let definitions = (definition_id(&world), world.collateral_definition);
    initialize_holding(&mut world, &bidder.stable, definitions.0);
    initialize_holding(&mut world, &bidder.collateral, definitions.1);
    transfer(&mut world, &lender.stable, account(&bidder.stable), FUNDS).expect("it lends");
    (world, user, lender, bidder)
}

/// Puts `price` in the feed's own account, where its real program reads it from.
fn set_price(world: &mut World, price: OraclePrice) {
    let feed = price_actor(world);
    let state = borsh::to_vec(&OracleState::Price(price)).expect("it encodes");
    let account = Account::default().with_actor_state(feed.program_account_id, state.into());
    world.state =
        std::mem::take(&mut world.state).with_public_accounts([(feed.account_id, account)]);
}

fn fresh_price(world: &mut World) {
    let price = quote(world, QUOTE);
    set_price(world, price);
}

fn offer(user: &User, bidder: &Bidder, pay: u128) -> Bid {
    Bid {
        auction: auction_id(liquidation_id(), user.id(), 0),
        bidder: account(&bidder.stable),
        pay,
        minimum_collateral: None,
        collateral_to: account(&bidder.collateral),
        change_to: account(&bidder.stable),
        rival_pay: None,
    }
}

fn preview_bid(world: &World, offer: &Bid) -> Value {
    bid(&shown(world), liquidation_id(), offer).expect("the preview reads")
}

#[test]
fn positions_are_listed_by_risk_and_add_up_to_the_engines_debt() {
    let (mut world, user, lender, _) = scene();
    fresh_price(&mut world);
    let opened = [
        stablecoin(&world, lender.id()),
        stablecoin(&world, engine_id(&world)),
    ];
    let second = [stablecoin(&world, user.id())];
    let view = overview(&world, &[&opened, &second]);
    assert_eq!(view["coverage"], "complete");
    assert_eq!(view["unlistedDebt"], "0");
    assert_eq!(amount(&view["totalDebt"]), DEBT + 2 * FUNDS);
    let loans = view["loans"].as_array().expect("loans");
    let owners: Vec<&str> = loans
        .iter()
        .map(|loan| loan["positionId"].as_str().expect("an id"))
        .collect();
    assert_eq!(owners, [user.id().to_string(), lender.id().to_string()]);
    assert_eq!(loans[0]["liquidatable"], false);
    // 150 % and 187.5 %, over the line at 149 %, give or take the fee of a moment.
    let health = |loan: &Value| amount(&loan["health"]);
    assert!(health(&loans[0]).abs_diff(1_500_000_000 * 100 / 149) < 1_000);
    assert!(health(&loans[1]).abs_diff(1_875_000_000_u128 * 100 / 149) < 1_000);
    assert_eq!(amount(&loans[0]["collateral"]), COLLATERAL);

    // A position the scan did not see, as a private account's would not be.
    let view = overview(&world, &[&opened]);
    assert_eq!(view["coverage"], "debt_unlisted");
    assert_eq!(amount(&view["unlistedDebt"]), DEBT);
    assert_eq!(view["loans"].as_array().map(Vec::len), Some(1));
}

/// The line is where the engine draws it: at every moment around it, the overview and the preview
/// say what the chain then does.
#[test]
fn a_position_is_liquidatable_from_the_very_moment_the_engine_agrees() {
    let (mut world, user, ..) = scene();
    let declared = [stablecoin(&world, user.id())];
    let start = world.state.clone();
    let go_to = |world: &mut World, time: u64| {
        world.state = start.clone();
        tick(&mut world.state, time);
        fresh_price(world);
        overview(world, &[&declared])["loans"][0]["liquidatable"]
            .as_bool()
            .expect("a flag")
    };
    let (mut healthy, mut unhealthy) = (T0, T0 + SIX_DAYS);
    assert!(!go_to(&mut world, healthy) && go_to(&mut world, unhealthy));
    while unhealthy - healthy > 1 {
        let middle = healthy + (unhealthy - healthy) / 2;
        if go_to(&mut world, middle) {
            unhealthy = middle;
        } else {
            healthy = middle;
        }
    }
    go_to(&mut world, healthy);
    assert_liquidation_refused(&mut world, user.id(), "position_healthy");
    go_to(&mut world, unhealthy);
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
    send_plan(&mut world, &preview, &[]).expect("the engine agrees a millisecond later");
}

#[test]
fn a_liquidation_seizes_and_pays_what_its_preview_says() {
    let (mut world, user, ..) = scene();
    tick(&mut world.state, T0 + SIX_DAYS);
    fresh_price(&mut world);
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
    send_plan(&mut world, &preview, &[]).expect("it is liquidated");

    let opened = auction(&world, liquidation_id(), user.id(), 0).expect("the auction is open");
    assert_eq!(
        amount(&preview["collateralSeized"]),
        opened.collateral_seized
    );
    assert_eq!(amount(&preview["reward"]), opened.reward);
    assert_eq!(
        amount(&preview["reward"]),
        holding_balance(&world, keeper_id())
    );
    assert_eq!(
        amount(&preview["collateralForSale"]),
        opened.remaining_collateral()
    );
    assert_eq!(amount(&preview["debtToCover"]), opened.debt_to_cover);
    assert_eq!(amount(&preview["startingPrice"]), opened.starting_price);
    assert_eq!(preview["nonce"], "0");

    // The next one of the same position gets the next number, and there is nothing to liquidate.
    let again = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(again["nonce"], "1");
    assert_liquidation_refused(&mut world, user.id(), "position_healthy");

    let lot = Actor::new(auction_id(liquidation_id(), user.id(), 0), liquidation_id());
    let view = overview(&world, &[&[lot, house(liquidation_id())]]);
    let auctions = view["auctions"].as_array().expect("auctions");
    assert_eq!(auctions.len(), 1);
    assert_eq!(auctions[0]["status"], "open");
    assert_eq!(auctions[0]["positionId"], user.id().to_string());
    assert_eq!(auctions[0]["auctionId"], preview["auctionId"]);
}

/// The feed may price the collateral in stablecoins instead.
#[test]
fn an_auction_opens_at_the_previews_price_when_the_feed_is_the_other_way_round() {
    let (mut world, user, ..) = scene();
    tick(&mut world.state, T0 + SIX_DAYS);
    let price = quote(&world, ORACLE_ONE / 5 * 4);
    set_price(
        &mut world,
        OraclePrice {
            base_asset: price.quote_asset,
            quote_asset: price.base_asset,
            ..price
        },
    );
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
    send_plan(&mut world, &preview, &[]).expect("it is liquidated");
    let opened = auction(&world, liquidation_id(), user.id(), 0).expect("the auction is open");
    assert_eq!(amount(&preview["startingPrice"]), opened.starting_price);
    // 1.25 collateral per stablecoin either way round, but for the rounding of the quote.
    let expected = stablecoin_core::FIXED_POINT_ONE / 4 * 5;
    assert!(opened.starting_price.abs_diff(expected) < expected / 1_000_000);
}

#[test]
fn every_reason_a_liquidation_is_refused_for_is_the_chains() {
    let (mut world, user, lender, bidder) = scene();
    tick(&mut world.state, T0 + SIX_DAYS);
    fresh_price(&mut world);
    let good = world.state.clone();

    assert_liquidation_refused(&mut world, lender.id(), "position_healthy");
    assert_liquidation_refused(&mut world, keeper_id(), "position_not_found");
    freeze(&mut world);
    assert_liquidation_refused(&mut world, user.id(), "protocol_frozen");
    world.state = good.clone();

    let price = quote(&world, QUOTE);
    let other = AccountId::new([0x77; 32]);
    for (code, price) in [
        (
            "price_stale",
            OraclePrice {
                timestamp: price.timestamp - MAXIMUM_PRICE_AGE - 1,
                ..price
            },
        ),
        (
            "price_in_future",
            OraclePrice {
                timestamp: price.timestamp + 1,
                ..price
            },
        ),
        ("price_out_of_range", OraclePrice { price: 0, ..price }),
        (
            "price_of_other_pair",
            OraclePrice {
                quote_asset: other,
                ..price
            },
        ),
    ] {
        set_price(&mut world, price);
        assert_liquidation_refused(&mut world, user.id(), code);
        world.state = good.clone();
    }
    // The oldest price that is still accepted.
    set_price(
        &mut world,
        OraclePrice {
            timestamp: price.timestamp - MAXIMUM_PRICE_AGE,
            ..price
        },
    );
    assert_eq!(
        preview_liquidate(&world, user.id(), keeper_id())["accepted"],
        true
    );
    world.state = good;

    // A reward needs a collateral holding.
    for wrong in [user.id(), account(&bidder.stable)] {
        let preview = preview_liquidate(&world, user.id(), wrong);
        assert_eq!(codes(&preview), ["invalid_reward_holding"]);
        let result = send_plan(&mut world, &preview, &[]);
        assert_refused(&result, INVALID_INPUT, "the reward has nowhere to go");
    }
}

#[test]
fn an_engine_without_this_house_takes_no_liquidation() {
    let mut world = harness::world();
    initialize(&mut world);
    let feed = price_actor(&world);
    deploy_liquidation(&mut world, &liquidation_key(), feed);
    let user = harness::user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("it opens");
    generate(&mut world, &user, DEBT).expect("it borrows");
    tick(&mut world.state, T0 + SIX_DAYS);
    fresh_price(&mut world);
    assert_liquidation_refused(&mut world, user.id(), "liquidation_not_configured");
    let view = overview(&world, &[&[stablecoin(&world, user.id())]]);
    assert_eq!(view["loans"][0]["health"], Value::Null);
    configure(&mut world, liquidation_id());
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
}

fn preview_price(world: &World, step: PriceStep) -> Value {
    update_price(&shown(world), liquidation_id(), step, WINDOW, Some(SOURCE)).expect("it reads")
}

fn send_price(world: &mut World, preview: &Value) -> Result<Vec<TransactionEvent>, LeeError> {
    send_plan_of::<OracleMessage>(world, preview, &[])
}

/// The preview says `code`, and the oracle takes the same transaction and changes nothing.
#[track_caller]
fn assert_useless(world: &mut World, step: PriceStep, code: &str) {
    let preview = preview_price(world, step);
    assert_eq!(codes(&preview), [code]);
    let before = preview_price(world, PriceStep::Record);
    let price = oracle_price(world);
    send_price(world, &preview).expect("the oracle takes it");
    assert_eq!(preview_price(world, PriceStep::Record), before);
    assert_eq!(oracle_price(world), price);
}

#[test]
fn the_price_is_kept_going_by_anybody_through_the_oracle() {
    let (mut world, user) = world_at_the_ratio_with(price_actor);
    publish_price(&mut world, QUOTE);
    let opened = oracle_price(&world);
    assert_useless(&mut world, PriceStep::Record, "recorded_already");
    assert_useless(&mut world, PriceStep::Publish, "too_few_records");

    // The loan can be liquidated now, but for the price.
    tick(&mut world.state, T0 + SIX_DAYS);
    assert_liquidation_refused(&mut world, user.id(), "price_stale");
    // After more than a window a lone record is replaced, and the average waits for another.
    let preview = preview_price(&world, PriceStep::Record);
    assert_eq!(preview["accepted"], true, "{preview}");
    send_price(&mut world, &preview).expect("anybody records");
    assert_useless(&mut world, PriceStep::Record, "recorded_already");
    assert_useless(&mut world, PriceStep::Publish, "too_few_records");

    // The interval of this window is a second.
    let recorded = now(&world);
    tick(&mut world.state, recorded + 999);
    assert_useless(&mut world, PriceStep::Record, "recorded_already");
    tick(&mut world.state, recorded + 1_000);
    let preview = preview_price(&world, PriceStep::Record);
    send_price(&mut world, &preview).expect("anybody records");
    let preview = preview_price(&world, PriceStep::Publish);
    assert_eq!(preview["records"], "2");
    assert_eq!(preview["recordedAt"], (recorded + 1_000).to_string());
    assert_eq!(preview["publishedAt"], opened.timestamp.to_string());

    // Four intervals after the last record it is too late, to the millisecond.
    let until: u64 = preview["publishableUntil"]
        .as_str()
        .and_then(|time| time.parse().ok())
        .expect("a time");
    assert_eq!(until, recorded + 5_000);
    tick(&mut world.state, until + 1);
    let late = preview_price(&world, PriceStep::Publish);
    assert_eq!(codes(&late), ["record_first"]);
    let message = late["refusals"][0]["message"].as_str().expect("text");
    let result = send_price(&mut world, &late);
    assert_refused(&result, INVALID_INPUT, message);

    let preview = preview_price(&world, PriceStep::Record);
    send_price(&mut world, &preview).expect("anybody records");
    let preview = preview_price(&world, PriceStep::Publish);
    assert_eq!(preview["accepted"], true, "{preview}");
    send_price(&mut world, &preview).expect("anybody publishes");
    let price = oracle_price(&world);
    assert_eq!(price.timestamp, now(&world));
    assert_eq!(price.price, opened.price);
    assert_eq!(
        preview_price(&world, PriceStep::Publish)["publishedAt"],
        price.timestamp.to_string()
    );
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
}

#[test]
fn another_window_or_source_is_not_taken_for_the_feeds() {
    let (mut world, _) = world_at_the_ratio_with(price_actor);
    let read = |world: &World, window, source| {
        let step = PriceStep::Record;
        update_price(&shown(world), liquidation_id(), step, window, source)
            .map_err(|error| error.0)
            .map(|_| ())
    };
    assert_eq!(
        read(&world, WINDOW, Some(SOURCE)),
        Err("price_unavailable"),
        "nothing was ever published"
    );
    publish_price(&mut world, QUOTE);
    assert_eq!(read(&world, WINDOW, Some(SOURCE)), Ok(()));
    for (window, source) in [
        (WINDOW + 1, Some(SOURCE)),
        (WINDOW, None),
        (WINDOW, Some(ORACLE)),
    ] {
        assert_eq!(read(&world, window, source), Err("price_window_differs"));
    }
}

/// A scene with the user's position liquidated.
fn open_auction() -> (World, User, User, Bidder) {
    let (mut world, user, lender, bidder) = scene();
    tick(&mut world.state, T0 + SIX_DAYS);
    fresh_price(&mut world);
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    send_plan(&mut world, &preview, &[]).expect("it is liquidated");
    (world, user, lender, bidder)
}

fn wait(world: &mut World, seconds: u64) {
    let time = now(world) + seconds * 1_000;
    tick(&mut world.state, time);
}

#[test]
fn bids_and_the_claim_move_what_their_previews_say() {
    let (mut world, user, _, bidder) = open_auction();
    let id = auction_id(liquidation_id(), user.id(), 0);
    let keys = [&bidder.stable, &user.owner];

    // Part of the debt, then more than the rest of it, each at the discount of its moment.
    for (seconds, pay) in [(10, 40_000_000), (30, 60_000_000), (20, 1)] {
        wait(&mut world, seconds);
        let mut offer = offer(&user, &bidder, pay);
        let before = auction(&world, liquidation_id(), user.id(), 0).expect("it is there");
        if pay == 1 {
            // Whatever is left, and change.
            offer.pay = before.remaining_debt() + 5;
        }
        let preview = preview_bid(&world, &offer);
        assert_eq!(preview["accepted"], true, "{preview}");
        let stable = holding_balance(&world, offer.bidder);
        let collateral = holding_balance(&world, offer.collateral_to);
        send_plan(&mut world, &preview, &keys).expect("the bid settles");
        let after = auction(&world, liquidation_id(), user.id(), 0).expect("it is there");
        let paid = amount(&preview["paid"]);
        assert_eq!(paid + amount(&preview["change"]), offer.pay);
        assert_eq!(stable - holding_balance(&world, offer.bidder), paid);
        assert_eq!(after.debt_covered - before.debt_covered, paid);
        assert_eq!(
            holding_balance(&world, offer.collateral_to) - collateral,
            amount(&preview["collateral"])
        );
        assert!(amount(&preview["minimumCollateral"]) > 0);
        if after.lot().is_open() {
            let early = claim(&shown(&world), liquidation_id(), id, user.collateral_id())
                .expect("the preview reads");
            assert_eq!(codes(&early), ["auction_running"]);
            let result = send_plan(&mut world, &early, &keys);
            assert_refused(&result, INVALID_INPUT, "this auction is still running");
        }
    }

    let late = preview_bid(&world, &offer(&user, &bidder, 1_000));
    assert_eq!(codes(&late), ["auction_over"]);
    assert_refused(
        &send_plan(&mut world, &late, &keys),
        INVALID_INPUT,
        "this auction is over",
    );

    // To a holding of the other token, then to the right one, then once more.
    let claim_to = |world: &World, to| {
        claim(&shown(world), liquidation_id(), id, to).expect("the preview reads")
    };
    let wrong = claim_to(&world, account(&bidder.stable));
    assert_eq!(codes(&wrong), ["invalid_collateral_holding"]);
    assert_refused(
        &send_plan(&mut world, &wrong, &keys),
        INVALID_INPUT,
        "recipient holds another token",
    );
    let vault = claim_to(&world, vault_id(&world, user.id()));
    assert_eq!(codes(&vault), ["invalid_collateral_holding"]);
    assert_refused(
        &send_plan(&mut world, &vault, &keys),
        INVALID_INPUT,
        "the collateral cannot go to the position's vault",
    );
    let right = claim_to(&world, user.collateral_id());
    assert_eq!(right["accepted"], true, "{right}");
    assert_eq!(right["ownerId"], user.id().to_string());
    let before = holding_balance(&world, user.collateral_id());
    send_plan(&mut world, &right, &keys).expect("the owner claims");
    assert_eq!(
        holding_balance(&world, user.collateral_id()) - before,
        amount(&right["collateral"])
    );
    let again = claim_to(&world, user.collateral_id());
    assert_eq!(codes(&again), ["nothing_to_claim"]);
    assert_refused(
        &send_plan(&mut world, &again, &keys),
        INVALID_INPUT,
        "nothing is left to claim",
    );
}

/// Someone else's bid lands first: the bid still settles as `afterRival` said, for less and with
/// more change, or is refused whole.
#[test]
fn a_bid_that_comes_second_gets_what_was_said() {
    let (mut world, user, lender, bidder) = open_auction();
    wait(&mut world, 10);
    let rival = Bidder {
        stable: lender.stable,
        collateral: lender.collateral,
    };
    let debt = auction(&world, liquidation_id(), user.id(), 0)
        .expect("it is there")
        .debt_to_cover;
    let start = world.state.clone();
    for (rival_pay, accepted) in [(70_000_000, true), (debt + 10, false)] {
        let mut ours = offer(&user, &bidder, 60_000_000);
        ours.rival_pay = Some(rival_pay);
        let preview = preview_bid(&world, &ours);
        assert_eq!(preview["accepted"], true, "{preview}");
        let second = &preview["afterRival"];
        assert_eq!(second["accepted"], accepted, "{second}");

        let theirs = preview_bid(&world, &offer(&user, &rival, rival_pay));
        send_plan(&mut world, &theirs, &[&rival.stable]).expect("the rival is first");
        let before = holding_balance(&world, ours.bidder);
        let result = send_plan(&mut world, &preview, &[&bidder.stable]);
        if accepted {
            result.expect("the second bid settles");
            let paid = amount(&second["paid"]);
            assert_eq!(paid, debt - rival_pay);
            assert_eq!(paid + amount(&second["change"]), ours.pay);
            assert_eq!(before - holding_balance(&world, ours.bidder), paid);
            assert_eq!(
                holding_balance(&world, ours.collateral_to),
                amount(&second["collateral"])
            );
        } else {
            assert_eq!(codes(second), ["auction_over"]);
            assert_refused(&result, INVALID_INPUT, "this auction is over");
            assert_eq!(holding_balance(&world, ours.bidder), before);
        }
        world.state = start.clone();
    }
}

/// A stablecoin with 18 decimals and a collateral with 6: a stablecoin's smallest unit buys far
/// less than one of the collateral, and the price the other way round doesn't fit in 128 bits.
#[test]
fn an_auction_at_a_tiny_price_takes_bids() {
    let (mut world, user, _, bidder) = open_auction();
    let id = auction_id(liquidation_id(), user.id(), 0);
    let token_program = world.token;
    let purse = account(&bidder.stable);
    let (definition_id, plenty) = (holding(&world, purse).definition_id, 10_u128.pow(20));
    for exponent in [15, 14, 12] {
        let mut lot = auction(&world, liquidation_id(), user.id(), 0).expect("it is there");
        lot.starting_price = 10_u128.pow(exponent);
        lot.debt_to_cover = plenty;
        set_state(
            &mut world,
            Actor::new(id, liquidation_id()),
            LiquidationState::Auction(lot).encode(),
        );
        let mut token = definition(&world, definition_id);
        token.total_supply = plenty;
        set_state(
            &mut world,
            Actor::new(definition_id, token_program),
            TokenState::Definition(token).encode(),
        );
        let rich = TokenHolding {
            definition_id,
            balance: plenty,
        };
        set_state(
            &mut world,
            Actor::new(purse, token_program),
            TokenState::Holding(rich).encode(),
        );

        // 1,000 units of collateral, before the discount.
        let preview = preview_bid(&world, &offer(&user, &bidder, 10_u128.pow(30 - exponent)));
        assert_eq!(preview["accepted"], true, "{preview}");
        let gets = amount(&preview["collateral"]);
        assert!((1_000..1_200).contains(&gets), "{gets}");
        let before = holding_balance(&world, account(&bidder.collateral));
        send_plan(&mut world, &preview, &[&bidder.stable]).expect("the bid settles");
        let after = holding_balance(&world, account(&bidder.collateral));
        assert_eq!(after - before, gets, "at 1e{exponent}");
    }
}

#[test]
fn every_reason_a_bid_is_refused_for_is_the_chains() {
    let (mut world, user, lender, bidder) = open_auction();
    let id = auction_id(liquidation_id(), user.id(), 0);
    // Enough collateral that paying with it fails for being the wrong token.
    transfer(
        &mut world,
        &user.collateral,
        account(&bidder.collateral),
        50_000_000,
    )
    .expect("the user has some left");
    let good = offer(&user, &bidder, 40_000_000);
    let expected = amount(&preview_bid(&world, &good)["collateral"]);
    let keys = [&bidder.stable, &bidder.collateral];
    let with = |change: fn(&mut Bid, u128, AccountId)| {
        let mut bid = offer(&user, &bidder, 40_000_000);
        change(&mut bid, expected, lender.id());
        bid
    };
    let cases = [
        (
            "nothing_offered",
            INVALID_INPUT,
            with(|bid, _, _| bid.pay = 0),
        ),
        (
            "below_minimum",
            INVALID_INPUT,
            with(|bid, expected, _| bid.minimum_collateral = Some(expected + 1)),
        ),
        (
            "insufficient_balance",
            INSUFFICIENT_BALANCE,
            with(|bid, _, _| bid.pay = FUNDS + 1),
        ),
        (
            "invalid_collateral_holding",
            INVALID_INPUT,
            with(|bid, _, _| bid.collateral_to = bid.auction),
        ),
        (
            "invalid_collateral_holding",
            INVALID_INPUT,
            with(|bid, _, stranger| bid.collateral_to = stranger),
        ),
        (
            "invalid_collateral_holding",
            INVALID_INPUT,
            with(|bid, _, _| bid.collateral_to = bid.bidder),
        ),
        (
            "invalid_bidder_holding",
            INVALID_INPUT,
            with(|bid, _, _| std::mem::swap(&mut bid.bidder, &mut bid.collateral_to)),
        ),
    ];
    for (code, exit, bid) in cases {
        let preview = preview_bid(&world, &bid);
        assert!(codes(&preview).contains(&code), "{code}: {preview}");
        assert_refused(&send_plan(&mut world, &preview, &keys), exit, code);
    }
    // The minimum that the first of them missed by one is met exactly.
    let mut exact = good;
    exact.minimum_collateral = Some(expected);
    let preview = preview_bid(&world, &exact);
    assert_eq!(preview["accepted"], true, "{preview}");
    send_plan(&mut world, &preview, &keys).expect("exactly the minimum is enough");
    assert_eq!(
        bid(
            &shown(&world),
            liquidation_id(),
            &Bid {
                auction: keeper_id(),
                ..exact
            }
        )
        .map_err(|error| error.0),
        Err("auction_not_found")
    );
    assert_ne!(id, keeper_id());
}

const THIRTY_DAYS: u64 = 5 * SIX_DAYS;

fn later_codes(preview: &Value) -> Vec<&str> {
    preview["laterRefusals"]
        .as_array()
        .expect("later refusals")
        .iter()
        .map(|refusal| refusal["code"].as_str().expect("a code"))
        .collect()
}

/// Puts `state` where the stablecoin program keeps it, with the rest of the account as it was.
fn set_stablecoin_state(world: &mut World, id: AccountId, state: &StablecoinState) {
    let program = stablecoin(world, id).program_account_id;
    let account = world
        .state
        .get_account_by_id(id)
        .with_actor_state(program, state.encode().into());
    world.state = std::mem::take(&mut world.state).with_public_accounts([(id, account)]);
}

fn set_state(world: &mut World, actor: Actor, state: Vec<u8>) {
    let changed = world
        .state
        .get_account_by_id(actor.account_id)
        .with_actor_state(actor.program_account_id, state.into());
    world.state =
        std::mem::take(&mut world.state).with_public_accounts([(actor.account_id, changed)]);
}

/// Nobody accrued for a month, so the fee has stopped. While a liquidation waits, anyone's accrual
/// starts it again: the debt it then finds is more than the preview's, but not more than its bound.
#[test]
fn a_stopped_fee_that_starts_again_stays_within_the_previews_bound() {
    let (mut world, user, ..) = scene();
    tick(&mut world.state, T0 + THIRTY_DAYS);
    fresh_price(&mut world);
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
    let (shown_debt, at_most) = (
        amount(&preview["debtToCover"]),
        amount(&preview["debtToCoverAtMost"]),
    );
    let start = world.state.clone();
    for accrued in [false, true] {
        world.state = start.clone();
        if accrued {
            accrue(&mut world).expect("anyone may accrue");
        }
        wait(&mut world, 3_599);
        fresh_price(&mut world);
        send_plan(&mut world, &preview, &[]).expect("it is still under the line");
        let debt = auction(&world, liquidation_id(), user.id(), 0)
            .expect("the auction is open")
            .debt_to_cover;
        assert_eq!(debt > shown_debt, accrued, "{debt} after {shown_debt}");
        assert!(debt <= at_most, "{debt} above {at_most}");
    }
}

/// The chain's clock stands still while no blocks come, and this device's doesn't.
struct Paused<'a>(Shown<'a>, u64);
impl Chain for Paused<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        self.0.last_block()
    }

    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        self.0.blocks(first, last)
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        self.0.accounts(ids)
    }

    fn device_time(&self) -> u64 {
        self.1
    }
}

/// The last block is three hours old. The debt an hour from now is still within the bound.
#[test]
fn the_bound_of_a_preview_counts_from_now_and_not_from_an_old_block() {
    let (mut world, user, ..) = scene();
    fresh_price(&mut world);
    let time = now(&world) + 3 * 3_600_000;
    let chain = Paused(shown(&world), time);
    let preview =
        liquidate(&chain, liquidation_id(), user.id(), keeper_id()).expect("the preview reads");
    let at_most = amount(&preview["debtToCoverAtMost"]);
    // A clock that is wrong counts for a day at most, and one that is behind not at all.
    let bound = |time| {
        let chain = Paused(shown(&world), time);
        let other =
            liquidate(&chain, liquidation_id(), user.id(), keeper_id()).expect("the preview reads");
        // Whether it goes through now is the chain's to say.
        assert_eq!(other["refusals"], preview["refusals"]);
        amount(&other["debtToCoverAtMost"])
    };
    assert_eq!(bound(u64::MAX), bound(now(&world) + 24 * 3_600_000));
    assert_eq!(bound(0), bound(now(&world)));
    assert!(bound(0) < at_most && at_most < bound(u64::MAX));
    // Two blocks: the first brings the clock up to date.
    wait(&mut world, 4 * 3_600 - 1);
    fresh_price(&mut world);
    accrue(&mut world).expect("anyone may accrue");
    let later = preview_liquidate(&world, user.id(), keeper_id());
    let debt = amount(&later["debtToCover"]);
    assert!(debt > amount(&preview["debtToCover"]));
    assert!(debt <= at_most, "{debt} above {at_most}");
}

/// The redemption price has stopped as well. An update that sets it falling can lift a loan that is
/// just under the line back over it: the preview says so, and only for such a loan.
#[test]
fn a_loan_that_a_moving_redemption_price_can_save_is_marked() {
    let (mut world, user, ..) = scene();
    tick(&mut world.state, T0 + THIRTY_DAYS);
    fresh_price(&mut world);
    let far = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(far["accepted"], true, "{far}");
    // The test's prices are good for ten seconds.
    assert_eq!(later_codes(&far), ["price_stale"]);

    // A hundred-thousandth under the line.
    let health =
        amount(&overview(&world, &[&[stablecoin(&world, user.id())]])["loans"][0]["health"]);
    let mut near = position(&world, user.id()).expect("it is there");
    near.collateral_amount = near.collateral_amount * 999_990_000 / health;
    set_stablecoin_state(&mut world, user.id(), &StablecoinState::Position(near));
    let preview = preview_liquidate(&world, user.id(), keeper_id());
    assert_eq!(preview["accepted"], true, "{preview}");
    assert_eq!(later_codes(&preview), ["position_healthy", "price_stale"]);

    // A stablecoin above its redemption price makes the controller lower that one.
    let Some(StablecoinState::LiquidatableEngine(mut state)) =
        stablecoin_state(&world, engine_id(&world))
    else {
        panic!("the engine takes liquidations");
    };
    state.engine.parameters.controller_proportional_gain =
        i128::try_from(stablecoin_core::FIXED_POINT_ONE).expect("it fits");
    let engine = engine_id(&world);
    set_stablecoin_state(
        &mut world,
        engine,
        &StablecoinState::LiquidatableEngine(state),
    );
    update_redemption_rate(&mut world).expect("anyone may update it");
    wait(&mut world, 3_000);
    fresh_price(&mut world);
    let result = send_plan(&mut world, &preview, &[]);
    assert_refused(
        &result,
        INVALID_INPUT,
        "Position is not undercollateralized",
    );
}

/// What a bid pays and gets depends on its auction alone: a fee that starts again, a new redemption
/// price, a stale feed or a frozen engine change nothing while it waits.
#[test]
fn a_waiting_bid_keeps_its_minimum_whatever_the_engine_does() {
    let (mut world, user, _, bidder) = open_auction();
    let time = now(&world) + THIRTY_DAYS;
    tick(&mut world.state, time);
    let mut ours = offer(&user, &bidder, 60_000_000);
    let first = preview_bid(&world, &ours);
    ours.minimum_collateral = Some(amount(&first["suggestedMinimum"]));
    let agreed = preview_bid(&world, &ours);
    fresh_price(&mut world);
    accrue(&mut world).expect("anyone may accrue");
    update_redemption_rate(&mut world).expect("anyone may update it");
    freeze(&mut world);
    wait(&mut world, 3_600);
    send_plan(&mut world, &agreed, &[&bidder.stable]).expect("the bid settles");
    assert_eq!(
        holding_balance(&world, ours.collateral_to),
        amount(&agreed["collateral"])
    );
}

#[test]
fn holdings_are_found_by_token_and_a_failed_read_is_not_an_empty_one() {
    struct Silent<'a>(Shown<'a>);
    impl Chain for Silent<'_> {
        fn last_block(&self) -> LiquidationResult<u64> {
            self.0.last_block()
        }

        fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
            self.0.blocks(first, last)
        }

        fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
            if ids.len() == 1 {
                self.0.accounts(ids)
            } else {
                Err(liquidation_ffi::LiquidationError("sequencer_unreachable"))
            }
        }
    }
    let (world, user, _, bidder) = scene();
    let ids = [
        account(&bidder.collateral),
        user.id(),
        user.stable_id(),
        account(&bidder.stable),
    ];
    let read = read_holdings(&shown(&world), liquidation_id(), &ids).expect("it reads");
    let named = |key: &str| -> Vec<String> {
        read[key]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row["id"].as_str().expect("an id").to_owned())
            .collect()
    };
    // The largest first.
    assert_eq!(
        named("stablecoins"),
        [ids[3].to_string(), ids[2].to_string()]
    );
    assert_eq!(named("collateral"), [ids[0].to_string()]);
    assert_eq!(amount(&read["stablecoins"][0]["balance"]), FUNDS);
    let failed = read_holdings(&Silent(shown(&world)), liquidation_id(), &ids);
    assert_eq!(
        failed.map_err(|error| error.0),
        Err("sequencer_unreachable")
    );
}

/// A chain that can't answer for some accounts, alone or in a batch with others.
struct Broken<'a>(Shown<'a>, Vec<AccountId>);
impl Chain for Broken<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        self.0.last_block()
    }

    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        self.0.blocks(first, last)
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        if ids.iter().any(|id| self.1.contains(id)) {
            return Err(liquidation_ffi::LiquidationError("sequencer_bad_reply"));
        }
        self.0.accounts(ids)
    }
}

#[test]
fn one_account_that_cannot_be_read_is_named_and_hides_no_other() {
    let (world, user, _, bidder) = scene();
    let ids = [
        account(&bidder.collateral),
        user.id(),
        user.stable_id(),
        account(&bidder.stable),
    ];
    let chain = Broken(shown(&world), vec![user.stable_id()]);
    let read = read_holdings(&chain, liquidation_id(), &ids).expect("the others read");
    assert_eq!(read["stablecoins"][0]["id"], ids[3].to_string());
    assert_eq!(read["stablecoins"].as_array().map(Vec::len), Some(1));
    assert_eq!(read["collateral"][0]["id"], ids[0].to_string());
    assert_eq!(
        read["unreadAccounts"],
        serde_json::json!([user.stable_id().to_string()])
    );
    assert_eq!(read["others"], serde_json::json!([]));
    // None of them: that says nothing about any.
    let chain = Broken(shown(&world), ids.to_vec());
    assert_eq!(
        read_holdings(&chain, liquidation_id(), &ids).map_err(|error| error.0),
        Err("sequencer_bad_reply")
    );
}

#[test]
fn one_loan_that_cannot_be_read_is_counted_and_not_forgotten() {
    let (world, user, lender, _) = scene();
    let declared = [
        stablecoin(&world, user.id()),
        stablecoin(&world, lender.id()),
    ];
    let healthy = Shown::new(&world, &[&declared]);
    let mut cursor = Cursor::new(liquidation_id(), world.stablecoin, 1);
    advance(&healthy, &mut cursor, || true).expect("the scan runs");
    let broken = Broken(Shown::new(&world, &[&declared]), vec![user.id()]);
    let view = read_overview(&broken, cursor).expect("the other one reads");
    assert_eq!(view["unread"], 1);
    assert_eq!(view["coverage"], "accounts_unread");
    assert_eq!(view["loans"].as_array().map(Vec::len), Some(1));
    // The same when none of them can be: the network answered for everything else.
    let cursor = serde_json::from_value(view["cursor"].clone()).expect("a cursor");
    let none = Broken(
        Shown::new(&world, &[&declared]),
        vec![user.id(), lender.id()],
    );
    let view = read_overview(&none, cursor).expect("the deployment reads");
    assert_eq!(view["unread"], 2);
    assert_eq!(view["coverage"], "accounts_unread");
    // It is read again as soon as the network answers for it.
    let cursor = serde_json::from_value(view["cursor"].clone()).expect("a cursor");
    let view = read_overview(&healthy, cursor).expect("both read");
    assert_eq!(view["unread"], 0);
    assert_eq!(view["loans"].as_array().map(Vec::len), Some(2));
}

/// Records which accounts were asked for. After every so many of them, another block is there.
struct Moving<'a> {
    shown: Shown<'a>,
    per_block: usize,
    asked: RefCell<Vec<AccountId>>,
}

impl<'a> Moving<'a> {
    fn new(shown: Shown<'a>, per_block: usize) -> Self {
        Self {
            shown,
            per_block,
            asked: RefCell::default(),
        }
    }
}

impl Chain for Moving<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        let more = self.asked.borrow().len() / self.per_block;
        Ok(self.shown.last_block()? + u64::try_from(more).expect("few blocks"))
    }

    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        self.shown.blocks(first, last)
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        self.asked.borrow_mut().extend(ids);
        self.shown.accounts(ids)
    }
}

/// What `world` declares, scanned.
fn scanned(world: &World, declared: &[&[Actor]]) -> Cursor {
    let mut cursor = Cursor::new(liquidation_id(), world.stablecoin, 1);
    advance(&Shown::new(world, declared), &mut cursor, || true).expect("the scan runs");
    cursor
}

fn cursor_of(view: &Value) -> Cursor {
    serde_json::from_value(view["cursor"].clone()).expect("a cursor")
}

fn owners(view: &Value) -> Vec<&str> {
    let loans = view["loans"].as_array().expect("loans");
    loans
        .iter()
        .map(|loan| loan["positionId"].as_str().expect("an id"))
        .collect()
}

/// For the price of the bytes, anyone can name thousands of accounts next to the program. They
/// must not keep the loans from being read, now or later.
#[test]
fn thousands_of_made_up_accounts_hide_no_loan() {
    let (world, user, lender, _) = scene();
    let made_up: Vec<Actor> = (0_u32..5_000)
        .map(|n| {
            let mut bytes = [0x55; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            stablecoin(&world, AccountId::new(bytes))
        })
        .collect();
    let first = [stablecoin(&world, user.id())];
    let last = [stablecoin(&world, lender.id())];
    let declared: [&[Actor]; 3] = [&first, &made_up, &last];
    let chain = || Moving::new(Shown::new(&world, &declared), 1_000);

    // The loan from before them is there at once, and the list says what it doesn't know.
    let view = read_overview(&chain(), scanned(&world, &declared)).expect("the overview reads");
    assert_eq!(owners(&view), [user.id().to_string()]);
    assert_eq!(view["coverage"], "accounts_unchecked");
    assert_eq!(view["unchecked"], 5_002 - 400);

    // Each overview gets further, whatever becomes of the ones before it.
    let mut view = view;
    for _ in 0..12 {
        view = read_overview(&chain(), cursor_of(&view)).expect("the overview reads");
    }
    assert_eq!(view["coverage"], "complete");
    assert_eq!(
        owners(&view),
        [user.id(), lender.id()].map(|id| id.to_string())
    );
    // Nothing of them is left to read.
    let quiet = chain();
    read_overview(&quiet, cursor_of(&view)).expect("the overview reads");
    let asked = quiet.asked.borrow();
    assert!(!made_up
        .iter()
        .any(|actor| asked.contains(&actor.account_id)));
    // The two loans, and the accounts of the deployment and its ledger.
    assert!(asked.len() < 20, "{} accounts", asked.len());
}

/// With more loans than can be read between two blocks there is still a list.
#[test]
fn a_list_too_long_for_one_block_is_from_several() {
    let (world, user, lender, _) = scene();
    let declared = [
        stablecoin(&world, user.id()),
        stablecoin(&world, lender.id()),
    ];
    // Every account it asks for takes a block.
    let chain = Moving::new(Shown::new(&world, &[&declared]), 1);
    let view = read_overview(&chain, scanned(&world, &[&declared]));
    let view = view.expect("the overview reads");
    assert_eq!(owners(&view).len(), 2);
    assert_eq!(view["unread"], 0);
    assert_ne!(view["coverage"], "complete");
}

/// Positions without debt and finished auctions pile up over the years. Only a block that names
/// one again is a reason to read it again.
#[test]
fn what_is_over_is_not_read_for_every_overview() {
    let (mut world, user, _, bidder) = open_auction();
    let saver = harness::user(&mut world, 60, 1_000_000);
    open_position(&mut world, &saver, 1_000_000).expect("it opens");
    let id = auction_id(liquidation_id(), user.id(), 0);
    let keys = [&bidder.stable, &user.owner];
    let everything = offer(&user, &bidder, FUNDS);
    let preview = preview_bid(&world, &everything);
    send_plan(&mut world, &preview, &keys).expect("the bid settles");
    let left = claim(&shown(&world), liquidation_id(), id, user.collateral_id());
    let left = left.expect("the preview reads");
    send_plan(&mut world, &left, &keys).expect("the owner claims");

    let named = [
        stablecoin(&world, saver.id()),
        Actor::new(id, liquidation_id()),
    ];
    let first = overview(&world, &[&named]);
    assert_eq!(first["auctions"][0]["status"], "finished");
    let chain = Moving::new(Shown::new(&world, &[&named]), usize::MAX);
    let second = read_overview(&chain, cursor_of(&first)).expect("the overview reads");
    assert_eq!(second["auctions"], first["auctions"]);
    assert_eq!(second["loans"], first["loans"]);
    for gone in [saver.id(), id] {
        assert!(
            !chain.asked.borrow().contains(&gone),
            "{gone} was read again"
        );
    }

    // The saver borrows after all.
    generate(&mut world, &saver, 1_000).expect("it borrows");
    let blocks: [&[Actor]; 2] = [&named, &named[..1]];
    let chain = Shown::new(&world, &blocks);
    let mut cursor = cursor_of(&second);
    advance(&chain, &mut cursor, || true).expect("the scan runs");
    let third = read_overview(&chain, cursor).expect("the overview reads");
    assert_eq!(owners(&third), [saver.id().to_string()]);
}

fn own_auctions(chain: &dyn Chain, cursor: Option<&Cursor>, position: AccountId) -> Value {
    read_own_auctions(chain, liquidation_id(), cursor, &BTreeSet::from([position]))
        .expect("they read")
}

/// The owner sees a liquidation at once, and what became of it for good.
#[test]
fn the_owners_auction_is_found_without_the_blocks() {
    let (mut world, user, lender, bidder) = open_auction();
    let id = auction_id(liquidation_id(), user.id(), 0);
    let named = [Actor::new(id, liquidation_id())];
    let open = own_auctions(&shown(&world), None, user.id());
    assert_eq!(open["coverage"], "not_scanned");
    assert_eq!(open["auctions"][0]["status"], "open");
    assert_eq!(open["auctions"][0]["auctionId"], id.to_string());
    assert_eq!(
        overview(&world, &[&named])["auctions"][0],
        open["auctions"][0]
    );
    let others = own_auctions(&shown(&world), None, lender.id());
    assert_eq!(others["auctions"], serde_json::json!([]));

    let keys = [&bidder.stable, &user.owner];
    let preview = preview_bid(&world, &offer(&user, &bidder, FUNDS));
    send_plan(&mut world, &preview, &keys).expect("the bid settles");
    let claimable = own_auctions(&shown(&world), None, user.id());
    assert_eq!(claimable["auctions"][0]["status"], "claimable");
    let left = claim(&shown(&world), liquidation_id(), id, user.collateral_id());
    send_plan(&mut world, &left.expect("the preview reads"), &keys).expect("the owner claims");
    let over = own_auctions(&shown(&world), None, user.id());
    assert_eq!(over["auctions"][0]["status"], "finished");
    assert_eq!(
        over["auctions"][0]["collateralClaimed"],
        claimable["auctions"][0]["collateralLeft"]
    );
    // A second claim is refused before anything is sent.
    let again = claim(&shown(&world), liquidation_id(), id, user.collateral_id());
    assert_eq!(
        codes(&again.expect("the preview reads")),
        ["nothing_to_claim"]
    );
}

/// An auction knows its owner by the account, not by the position in it. Closing the emptied
/// position, or opening a new one there, takes nothing away.
#[test]
fn the_owner_claims_after_closing_the_position_and_after_opening_a_new_one() {
    for opens_again in [false, true] {
        let (mut world, user, _, bidder) = open_auction();
        let id = auction_id(liquidation_id(), user.id(), 0);
        let position = |world: &World| {
            let account = world.state.get_account_by_id(user.id());
            account.data.actor_state(world.stablecoin).to_vec()
        };
        close(&mut world, &user).expect("the emptied position closes");
        assert!(position(&world).is_empty());
        let keys = [&bidder.stable, &user.owner];
        let preview = preview_bid(&world, &offer(&user, &bidder, FUNDS));
        send_plan(&mut world, &preview, &keys).expect("the bid settles");
        if opens_again {
            open_position(&mut world, &user, 1_000).expect("it opens");
        }
        let before = position(&world);
        assert_eq!(before.is_empty(), !opens_again);

        let found = own_auctions(&shown(&world), None, user.id());
        assert_eq!(found["auctions"][0]["status"], "claimable");
        let had = holding_balance(&world, user.collateral_id());
        let left = claim(&shown(&world), liquidation_id(), id, user.collateral_id())
            .expect("the preview reads");
        assert_eq!(left["accepted"], true);
        send_plan(&mut world, &left, &keys).expect("the owner claims");
        assert_eq!(
            holding_balance(&world, user.collateral_id()) - had,
            amount(&left["collateral"])
        );
        // The new position is not touched, and the old auction is still shown.
        assert_eq!(position(&world), before);
        let found = own_auctions(&shown(&world), None, user.id());
        assert_eq!(found["auctions"][0]["status"], "finished");
    }
}

/// The liquidator picks the auction's number. One that nobody would try is in the blocks, and the
/// list only says that it is complete when they were all read.
#[test]
fn an_auction_with_an_odd_number_is_found_in_the_blocks() {
    let (mut world, user, _, bidder) = scene();
    tick(&mut world.state, T0 + SIX_DAYS);
    fresh_price(&mut world);
    let feed = price_actor(&world);
    liquidate_at(&mut world, liquidation_id(), feed, user.id(), 9_000).expect("it is liquidated");
    let id = auction_id(liquidation_id(), user.id(), 9_000);
    let named = [Actor::new(id, liquidation_id())];

    let blind = own_auctions(&shown(&world), None, user.id());
    assert_eq!(blind["coverage"], "not_scanned");
    assert_eq!(blind["auctions"], serde_json::json!([]));
    let cursor = scanned(&world, &[&named]);
    let chain = Shown::new(&world, &[&named]);
    let found = own_auctions(&chain, Some(&cursor), user.id());
    assert_eq!(found["coverage"], "complete");
    assert_eq!(found["auctions"][0]["nonce"], "9000");
    // One more block that wasn't read, and a node that hasn't the last one yet.
    let longer = Shown::new(&world, &[&named, &[]]);
    let found = own_auctions(&longer, Some(&cursor), user.id());
    assert_eq!(found["coverage"], "scanning");
    let ahead = scanned(&world, &[&named, &[]]);
    let found = own_auctions(&chain, Some(&ahead), user.id());
    assert_eq!(found["coverage"], "node_behind");
    // It can't be read: then it is not called complete.
    let broken = Broken(Shown::new(&world, &[&named]), vec![id]);
    let found = own_auctions(&broken, Some(&cursor), user.id());
    assert_eq!(found["coverage"], "accounts_unread");
    assert_eq!(found["unread"], 1);

    // It is over, and so many others are since that its state isn't kept any more.
    let keys = [&bidder.stable, &user.owner];
    let bid = Bid {
        auction: id,
        ..offer(&user, &bidder, FUNDS)
    };
    let preview = preview_bid(&world, &bid);
    send_plan(&mut world, &preview, &keys).expect("the bid settles");
    let left = claim(&shown(&world), liquidation_id(), id, user.collateral_id());
    send_plan(&mut world, &left.expect("the preview reads"), &keys).expect("the owner claims");
    let mut kept = overview(&world, &[&named])["cursor"].clone();
    assert_eq!(kept["finished"].as_object().map(|all| all.len()), Some(1));
    for finished in [kept["finished"].clone(), serde_json::json!({})] {
        kept["finished"] = finished;
        let cursor = serde_json::from_value(kept.clone()).expect("a cursor");
        let found = own_auctions(&Shown::new(&world, &[&named]), Some(&cursor), user.id());
        assert_eq!(found["coverage"], "complete");
        assert_eq!(found["auctions"][0]["status"], "finished");
    }
}

/// A node that is behind has not seen the loan yet. That is no reason to forget it.
#[test]
fn an_account_that_a_node_behind_has_not_seen_is_asked_for_again() {
    /// Has one block, from before this account had anything in it.
    struct Behind<'a>(Shown<'a>, AccountId);
    impl Chain for Behind<'_> {
        fn last_block(&self) -> LiquidationResult<u64> {
            Ok(1)
        }

        fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
            self.0.blocks(first, last)
        }

        fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
            let mut accounts = self.0.accounts(ids)?;
            for (id, account) in ids.iter().zip(&mut accounts) {
                if *id == self.1 {
                    *account = Account::default();
                }
            }
            Ok(accounts)
        }
    }
    let (world, user, lender, _) = scene();
    let blocks: [&[Actor]; 2] = [
        &[stablecoin(&world, user.id())],
        &[stablecoin(&world, lender.id())],
    ];
    let behind = Behind(Shown::new(&world, &blocks), lender.id());
    let view = read_overview(&behind, scanned(&world, &blocks)).expect("the overview reads");
    assert_eq!(view["behind"], true);
    assert_eq!(view["coverage"], "node_behind");
    assert_eq!(owners(&view), [user.id().to_string()]);
    let chain = Shown::new(&world, &blocks);
    let view = read_overview(&chain, cursor_of(&view)).expect("the overview reads");
    assert_eq!(view["behind"], false);
    assert_eq!(owners(&view).len(), 2);
}

/// The number of the last block comes from one node and the accounts from another that is behind
/// it. A loan that this one has not seen yet, or knows only without its debt, stays known.
#[test]
fn a_loan_is_not_forgotten_when_only_the_accounts_are_old() {
    struct TwoNodes<'a> {
        shown: Shown<'a>,
        head: Cell<u64>,
        old: RefCell<BTreeMap<AccountId, Account>>,
        asked: RefCell<Vec<AccountId>>,
    }
    impl Chain for TwoNodes<'_> {
        fn last_block(&self) -> LiquidationResult<u64> {
            Ok(self.head.get())
        }

        fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
            self.shown.blocks(first, last)
        }

        fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
            self.asked.borrow_mut().extend(ids);
            let mut accounts = self.shown.accounts(ids)?;
            for (id, account) in ids.iter().zip(&mut accounts) {
                if let Some(old) = self.old.borrow().get(id) {
                    *account = old.clone();
                }
            }
            Ok(accounts)
        }
    }
    let (mut world, user, lender, _) = scene();
    let now = world.state.get_account_by_id(user.id());
    let mut saved = position(&world, user.id()).expect("a loan");
    saved.normalized_debt_amount = 0;
    set_stablecoin_state(&mut world, user.id(), &StablecoinState::Position(saved));
    let without_debt = world.state.get_account_by_id(user.id());
    world.state = std::mem::take(&mut world.state).with_public_accounts([(user.id(), now)]);

    let nobody = AccountId::new([0x55; 32]);
    let named = [
        stablecoin(&world, user.id()),
        stablecoin(&world, lender.id()),
        stablecoin(&world, nobody),
        // Named by every transaction, and never a loan.
        stablecoin(&world, engine_id(&world)),
    ];
    let mut cursor = scanned(&world, &[&named]);
    let chain = TwoNodes {
        shown: Shown::new(&world, &[&named]),
        head: Cell::new(1),
        old: RefCell::new(BTreeMap::from([
            (user.id(), without_debt),
            (lender.id(), Account::default()),
        ])),
        asked: RefCell::default(),
    };
    // It is behind for as long as it may be.
    for head in [1, 2, SURE_AFTER] {
        chain.head.set(head);
        check(&chain, &mut cursor, || true).expect("it checks");
    }
    let view = read_overview(&chain, cursor.clone()).expect("the overview reads");
    assert!(owners(&view).is_empty());
    assert_ne!(view["unlistedDebt"], "0");
    // Nobody can say yet that there is nothing more, and the engine is no reason for that.
    assert_eq!(view["doubtful"], 3);
    chain.old.borrow_mut().clear();
    check(&chain, &mut cursor, || true).expect("it checks");
    let view = read_overview(&chain, cursor.clone()).expect("the overview reads");
    assert_eq!(
        owners(&view),
        [user.id(), lender.id()].map(|id| id.to_string())
    );

    // The one that has nothing is asked for once more, and then never.
    assert_eq!(view["doubtful"], 1);
    chain.head.set(1 + SURE_AFTER);
    check(&chain, &mut cursor, || true).expect("it checks");
    let view = read_overview(&chain, cursor.clone()).expect("the overview reads");
    assert_eq!(view["doubtful"], 0);
    chain.asked.borrow_mut().clear();
    for head in 12..20 {
        chain.head.set(head);
        check(&chain, &mut cursor, || true).expect("it checks");
        read_overview(&chain, cursor.clone()).expect("the overview reads");
    }
    assert!(!chain.asked.borrow().contains(&nobody));
}

/// Hundreds of auctions of others, newer and larger, don't take the place of one's own.
#[test]
fn ones_own_auction_is_listed_however_many_there_are() {
    let (mut world, user, lender, _) = open_auction();
    let own = auction_id(liquidation_id(), user.id(), 0);
    let mut named = vec![Actor::new(own, liquidation_id())];
    let mut other = auction(&world, liquidation_id(), user.id(), 0).expect("it is there");
    other.position = lender.id();
    other.opened_at += 1_000;
    other.debt_to_cover *= 2;
    for n in 0..250_u32 {
        let mut bytes = [0x66; 32];
        bytes[..4].copy_from_slice(&n.to_le_bytes());
        let actor = Actor::new(AccountId::new(bytes), liquidation_id());
        set_state(
            &mut world,
            actor,
            LiquidationState::Auction(other.clone()).encode(),
        );
        named.push(actor);
    }
    let chain = Shown::new(&world, &[&named]);
    let listed = |own_accounts: &[AccountId]| {
        let own_accounts = own_accounts.iter().copied().collect();
        let view =
            liquidation_ffi::read_overview(&chain, scanned(&world, &[&named]), &own_accounts)
                .expect("the overview reads");
        let auctions = view["auctions"].as_array().expect("auctions").clone();
        let there = auctions
            .iter()
            .any(|one| one["auctionId"] == own.to_string());
        (auctions.len(), view["auctionsLeftOut"].clone(), there)
    };
    assert_eq!(listed(&[]), (200, 51.into(), false));
    assert_eq!(listed(&[user.id()]), (201, 50.into(), true));
}

/// The same for a small and safe loan of one's own.
#[test]
fn ones_own_loan_is_listed_however_many_there_are() {
    let (mut world, user, ..) = scene();
    let mut own = position(&world, user.id()).expect("a loan");
    let other = own.clone();
    own.normalized_debt_amount /= 10;
    set_stablecoin_state(&mut world, user.id(), &StablecoinState::Position(own));
    let mut named = vec![stablecoin(&world, user.id())];
    for n in 0..250_u32 {
        let mut bytes = [0x66; 32];
        bytes[..4].copy_from_slice(&n.to_le_bytes());
        let actor = stablecoin(&world, AccountId::new(bytes));
        let state = StablecoinState::Position(other.clone()).encode();
        set_state(&mut world, actor, state);
        named.push(actor);
    }
    let chain = Shown::new(&world, &[&named]);
    let listed = |own_accounts: &[AccountId]| {
        let own_accounts = own_accounts.iter().copied().collect();
        let view =
            liquidation_ffi::read_overview(&chain, scanned(&world, &[&named]), &own_accounts)
                .expect("the overview reads");
        let there = owners(&view).contains(&user.id().to_string().as_str());
        (owners(&view).len(), view["loansLeftOut"].clone(), there)
    };
    assert_eq!(listed(&[]), (200, 51.into(), false));
    assert_eq!(listed(&[user.id()]), (201, 50.into(), true));
}

// ── Private accounts ─────────────────────────────────────────────────────────────

/// A message as its plan has it: bytes already.
struct Raw(Vec<u8>);

impl borsh::BorshSerialize for Raw {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        writer.write_all(&self.0)
    }
}

fn catalog(world: &World) -> Vec<(AccountId, &'static [u8])> {
    let clock: &'static [u8] = Box::leak(programs::clock().elf().to_vec().into_boxed_slice());
    vec![
        (world.stablecoin, stablecoin_methods::STABLECOIN_ELF),
        (world.token, token_methods::TOKEN_ELF),
        (liquidation_id(), liquidation_methods::LIQUIDATION_ELF),
        (clock_account_id(), clock),
    ]
}

/// The account as the wallet hands it to the module.
fn as_the_wallet_has_it(world: &World, account: &PrivateAccount) -> WalletAccount {
    let state = account.actor_state(world.token);
    WalletAccount {
        id: account.id().to_string(),
        actor_states: if state.is_empty() {
            Vec::new()
        } else {
            vec![PrivateState {
                program: hex(world.token.value()),
                data: hex(&state),
            }]
        },
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Proves and sends a preview's plan with one private account in it, which signs if the plan asks
/// it to and is only credited otherwise. The proof is made now, and lands at `settle_at`.
fn prove_plan(
    world: &mut World,
    preview: &Value,
    private: &PrivateAccount,
    keys: &[&TestSigner],
    settle_at: Option<u64>,
) -> Result<(), LeeError> {
    let plan = &preview["plan"];
    let id = |value: &Value| parse_id(value.as_str().expect("text")).expect("an id");
    let actors: Vec<Actor> = plan["accountIds"]
        .as_array()
        .expect("ids")
        .iter()
        .zip(plan["actorProgramIds"].as_array().expect("ids"))
        .map(|(account, program)| Actor::new(id(account), id(program)))
        .collect();
    let signs: Vec<bool> =
        serde_json::from_value(plan["signingRequirements"].clone()).expect("signers");
    let bytes: Vec<u8> = serde_json::from_value(plan["message"].clone()).expect("a message");
    let mut call = PrivateCall::to(actors[0], &Raw(bytes));
    let mut taken = BTreeSet::new();
    for (actor, signs) in actors.iter().zip(signs) {
        if actor.account_id == private.id() {
            if taken.insert(actor.account_id) {
                call = if signs {
                    call.authorized(private)
                } else {
                    call.witnessed(private).promote(private)
                };
            }
            continue;
        }
        call = call.public(*actor);
        if signs && taken.insert(actor.account_id) {
            let signer = keys
                .iter()
                .find(|key| account(key) == actor.account_id)
                .expect("a key for every signer");
            call = call.signer(signer);
        }
    }
    call.settle_at = settle_at;
    let programs = catalog(world);
    call.submit(&mut world.state, &programs)
}

/// What the private account holds after a transaction that changed its balance.
fn settles(world: &World, account: &mut PrivateAccount, definition_id: AccountId, balance: u128) {
    let state = TokenState::Holding(TokenHolding {
        definition_id,
        balance,
    })
    .encode();
    account.settle(&world.state, world.token, state);
}

/// A private account prepared by the module's plan.
fn prepared(world: &mut World, byte: u8, asset: Asset) -> PrivateAccount {
    let mut private = PrivateAccount::new(byte);
    let base = shown(world);
    let chain = WithPrivate::new(&base, vec![as_the_wallet_has_it(world, &private)]).expect("read");
    let preview = prepare(&chain, liquidation_id(), private.id(), asset).expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    prove_plan(world, &preview, &private, &[], None).expect("the holding is prepared");
    let definition = match asset {
        Asset::Collateral => world.collateral_definition,
        Asset::Stablecoins | Asset::ProtocolTokens | Asset::Native => definition_id(world),
    };
    settles(world, &mut private, definition, 0);

    let base = shown(world);
    let chain = WithPrivate::new(&base, vec![as_the_wallet_has_it(world, &private)]).expect("read");
    let again = prepare(&chain, liquidation_id(), private.id(), asset).expect("it reads");
    assert_eq!(codes(&again), ["holding_exists"]);
    private
}

fn preview_private_bid(world: &World, private: &PrivateAccount, offer: &Bid) -> Value {
    let base = shown(world);
    let chain = WithPrivate::new(&base, vec![as_the_wallet_has_it(world, private)]).expect("read");
    bid(&chain, liquidation_id(), offer).expect("the preview reads")
}

/// The whole way of a private bid with the module's plans: prepared, filled, and settled a minute
/// after its proof, for more than the preview said; then one that somebody else was before, one
/// that came too late, and what is left taken out again.
#[test]
fn a_private_bid_does_what_its_preview_says_or_nothing() {
    let (mut world, user, _, bidder) = open_auction();
    let stable = definition_id(&world);
    let mut private = prepared(&mut world, 100, Asset::Stablecoins);

    let move_preview = |world: &World, private: &PrivateAccount, from, to, amount| {
        let base = shown(world);
        let chain =
            WithPrivate::new(&base, vec![as_the_wallet_has_it(world, private)]).expect("read");
        move_tokens(
            &chain,
            liquidation_id(),
            from,
            to,
            Asset::Stablecoins,
            amount,
        )
        .expect("the preview reads")
    };
    let purse = account(&bidder.stable);
    let fill = move_preview(&world, &private, purse, private.id(), 40_000_000);
    assert_eq!(fill["accepted"], true, "{fill}");
    prove_plan(&mut world, &fill, &private, &[&bidder.stable], None).expect("it is filled");
    settles(&world, &mut private, stable, 40_000_000);
    assert_eq!(holding_balance(&world, purse), FUNDS - 40_000_000);
    let too_much = move_preview(&world, &private, private.id(), purse, 40_000_001);
    assert_eq!(codes(&too_much), ["insufficient_balance"]);

    // A minute between the proof and its settlement: the price fell, and nothing else changed.
    wait(&mut world, 5);
    let mut mine = offer(&user, &bidder, 30_000_000);
    mine.bidder = private.id();
    let preview = preview_private_bid(&world, &private, &mine);
    assert_eq!(preview["accepted"], true, "{preview}");
    let before = holding_balance(&world, mine.collateral_to);
    let lands = now(&world) + 60_000;
    prove_plan(&mut world, &preview, &private, &[], Some(lands)).expect("the bid settles");
    settles(&world, &mut private, stable, 10_000_000);
    let bought = holding_balance(&world, mine.collateral_to) - before;
    assert!(bought > amount(&preview["collateral"]), "{bought}");

    // Nothing left when it lands: refused whole, and the private account keeps its money.
    let mut rival = offer(&user, &bidder, 0);
    let left = auction(&world, liquidation_id(), user.id(), 0)
        .expect("it is there")
        .remaining_debt();
    mine.pay = 8_000_000;
    let shared = preview_private_bid(&world, &private, &mine);
    let snapshot = world.state.clone();
    rival.pay = left;
    let all = preview_bid(&world, &rival);
    send_plan(&mut world, &all, &[&bidder.stable]).expect("the rival ends it");
    let late = prove_plan(&mut world, &shared, &private, &[], None);
    assert_refused(&late, INVALID_INPUT, "this auction is over");
    world.state = snapshot;

    // Less left than it pays for: it gets that, and the change goes to the public account.
    rival.pay = left - 3_000_000;
    let first = preview_bid(&world, &rival);
    send_plan(&mut world, &first, &[&bidder.stable]).expect("the rival bids first");
    let change = holding_balance(&world, mine.change_to);
    prove_plan(&mut world, &shared, &private, &[], None).expect("it gets what is left");
    settles(&world, &mut private, stable, 2_000_000);
    assert_eq!(holding_balance(&world, mine.change_to) - change, 5_000_000);

    let out = move_preview(&world, &private, private.id(), purse, 2_000_000);
    assert_eq!(out["accepted"], true, "{out}");
    let before = holding_balance(&world, purse);
    prove_plan(&mut world, &out, &private, &[], None).expect("it is taken out");
    settles(&world, &mut private, stable, 0);
    assert_eq!(holding_balance(&world, purse) - before, 2_000_000);
}

/// The owner signs a claim in public. The collateral arrives in the private account in that same
/// transaction, exactly as much as the preview said.
#[test]
fn a_claim_arrives_in_a_private_account_at_once() {
    let (mut world, user, _, bidder) = open_auction();
    wait(&mut world, 10);
    let mut all = offer(&user, &bidder, 0);
    all.pay = auction(&world, liquidation_id(), user.id(), 0)
        .expect("it is there")
        .remaining_debt();
    let preview = preview_bid(&world, &all);
    send_plan(&mut world, &preview, &[&bidder.stable]).expect("the auction ends");

    let collateral = world.collateral_definition;
    let mut private = prepared(&mut world, 120, Asset::Collateral);
    let id = auction_id(liquidation_id(), user.id(), 0);
    let base = shown(&world);
    let chain =
        WithPrivate::new(&base, vec![as_the_wallet_has_it(&world, &private)]).expect("read");
    let preview = claim(&chain, liquidation_id(), id, private.id()).expect("the preview reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    prove_plan(&mut world, &preview, &private, &[&user.owner], None).expect("the owner claims");
    settles(
        &world,
        &mut private,
        collateral,
        amount(&preview["collateral"]),
    );
}
