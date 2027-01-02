//! Reads, previews and transaction plans for the auctions of the liquidation program: of seized
//! collateral, of surplus and of bad debt.
//!
//! Every amount comes from `liquidation_core` and `stablecoin_core`, the crates the deployed
//! programs are built from. What the programs keep private (which refusal comes first, how a feed's
//! price is accepted) is composed here from their public parts, and
//! `programs/integration_tests/tests/liquidation_ffi.rs` checks it against the real guests.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod chain;
mod deployment;
mod ffi;
mod found;
pub mod ids;
mod overview;
mod own;
pub mod pins;
mod plan;
mod preview;
mod price;
mod private;
mod reads;
mod sale;
mod scan;
mod system;

use std::fmt;

pub use deployment::{deployment, DeploymentRequest};
pub use found::{check, SURE_AFTER};
pub use overview::{overview, read_overview, OverviewRequest};
pub use own::{own_auctions, read_own_auctions, OwnAuctionsRequest};
pub use pins::{known, ProgramsRequest};
pub use preview::{
    bid, claim, liquidate, preview_bid, preview_claim, preview_liquidate, Bid, BidRequest,
    ClaimRequest, LiquidateRequest,
};
pub use price::{preview_price, update_price, PriceRequest, PriceStep};
pub use private::{
    move_tokens, prepare, preview_move, preview_prepare, Asset, MoveRequest, PrepareRequest,
    PrivateAccount, PrivateState, WithPrivate,
};
pub use reads::{
    holdings, nonces, program, read_holdings, receipt, HoldingsRequest, ProgramRequest,
};
pub use scan::{advance, sync, Cursor, SyncRequest};
use serde_json::Value;
pub use system::{
    close, preview_close, preview_settle, preview_start, read_system, settle, start, system,
    CloseRequest, StartRequest, SystemAuction, SystemRequest,
};

pub type LiquidationResult<T = Value> = Result<T, LiquidationError>;

/// A stable error code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiquidationError(pub &'static str);

impl fmt::Display for LiquidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for LiquidationError {}
