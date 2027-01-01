//! The liquidation world with a protocol token: the ledger, `Settle`, the two system auctions, and
//! the books that every transaction has to keep.

use clock_core::clock_actor;
use integration_tests::{account, key, submit, tick, TestSigner};
use lee::{error::LeeError, program::Program, V03State};
use lee_core::{
    account::{AccountId, Actor},
    program::TransactionEvent,
};
use liquidation_core::{
    auction::ONE, compute_debt_auction_pda, compute_proceeds_pda, compute_surplus_auction_pda,
    Auction, DebtAuction, Ledger, LiquidationState, Message as LiquidationMessage, SurplusAuction,
};
use liquidation_methods::LIQUIDATION_ELF;
use stablecoin_core::{math::mul_div_ceil, FIXED_POINT_ONE};

use super::{harness::*, liquidation_harness::*};

/// 0.25 protocol tokens for a stablecoin at the start, 20 % more every 10 seconds, 4 at most: the
/// cap is reached after 16 steps.
pub const DEBT_LOT: u128 = 10_000_000;
pub const DEBT_PRICE: u128 = ONE / 4;
pub const DEBT_STEP_RATIO: u128 = ONE / 10 * 12;
pub const DEBT_CAP: u128 = 4 * ONE;
pub const STEP_SECONDS: u64 = 10;
pub const STEPS_TO_CAP: u64 = 16;

/// 8 protocol tokens for a stablecoin at the start, 20 % less every 10 seconds, 0.5 at least.
pub const SURPLUS_THRESHOLD: u128 = 100_000;
pub const SURPLUS_LOT: u128 = 500_000;
pub const SURPLUS_PRICE: u128 = 8 * ONE;
pub const SURPLUS_STEP_RATIO: u128 = ONE / 10 * 8;
pub const SURPLUS_FLOOR: u128 = ONE / 2;

/// What the treasury holds before any auction.
pub const PROTOCOL_SUPPLY: u128 = 1_000_000_000;

pub fn protocol_token_key() -> TestSigner {
    key(70)
}

pub fn treasury() -> TestSigner {
    key(71)
}

pub fn protocol_token() -> AccountId {
    account(&protocol_token_key())
}

/// The protocol token, which `authority` may mint.
pub fn create_protocol_token(world: &mut World, authority: Option<AccountId>) {
    let (definition, holder) = (protocol_token_key(), treasury());
    let root = token(world, account(&definition));
    let declared = [root, token(world, account(&holder))];
    submit(
        &mut world.state,
        root,
        &declared,
        &[&definition, &holder],
        &token_core::Message::NewDefinition {
            name: "Protocol".to_owned(),
            total_supply: PROTOCOL_SUPPLY,
            mint_authority: authority,
            holding: account(&holder),
        },
    )
    .expect("the protocol token is created");
}

/// `Initialize` with both system auctions.
pub fn message_with_auctions(world: &World) -> LiquidationMessage {
    let host = stablecoin(world, engine_id(world));
    let mut message = initialize_message(world, host, source_actor(), definition_id(world));
    let LiquidationMessage::Initialize {
        protocol_token_definition_id,
        surplus_threshold,
        surplus_lot,
        surplus_initial_price,
        surplus_step_ratio,
        surplus_step_milliseconds,
        surplus_price_floor,
        debt_lot,
        debt_initial_price,
        debt_step_ratio,
        debt_step_milliseconds,
        debt_price_cap,
        ..
    } = &mut message
    else {
        unreachable!("it is an Initialize");
    };
    *protocol_token_definition_id = Some(protocol_token());
    *surplus_threshold = SURPLUS_THRESHOLD;
    *surplus_lot = SURPLUS_LOT;
    *surplus_initial_price = SURPLUS_PRICE;
    *surplus_step_ratio = SURPLUS_STEP_RATIO;
    *surplus_step_milliseconds = STEP_SECONDS * 1_000;
    *surplus_price_floor = SURPLUS_FLOOR;
    *debt_lot = DEBT_LOT;
    *debt_initial_price = DEBT_PRICE;
    *debt_step_ratio = DEBT_STEP_RATIO;
    *debt_step_milliseconds = STEP_SECONDS * 1_000;
    *debt_price_cap = DEBT_CAP;
    message
}

/// The liquidation program's file on its account, not initialized, and the keeper's holding.
pub fn deploy_only(world: &mut World) {
    initialize_holding(world, &key(80), world.collateral_definition);
    let state = std::mem::replace(&mut world.state, V03State::new());
    world.state = state.with_programs_at([(
        liquidation_id(),
        Program::new(LIQUIDATION_ELF.into()).expect("the guest loads"),
        true,
    )]);
}

/// `Initialize`, declaring the protocol token that the ledger asks.
pub fn initialize_system(
    world: &mut World,
    message: &LiquidationMessage,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let id = liquidation_id();
    let root = Actor::new(id, id);
    let declared = [root, house(id), ledger(id), token(world, protocol_token())];
    submit(
        &mut world.state,
        root,
        &declared,
        &[&liquidation_key()],
        message,
    )
}

/// A stablecoin with the liquidation program and both system auctions, and no loan yet.
pub fn system_world() -> World {
    let mut world = world();
    initialize(&mut world);
    create_protocol_token(&mut world, Some(house(liquidation_id()).account_id));
    deploy_only(&mut world);
    let message = message_with_auctions(&world);
    initialize_system(&mut world, &message).expect("house and ledger are initialized");
    configure(&mut world, liquidation_id());
    world
}

/// A holding of each token.
pub struct Trader {
    pub stable: TestSigner,
    pub collateral: TestSigner,
    pub protocol: TestSigner,
}

impl Trader {
    pub fn stable_id(&self) -> AccountId {
        account(&self.stable)
    }

    pub fn collateral_id(&self) -> AccountId {
        account(&self.collateral)
    }

    pub fn protocol_id(&self) -> AccountId {
        account(&self.protocol)
    }
}

pub const FUNDS: u128 = 100_000_000;

/// The lender of [`traders`], whose loan is never liquidated.
pub fn lender(world: &mut World) -> User {
    let lender = user(world, 40, 450_000_000);
    open_position(world, &lender, 450_000_000).expect("the lender's position opens");
    generate(world, &lender, 2 * FUNDS).expect("the lender borrows");
    lender
}

/// Two traders with [`FUNDS`] each, borrowed by `lender` from the same stablecoin.
pub fn traders(world: &mut World, lender: &User) -> [Trader; 2] {
    [90_u8, 95].map(|byte| {
        let trader = Trader {
            stable: key(byte),
            collateral: key(byte + 1),
            protocol: key(byte + 2),
        };
        initialize_holding(world, &trader.stable, definition_id(world));
        initialize_holding(world, &trader.collateral, world.collateral_definition);
        initialize_holding(world, &trader.protocol, protocol_token());
        transfer(world, &lender.stable, trader.stable_id(), FUNDS).expect("the lender lends");
        trader
    })
}

pub fn wait(world: &mut World, seconds: u64) {
    let time = now(world) + seconds * 1_000;
    tick(&mut world.state, time);
}

// ── The ledger ───────────────────────────────────────────────────────────────────

pub fn liquidation_state(world: &World, id: AccountId) -> Option<LiquidationState> {
    let account = world.state.get_account_by_id(id);
    LiquidationState::decode(account.data.actor_state(liquidation_id()))
}

pub fn ledger_of(world: &World) -> Ledger {
    match liquidation_state(world, ledger(liquidation_id()).account_id) {
        Some(LiquidationState::Ledger(ledger)) => ledger,
        other => panic!("expected the ledger, got {other:?}"),
    }
}

/// Every actor `Settle` reaches past the ledger.
pub fn settle_actors(world: &World) -> Vec<Actor> {
    vec![
        stablecoin(world, engine_id(world)),
        clock_actor(),
        token(world, definition_id(world)),
        token(world, surplus_id(world)),
        house(liquidation_id()),
    ]
}

pub fn settle(world: &mut World) -> Result<Vec<TransactionEvent>, LeeError> {
    let actors = settle_actors(world);
    send(
        world,
        ledger(liquidation_id()),
        &actors,
        &[],
        &LiquidationMessage::Settle,
    )
}

// ── Debt auctions ────────────────────────────────────────────────────────────────

pub fn debt_auction_id(id: u64) -> AccountId {
    compute_debt_auction_pda(liquidation_id(), id)
}

pub fn debt_auction(world: &World, id: u64) -> DebtAuction {
    match liquidation_state(world, debt_auction_id(id)) {
        Some(LiquidationState::DebtAuction(auction)) => auction,
        other => panic!("expected a debt auction, got {other:?}"),
    }
}

/// Every actor `StartDebtAuction` reaches past the ledger, for the auction `id`.
pub fn start_debt_actors(world: &World, id: u64) -> Vec<Actor> {
    let auction = debt_auction_id(id);
    let mut actors = settle_actors(world);
    actors.push(token(
        world,
        compute_proceeds_pda(liquidation_id(), auction),
    ));
    actors.push(Actor::new(auction, liquidation_id()));
    actors
}

pub fn start_debt_auction(world: &mut World) -> Result<Vec<TransactionEvent>, LeeError> {
    let actors = start_debt_actors(world, ledger_of(world).next_debt_auction);
    send(
        world,
        ledger(liquidation_id()),
        &actors,
        &[],
        &LiquidationMessage::StartDebtAuction,
    )
}

pub fn bid_message(
    world: &World,
    auction: AccountId,
    pay: u128,
    minimum: u128,
    bought_to: AccountId,
    change_to: AccountId,
) -> LiquidationMessage {
    LiquidationMessage::Bid {
        auction,
        token_program_id: world.token,
        pay,
        minimum_collateral: minimum,
        collateral_to: bought_to,
        change_to,
    }
}

/// Every actor a bid on a debt auction reaches past the bidder's own account.
pub fn debt_bid_actors(world: &World, auction: AccountId) -> Vec<Actor> {
    vec![
        token(world, compute_proceeds_pda(liquidation_id(), auction)),
        Actor::new(auction, liquidation_id()),
        clock_actor(),
        token(world, definition_id(world)),
        token(world, house(liquidation_id()).account_id),
        token(world, protocol_token()),
        // Reached only by the bid that ends the auction.
        ledger(liquidation_id()),
    ]
}

/// A bid from `trader`, whose stablecoin holding signs, with the change back to it.
pub fn bid_for_debt(
    world: &mut World,
    id: u64,
    trader: &Trader,
    pay: u128,
    minimum: u128,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let auction = debt_auction_id(id);
    let mut actors = vec![
        token(world, trader.stable_id()),
        token(world, trader.protocol_id()),
    ];
    actors.extend(debt_bid_actors(world, auction));
    let (bought, change) = (trader.protocol_id(), trader.stable_id());
    let message = bid_message(world, auction, pay, minimum, bought, change);
    let root = Actor::new(trader.stable_id(), liquidation_id());
    send(world, root, &actors, &[&trader.stable], &message)
}

pub fn close_debt_auction(world: &mut World, id: u64) -> Result<Vec<TransactionEvent>, LeeError> {
    send(
        world,
        Actor::new(debt_auction_id(id), liquidation_id()),
        &[clock_actor(), ledger(liquidation_id())],
        &[],
        &LiquidationMessage::Close,
    )
}

// ── Surplus auctions ─────────────────────────────────────────────────────────────

pub fn surplus_lot_id(id: u64) -> AccountId {
    compute_surplus_auction_pda(liquidation_id(), id)
}

pub fn surplus_proceeds_id(id: u64) -> AccountId {
    compute_proceeds_pda(liquidation_id(), surplus_lot_id(id))
}

pub fn surplus_auction(world: &World, id: u64) -> SurplusAuction {
    match liquidation_state(world, surplus_lot_id(id)) {
        Some(LiquidationState::SurplusAuction(auction)) => auction,
        other => panic!("expected a surplus auction, got {other:?}"),
    }
}

/// Every actor `StartSurplusAuction` reaches past the ledger, for the auction `id`.
pub fn start_surplus_actors(world: &World, id: u64) -> Vec<Actor> {
    let mut actors = settle_actors(world);
    actors.extend([
        token(world, surplus_lot_id(id)),
        token(world, surplus_proceeds_id(id)),
        token(world, protocol_token()),
        Actor::new(surplus_lot_id(id), liquidation_id()),
    ]);
    actors
}

pub fn start_surplus_auction(world: &mut World) -> Result<Vec<TransactionEvent>, LeeError> {
    let actors = start_surplus_actors(world, ledger_of(world).next_surplus_auction);
    let root = ledger(liquidation_id());
    send(
        world,
        root,
        &actors,
        &[],
        &LiquidationMessage::StartSurplusAuction,
    )
}

/// Every actor a bid reaches past the bidder's own account and the two holdings it names. The
/// ledger is reached only by the bid that ends the auction.
pub fn surplus_bid_actors(world: &World, id: u64) -> Vec<Actor> {
    vec![
        token(world, surplus_proceeds_id(id)),
        Actor::new(surplus_lot_id(id), liquidation_id()),
        clock_actor(),
        token(world, protocol_token()),
        token(world, surplus_lot_id(id)),
        ledger(liquidation_id()),
    ]
}

/// A bid from `trader`, whose holding of protocol tokens signs, with the change back to it.
pub fn bid_for_surplus(
    world: &mut World,
    id: u64,
    trader: &Trader,
    pay: u128,
    minimum: u128,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let (bought, change) = (trader.stable_id(), trader.protocol_id());
    let message = bid_message(world, surplus_lot_id(id), pay, minimum, bought, change);
    send_surplus_bid(world, id, trader, &message)
}

pub fn send_surplus_bid(
    world: &mut World,
    id: u64,
    trader: &Trader,
    message: &LiquidationMessage,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let mut actors = vec![
        token(world, trader.protocol_id()),
        token(world, trader.stable_id()),
    ];
    actors.extend(surplus_bid_actors(world, id));
    let root = Actor::new(trader.protocol_id(), liquidation_id());
    send(world, root, &actors, &[&trader.protocol], message)
}

pub fn close_surplus_actors(world: &World, id: u64) -> Vec<Actor> {
    vec![
        clock_actor(),
        token(world, surplus_lot_id(id)),
        token(world, surplus_id(world)),
        ledger(liquidation_id()),
    ]
}

pub fn close_surplus_auction(
    world: &mut World,
    id: u64,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let actors = close_surplus_actors(world, id);
    let root = Actor::new(surplus_lot_id(id), liquidation_id());
    send(world, root, &actors, &[], &LiquidationMessage::Close)
}

// ── Collateral auctions ──────────────────────────────────────────────────────────

/// Every actor a bid on a collateral auction reaches past the bidder's own account.
pub fn collateral_bid_actors(world: &World, lot: AccountId) -> Vec<Actor> {
    vec![
        token(world, compute_proceeds_pda(liquidation_id(), lot)),
        Actor::new(lot, liquidation_id()),
        clock_actor(),
        token(world, definition_id(world)),
        token(world, lot),
        ledger(liquidation_id()),
    ]
}

pub fn bid_for_collateral(
    world: &mut World,
    lot: AccountId,
    trader: &Trader,
    pay: u128,
) -> Result<Vec<TransactionEvent>, LeeError> {
    let mut actors = vec![
        token(world, trader.stable_id()),
        token(world, trader.collateral_id()),
    ];
    actors.extend(collateral_bid_actors(world, lot));
    let (bought, change) = (trader.collateral_id(), trader.stable_id());
    let message = bid_message(world, lot, pay, 0, bought, change);
    let root = Actor::new(trader.stable_id(), liquidation_id());
    send(world, root, &actors, &[&trader.stable], &message)
}

// ── The books ────────────────────────────────────────────────────────────────────

/// All the stablecoin debt there is, at the rate of the last accrual and rounded up: what positions
/// owe, what open collateral auctions have left to cover, bad debt, and what the open debt auction
/// has left to raise.
pub fn all_debt(world: &World, lots: &[AccountId]) -> u128 {
    let engine = engine(world);
    let owed = mul_div_ceil(
        engine.fee.total_normalized_debt,
        engine.fee.accumulated_rate_at_last_accrual,
        FIXED_POINT_ONE,
    );
    let in_collateral_auctions: u128 = lots
        .iter()
        .filter_map(|lot| match liquidation_state(world, *lot) {
            Some(LiquidationState::Auction(auction)) => Some(auction),
            _ => None,
        })
        // An ended one has handed its shortfall to the ledger.
        .filter(|auction| auction.shortfall == 0)
        .map(|auction: Auction| auction.remaining_debt())
        .sum();
    let ledger = ledger_of(world);
    let in_debt_auctions: u128 = (0..ledger.next_debt_auction)
        .map(|id| debt_auction(world, id).remaining())
        .sum();
    owed + in_collateral_auctions + ledger.bad_debt + in_debt_auctions
}

/// The books after `transactions` of them: no stablecoin without a debt behind it, and every debt
/// has its stablecoin but for rounding, which always goes against the borrower. A transaction
/// rounds at most three times (an accrual, a loan's share, its repayment), by at most one unit at
/// the rates of these tests.
///
/// `burned` is what holders burned of their own.
#[track_caller]
pub fn assert_balanced(world: &World, lots: &[AccountId], transactions: u128, burned: u128) {
    let supply = total_supply(world, definition_id(world)) + burned;
    let debt = all_debt(world, lots);
    assert!(
        supply <= debt,
        "supply {supply} is more than the debt {debt} behind it"
    );
    assert!(
        debt - supply <= 3 * transactions + 1,
        "{} of debt has no stablecoin after {transactions} transactions",
        debt - supply
    );
    let ledger = ledger_of(world);
    assert_eq!(ledger.pending, None, "the ledger was left waiting");
    if let Some(last) = ledger.next_debt_auction.checked_sub(1) {
        let auction = debt_auction(world, last);
        assert_eq!(auction.pending, None, "the auction was left waiting");
        let open = auction.remaining() > 0;
        assert_eq!(
            ledger.debt_on_auction,
            if open { auction.debt_to_cover } else { 0 }
        );
    }
    if let Some(last) = ledger.next_surplus_auction.checked_sub(1) {
        let auction = surplus_auction(world, last);
        assert_eq!(auction.pending, None, "the auction was left waiting");
        let open = auction.remaining() > 0;
        assert_eq!(
            ledger.surplus_on_auction,
            if open { auction.lot } else { 0 }
        );
    }
}

/// The supply is exactly what these holdings have.
#[track_caller]
pub fn assert_held(world: &World, holdings: &[AccountId]) {
    let held: u128 = holdings
        .iter()
        .filter(|id| token_state(world, **id).is_some())
        .map(|id| holding_balance(world, *id))
        .sum();
    assert_eq!(held, total_supply(world, definition_id(world)));
}
