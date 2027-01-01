//! The debt auction: newly minted protocol tokens for stablecoin, at a rate that rises.
//!
//! Not built yet: this is the interface the rest of the program calls.

use lee_core::{
    account::AccountId,
    program::{ReceiveInput, Response},
};
use liquidation_core::{AuctionTerms, Bid, DebtAuction, SystemTerms};
use program_revert::{revert, INVALID_INPUT};

/// At the ledger, which has checked that there is enough bad debt: add to `response`
/// what starts the auction `id`.
#[expect(dead_code, reason = "the ledger calls it once it is built")]
pub(crate) fn start(
    _input: &ReceiveInput,
    _response: Response,
    _terms: &SystemTerms,
    _auctions: &AuctionTerms,
    _id: u64,
) -> Response {
    not_built()
}

/// At the new auction, from the ledger: note it and ask for the time.
pub(crate) fn open(_input: &ReceiveInput, _auction: DebtAuction) -> Response {
    not_built()
}

/// At the auction, from a bidder's seat: park the bid and ask for the time.
pub(crate) fn bid(
    _input: &ReceiveInput,
    _auction: DebtAuction,
    _token_program_id: AccountId,
    _bid: Bid,
) -> Response {
    not_built()
}

/// At the auction, from anyone: ask for the time, to end it.
pub(crate) fn close(_input: &ReceiveInput, _auction: DebtAuction) -> Response {
    not_built()
}

/// At the auction, from the clock: do what was parked.
pub(crate) fn on_clock(_input: &ReceiveInput, _auction: DebtAuction) -> Response {
    not_built()
}

fn not_built() -> Response {
    revert!(INVALID_INPUT, "debt auctions are not built yet")
}
