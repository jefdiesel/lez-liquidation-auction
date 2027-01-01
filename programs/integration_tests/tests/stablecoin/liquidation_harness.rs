//! The liquidation program on top of the stablecoin's world: one house for the world's stablecoin,
//! a keeper, and one helper per transaction. Used by `tests/stablecoin_liquidation.rs` (the hook)
//! and `tests/stablecoin_auction.rs` (the auction).

use clock_core::clock_actor;
use integration_tests::{account, clock, key, submit, tick, TestSigner};
use lee::{error::LeeError, program::Program, V03State};
use lee_core::{
    account::{AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{
    auction::ONE, compute_auction_pda, compute_house_pda, compute_ledger_pda, compute_proceeds_pda,
    Auction, LiquidationState, Message as LiquidationMessage,
};
use liquidation_methods::LIQUIDATION_ELF;
use stablecoin_core::{Message, FIXED_POINT_ONE};
use twap_oracle_core::OraclePrice;

use super::harness::*;

pub const SIX_DAYS: u64 = 6 * 24 * 60 * 60 * 1_000;
pub const COLLATERAL: u128 = 150_000_000;
pub const DEBT: u128 = 100_000_000;
/// Just under the 1.5 of `initialize_args`, so that a few days of fees at the harness's rate cross
/// the gap.
pub const LIQUIDATION_RATIO: u128 = FIXED_POINT_ONE / 100 * 149;

/// 1.25 collateral per stablecoin, in Q64.64: a price that shows when it is upside down.
pub const QUOTE: u128 = ORACLE_ONE / 4 * 5;
pub const MAXIMUM_PRICE_AGE: u64 = 10_000;
/// 2 % at the start, 0.1 % more a second, 10 % after 80 seconds.
pub const INITIAL_DISCOUNT: u128 = ONE / 50;
pub const DISCOUNT_PER_MILLISECOND: u128 = ONE / 1_000_000;
pub const MAXIMUM_DISCOUNT: u128 = ONE / 10;
/// 5 %.
pub const REWARD_RATIO: u128 = ONE / 20;

/// The key whose account is the liquidation program's header.
pub fn liquidation_key() -> TestSigner {
    key(60)
}

pub fn liquidation_id() -> AccountId {
    account(&liquidation_key())
}

pub fn house(program: AccountId) -> Actor {
    Actor::new(compute_house_pda(program), program)
}

pub fn ledger(program: AccountId) -> Actor {
    Actor::new(compute_ledger_pda(program), program)
}

/// The keeper's collateral holding, where rewards go. Its key signs nothing.
pub fn keeper_id() -> AccountId {
    account(&key(80))
}

/// Deploys the liquidation program at `program`'s account and initializes its house for the
/// world's stablecoin, reading prices from `feed`.
pub fn deploy_liquidation(world: &mut World, program: &TestSigner, feed: Actor) {
    let host = stablecoin(world, engine_id(world));
    deploy_liquidation_for(world, program, host, feed);
}

/// The same, taking the word of `host_engine` for what was seized.
pub fn deploy_liquidation_for(
    world: &mut World,
    program: &TestSigner,
    host_engine: Actor,
    feed: Actor,
) {
    let definition = definition_id(world);
    deploy_liquidation_with(world, program, host_engine, feed, definition);
}

/// The same, told that the stablecoin is `stablecoin_definition`.
pub fn deploy_liquidation_with(
    world: &mut World,
    program: &TestSigner,
    host_engine: Actor,
    feed: Actor,
    stablecoin_definition: AccountId,
) {
    initialize_holding(world, &key(80), world.collateral_definition);
    let id = account(program);
    let state = std::mem::replace(&mut world.state, V03State::new());
    world.state = state.with_programs_at([(
        id,
        Program::new(LIQUIDATION_ELF.into()).expect("the guest loads"),
        true,
    )]);
    let message = initialize_message(world, host_engine, feed, stablecoin_definition);
    initialize_liquidation(world, program, &message).expect("the house is initialized");
}

/// `Initialize` at `program`'s account, signed by it.
pub fn initialize_liquidation(
    world: &mut World,
    program: &TestSigner,
    message: &LiquidationMessage,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let id = account(program);
    let root = Actor::new(id, id);
    submit(
        &mut world.state,
        root,
        &[root, house(id), ledger(id)],
        &[program],
        message,
    )
}

pub fn initialize_message(
    world: &World,
    host_engine: Actor,
    feed: Actor,
    stablecoin_definition_id: AccountId,
) -> LiquidationMessage {
    LiquidationMessage::Initialize {
        host_engine_id: host_engine.account_id,
        host_program_id: host_engine.program_account_id,
        token_program_id: world.token,
        collateral_definition_id: world.collateral_definition,
        stablecoin_definition_id,
        price_feed_id: feed.account_id,
        price_feed_program_id: feed.program_account_id,
        maximum_price_age_milliseconds: MAXIMUM_PRICE_AGE,
        initial_discount: INITIAL_DISCOUNT,
        discount_per_millisecond: DISCOUNT_PER_MILLISECOND,
        maximum_discount: MAXIMUM_DISCOUNT,
        reward_ratio: REWARD_RATIO,
        protocol_token_definition_id: None,
        surplus_threshold: 0,
        surplus_lot: 0,
        surplus_initial_price: 0,
        surplus_step_ratio: 0,
        surplus_step_milliseconds: 0,
        surplus_price_floor: 0,
        debt_lot: 0,
        debt_initial_price: 0,
        debt_step_ratio: 0,
        debt_step_milliseconds: 0,
        debt_price_cap: 0,
    }
}

pub fn configuration(program: AccountId) -> Message {
    Message::ConfigureLiquidation {
        liquidation_account_id: house(program).account_id,
        liquidation_program_id: program,
        liquidation_ratio: LIQUIDATION_RATIO,
    }
}

pub fn configure(world: &mut World, program: AccountId) {
    admin(world, &configuration(program)).expect("the admin configures the liquidation");
}

/// A world whose stablecoin accepts liquidations from the liquidation program, which reads prices
/// from `feed`, and a user exactly at the 1.5 borrowing ratio: healthy now, under the liquidation
/// ratio in a few days.
pub fn world_at_the_ratio_with(feed: impl FnOnce(&World) -> Actor) -> (World, User) {
    let mut world = world();
    initialize(&mut world);
    let feed = feed(&world);
    deploy_liquidation(&mut world, &liquidation_key(), feed);
    configure(&mut world, liquidation_id());
    let user = user(&mut world, 30, 400_000_000);
    open_position(&mut world, &user, COLLATERAL).expect("the position opens");
    generate(&mut world, &user, DEBT).expect("the debt is generated");
    (world, user)
}

/// The same, priced by the price source's own actor, which repeats what a test makes it say
/// ([`set_quote`]).
pub fn world_at_the_ratio() -> (World, User) {
    world_at_the_ratio_with(|_| source_actor())
}

/// The same, six days of fees later.
pub fn world_with_an_unhealthy_position() -> (World, User) {
    let (mut world, user) = world_at_the_ratio();
    tick(&mut world.state, T0 + SIX_DAYS);
    (world, user)
}

pub fn now(world: &World) -> u64 {
    clock(&world.state).timestamp
}

/// `price` of the stablecoin in collateral, as of now.
pub fn quote(world: &World, price: u128) -> OraclePrice {
    OraclePrice {
        base_asset: definition_id(world),
        quote_asset: world.collateral_definition,
        price,
        timestamp: now(world),
        source_id: source_actor().account_id,
        confidence_interval: 0,
    }
}

/// Makes the price source's actor answer `ReadPrice` with `price`.
pub fn set_quote(world: &mut World, price: OraclePrice) {
    publish_opaque_price(world, 1, price);
}

pub fn auction_id(program: AccountId, position: AccountId, nonce: u64) -> AccountId {
    compute_auction_pda(program, position, nonce)
}

/// Every actor `Liquidate` reaches past the house, but for the price feed.
pub fn liquidate_actors_but_feed(
    world: &World,
    program: AccountId,
    position: AccountId,
    nonce: u64,
) -> Vec<Actor> {
    let auction = auction_id(program, position, nonce);
    vec![
        token(world, auction),
        token(world, compute_proceeds_pda(program, auction)),
        token(world, world.collateral_definition),
        stablecoin(world, engine_id(world)),
        stablecoin(world, position),
        clock_actor(),
        token(world, definition_id(world)),
        token(world, surplus_id(world)),
        token(world, vault_id(world, position)),
        Actor::new(auction, program),
        ledger(program),
        token(world, keeper_id()),
    ]
}

pub fn liquidate_message(position: AccountId, nonce: u64) -> LiquidationMessage {
    LiquidationMessage::Liquidate {
        position,
        nonce,
        reward_to: keeper_id(),
    }
}

/// `Liquidate`, with nobody's signature, at whatever `feed` says.
pub fn liquidate_at(
    world: &mut World,
    program: AccountId,
    feed: Actor,
    position: AccountId,
    nonce: u64,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let mut past_root = liquidate_actors_but_feed(world, program, position, nonce);
    past_root.push(feed);
    send(
        world,
        house(program),
        &past_root,
        &[],
        &liquidate_message(position, nonce),
    )
}

/// `Liquidate` at a fresh price of [`QUOTE`].
pub fn liquidate_with(
    world: &mut World,
    program: AccountId,
    position: AccountId,
    nonce: u64,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let price = quote(world, QUOTE);
    set_quote(world, price);
    liquidate_at(world, program, source_actor(), position, nonce)
}

pub fn liquidate(
    world: &mut World,
    position: AccountId,
    nonce: u64,
) -> Result<Vec<TransactionEvent>, LeeError> {
    liquidate_with(world, liquidation_id(), position, nonce)
}

pub fn auction(
    world: &World,
    program: AccountId,
    position: AccountId,
    nonce: u64,
) -> Option<Auction> {
    let id = auction_id(program, position, nonce);
    match LiquidationState::decode(world.state.get_account_by_id(id).data.actor_state(program)) {
        Some(LiquidationState::Auction(auction)) => Some(auction),
        None => None,
        other => panic!("expected an auction, got {other:?}"),
    }
}

/// The whole account behind every actor a liquidation declares but the feed's.
pub fn snapshot(world: &World, position: AccountId, nonce: u64) -> Vec<lee_core::account::Account> {
    let mut actors = liquidate_actors_but_feed(world, liquidation_id(), position, nonce);
    actors.push(house(liquidation_id()));
    actors
        .iter()
        .map(|actor| world.state.get_account_by_id(actor.account_id))
        .collect()
}
