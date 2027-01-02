//! The liquidation module's FFI against the real guests, for the ledger and the surplus and debt
//! auctions. As in `liquidation_ffi.rs`, each plan is submitted the way the wallet sends it, the
//! amounts of a preview are checked against the state afterwards, and its refusals against the same
//! transaction being refused.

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
#[expect(
    dead_code,
    reason = "the harness is shared with tests/system_auctions.rs; this target uses part of it"
)]
#[path = "stablecoin/system_harness.rs"]
mod system_harness;

use std::collections::BTreeSet;

use clock_core::clock_account_id;
use harness::*;
use integration_tests::{
    account, assert_refused,
    private::{PrivateAccount, PrivateCall},
    tick, TestSigner,
};
use lee::{error::LeeError, PublicExecutionContext};
use lee_core::{
    account::{Account, AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{
    auction::ONE, compute_surplus_auction_pda, LiquidationState, Message as LiquidationMessage,
    SurplusAuction,
};
use liquidation_ffi::{
    advance, bid, chain::Chain, close, ids::parse_id, liquidate as preview_liquidate, move_tokens,
    prepare, read_holdings, read_overview, read_system, settle as preview_settle, start, Asset,
    Bid, Cursor, LiquidationError, LiquidationResult, PrivateAccount as WalletAccount,
    PrivateState, SystemAuction, WithPrivate,
};
use liquidation_harness::*;
use program_revert::INVALID_INPUT;
use serde_json::Value;
use stablecoin_core::StablecoinState;
use system_harness::*;
use token_core::{TokenHolding, TokenState};

/// A price at which the collateral of a loan at the ratio is worth about 80 % of its debt.
const LOW_QUOTE: u128 = ORACLE_ONE / 10 * 18;

/// The accounts as the sequencer would show them.
struct Shown<'a>(&'a World);

impl Chain for Shown<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        Ok(1)
    }

    fn blocks(&self, _: u64, _: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        Ok(Vec::new())
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        Ok(ids
            .iter()
            .map(|id| self.0.state.get_account_by_id(*id))
            .collect())
    }
}

/// The same with one block, whose transaction declares these.
struct Named<'a>(&'a World, &'a [Actor]);

impl Chain for Named<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        Ok(1)
    }

    fn blocks(&self, _: u64, _: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        let actors = self.1.iter().map(|actor| (*actor, lee::Authority::None));
        let context = PublicExecutionContext::new(actors, []);
        let mut block = borsh::to_vec(&(1_u64, [0_u8; 32], [1_u8; 32], 0_u64)).expect("encodes");
        block.extend(borsh::to_vec(&context).expect("encodes"));
        Ok(vec![block])
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        Shown(self.0).accounts(ids)
    }
}

fn amount(value: &Value) -> u128 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .unwrap_or_else(|| panic!("{value} is not an amount"))
}

fn codes(refusals: &Value) -> Vec<&str> {
    refusals
        .as_array()
        .expect("refusals")
        .iter()
        .map(|refusal| refusal["code"].as_str().expect("a code"))
        .collect()
}

/// The module's ledger view, checked against the ledger.
fn system(world: &World) -> Value {
    let view = read_system(&Shown(world), liquidation_id()).expect("it reads")["system"].take();
    let ledger = ledger_of(world);
    assert_eq!(view["available"], true);
    assert_eq!(amount(&view["badDebt"]), ledger.bad_debt);
    assert_eq!(amount(&view["debtOnAuction"]), ledger.debt_on_auction);
    assert_eq!(amount(&view["surplusOnAuction"]), ledger.surplus_on_auction);
    assert_eq!(
        amount(&view["surplusMinted"]),
        holding_balance(world, surplus_id(world))
    );
    view
}

/// What a plan declares, and which of it signs.
fn actors(plan: &Value) -> Vec<(Actor, bool)> {
    let ids = |key: &str| -> Vec<AccountId> {
        plan[key]
            .as_array()
            .expect("ids")
            .iter()
            .map(|id| parse_id(id.as_str().expect("text")).expect("an id"))
            .collect()
    };
    let signs: Vec<bool> =
        serde_json::from_value(plan["signingRequirements"].clone()).expect("signers");
    assert_eq!(plan["rootMention"], 0);
    let actors: Vec<Actor> = ids("accountIds")
        .into_iter()
        .zip(ids("actorProgramIds"))
        .map(|(id, program)| Actor::new(id, program))
        .collect();
    assert_eq!(signs.len(), actors.len());
    actors.into_iter().zip(signs).collect()
}

/// Submits a preview's plan, accepted or not, signing where it asks for it.
fn send_plan(
    world: &mut World,
    preview: &Value,
    keys: &[&TestSigner],
) -> Result<Vec<TransactionEvent>, LeeError> {
    send_without(world, preview, keys, None)
}

/// The same with one actor less than the plan declares.
fn send_without(
    world: &mut World,
    preview: &Value,
    keys: &[&TestSigner],
    left_out: Option<Actor>,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let plan = &preview["plan"];
    let declared = actors(plan);
    let mut signers: Vec<&TestSigner> = Vec::new();
    for (actor, _) in declared.iter().filter(|(_, signs)| *signs) {
        if signers.iter().all(|key| account(key) != actor.account_id) {
            signers.push(
                keys.iter()
                    .find(|key| account(key) == actor.account_id)
                    .expect("a key for every signer"),
            );
        }
    }
    let bytes: Vec<u8> = serde_json::from_value(plan["message"].clone()).expect("a message");
    let message: LiquidationMessage = borsh::from_slice(&bytes).expect("it decodes");
    let past_root: Vec<Actor> = declared[1..]
        .iter()
        .map(|(actor, _)| *actor)
        .filter(|actor| Some(*actor) != left_out)
        .collect();
    if left_out.is_some() {
        assert_eq!(past_root.len() + 2, declared.len());
    }
    send(world, declared[0].0, &past_root, &signers, &message)
}

fn declares_ledger(preview: &Value) -> bool {
    actors(&preview["plan"])
        .iter()
        .any(|(actor, _)| *actor == ledger(liquidation_id()))
}

fn set_state(world: &mut World, actor: Actor, state: Vec<u8>) {
    let changed = world
        .state
        .get_account_by_id(actor.account_id)
        .with_actor_state(actor.program_account_id, state.into());
    world.state =
        std::mem::take(&mut world.state).with_public_accounts([(actor.account_id, changed)]);
}

fn surplus_auction(world: &World, id: u64) -> SurplusAuction {
    let id = compute_surplus_auction_pda(liquidation_id(), id);
    match liquidation_state(world, id) {
        Some(LiquidationState::SurplusAuction(auction)) => auction,
        other => panic!("expected a surplus auction, got {other:?}"),
    }
}

// ── The worlds ───────────────────────────────────────────────────────────────────

/// A loan six days past its limit, and two traders with every token but the protocol's.
fn indebted_world() -> (World, User, [Trader; 2]) {
    let (world, user, _, traders) = indebted_world_and_lender();
    (world, user, traders)
}

/// The same with the other borrower, whose stablecoins the traders have.
fn indebted_world_and_lender() -> (World, User, User, [Trader; 2]) {
    let mut world = system_world();
    let user = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("the position opens");
    generate(&mut world, &user, DEBT).expect("the debt is generated");
    let lender = lender(&mut world);
    let traders = traders(&mut world, &lender);
    tick(&mut world.state, T0 + SIX_DAYS);
    (world, user, lender, traders)
}

/// The loan's auction, at a price at which it can't cover the debt.
fn open_auction(world: &mut World, user: &User) -> AccountId {
    let price = quote(world, LOW_QUOTE);
    set_quote(world, price);
    let preview =
        preview_liquidate(&Shown(world), liquidation_id(), user.id(), keeper_id()).expect("reads");
    send_plan(world, &preview, &[]).expect("the loan is liquidated");
    auction_id(liquidation_id(), user.id(), 0)
}

fn world_with_bad_debt() -> (World, [Trader; 2]) {
    let (mut world, user, traders) = indebted_world();
    let lot = open_auction(&mut world, &user);
    let offer = collateral_offer(lot, &traders[0], FUNDS);
    buy(&mut world, &offer, &traders[0].stable).expect("all the collateral is sold");
    (world, traders)
}

fn collateral_offer(lot: AccountId, trader: &Trader, pay: u128) -> Bid {
    Bid {
        auction: lot,
        bidder: trader.stable_id(),
        pay,
        minimum_collateral: None,
        collateral_to: trader.collateral_id(),
        change_to: trader.stable_id(),
        rival_pay: None,
    }
}

fn debt_offer(number: u64, trader: &Trader, pay: u128) -> Bid {
    Bid {
        collateral_to: trader.protocol_id(),
        ..collateral_offer(debt_auction_id(number), trader, pay)
    }
}

fn surplus_offer(number: u64, trader: &Trader, pay: u128) -> Bid {
    Bid {
        bidder: trader.protocol_id(),
        collateral_to: trader.stable_id(),
        change_to: trader.protocol_id(),
        ..collateral_offer(
            compute_surplus_auction_pda(liquidation_id(), number),
            trader,
            pay,
        )
    }
}

fn preview_bid(world: &World, offer: &Bid) -> Value {
    bid(&Shown(world), liquidation_id(), offer).expect("the preview reads")
}

/// Sends the bid's plan and checks that it paid and got what its preview says.
fn buy(
    world: &mut World,
    offer: &Bid,
    signer: &TestSigner,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let preview = preview_bid(world, offer);
    let held = |world: &World| {
        [offer.bidder, offer.collateral_to].map(|account| holding_balance(world, account))
    };
    let before = held(world);
    let events = send_plan(world, &preview, &[signer])?;
    assert_eq!(preview["accepted"], true, "{preview}");
    let after = held(world);
    let paid = amount(&preview["paid"]);
    assert_eq!(before[0] - after[0], paid);
    assert_eq!(after[1] - before[1], amount(&preview["collateral"]));
    assert_eq!(paid + amount(&preview["change"]), offer.pay);
    Ok(events)
}

/// The preview says `code`, and the chain refuses the same transaction.
#[track_caller]
fn assert_bid_refused(world: &mut World, offer: &Bid, signer: &TestSigner, code: &str) {
    let preview = preview_bid(world, offer);
    assert!(
        codes(&preview["refusals"]).contains(&code),
        "{code}: {preview}"
    );
    let state = world.state.clone();
    assert!(
        send_plan(world, &preview, &[signer]).is_err(),
        "the chain takes it: {preview}"
    );
    world.state = state;
}

#[track_caller]
fn assert_step_refused(preview: LiquidationResult, world: &mut World, code: &str) {
    let preview = preview.expect("the preview reads");
    assert_eq!(codes(&preview["refusals"]), [code]);
    assert_eq!(preview["accepted"], false);
    assert_refused(&send_plan(world, &preview, &[]), INVALID_INPUT, code);
}

fn start_of(world: &World, kind: SystemAuction) -> LiquidationResult {
    start(&Shown(world), liquidation_id(), kind)
}

fn close_of(world: &World, id: AccountId) -> LiquidationResult {
    close(&Shown(world), liquidation_id(), id)
}

fn settle_of(world: &World) -> LiquidationResult {
    preview_settle(&Shown(world), liquidation_id())
}

// ── What reaches the ledger ──────────────────────────────────────────────────────

/// Whether a bid ends an auction short is only known when it settles, so every plan declares the
/// ledger. The same bid without it fails as a whole.
#[test]
fn a_bid_that_ends_short_reaches_the_ledger() {
    let (mut world, user, [alice, bob]) = indebted_world();
    let lot = open_auction(&mut world, &user);
    let part = collateral_offer(lot, &bob, 1_000_000);
    assert!(declares_ledger(&preview_bid(&world, &part)));
    buy(&mut world, &part, &bob.stable).expect("a part is sold");

    let all = preview_bid(&world, &collateral_offer(lot, &alice, FUNDS));
    let state = world.state.clone();
    let result = send_without(
        &mut world,
        &all,
        &[&alice.stable],
        Some(ledger(liquidation_id())),
    );
    println!("without the ledger: {result:?}");
    assert!(result.is_err());
    for actor in [
        Actor::new(lot, liquidation_id()),
        token(&world, lot),
        token(&world, alice.stable_id()),
    ] {
        assert_eq!(
            world.state.get_account_by_id(actor.account_id),
            state.get_account_by_id(actor.account_id)
        );
    }
    // A bid that doesn't end it gets by without.
    let small = preview_bid(&world, &collateral_offer(lot, &alice, 1_000_000));
    send_without(
        &mut world,
        &small,
        &[&alice.stable],
        Some(ledger(liquidation_id())),
    )
    .expect("an open auction reports nothing");
    world.state = state;

    send_plan(&mut world, &all, &[&alice.stable]).expect("the rest is sold");
    let ended = auction(&world, liquidation_id(), user.id(), 0).expect("it is there");
    assert!(ended.shortfall > 0);
    assert_eq!(amount(&system(&world)["badDebt"]), ended.shortfall);
}

#[test]
fn a_liquidation_with_nothing_to_sell_reaches_the_ledger() {
    let (mut world, user, _) = indebted_world();
    let price = quote(&world, LOW_QUOTE);
    set_quote(&mut world, price);
    let mut empty = position(&world, user.id()).expect("it is there");
    empty.collateral_amount = 0;
    let actor = stablecoin(&world, user.id());
    set_state(&mut world, actor, StablecoinState::Position(empty).encode());
    let preview =
        preview_liquidate(&Shown(&world), liquidation_id(), user.id(), keeper_id()).expect("reads");
    let state = world.state.clone();
    let result = send_without(&mut world, &preview, &[], Some(ledger(liquidation_id())));
    println!("without the ledger: {result:?}");
    assert!(result.is_err());
    world.state = state;
    send_plan(&mut world, &preview, &[]).expect("it is liquidated");
    assert!(ledger_of(&world).bad_debt >= DEBT);
}

// ── Settle and the debt auction ──────────────────────────────────────────────────

#[test]
fn surplus_is_burned_against_bad_debt_as_the_preview_says() {
    let (mut world, user, [alice, _]) = indebted_world();
    assert_step_refused(settle_of(&world), &mut world, "no_bad_debt");
    let lot = open_auction(&mut world, &user);
    buy(
        &mut world,
        &collateral_offer(lot, &alice, FUNDS),
        &alice.stable,
    )
    .expect("all the collateral is sold");

    for seconds in [0, 3_600, 7 * 24 * 3_600] {
        // Fees that nobody has minted yet count: the program has them minted first.
        wait(&mut world, seconds);
        let before = ledger_of(&world).bad_debt;
        let view = system(&world);
        assert!(codes(&view["settleRefusals"]).is_empty());
        let preview = settle_of(&world).expect("it reads");
        assert_eq!(preview["accepted"], true, "{preview}");
        let settled = amount(&preview["settled"]);
        assert!(settled > 0 && settled == amount(&view["surplus"]).min(before));
        assert!(actors(&preview["plan"]).iter().all(|(_, signs)| !signs));
        let supply = total_supply(&world, definition_id(&world));
        let minted = amount(&preview["surplus"]) - amount(&view["surplusMinted"]);
        assert_eq!(minted > 0, seconds > 0);
        send_plan(&mut world, &preview, &[]).expect("it settles");
        assert_eq!(ledger_of(&world).bad_debt, before - settled);
        assert_eq!(amount(&preview["badDebtAfter"]), before - settled);
        assert_eq!(
            holding_balance(&world, surplus_id(&world)),
            amount(&preview["surplusAfter"])
        );
        assert_eq!(
            total_supply(&world, definition_id(&world)),
            supply + minted - settled
        );
        assert_step_refused(settle_of(&world), &mut world, "no_surplus");
    }
}

#[test]
fn a_debt_auction_goes_as_its_previews_say() {
    let (mut world, [alice, bob]) = world_with_bad_debt();
    wait(&mut world, 3_600);
    let before = ledger_of(&world);
    let preview = start_of(&world, SystemAuction::Debt).expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    assert_eq!(codes(&preview["laterRefusals"]), [""; 0]);
    assert_eq!(preview["auctionId"], debt_auction_id(0).to_string());
    assert_eq!(amount(&preview["price"]), DEBT_PRICE);
    assert_eq!(amount(&preview["protocolTokensAtMost"]), 4 * DEBT_LOT);
    send_plan(&mut world, &preview, &[]).expect("it starts");
    let after = ledger_of(&world);
    assert_eq!(after.bad_debt, amount(&preview["badDebtAfter"]));
    assert_eq!(
        before.bad_debt - after.bad_debt,
        DEBT_LOT + amount(&preview["settled"])
    );
    assert_step_refused(
        start_of(&world, SystemAuction::Debt),
        &mut world,
        "auction_open",
    );
    // Starting it took the surplus too, and the preview names every reason.
    let surplus = start_of(&world, SystemAuction::Surplus).expect("it reads");
    assert_eq!(
        codes(&surplus["refusals"]),
        ["bad_debt_first", "surplus_too_small"]
    );
    let refused = send_plan(&mut world, &surplus, &[]);
    assert_refused(&refused, INVALID_INPUT, "bad_debt_first");

    let id = debt_auction_id(0);
    assert_bid_refused(
        &mut world,
        &debt_offer(0, &bob, 0),
        &bob.stable,
        "nothing_offered",
    );
    // 0.25 tokens a unit: three are worth less than one.
    assert_bid_refused(
        &mut world,
        &debt_offer(0, &bob, 3),
        &bob.stable,
        "buys_nothing",
    );
    assert_bid_refused(
        &mut world,
        &debt_offer(0, &bob, FUNDS + 1),
        &bob.stable,
        "insufficient_balance",
    );
    let mut wrong = debt_offer(0, &bob, 1_000);
    wrong.collateral_to = bob.collateral_id();
    assert_bid_refused(
        &mut world,
        &wrong,
        &bob.stable,
        "invalid_collateral_holding",
    );
    wrong.collateral_to = id;
    assert_bid_refused(
        &mut world,
        &wrong,
        &bob.stable,
        "invalid_collateral_holding",
    );
    let mut wrong = debt_offer(0, &bob, 1_000);
    wrong.collateral_to = bob.stable_id();
    assert_bid_refused(
        &mut world,
        &wrong,
        &bob.stable,
        "invalid_collateral_holding",
    );
    // Also where no change is due.
    let mut wrong = debt_offer(0, &bob, 1_000);
    wrong.change_to = wrong.collateral_to;
    assert_bid_refused(&mut world, &wrong, &bob.stable, "invalid_change_holding");
    let mut wrong = debt_offer(0, &bob, DEBT_LOT + 1);
    wrong.change_to = bob.collateral_id();
    assert_bid_refused(&mut world, &wrong, &bob.stable, "invalid_change_holding");
    // Nothing comes back from this one now, but something does if somebody else is first. The chain
    // takes it, the module doesn't offer it.
    wrong.pay = 1_000;
    assert_eq!(
        codes(&preview_bid(&world, &wrong)["refusals"]),
        ["invalid_change_holding"]
    );

    // Rounding, and both sides of a step.
    for (seconds, pay) in [(0, 4), (0, 7), (9, 1_001), (1, 1_001), (33, 999_999)] {
        wait(&mut world, seconds);
        let mut offer = debt_offer(0, &bob, pay);
        let gets = amount(&preview_bid(&world, &offer)["collateral"]);
        offer.minimum_collateral = Some(gets + 1);
        assert_bid_refused(&mut world, &offer, &bob.stable, "below_minimum");
        offer.minimum_collateral = Some(gets);
        buy(&mut world, &offer, &bob.stable).expect("exactly the minimum is enough");
    }
    let shown = &system(&world)["debtAuction"];
    let auction = debt_auction(&world, 0);
    assert_eq!(shown["status"], "open");
    assert_eq!(amount(&shown["left"]), auction.remaining());
    assert_eq!(amount(&shown["protocolTokensMinted"]), auction.minted);

    // Somebody else first, and then more than is left.
    let mut second = debt_offer(0, &alice, DEBT_LOT);
    second.rival_pay = Some(auction.remaining() - 5);
    // Five units buy one and a bit, and the one is a worse rate than the suggested minimum. The
    // preview says so, and nothing but the fee would be lost.
    let asked = preview_bid(&world, &second);
    assert_eq!(asked["accepted"], true, "{asked}");
    assert_eq!(codes(&asked["afterRival"]["refusals"]), ["below_minimum"]);
    assert_eq!(asked["afterRival"]["paid"], "0");
    // Without any minimum the payment could buy nothing.
    second.minimum_collateral = Some(0);
    let careless = preview_bid(&world, &second);
    assert_eq!(codes(&careless["refusals"]), ["minimum_zero"], "{careless}");
    second.minimum_collateral = Some(1);
    let waiting = preview_bid(&world, &second);
    let promised = waiting["afterRival"].clone();
    assert_eq!(amount(&promised["paid"]), 5);
    buy(
        &mut world,
        &debt_offer(0, &bob, auction.remaining() - 5),
        &bob.stable,
    )
    .expect("the rival bids first");
    let purse = holding_balance(&world, alice.stable_id());
    send_plan(&mut world, &asked, &[&alice.stable]).expect_err("less than its minimum");
    assert_eq!(holding_balance(&world, alice.stable_id()), purse);
    let had = holding_balance(&world, alice.protocol_id());
    send_plan(&mut world, &waiting, &[&alice.stable]).expect("the last units");
    assert_eq!(
        holding_balance(&world, alice.protocol_id()) - had,
        amount(&promised["collateral"])
    );
    assert_eq!(system(&world)["debtAuction"]["status"], "covered");
    assert_bid_refused(
        &mut world,
        &debt_offer(0, &bob, 1_000),
        &bob.stable,
        "auction_over",
    );
    assert_step_refused(close_of(&world, id), &mut world, "auction_over");
}

#[test]
fn an_auction_is_closable_from_the_moment_the_module_says() {
    let (mut world, [alice, _]) = world_with_bad_debt();
    let preview = start_of(&world, SystemAuction::Debt).expect("it reads");
    send_plan(&mut world, &preview, &[]).expect("it starts");
    let id = debt_auction_id(0);
    buy(&mut world, &debt_offer(0, &alice, 1_000), &alice.stable).expect("a little is sold");
    let shown = system(&world)["debtAuction"].take();
    let from = u64::try_from(amount(&shown["closableFrom"])).expect("a time");
    tick(&mut world.state, from - 1);
    assert_eq!(system(&world)["debtAuction"]["nextPrice"], Value::Null);
    assert_step_refused(close_of(&world, id), &mut world, "auction_has_time");
    tick(&mut world.state, from);
    assert_eq!(system(&world)["debtAuction"]["closable"], true);
    let bad_debt = ledger_of(&world).bad_debt;
    let preview = close_of(&world, id).expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    assert_eq!(amount(&preview["returned"]), DEBT_LOT - 1_000);
    send_plan(&mut world, &preview, &[]).expect("anybody closes it");
    assert_eq!(ledger_of(&world).bad_debt, bad_debt + DEBT_LOT - 1_000);
    assert_eq!(system(&world)["debtAuction"]["status"], "closed");
    assert_step_refused(close_of(&world, id), &mut world, "auction_over");
}

/// Two lots of bad debt, no more: after the first there is less than one.
#[test]
fn too_little_bad_debt_starts_no_auction() {
    let (mut world, _) = world_with_bad_debt();
    let preview = settle_of(&world).expect("it reads");
    send_plan(&mut world, &preview, &[]).expect("it settles");
    let mut books = ledger_of(&world);
    books.bad_debt = DEBT_LOT;
    set_state(
        &mut world,
        ledger(liquidation_id()),
        LiquidationState::Ledger(books).encode(),
    );
    let exact = start_of(&world, SystemAuction::Debt).expect("it reads");
    assert_eq!(exact["accepted"], true, "{exact}");
    assert_eq!(codes(&exact["laterRefusals"]), ["bad_debt_too_small"]);
    // Fees accrued meanwhile and were burned against it.
    wait(&mut world, 3_600);
    assert_step_refused(
        start_of(&world, SystemAuction::Debt),
        &mut world,
        "bad_debt_too_small",
    );
}

// ── The surplus auction ──────────────────────────────────────────────────────────

/// A world whose fees are enough for a surplus auction, and a trader with protocol tokens.
fn world_with_a_surplus() -> (World, [Trader; 2]) {
    let (mut world, _, traders) = indebted_world();
    transfer(
        &mut world,
        &treasury(),
        traders[0].protocol_id(),
        PROTOCOL_SUPPLY / 2,
    )
    .expect("the treasury sends protocol tokens");
    (world, traders)
}

fn start_surplus(world: &mut World) {
    let preview = start_of(world, SystemAuction::Surplus).expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    send_plan(world, &preview, &[]).expect("it starts");
}

#[test]
fn a_surplus_auction_goes_as_its_previews_say() {
    let (mut world, [alice, _]) = world_with_a_surplus();
    let mut small = ledger_of(&world);
    let surplus = amount(&system(&world)["surplus"]);
    assert!(surplus > SURPLUS_THRESHOLD + SURPLUS_LOT, "{surplus}");
    // The same one unit short.
    if let Some(terms) = &mut small.terms.auctions {
        terms.surplus_threshold = surplus - SURPLUS_LOT + 1;
    }
    let state = world.state.clone();
    set_state(
        &mut world,
        ledger(liquidation_id()),
        LiquidationState::Ledger(small).encode(),
    );
    assert_step_refused(
        start_of(&world, SystemAuction::Surplus),
        &mut world,
        "surplus_too_small",
    );
    world.state = state;

    start_surplus(&mut world);
    assert_eq!(
        holding_balance(&world, surplus_id(&world)),
        surplus - SURPLUS_LOT
    );
    assert_step_refused(
        start_of(&world, SystemAuction::Surplus),
        &mut world,
        "auction_open",
    );
    let id = compute_surplus_auction_pda(liquidation_id(), 0);
    let key = &alice.protocol;
    assert_bid_refused(
        &mut world,
        &surplus_offer(0, &alice, 0),
        key,
        "nothing_offered",
    );
    assert_bid_refused(
        &mut world,
        &surplus_offer(0, &alice, 7),
        key,
        "buys_nothing",
    );
    assert_bid_refused(
        &mut world,
        &surplus_offer(0, &alice, PROTOCOL_SUPPLY),
        key,
        "insufficient_balance",
    );
    let mut wrong = surplus_offer(0, &alice, 1_000);
    wrong.collateral_to = id;
    assert_bid_refused(&mut world, &wrong, key, "invalid_collateral_holding");
    wrong.collateral_to = alice.collateral_id();
    assert_bid_refused(&mut world, &wrong, key, "invalid_collateral_holding");

    let supply = total_supply(&world, protocol_token());
    for (seconds, pay) in [(0, 8), (0, 15), (9, 1_001), (1, 1_001), (33, 99_999)] {
        wait(&mut world, seconds);
        let mut offer = surplus_offer(0, &alice, pay);
        let gets = amount(&preview_bid(&world, &offer)["collateral"]);
        offer.minimum_collateral = Some(gets + 1);
        assert_bid_refused(&mut world, &offer, key, "below_minimum");
        offer.minimum_collateral = Some(gets);
        buy(&mut world, &offer, key).expect("exactly the minimum is enough");
    }
    let auction = surplus_auction(&world, 0);
    assert_eq!(
        supply - total_supply(&world, protocol_token()),
        auction.raised
    );
    let shown = system(&world)["surplusAuction"].take();
    assert_eq!(amount(&shown["left"]), auction.remaining());
    assert_eq!(amount(&shown["protocolTokensBurned"]), auction.raised);

    // All but the last unit, and then far more than that one costs.
    let price = amount(&shown["price"]);
    let most = (auction.remaining() - 1) * price;
    buy(
        &mut world,
        &surplus_offer(0, &alice, most.div_ceil(ONE)),
        key,
    )
    .expect("all but one");
    assert_eq!(surplus_auction(&world, 0).remaining(), 1);
    buy(&mut world, &surplus_offer(0, &alice, 1_000_000), key).expect("the last unit");
    assert_eq!(system(&world)["surplusAuction"]["status"], "sold");
    assert_eq!(ledger_of(&world).surplus_on_auction, 0);
    assert_bid_refused(
        &mut world,
        &surplus_offer(0, &alice, 1_000),
        key,
        "auction_over",
    );
    assert_step_refused(close_of(&world, id), &mut world, "auction_over");
}

/// The ledger and its auctions are this program's accounts too, and the blocks name them. They
/// are neither loans nor auctions of collateral, and no gap in the list of those.
#[test]
fn the_list_of_loans_stays_complete_with_a_system_auction() {
    let (mut world, user, lender, _) = indebted_world_and_lender();
    start_surplus(&mut world);
    let program = liquidation_id();
    let named = [
        stablecoin(&world, user.id()),
        stablecoin(&world, lender.id()),
        ledger(program),
        Actor::new(compute_surplus_auction_pda(program, 0), program),
    ];
    let chain = Named(&world, &named);
    let mut cursor = Cursor::new(program, world.stablecoin, 1);
    advance(&chain, &mut cursor, || true).expect("the scan runs");
    let view = read_overview(&chain, cursor, &BTreeSet::new()).expect("it reads");
    assert_eq!(view["coverage"], "complete", "{view}");
    assert_eq!(view["unread"], 0);
    assert_eq!(view["loans"].as_array().map(Vec::len), Some(2));
    assert_eq!(view["auctions"].as_array().map(Vec::len), Some(0));
}

#[test]
fn what_nobody_buys_goes_back_to_the_surplus() {
    let (mut world, [alice, _]) = world_with_a_surplus();
    start_surplus(&mut world);
    let id = compute_surplus_auction_pda(liquidation_id(), 0);
    let from = amount(&system(&world)["surplusAuction"]["closableFrom"]);
    let from = u64::try_from(from).expect("a time");
    tick(&mut world.state, from - 1);
    assert_step_refused(close_of(&world, id), &mut world, "auction_has_time");
    buy(
        &mut world,
        &surplus_offer(0, &alice, 1_000),
        &alice.protocol,
    )
    .expect("it still sells");
    tick(&mut world.state, from);
    let surplus = holding_balance(&world, surplus_id(&world));
    let preview = close_of(&world, id).expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    send_plan(&mut world, &preview, &[]).expect("anybody closes it");
    assert_eq!(
        holding_balance(&world, surplus_id(&world)) - surplus,
        amount(&preview["returned"])
    );
    assert_eq!(system(&world)["surplusAuction"]["status"], "closed");
    start_surplus(&mut world);
    assert_eq!(system(&world)["surplusAuction"]["number"], "1");
}

// ── Deployments without these auctions ───────────────────────────────────────────

/// As in a deployment of the first version, which has no ledger and never gets one.
#[test]
fn a_deployment_without_a_ledger_stays_readable() {
    let (mut world, user, [alice, _]) = indebted_world();
    let lot = open_auction(&mut world, &user);
    let offer = collateral_offer(lot, &alice, 1_000);
    let with_ledger = preview_bid(&world, &offer);
    set_state(&mut world, ledger(liquidation_id()), Vec::new());
    let view = read_system(&Shown(&world), liquidation_id()).expect("it reads");
    assert_eq!(view["system"]["available"], false);
    assert_eq!(view["system"]["reason"], "no_ledger");
    let none = Err(LiquidationError("no_system_auctions"));
    assert_eq!(settle_of(&world), none);
    assert_eq!(start_of(&world, SystemAuction::Surplus), none);
    assert_eq!(start_of(&world, SystemAuction::Debt), none);
    assert_eq!(close_of(&world, lot), none);

    let old = preview_bid(&world, &offer);
    assert!(!declares_ledger(&old));
    assert_eq!(
        actors(&old["plan"]).len() + 1,
        actors(&with_ledger["plan"]).len()
    );
    buy(&mut world, &offer, &alice.stable).expect("bids go on as before");
    let held = read_holdings(&Shown(&world), liquidation_id(), &[alice.protocol_id()])
        .expect("holdings read");
    assert_eq!(held["protocolTokens"], Value::Null);
    assert_eq!(held["others"].as_array().map(Vec::len), Some(1));

    // One that is there and can't be read is not a missing one.
    set_state(&mut world, ledger(liquidation_id()), vec![255]);
    assert_eq!(
        bid(&Shown(&world), liquidation_id(), &offer),
        Err(LiquidationError("invalid_ledger_data"))
    );
}

#[test]
fn a_deployment_without_a_protocol_token_only_settles() {
    let (mut world, _) = world_with_bad_debt();
    let mut books = ledger_of(&world);
    books.terms.auctions = None;
    set_state(
        &mut world,
        ledger(liquidation_id()),
        LiquidationState::Ledger(books).encode(),
    );
    let view = system(&world);
    assert_eq!(view["auctionsAvailable"], false);
    assert_eq!(view["reason"], "no_protocol_token");
    assert_eq!(codes(&view["startDebtRefusals"]), ["no_protocol_token"]);
    for kind in [SystemAuction::Surplus, SystemAuction::Debt] {
        assert_eq!(
            start_of(&world, kind),
            Err(LiquidationError("no_protocol_token"))
        );
    }
    let preview = settle_of(&world).expect("it reads");
    send_plan(&mut world, &preview, &[]).expect("it settles");
}

/// A collateral auction isn't closed, and nobody owns the rest of the others.
#[test]
fn each_auction_ends_its_own_way() {
    let (mut world, user, _) = indebted_world();
    let lot = open_auction(&mut world, &user);
    assert_eq!(
        close_of(&world, lot),
        Err(LiquidationError("collateral_auction_not_closable"))
    );
    let (mut world, [alice, _]) = world_with_bad_debt();
    let preview = start_of(&world, SystemAuction::Debt).expect("it reads");
    send_plan(&mut world, &preview, &[]).expect("it starts");
    assert_eq!(
        liquidation_ffi::claim(
            &Shown(&world),
            liquidation_id(),
            debt_auction_id(0),
            alice.collateral_id()
        ),
        Err(LiquidationError("nothing_to_claim_here"))
    );
    assert_eq!(
        close_of(&world, alice.stable_id()),
        Err(LiquidationError("auction_not_found"))
    );
}

// ── Private bidders ──────────────────────────────────────────────────────────────

struct Raw(Vec<u8>);

impl borsh::BorshSerialize for Raw {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        writer.write_all(&self.0)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn with_private<'a>(
    world: &World,
    base: &'a dyn Chain,
    account: &PrivateAccount,
) -> WithPrivate<'a> {
    let state = account.actor_state(world.token);
    let states = (!state.is_empty()).then(|| PrivateState {
        program: hex(world.token.value()),
        data: hex(&state),
    });
    let wallet = WalletAccount {
        id: account.id().to_string(),
        actor_states: states.into_iter().collect(),
    };
    WithPrivate::new(base, vec![wallet]).expect("the wallet's account reads")
}

/// Proves and sends a preview's plan with one private account in it.
fn prove_plan(
    world: &mut World,
    preview: &Value,
    private: &PrivateAccount,
    signer: Option<&TestSigner>,
    settle_at: Option<u64>,
) -> Result<(), LeeError> {
    let declared = actors(&preview["plan"]);
    let bytes = serde_json::from_value(preview["plan"]["message"].clone()).expect("a message");
    let mut call = PrivateCall::to(declared[0].0, &Raw(bytes));
    let mut authorized = false;
    for (actor, signs) in declared {
        if actor.account_id != private.id() {
            call = call.public(actor);
            continue;
        }
        if !authorized {
            call = if signs {
                call.authorized(private)
            } else {
                call.witnessed(private).promote(private)
            };
        }
        authorized = true;
    }
    if let Some(signer) = signer {
        call = call.signer(signer);
    }
    call.settle_at = settle_at;
    let clock: &'static [u8] = Box::leak(programs::clock().elf().to_vec().into_boxed_slice());
    let programs = [
        (world.token, token_methods::TOKEN_ELF),
        (liquidation_id(), liquidation_methods::LIQUIDATION_ELF),
        (clock_account_id(), clock),
    ];
    call.submit(&mut world.state, &programs)
}

fn settles(world: &World, account: &mut PrivateAccount, definition_id: AccountId, balance: u128) {
    let state = TokenState::Holding(TokenHolding {
        definition_id,
        balance,
    });
    account.settle(&world.state, world.token, state.encode());
}

/// A private account prepared and filled by the module's plans.
fn private_purse(
    world: &mut World,
    byte: u8,
    asset: Asset,
    from: &TestSigner,
    balance: u128,
) -> PrivateAccount {
    let mut private = PrivateAccount::new(byte);
    let definition = match asset {
        Asset::ProtocolTokens => protocol_token(),
        Asset::Stablecoins | Asset::Collateral | Asset::Native => definition_id(world),
    };
    let program = liquidation_id();
    let preview = prepare(
        &with_private(world, &Shown(world), &private),
        program,
        private.id(),
        asset,
    )
    .expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    prove_plan(world, &preview, &private, None, None).expect("the holding is prepared");
    settles(world, &mut private, definition, 0);
    let preview = move_tokens(
        &with_private(world, &Shown(world), &private),
        program,
        account(from),
        private.id(),
        asset,
        balance,
    )
    .expect("it reads");
    assert_eq!(preview["accepted"], true, "{preview}");
    prove_plan(world, &preview, &private, Some(from), None).expect("it is filled");
    settles(world, &mut private, definition, balance);
    private
}

/// Bids from a private account at the auction of `offer`, proven now and settled two steps later.
/// When `offer`, which buys everything, was first, the same bid is refused and keeps its money.
fn bids_privately(
    world: &mut World,
    offer: &Bid,
    asset: Asset,
    from: &TestSigner,
    rival: &TestSigner,
) {
    const PURSE: u128 = 5_000_000;
    let mut private = private_purse(world, 100, asset, from, PURSE);
    let definition = match asset {
        Asset::ProtocolTokens => protocol_token(),
        Asset::Stablecoins | Asset::Collateral | Asset::Native => definition_id(world),
    };
    let mine = Bid {
        bidder: private.id(),
        pay: 400_000,
        ..*offer
    };
    let preview = bid(
        &with_private(world, &Shown(world), &private),
        liquidation_id(),
        &mine,
    )
    .expect("the preview reads");
    assert_eq!(preview["accepted"], true, "{preview}");

    let state = world.state.clone();
    buy(world, offer, rival).expect("the rival buys everything");
    let late = prove_plan(world, &preview, &private, None, None);
    assert_refused(&late, INVALID_INPUT, "this auction is over");
    world.state = state;

    let before = holding_balance(world, mine.collateral_to);
    let lands = now(world) + 2 * STEP_SECONDS * 1_000;
    prove_plan(world, &preview, &private, None, Some(lands)).expect("the bid settles");
    settles(world, &mut private, definition, PURSE - 400_000);
    let bought = holding_balance(world, mine.collateral_to) - before;
    assert!(bought > amount(&preview["collateral"]), "{bought}");
}

#[test]
fn a_private_bid_for_debt_does_what_its_preview_says() {
    let (mut world, [_, bob]) = world_with_bad_debt();
    let preview = start_of(&world, SystemAuction::Debt).expect("it reads");
    send_plan(&mut world, &preview, &[]).expect("it starts");
    let everything = debt_offer(0, &bob, 2 * DEBT_LOT);
    bids_privately(
        &mut world,
        &everything,
        Asset::Stablecoins,
        &bob.stable,
        &bob.stable,
    );
}

#[test]
fn a_private_bid_for_surplus_does_what_its_preview_says() {
    let (mut world, [alice, _]) = world_with_a_surplus();
    start_surplus(&mut world);
    let everything = surplus_offer(0, &alice, 20 * SURPLUS_LOT);
    bids_privately(
        &mut world,
        &everything,
        Asset::ProtocolTokens,
        &alice.protocol,
        &alice.protocol,
    );
}
