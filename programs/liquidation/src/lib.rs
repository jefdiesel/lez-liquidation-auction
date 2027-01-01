//! The liquidation program (RFP-014 demo) on LEZ's actor interface.
//!
//! `Liquidate`, in one transaction, depth first ([`liquidate`]):
//!
//! 1. Anyone sends the house `Liquidate`. The house initializes the auction's two token holdings
//!    under their seeds, prepares the auction, asks the host's engine to liquidate the position
//!    into the holding, and last makes the auction assert that it opened.
//! 2. The host checks the position by its own rules, moves its collateral and replies to the house,
//!    which tells the auction.
//! 3. The auction reads the price feed. A price it cannot use fails the whole transaction, so the
//!    position keeps its collateral: that is the pause. Otherwise it opens at that price and pays
//!    the liquidator.
//!
//! `Bid` ([`bid`]) and `Claim` ([`claim`]) start at the sender's own account, which never gets an
//! answer: a private transaction predicts every public reply to a private actor, and a reply that
//! depends on the clock would break it.
//!
//! The house keeps nothing between messages, and each auction has its own state, lot and
//! proceeds holding, so auctions share nothing.
//!
//! Trust rests on the sender, checked in this order by [`handle_message`]: [`Internal`] messages
//! only from this program's actors, and each receiver checks which one; the clock's reply only from
//! `clock_actor()`; the host's and the price feed's replies only from the actors the house is
//! configured with; then a [`Message`] from anyone else.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response},
};
pub use liquidation_core as core;
use liquidation_core::{
    auction::DiscountSchedule, compute_house_pda, compute_ledger_pda, Auction, AuctionTerms, House,
    Internal, Ledger, LedgerStep, LiquidationState, Message, Opening, PriceSchedule,
};
use program_revert::{revert, UnwrapOrRevert as _, INVALID_INPUT};

mod bid;
mod claim;
mod debt_auction;
mod initialize;
mod ledger;
mod liquidate;
mod surplus_auction;
#[cfg(test)]
mod test_utils;

/// The guest entry point.
pub fn handle_message(input: &ReceiveInput) -> Response {
    if input.from_own_program() {
        return handle_internal(input);
    }
    let state = LiquidationState::decode(&input.pre_state);
    match &state {
        Some(LiquidationState::House(house)) if input.from == Some(house.host_engine()) => {
            return liquidate::on_host_reply(input, house);
        }
        Some(LiquidationState::Opening(opening))
            if input.from == Some(opening.house.price_feed()) =>
        {
            return liquidate::on_price(input, opening);
        }
        Some(LiquidationState::Auction(auction))
            if input.from == Some(clock_core::clock_actor()) =>
        {
            return bid::on_clock(input, auction.clone());
        }
        Some(LiquidationState::SurplusAuction(auction))
            if input.from == Some(clock_core::clock_actor()) =>
        {
            return surplus_auction::on_clock(input, auction.clone());
        }
        Some(LiquidationState::DebtAuction(auction))
            if input.from == Some(clock_core::clock_actor()) =>
        {
            return debt_auction::on_clock(input, auction.clone());
        }
        Some(LiquidationState::Ledger(ledger))
            if input
                .from
                .is_some_and(|from| from.program_account_id == ledger.terms.token_program_id) =>
        {
            return ledger::on_token_reply(input, ledger.clone());
        }
        _ => {}
    }
    let message: Message = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "liquidation message must decode");
    match message {
        Message::Initialize {
            host_engine_id,
            host_program_id,
            token_program_id,
            collateral_definition_id,
            stablecoin_definition_id,
            price_feed_id,
            price_feed_program_id,
            maximum_price_age_milliseconds,
            initial_discount,
            discount_per_millisecond,
            maximum_discount,
            reward_ratio,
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
        } => initialize::initialize(
            input,
            House {
                host_engine_id,
                host_program_id,
                token_program_id,
                collateral_definition_id,
                stablecoin_definition_id,
                price_feed_id,
                price_feed_program_id,
                maximum_price_age_milliseconds,
                discount: DiscountSchedule {
                    initial_discount,
                    discount_per_millisecond,
                    maximum_discount,
                },
                reward_ratio,
            },
            protocol_token_definition_id,
            AuctionTerms {
                protocol_token_definition_id: protocol_token_definition_id.unwrap_or_default(),
                surplus_threshold,
                surplus_lot,
                surplus_price: PriceSchedule {
                    initial_price: surplus_initial_price,
                    step_ratio: surplus_step_ratio,
                    step_milliseconds: surplus_step_milliseconds,
                    limit: surplus_price_floor,
                },
                debt_lot,
                debt_price: PriceSchedule {
                    initial_price: debt_initial_price,
                    step_ratio: debt_step_ratio,
                    step_milliseconds: debt_step_milliseconds,
                    limit: debt_price_cap,
                },
            },
        ),
        Message::Liquidate {
            position,
            nonce,
            reward_to,
        } => {
            let Some(LiquidationState::House(house)) = state else {
                revert!(INVALID_INPUT, "this actor is not the house");
            };
            liquidate::liquidate(input, house, position, nonce, reward_to)
        }
        Message::Bid {
            auction,
            token_program_id,
            pay,
            minimum_collateral,
            collateral_to,
            change_to,
        } => bid::pay_and_bid(
            input,
            auction,
            token_program_id,
            liquidation_core::Bid {
                pay,
                minimum_collateral,
                collateral_to,
                change_to,
            },
        ),
        Message::Claim { auction, to } => claim::claim(input, auction, to),
        Message::Settle => ledger::begin(ledger_state(input), LedgerStep::Settle),
        Message::StartSurplusAuction => {
            ledger::begin(ledger_state(input), LedgerStep::StartSurplusAuction)
        }
        Message::StartDebtAuction => {
            ledger::begin(ledger_state(input), LedgerStep::StartDebtAuction)
        }
        Message::Close => match state {
            Some(LiquidationState::SurplusAuction(auction)) => {
                surplus_auction::close(input, auction)
            }
            Some(LiquidationState::DebtAuction(auction)) => debt_auction::close(input, auction),
            Some(
                LiquidationState::House(_)
                | LiquidationState::Opening(_)
                | LiquidationState::Auction(_)
                | LiquidationState::Ledger(_),
            )
            | None => revert!(INVALID_INPUT, "this account has no surplus or debt auction"),
        },
    }
}

/// A message only this program's code can have sent.
fn handle_internal(input: &ReceiveInput) -> Response {
    let message: Internal = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "internal liquidation message must decode");
    match message {
        Internal::InitializeHouse(house) => initialize::initialize_house(input, house),
        Internal::Prepare(opening) => liquidate::prepare(input, opening),
        Internal::Seized { position, seizure } => liquidate::seized(input, position, seizure),
        Internal::AssertOpened => liquidate::assert_opened(input),
        Internal::Bid {
            token_program_id,
            bid,
        } => match LiquidationState::decode(&input.pre_state) {
            Some(LiquidationState::SurplusAuction(auction)) => {
                surplus_auction::bid(input, auction, token_program_id, bid)
            }
            Some(LiquidationState::DebtAuction(auction)) => {
                debt_auction::bid(input, auction, token_program_id, bid)
            }
            Some(
                LiquidationState::House(_)
                | LiquidationState::Opening(_)
                | LiquidationState::Auction(_)
                | LiquidationState::Ledger(_),
            )
            | None => bid::bid(input, token_program_id, bid),
        },
        Internal::Claim { to } => claim::claimed(input, to),
        Internal::InitializeLedger(terms) => ledger::initialize_ledger(input, terms),
        Internal::OpenSurplusAuction(auction) => surplus_auction::open(input, auction),
        Internal::OpenDebtAuction(auction) => debt_auction::open(input, auction),
        Internal::ReportShortfall {
            position,
            nonce,
            shortfall,
        } => ledger::report_shortfall(input, ledger_state(input), position, nonce, shortfall),
        Internal::CancelBadDebt { amount } => ledger::cancel_bad_debt(input, amount),
        Internal::ReleaseSurplus { to, amount } => ledger::release_surplus(input, to, amount),
        Internal::SurplusAuctionEnded { id } => {
            ledger::surplus_auction_ended(input, ledger_state(input), id)
        }
        Internal::DebtAuctionEnded { id, debt_returned } => {
            ledger::debt_auction_ended(input, ledger_state(input), id, debt_returned)
        }
        Internal::AssertTokenChecked => ledger::assert_token_checked(input, &ledger_state(input)),
    }
}

/// The program's own account id: the header account every PDA derives from.
fn program_id(input: &ReceiveInput) -> AccountId {
    input.receiver.program_account_id
}

/// This program's actor on `account_id`.
fn own_actor(input: &ReceiveInput, account_id: AccountId) -> Actor {
    Actor::new(account_id, program_id(input))
}

fn house_actor(input: &ReceiveInput) -> Actor {
    own_actor(input, compute_house_pda(program_id(input)))
}

fn ledger_actor(input: &ReceiveInput) -> Actor {
    own_actor(input, compute_ledger_pda(program_id(input)))
}

/// # Failures
/// - `"this actor is not the ledger"`.
fn ledger_state(input: &ReceiveInput) -> Ledger {
    match LiquidationState::decode(&input.pre_state) {
        Some(LiquidationState::Ledger(ledger)) => ledger,
        Some(
            LiquidationState::House(_)
            | LiquidationState::Opening(_)
            | LiquidationState::Auction(_)
            | LiquidationState::SurplusAuction(_)
            | LiquidationState::DebtAuction(_),
        )
        | None => revert!(INVALID_INPUT, "this actor is not the ledger"),
    }
}

/// The receiver's open or ended collateral auction.
///
/// # Failures
/// - `"this account has no auction"` for any other state, one still opening included.
fn auction_state(input: &ReceiveInput) -> Auction {
    match LiquidationState::decode(&input.pre_state) {
        Some(LiquidationState::Auction(auction)) => auction,
        Some(
            LiquidationState::House(_)
            | LiquidationState::Opening(_)
            | LiquidationState::Ledger(_)
            | LiquidationState::SurplusAuction(_)
            | LiquidationState::DebtAuction(_),
        )
        | None => revert!(INVALID_INPUT, "this account has no auction"),
    }
}

fn save_auction(auction: Auction) -> Response {
    Response::set_state(LiquidationState::Auction(auction).encode())
}

fn save_opening(opening: Opening) -> Response {
    Response::set_state(LiquidationState::Opening(opening).encode())
}
