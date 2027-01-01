//! The ledger: bad debt in, and out again through the surplus or a debt auction.

use lee_core::program::{ReceiveInput, Response};
use liquidation_core::{Ledger, LedgerStep, LiquidationState, SystemTerms};
use program_revert::{require, revert, INVALID_INPUT};

use crate::{ledger_actor, own_actor, program_id};

/// At the ledger, from the program account.
///
/// # Failures
/// - `"only the program account may send this"`.
/// - `"the ledger is already initialized"`.
pub(crate) fn initialize_ledger(input: &ReceiveInput, terms: SystemTerms) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, program_id(input)))
            && input.receiver == ledger_actor(input),
        "only the program account may send this"
    );
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "the ledger is already initialized"
    );
    save(Ledger {
        terms,
        bad_debt: 0,
        debt_on_auction: 0,
        surplus_on_auction: 0,
        next_surplus_auction: 0,
        next_debt_auction: 0,
        pending: None,
    })
}

/// At the ledger, from anyone: park `step`, have the host mint its fees and ask the
/// surplus holding what it has.
pub(crate) fn begin(_input: &ReceiveInput, _ledger: Ledger, _step: LedgerStep) -> Response {
    revert!(INVALID_INPUT, "the ledger is not built yet")
}

/// At the ledger, from an account of the token program: the state that was asked for with
/// `token_core::Message::ReadState`.
pub(crate) fn on_token_reply(_input: &ReceiveInput, _ledger: Ledger) -> Response {
    revert!(INVALID_INPUT, "the ledger is not built yet")
}

pub(crate) fn save(ledger: Ledger) -> Response {
    Response::set_state(LiquidationState::Ledger(ledger).encode())
}
