//! The liquidation program (RFP-014 spike) on LEZ's actor interface.
//!
//! `Liquidate`, in one transaction, depth first:
//!
//! 1. Anyone sends the house `Liquidate`. The house initializes the auction account's collateral
//!    holding under the auction's seed, then asks the host's engine to liquidate the position into
//!    it. The first message is a sync one to the holding, so the transaction must declare it and
//!    the collateral's credit lands in this transaction, never in a mailbox.
//! 2. The host checks the position, moves its collateral and replies to the house.
//! 3. The house opens the auction record on the same account. An auction that exists already
//!    fails the whole transaction.
//!
//! The house keeps nothing between the request and the reply: the reply names the holding, which
//! is the auction's account.

use lee_core::{
    account::Actor,
    program::{ReceiveInput, Response, SyncMessage},
};
pub use liquidation_core as core;
use liquidation_core::{
    compute_auction_pda, compute_auction_pda_seed, compute_house_pda, compute_house_pda_seed,
    Auction, House, Internal, LiquidationState, Message,
};
use program_revert::{require, revert, UnwrapOrRevert as _, INVALID_INPUT};
use stablecoin_core::LiquidationReply;

/// The guest entry point: [`Internal`] from this program's actors, the host's reply from the host
/// engine the house is configured with, then a [`Message`] from anyone else.
pub fn handle_message(input: &ReceiveInput) -> Response {
    if input.from_own_program() {
        let message: Internal = borsh::from_slice(&input.message)
            .unwrap_or_revert(INVALID_INPUT, "internal liquidation message must decode");
        return match message {
            Internal::InitializeHouse(house) => initialize_house(input, house),
            Internal::OpenAuction(auction) => open_auction(input, auction),
        };
    }
    let state = LiquidationState::decode(&input.pre_state);
    if let Some(LiquidationState::House(house)) = &state {
        if input.from == Some(house.host_engine()) {
            return liquidated(input);
        }
    }
    let message: Message = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "liquidation message must decode");
    match message {
        Message::Initialize {
            host_engine_id,
            host_program_id,
            token_program_id,
            collateral_definition_id,
        } => initialize(
            input,
            House {
                host_engine_id,
                host_program_id,
                token_program_id,
                collateral_definition_id,
            },
        ),
        Message::Liquidate { position, nonce } => {
            let Some(LiquidationState::House(house)) = state else {
                revert!(INVALID_INPUT, "this actor is not the house");
            };
            liquidate(input, &house, position, nonce)
        }
    }
}

/// At the program account, signed by it as a root message.
fn initialize(input: &ReceiveInput, house: House) -> Response {
    let program = input.receiver.program_account_id;
    require!(
        INVALID_INPUT,
        input.receiver.account_id == program && input.is_authorized() && input.from.is_none(),
        "only the program's own account may initialize it"
    );
    Response::keep_state().send(
        SyncMessage::new(house_actor(input), &Internal::InitializeHouse(house))
            .with_pda_seeds([compute_house_pda_seed()]),
    )
}

/// At the house, from the program account.
fn initialize_house(input: &ReceiveInput, house: House) -> Response {
    let program = input.receiver.program_account_id;
    require!(
        INVALID_INPUT,
        input.from == Some(Actor::new(program, program)) && input.receiver == house_actor(input),
        "only the program account may send this"
    );
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "the house is already initialized"
    );
    Response::set_state(LiquidationState::House(house).encode())
}

/// At the house, from anyone.
fn liquidate(
    input: &ReceiveInput,
    house: &House,
    position: lee_core::account::AccountId,
    nonce: u64,
) -> Response {
    let auction = compute_auction_pda(input.receiver.program_account_id, position, nonce);
    Response::keep_state()
        .send(
            SyncMessage::new(
                Actor::new(auction, house.token_program_id),
                &token_core::Message::InitializeHolding {
                    definition: house.collateral_definition_id,
                },
            )
            .with_pda_seeds([compute_auction_pda_seed(position, nonce)]),
        )
        .send_sync(
            house.host_engine(),
            &stablecoin_core::Message::Liquidate {
                position,
                collateral_to: auction,
            },
        )
}

/// At the house, from the host's engine: the collateral is in the auction's holding.
fn liquidated(input: &ReceiveInput) -> Response {
    let reply: LiquidationReply = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "the host's reply must decode");
    Response::keep_state().send_sync(
        Actor::new(reply.collateral_to, input.receiver.program_account_id),
        &Internal::OpenAuction(Auction {
            position: reply.position,
            collateral_amount: reply.collateral_seized,
            debt_to_cover: reply.debt_to_cover,
            redemption_price: reply.redemption_price,
            opened_at: reply.now,
        }),
    )
}

/// At the auction's account, from the house.
fn open_auction(input: &ReceiveInput, auction: Auction) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(house_actor(input)),
        "only the house may send this"
    );
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "this auction already exists"
    );
    Response::set_state(LiquidationState::Auction(auction).encode())
}

fn house_actor(input: &ReceiveInput) -> Actor {
    let program = input.receiver.program_account_id;
    Actor::new(compute_house_pda(program), program)
}
