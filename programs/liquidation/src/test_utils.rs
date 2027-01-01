//! Fixtures for the handler tests: one hand-built `ReceiveInput` per message, compared against the
//! expected `Response`. Conversations between actors are covered by the integration tests.

pub(crate) use borsh::BorshSerialize;
pub(crate) use lee_core::{
    account::{AccountId, Actor, ActorState},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    auction::{DiscountSchedule, ONE},
    compute_auction_pda, compute_house_pda, compute_ledger_pda, compute_proceeds_pda, AuctionTerms,
    Ledger, PriceSchedule, SystemTerms,
};
pub(crate) use liquidation_core::{
    Auction, Bid, House, Internal, LiquidationState, Message, Opening,
};

use crate::handle_message;

pub(crate) const LIQUIDATION: AccountId = AccountId::new([0xAA; 32]);
pub(crate) const TOKEN: AccountId = AccountId::new([0xBB; 32]);
pub(crate) const HOST: AccountId = AccountId::new([0xCC; 32]);
pub(crate) const FEED_PROGRAM: AccountId = AccountId::new([0xDD; 32]);

pub(crate) const OWNER: AccountId = AccountId::new([1; 32]);
pub(crate) const KEEPER: AccountId = AccountId::new([2; 32]);
pub(crate) const BIDDER: AccountId = AccountId::new([3; 32]);
pub(crate) const COLLATERAL_DEFINITION: AccountId = AccountId::new([4; 32]);
pub(crate) const STABLECOIN_DEFINITION: AccountId = AccountId::new([5; 32]);
pub(crate) const FEED: AccountId = AccountId::new([6; 32]);
pub(crate) const HOST_ENGINE: AccountId = AccountId::new([7; 32]);
pub(crate) const PROTOCOL_TOKEN: AccountId = AccountId::new([8; 32]);
pub(crate) const NONCE: u64 = 9;

/// The liquidation program's actor on `account_id`.
pub(crate) fn own(account_id: AccountId) -> Actor {
    Actor::new(account_id, LIQUIDATION)
}

pub(crate) fn token(account_id: AccountId) -> Actor {
    Actor::new(account_id, TOKEN)
}

pub(crate) fn house_actor() -> Actor {
    own(compute_house_pda(LIQUIDATION))
}

pub(crate) fn ledger_actor() -> Actor {
    own(compute_ledger_pda(LIQUIDATION))
}

pub(crate) fn auction_id() -> AccountId {
    compute_auction_pda(LIQUIDATION, OWNER, NONCE)
}

pub(crate) fn auction_actor() -> Actor {
    own(auction_id())
}

pub(crate) fn proceeds() -> Actor {
    token(compute_proceeds_pda(LIQUIDATION, auction_id()))
}

pub(crate) fn host() -> Actor {
    Actor::new(HOST_ENGINE, HOST)
}

pub(crate) fn feed() -> Actor {
    Actor::new(FEED, FEED_PROGRAM)
}

/// 2 % at the start, 1 % more a second, 10 % at most; the liquidator gets 5 %.
pub(crate) fn house() -> House {
    House {
        host_engine_id: HOST_ENGINE,
        host_program_id: HOST,
        token_program_id: TOKEN,
        collateral_definition_id: COLLATERAL_DEFINITION,
        stablecoin_definition_id: STABLECOIN_DEFINITION,
        price_feed_id: FEED,
        price_feed_program_id: FEED_PROGRAM,
        maximum_price_age_milliseconds: 10_000,
        discount: DiscountSchedule {
            initial_discount: ONE / 50,
            discount_per_millisecond: ONE / 100_000,
            maximum_discount: ONE / 10,
        },
        reward_ratio: ONE / 20,
    }
}

/// Lots of 100 and 50 stablecoin. A surplus auction starts at 8 protocol tokens for each and halves
/// every second down to 1; a debt auction starts at 1 and doubles every second up to 8.
pub(crate) fn auction_terms() -> AuctionTerms {
    AuctionTerms {
        protocol_token_definition_id: PROTOCOL_TOKEN,
        surplus_threshold: 1_000,
        surplus_lot: 100,
        surplus_price: PriceSchedule {
            initial_price: 8 * ONE,
            step_ratio: ONE / 2,
            step_milliseconds: 1_000,
            limit: ONE,
        },
        debt_lot: 50,
        debt_price: PriceSchedule {
            initial_price: ONE,
            step_ratio: 2 * ONE,
            step_milliseconds: 1_000,
            limit: 8 * ONE,
        },
    }
}

pub(crate) fn system_terms() -> SystemTerms {
    SystemTerms {
        host_engine_id: HOST_ENGINE,
        host_program_id: HOST,
        token_program_id: TOKEN,
        stablecoin_definition_id: STABLECOIN_DEFINITION,
        surplus_holding_id: stablecoin_core::compute_surplus_holding_pda(HOST),
        auctions: Some(auction_terms()),
    }
}

pub(crate) fn ledger() -> Ledger {
    Ledger {
        terms: system_terms(),
        bad_debt: 0,
        debt_on_auction: 0,
        surplus_on_auction: 0,
        next_surplus_auction: 0,
        next_debt_auction: 0,
        pending: None,
    }
}

pub(crate) fn opening(seizure: Option<liquidation_core::Seizure>) -> Opening {
    Opening {
        house: house(),
        position: OWNER,
        nonce: NONCE,
        reward_to: KEEPER,
        seizure,
    }
}

/// Opened at 1,000 ms at 1.25 collateral per stablecoin: 950 of 1,000 collateral for 600 of debt.
pub(crate) fn auction() -> Auction {
    Auction {
        position: OWNER,
        nonce: NONCE,
        host_program_id: HOST,
        token_program_id: TOKEN,
        discount: house().discount,
        starting_price: ONE / 4 * 5,
        opened_at: 1_000,
        collateral_seized: 1_000,
        reward: 50,
        collateral_sold: 0,
        collateral_claimed: 0,
        debt_to_cover: 600,
        debt_covered: 0,
        shortfall: 0,
        pending: None,
    }
}

/// The same with its debt covered and 185 collateral left.
pub(crate) fn ended() -> Auction {
    Auction {
        collateral_sold: 765,
        debt_covered: 600,
        ..auction()
    }
}

/// Runs `message` at `receiver`; `is_authorized` gives the delivery a grant over the receiver.
pub(crate) fn run<M: BorshSerialize>(
    receiver: Actor,
    from: Option<Actor>,
    is_authorized: bool,
    pre: Option<&LiquidationState>,
    message: &M,
) -> Response {
    let grants: &[Actor] = if is_authorized { &[receiver] } else { &[] };
    run_granted(receiver, from, grants, pre, message)
}

/// Runs `message` at `receiver`, whose delivery carries `grants`.
pub(crate) fn run_granted<M: BorshSerialize>(
    receiver: Actor,
    from: Option<Actor>,
    grants: &[Actor],
    pre: Option<&LiquidationState>,
    message: &M,
) -> Response {
    handle_message(&ReceiveInput {
        receiver,
        from,
        grants: grants.iter().copied().collect(),
        pre_state: ActorState::from(pre.map(LiquidationState::encode).unwrap_or_default()),
        message: borsh::to_vec(message).expect("test message encodes"),
    })
}

/// Decodes the auction the response saves.
pub(crate) fn saved_auction(response: &Response) -> Auction {
    let state = response.post_state.clone().expect("state is set");
    match LiquidationState::decode(&state) {
        Some(LiquidationState::Auction(auction)) => auction,
        other => panic!("expected an auction, got {other:?}"),
    }
}

/// What `act` is refused with. A literal text panics as `&str`, a formatted one as `String`.
pub(crate) fn refusal(act: impl Fn() -> Response) -> String {
    let refused =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(act)).expect_err("it is refused");
    match refused.downcast::<String>() {
        Ok(text) => *text,
        Err(other) => (*other.downcast::<&str>().expect("a refusal has a text")).to_owned(),
    }
}
