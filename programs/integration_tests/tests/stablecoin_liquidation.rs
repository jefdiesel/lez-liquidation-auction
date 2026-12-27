//! RFP-014 spike: a separate liquidation program (`programs/liquidation`) liquidates stablecoin
//! positions through the stablecoin's `Liquidate` hook, in one transaction, on the real guests.
//!
//! [`assert_refused`] sees only an exit code, and most refusals share one. So each refusal here is
//! paired with the same transaction succeeding once the one thing under test changes, and the
//! handlers' unit tests pin the messages.
//!
//! The cycle measurement is ignored by default:
//!
//! ```sh
//! RISC0_DEV_MODE=1 cargo test -p integration_tests --test stablecoin_liquidation -- --ignored --nocapture
//! ```

#[expect(
    dead_code,
    reason = "the harness is shared with tests/stablecoin.rs; this target uses part of it"
)]
#[path = "stablecoin/harness.rs"]
mod harness;

use clock_core::{clock_account_id, clock_actor};
use fee_core::market::MAX_GAS_EXEC;
use harness::*;
use integration_test_methods::PRICE_SOURCE_ELF;
use integration_tests::{
    account, assert_refused, key,
    private::{PrivateAccount, PrivateCall},
    submit, tick, TestSigner,
};
use lee::{error::LeeError, program::Program, V03State, ValidatedStateDiff};
use lee_core::{
    account::{AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{
    compute_auction_pda, compute_house_pda, Auction, LiquidationState,
    Message as LiquidationMessage,
};
use liquidation_methods::LIQUIDATION_ELF;
use program_revert::INVALID_INPUT;
use stablecoin_core::{
    event::{PositionLiquidated, StabilityFeeAccrued},
    math::mul_div_ceil,
    Message, Position, StablecoinState, FIXED_POINT_ONE,
};
use stablecoin_methods::STABLECOIN_ELF;
use token_methods::TOKEN_ELF;
use twap_oracle_methods::TWAP_ORACLE_ELF;

const SIX_DAYS: u64 = 6 * 24 * 60 * 60 * 1_000;
/// The wallet's default `gas_limit`.
const WALLET_DEFAULT_GAS_LIMIT: u64 = 2_000_000;
const COLLATERAL: u128 = 150_000_000;
const DEBT: u128 = 100_000_000;
/// Just under the 1.5 of `initialize_args`, so that a few days of fees at the harness's rate cross
/// the gap.
const LIQUIDATION_RATIO: u128 = FIXED_POINT_ONE / 100 * 149;

/// The key whose account is the liquidation program's header.
fn liquidation_key() -> TestSigner {
    key(60)
}

/// The same program deployed at another header, for the same host.
fn other_liquidation_key() -> TestSigner {
    key(61)
}

fn liquidation_id() -> AccountId {
    account(&liquidation_key())
}

fn house(program: AccountId) -> Actor {
    Actor::new(compute_house_pda(program), program)
}

/// Deploys the liquidation program at `program`'s account and initializes its house for the
/// world's stablecoin.
fn deploy_liquidation(world: &mut World, program: &TestSigner) {
    let id = account(program);
    let state = std::mem::replace(&mut world.state, V03State::new());
    world.state = state.with_programs_at([(
        id,
        Program::new(LIQUIDATION_ELF.into()).expect("the guest loads"),
        true,
    )]);
    let root = Actor::new(id, id);
    let host_engine = stablecoin(world, engine_id(world));
    submit(
        &mut world.state,
        root,
        &[root, house(id)],
        &[program],
        &LiquidationMessage::Initialize {
            host_engine_id: host_engine.account_id,
            host_program_id: host_engine.program_account_id,
            token_program_id: world.token,
            collateral_definition_id: world.collateral_definition,
        },
    )
    .expect("the house is initialized");
}

fn configure(world: &mut World, program: AccountId) {
    admin(world, &configuration(program)).expect("the admin configures the liquidation");
}

fn configuration(program: AccountId) -> Message {
    Message::ConfigureLiquidation {
        liquidation_account_id: house(program).account_id,
        liquidation_program_id: program,
        liquidation_ratio: LIQUIDATION_RATIO,
    }
}

/// A world whose stablecoin accepts liquidations from the liquidation program, and a user exactly
/// at the 1.5 borrowing ratio: healthy now, under the liquidation ratio in a few days.
fn world_at_the_ratio() -> (World, User) {
    let mut world = world();
    initialize(&mut world);
    deploy_liquidation(&mut world, &liquidation_key());
    configure(&mut world, liquidation_id());
    let user = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("the position opens");
    generate(&mut world, &user, DEBT).expect("the debt is generated");
    (world, user)
}

/// The same, six days of fees later.
fn world_with_an_unhealthy_position() -> (World, User) {
    let (mut world, user) = world_at_the_ratio();
    tick(&mut world.state, T0 + SIX_DAYS);
    (world, user)
}

fn auction_id(program: AccountId, position: AccountId, nonce: u64) -> AccountId {
    compute_auction_pda(program, position, nonce)
}

/// Every actor `Liquidate` reaches past the house.
fn liquidate_actors(
    world: &World,
    program: AccountId,
    position: AccountId,
    nonce: u64,
) -> Vec<Actor> {
    let auction = auction_id(program, position, nonce);
    vec![
        token(world, auction),
        token(world, world.collateral_definition),
        stablecoin(world, engine_id(world)),
        stablecoin(world, position),
        clock_actor(),
        token(world, definition_id(world)),
        token(world, surplus_id(world)),
        token(world, vault_id(world, position)),
        Actor::new(auction, program),
    ]
}

/// `Liquidate`, with nobody's signature.
fn liquidate_with(
    world: &mut World,
    program: AccountId,
    position: AccountId,
    nonce: u64,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let past_root = liquidate_actors(world, program, position, nonce);
    send(
        world,
        house(program),
        &past_root,
        &[],
        &LiquidationMessage::Liquidate { position, nonce },
    )
}

fn liquidate(
    world: &mut World,
    position: AccountId,
    nonce: u64,
) -> Result<Vec<TransactionEvent>, LeeError> {
    liquidate_with(world, liquidation_id(), position, nonce)
}

fn auction(world: &World, program: AccountId, position: AccountId, nonce: u64) -> Option<Auction> {
    let id = auction_id(program, position, nonce);
    match LiquidationState::decode(world.state.get_account_by_id(id).data.actor_state(program)) {
        Some(LiquidationState::Auction(auction)) => Some(auction),
        None => None,
        other => panic!("expected an auction, got {other:?}"),
    }
}

/// The whole account behind every actor a liquidation declares.
fn snapshot(world: &World, position: AccountId, nonce: u64) -> Vec<lee_core::account::Account> {
    let mut actors = liquidate_actors(world, liquidation_id(), position, nonce);
    actors.push(house(liquidation_id()));
    actors
        .iter()
        .map(|actor| world.state.get_account_by_id(actor.account_id))
        .collect()
}

fn position_of(world: &World, user: &User) -> Position {
    position(world, user.id()).expect("the user has a position")
}

#[test]
fn a_healthy_position_is_refused_until_its_fees_make_it_unhealthy() {
    let (mut world, user) = world_at_the_ratio();
    let before = snapshot(&world, user.id(), 0);

    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "Position is not undercollateralized",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);

    tick(&mut world.state, T0 + SIX_DAYS);
    liquidate(&mut world, user.id(), 0).expect("the same position is liquidated once unhealthy");
}

#[test]
fn an_unhealthy_position_is_liquidated_in_one_transaction_and_the_sums_hold() {
    let (mut world, user) = world_with_an_unhealthy_position();
    // A second, healthy borrower: only the liquidated debt may leave the total.
    let other = harness::user(&mut world, 40, 90_000_000);
    open_position(&mut world, &other, 90_000_000).expect("the other position opens");
    generate(&mut world, &other, 10_000_000).expect("the other debt is generated");
    let other_position = position_of(&world, &other);
    tick(&mut world.state, T0 + 2 * SIX_DAYS);

    let taken = position_of(&world, &user);
    let total_before = engine(&world).fee.total_normalized_debt;
    let supply_before = total_supply(&world, definition_id(&world));
    let vault = vault_id(&world, user.id());
    assert_eq!(holding_balance(&world, vault), COLLATERAL);

    let events = liquidate(&mut world, user.id(), 7).expect("the position is liquidated");

    // Collateral: the vault is empty and the whole of it is in the auction's holding.
    let id = auction_id(liquidation_id(), user.id(), 7);
    let auction = auction(&world, liquidation_id(), user.id(), 7).expect("the auction is open");
    assert_eq!(holding_balance(&world, vault), 0);
    assert_eq!(holding_balance(&world, id), taken.collateral_amount);
    assert_eq!(auction.collateral_amount, taken.collateral_amount);
    assert_eq!(auction.position, user.id());
    assert_eq!(auction.opened_at, T0 + 2 * SIX_DAYS);
    assert_eq!(auction.redemption_price, FIXED_POINT_ONE);

    // Debt: gone from the position, by as much from the total, and in the auction's record.
    let after = position_of(&world, &user);
    assert_eq!(after.collateral_amount, 0);
    assert_eq!(after.normalized_debt_amount, 0);
    let engine = engine(&world);
    assert_eq!(
        total_before - engine.fee.total_normalized_debt,
        taken.normalized_debt_amount
    );
    assert_eq!(
        engine.fee.total_normalized_debt,
        other_position.normalized_debt_amount
    );
    assert_eq!(
        auction.debt_to_cover,
        mul_div_ceil(
            taken.normalized_debt_amount,
            engine.fee.accumulated_rate_at_last_accrual,
            FIXED_POINT_ONE,
        )
    );
    assert!(auction.debt_to_cover > DEBT, "twelve days of fees are owed");
    assert_eq!(
        events_of::<PositionLiquidated>(&events),
        vec![PositionLiquidated {
            owner: user.id(),
            collateral_to: id,
            collateral_seized: taken.collateral_amount,
            debt_to_cover: auction.debt_to_cover,
            normalized_debt_removed: taken.normalized_debt_amount,
        }]
    );

    // Supply: the liquidation burns nothing, so the stablecoin in circulation is what positions
    // still owe plus what the auction has to raise, up to a unit of rounding per debt.
    let accrued = events_of::<StabilityFeeAccrued>(&events);
    let [accrual] = accrued.as_slice() else {
        panic!("expected one accrual, got {accrued:?}");
    };
    let supply = total_supply(&world, definition_id(&world));
    assert!(accrual.accrued_fees > 0, "this run mints the surplus");
    assert_eq!(supply, supply_before + accrual.accrued_fees);
    let still_owed = mul_div_ceil(
        engine.fee.total_normalized_debt,
        engine.fee.accumulated_rate_at_last_accrual,
        FIXED_POINT_ONE,
    );
    let covered = still_owed + auction.debt_to_cover;
    assert!(
        covered >= supply && covered - supply <= 4,
        "supply {supply}, owed {still_owed} and {}",
        auction.debt_to_cover
    );
    assert_eq!(position_of(&world, &other), other_position);
}

#[test]
fn a_position_is_not_liquidated_twice_and_its_owner_can_start_again() {
    let (mut world, user) = world_with_an_unhealthy_position();
    liquidate(&mut world, user.id(), 0).expect("the position is liquidated");
    let before = snapshot(&world, user.id(), 1);

    assert_refused(
        &liquidate(&mut world, user.id(), 1),
        INVALID_INPUT,
        "Position is not undercollateralized",
    );
    assert_eq!(snapshot(&world, user.id(), 1), before);

    // The empty position still belongs to its owner, who can use it and close it.
    deposit(&mut world, &user, 100).expect("the owner deposits again");
    withdraw(&mut world, &user, 100).expect("and withdraws");
    close(&mut world, &user).expect("and closes");
}

#[test]
fn only_the_configured_actor_is_accepted() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let other = account(&other_liquidation_key());
    deploy_liquidation(&mut world, &other_liquidation_key());
    let before = snapshot(&world, user.id(), 0);

    // The same code at another header, asking for the same host.
    assert_refused(
        &liquidate_with(&mut world, other, user.id(), 0),
        INVALID_INPUT,
        "only the liquidation actor may send this",
    );
    // Straight at the engine, signed by the admin itself.
    let root = stablecoin(&world, engine_id(&world));
    let past_root = liquidate_actors(&world, liquidation_id(), user.id(), 0);
    let admin = world.admin.clone();
    let message = Message::Liquidate {
        position: user.id(),
        collateral_to: user.collateral_id(),
    };
    let direct = send(&mut world, root, &past_root[3..], &[&admin], &message);
    assert_refused(
        &direct,
        INVALID_INPUT,
        "only the liquidation actor may send this",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);

    // Only the sender stood in the way.
    liquidate(&mut world, user.id(), 0).expect("the configured one liquidates");
}

/// Set once: neither the admin, nor an admin it hands over to, can point the hook at another
/// program or move its ratio, and raising the borrowing ratio puts nobody under liquidation.
#[test]
fn the_configuration_cannot_be_replaced() {
    let (mut world, user) = world_at_the_ratio();
    let other = account(&other_liquidation_key());
    deploy_liquidation(&mut world, &other_liquidation_key());
    let before = engine_bytes(&world);
    let refused = "liquidation is already configured";
    for program in [other, liquidation_id()] {
        assert_refused(
            &admin(&mut world, &configuration(program)),
            INVALID_INPUT,
            refused,
        );
    }
    assert_eq!(engine_bytes(&world), before);

    let successor = key(70);
    admin(
        &mut world,
        &Message::SetAdmin {
            new_admin_account_id: account(&successor),
        },
    )
    .expect("the admin hands over");
    world.admin = successor;
    assert_refused(
        &admin(&mut world, &configuration(other)),
        INVALID_INPUT,
        refused,
    );

    // The seat works; it is the configuration that is closed.
    let set_ratio = |new_ratio| Message::SetMinimumCollateralizationRatio { new_ratio };
    assert_refused(
        &admin(&mut world, &set_ratio(LIQUIDATION_RATIO)),
        INVALID_INPUT,
        "must stay above the liquidation ratio",
    );
    admin(&mut world, &set_ratio(10 * FIXED_POINT_ONE)).expect("the borrowing ratio moves");
    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "Position is not undercollateralized",
    );
    assert_refused(
        &liquidate_with(&mut world, other, user.id(), 0),
        INVALID_INPUT,
        "only the liquidation actor may send this",
    );
    tick(&mut world.state, T0 + SIX_DAYS);
    liquidate(&mut world, user.id(), 0).expect("the first configuration still liquidates");
}

/// Borrowing keeps to a higher ratio than liquidation, so a position borrowed to the limit has a
/// margin: a second of fees takes it under the borrowing ratio, not under the liquidation ratio.
#[test]
fn a_position_borrowed_to_the_limit_is_not_liquidated_a_second_later() {
    let (mut world, user) = world_at_the_ratio();
    tick(&mut world.state, T0 + 1_000);
    accrue(&mut world).expect("a second of fees accrues");
    assert_refused(
        &withdraw(&mut world, &user, 1),
        INVALID_INPUT,
        "Position is undercollateralized",
    );
    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "Position is not undercollateralized",
    );
    tick(&mut world.state, T0 + SIX_DAYS);
    liquidate(&mut world, user.id(), 0).expect("six days of fees cross the margin");
}

/// `seize` needs `pending_burn` empty, so an owner who could leave it set would block their own
/// liquidation. It is set only while `RepayDebt` runs, and the settlement that clears it is a
/// message of the same root run: a repayment that cannot finish leaves nothing behind.
#[test]
fn a_repayment_cannot_leave_a_burn_pending() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let untouched = position_of(&world, &user);
    let holding = token(&world, user.stable_id());
    let all = [
        stablecoin(&world, engine_id(&world)),
        clock_actor(),
        token(&world, definition_id(&world)),
        token(&world, surplus_id(&world)),
        holding,
    ];
    let message = |stablecoin_holding, maximum_amount| Message::RepayDebt {
        stablecoin_holding,
        maximum_amount,
    };
    // Every step after the one that parks the burn, made to fail: the settlement's transfer
    // (another token, no signature, no declaration, too little money) and the burn's credit.
    let ok = message(user.stable_id(), 1_000);
    for missing in all {
        let some: Vec<_> = all
            .iter()
            .copied()
            .filter(|actor| *actor != missing)
            .collect();
        // A signer's account must be declared.
        let also: &[&TestSigner] = if missing == holding {
            &[]
        } else {
            &[&user.stable]
        };
        position_message(&mut world, &user, &some, also, &ok).expect_err("an actor is missing");
        assert_eq!(position_of(&world, &user), untouched);
    }
    position_message(&mut world, &user, &all, &[], &ok).expect_err("the holding did not sign");
    assert_eq!(position_of(&world, &user), untouched);
    let mut wrong = all;
    wrong[4] = token(&world, user.collateral_id());
    position_message(
        &mut world,
        &user,
        &wrong,
        &[&user.collateral],
        &message(user.collateral_id(), 1_000),
    )
    .expect_err("the holding holds collateral");
    assert_eq!(position_of(&world, &user), untouched);
    let surplus = surplus_id(&world);
    transfer(&mut world, &user.stable, surplus, DEBT - 999).expect("the owner spends");
    repay(&mut world, &user, 1_000).expect_err("the holding holds 999");
    assert_eq!(position_of(&world, &user), untouched);

    // The settlement cannot be sent alone, and a repayment that goes through settles itself.
    for amount in [0, 500] {
        repay(&mut world, &user, amount).expect("the owner repays");
        assert_eq!(position_of(&world, &user).pending_burn, None);
    }
    liquidate(&mut world, user.id(), 0).expect("and nothing blocks the liquidation");
}

/// An engine whose admin never set a liquidation actor accepts none, and keeps its old encoding.
#[test]
fn an_unconfigured_engine_refuses_every_liquidation() {
    let mut world = world();
    initialize(&mut world);
    deploy_liquidation(&mut world, &liquidation_key());
    let user = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("the position opens");
    generate(&mut world, &user, DEBT).expect("the debt is generated");
    tick(&mut world.state, T0 + SIX_DAYS);
    assert_eq!(engine_bytes(&world).first(), Some(&0));

    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "only the liquidation actor may send this",
    );

    configure(&mut world, liquidation_id());
    assert_eq!(engine_bytes(&world).first(), Some(&2));
    liquidate(&mut world, user.id(), 0).expect("configured, it liquidates");
    // Every other message keeps the configuration.
    accrue(&mut world).expect("the poke succeeds");
    assert_eq!(engine_bytes(&world).first(), Some(&2));
}

/// The last message of the transaction opens the auction. When it fails, the seizure, the debt,
/// the surplus mint and the clock-parked engine all go back.
#[test]
fn a_failure_at_the_last_step_reverts_everything() {
    let (mut world, user) = world_with_an_unhealthy_position();
    liquidate(&mut world, user.id(), 0).expect("the position is liquidated");
    let first = auction(&world, liquidation_id(), user.id(), 0);
    deposit(&mut world, &user, COLLATERAL).expect("the owner starts again");
    // The fees minted since the first debt make the second one unhealthy in six days as well.
    generate(&mut world, &user, 99_999_990).expect("the debt is generated");
    tick(&mut world.state, T0 + 3 * SIX_DAYS);
    let before = snapshot(&world, user.id(), 0);
    let taken = position_of(&world, &user);

    // Nonce 0 names the auction that is open already.
    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "this auction already exists",
    );
    assert_eq!(snapshot(&world, user.id(), 0), before);
    assert_eq!(position_of(&world, &user), taken);
    assert_eq!(auction(&world, liquidation_id(), user.id(), 0), first);

    // Only the nonce was wrong: every step before the last one passes.
    liquidate(&mut world, user.id(), 1).expect("a fresh nonce liquidates");
    let second = auction(&world, liquidation_id(), user.id(), 1).expect("a second auction");
    assert_eq!(second.collateral_amount, COLLATERAL);
}

#[test]
fn a_frozen_protocol_does_not_liquidate() {
    let (mut world, user) = world_with_an_unhealthy_position();
    freeze(&mut world);
    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "Protocol is frozen",
    );
    unfreeze(&mut world);
    liquidate(&mut world, user.id(), 0).expect("unfrozen, it liquidates");
}

/// The owner acts in the same block, before the keeper: the liquidation judges what it finds.
#[test]
fn a_repayment_in_the_same_block_saves_the_position() {
    let (mut world, user) = world_with_an_unhealthy_position();
    repay(&mut world, &user, 50_000_000).expect("the owner repays half");
    assert_refused(
        &liquidate(&mut world, user.id(), 0),
        INVALID_INPUT,
        "Position is not undercollateralized",
    );
}

/// Leaving out any declared actor fails the transaction, so the list is exactly what a client
/// has to declare after a gap, and a keeper cannot leave the collateral undelivered.
#[test]
fn every_declared_actor_is_needed() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let all = liquidate_actors(&world, liquidation_id(), user.id(), 0);
    let message = LiquidationMessage::Liquidate {
        position: user.id(),
        nonce: 0,
    };
    for missing in &all {
        let some: Vec<_> = all.iter().copied().filter(|a| a != missing).collect();
        let error = send(&mut world, house(liquidation_id()), &some, &[], &message)
            .expect_err("every declared actor is needed");
        println!("without {missing:?}: {error:?}");
    }
    println!("declared actors, the root included: {}", all.len() + 1);
    send(&mut world, house(liquidation_id()), &all, &[], &message).expect("all of them suffice");
}

// ── Private accounts ─────────────────────────────────────────────────────────────

/// Every program a private transaction here can reach.
fn catalog(world: &World) -> Vec<(AccountId, &'static [u8])> {
    let clock: &'static [u8] = Box::leak(programs::clock().elf().to_vec().into_boxed_slice());
    vec![
        (world.stablecoin, STABLECOIN_ELF),
        (world.token, TOKEN_ELF),
        (world.oracle, TWAP_ORACLE_ELF),
        (SOURCE, PRICE_SOURCE_ELF),
        (liquidation_id(), LIQUIDATION_ELF),
        (clock_account_id(), clock),
    ]
}

/// The price source guest's message, which has any actor of its own send a message on.
#[derive(borsh::BorshSerialize)]
enum SourceMessage {
    Forward {
        to: Actor,
        message: Vec<u8>,
        seeds: Vec<lee_core::program::PdaSeed>,
    },
}

/// A private account's own actor sends the house `Liquidate`. Nothing answers it, so its proof
/// predicts no public reply.
#[test]
fn a_private_account_triggers_a_liquidation() {
    let (mut world, user) = world_with_an_unhealthy_position();
    let keeper = PrivateAccount::new(100);
    let mut call = PrivateCall::to(
        Actor::new(keeper.id(), SOURCE),
        &SourceMessage::Forward {
            to: house(liquidation_id()),
            message: borsh::to_vec(&LiquidationMessage::Liquidate {
                position: user.id(),
                nonce: 0,
            })
            .expect("the message encodes"),
            seeds: vec![],
        },
    )
    .authorized(&keeper)
    .blinded()
    .public(house(liquidation_id()));
    for actor in liquidate_actors(&world, liquidation_id(), user.id(), 0) {
        call = call.public(actor);
    }
    let programs = catalog(&world);
    call.submit(&mut world.state, &programs)
        .expect("the private keeper liquidates");

    let auction = auction(&world, liquidation_id(), user.id(), 0).expect("the auction is open");
    assert_eq!(auction.collateral_amount, COLLATERAL);
    assert_eq!(position_of(&world, &user).normalized_debt_amount, 0);
}

/// A position on a private account: it opens and borrows, and once unhealthy nobody but its owner
/// can bring it into a transaction, so the hook cannot reach it.
#[test]
fn a_private_owners_position_borrows_and_cannot_be_liquidated() {
    let mut world = world();
    initialize(&mut world);
    deploy_liquidation(&mut world, &liquidation_key());
    configure(&mut world, liquidation_id());
    // The holdings are public accounts of the same person; the position is private.
    let funds = user(&mut world, 30, 400_000_000);
    let mut owner = PrivateAccount::new(110);
    let programs = catalog(&world);
    let vault = vault_id(&world, owner.id());
    let held = |collateral_amount, normalized_debt_amount| Position {
        token_program_id: TOKEN,
        collateral_definition_id: world.collateral_definition,
        collateral_amount,
        normalized_debt_amount,
        pending_burn: None,
    };
    let (opened, indebted) = (held(COLLATERAL, 0), held(COLLATERAL, DEBT));

    PrivateCall::to(
        stablecoin(&world, owner.id()),
        &Message::OpenPosition {
            collateral_holding: funds.collateral_id(),
            initial_collateral_amount: COLLATERAL,
        },
    )
    .authorized(&owner)
    .public(stablecoin(&world, engine_id(&world)))
    .public(token(&world, vault))
    .public(token(&world, world.collateral_definition))
    .public(token(&world, funds.collateral_id()))
    .signer(&funds.collateral)
    .submit(&mut world.state, &programs)
    .expect("a private account opens a position");
    owner.settle(
        &world.state,
        world.stablecoin,
        StablecoinState::Position(opened).encode(),
    );

    PrivateCall::to(
        stablecoin(&world, owner.id()),
        &Message::GenerateDebt {
            to: funds.stable_id(),
            amount: DEBT,
        },
    )
    .authorized(&owner)
    .public(stablecoin(&world, engine_id(&world)))
    .public(clock_actor())
    .public(token(&world, definition_id(&world)))
    .public(token(&world, surplus_id(&world)))
    .public(token(&world, funds.stable_id()))
    .submit(&mut world.state, &programs)
    .expect("a private position borrows");
    owner.settle(
        &world.state,
        world.stablecoin,
        StablecoinState::Position(indebted).encode(),
    );
    assert_eq!(engine(&world).fee.total_normalized_debt, DEBT);
    assert_eq!(holding_balance(&world, funds.stable_id()), DEBT);

    // The amounts and the gap that make a public position liquidatable.
    tick(&mut world.state, T0 + SIX_DAYS);
    let result = liquidate(&mut world, owner.id(), 0);
    println!("liquidating a private position: {result:?}");
    assert!(result.is_err(), "a keeper reached a private position");
    assert_eq!(engine(&world).fee.total_normalized_debt, DEBT);
    assert_eq!(holding_balance(&world, vault), COLLATERAL);
}

// ── Cycles ───────────────────────────────────────────────────────────────────────

/// What a liquidation is charged, metered as in `stablecoin_cycles.rs`.
fn charge(world: &World, position: AccountId, nonce: u64) -> u64 {
    let root = house(liquidation_id());
    let mut declared = vec![root];
    declared.extend(liquidate_actors(world, liquidation_id(), position, nonce));
    let tx = transaction(
        &world.state,
        root,
        &declared,
        &[],
        &LiquidationMessage::Liquidate { position, nonce },
    );
    ValidatedStateDiff::from_public_transaction_with_cycle_budget(&tx, &world.state, 1, 0, 1 << 36)
        .map(|(_, charge)| charge.cycles)
        .unwrap_or_else(|error| panic!("the metered dry run fails: {error:?}"))
}

#[test]
#[ignore = "cycle measurement; run explicitly with --ignored --nocapture"]
fn a_liquidation_fits_the_cycle_budget() {
    let (mut world, user) = world_at_the_ratio();
    tick(&mut world.state, T0 + SIX_DAYS);
    let after_six_days = charge(&world, user.id(), 0);
    accrue(&mut world).expect("the fees accrue");
    tick(&mut world.state, T0 + SIX_DAYS + 1_000);
    let after_a_second = charge(&world, user.id(), 0);

    // With the controller running, the redemption price compounds over the gap as well.
    publish_price(&mut world, 2 * ORACLE_ONE);
    refresh(&mut world, true).expect("the refresh applies the price");
    assert_ne!(
        engine(&world).redemption.redemption_rate_per_millisecond,
        FIXED_POINT_ONE
    );
    tick(&mut world.state, T0 + 2 * SIX_DAYS);
    let with_a_moving_price = charge(&world, user.id(), 0);
    liquidate(&mut world, user.id(), 0).expect("the measured transaction succeeds");

    for (name, cycles) in [
        ("Liquidate (1 second)", after_a_second),
        ("Liquidate (6 days, surplus mint)", after_six_days),
        ("Liquidate (6 days, price drifting)", with_a_moving_price),
    ] {
        println!("| {name:<36} | {cycles:>8} | of {WALLET_DEFAULT_GAS_LIMIT} and {MAX_GAS_EXEC} |");
        assert!(cycles < WALLET_DEFAULT_GAS_LIMIT);
    }
}
