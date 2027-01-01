//! The ledger: what the protocol owes and may sell. One per house, on its own PDA.

use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::account::{AccountId, Actor};
use serde::{Deserialize, Serialize};

use crate::price::PriceSchedule;

/// The bad debt of a house, and the two kinds of auction that deal with it and with the surplus.
///
/// Every shortfall is in exactly one place: in `bad_debt`, in the open debt auction
/// (`DebtAuction::remaining`), or gone with the stablecoin that was burned for it. `Settle` only
/// touches the first, so it never takes away what an auction is raising.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct Ledger {
    pub terms: SystemTerms,
    /// Stablecoin in circulation that nothing backs and no debt auction is raising.
    pub bad_debt: u128,
    /// What the open debt auction was started with, zero when none is open: one runs at a time. It
    /// includes what its bids have burned, until the auction ends.
    pub debt_on_auction: u128,
    /// The same for the surplus auction: the stablecoin it was started with.
    pub surplus_on_auction: u128,
    /// The id the next auction of each kind gets. They count up from 0, so every auction's
    /// address can be computed; the one before is the latest.
    pub next_surplus_auction: u64,
    pub next_debt_auction: u64,
    /// The step waiting for an answer of the token program; `None` between transactions.
    pub pending: Option<LedgerStep>,
}

/// What the ledger works with. Written once, by `Message::Initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct SystemTerms {
    /// The host's engine, asked to mint the fees that have accrued before the surplus is read.
    pub host_engine_id: AccountId,
    pub host_program_id: AccountId,
    pub token_program_id: AccountId,
    pub stablecoin_definition_id: AccountId,
    /// The host's holding that its fees are minted to.
    pub surplus_holding_id: AccountId,
    /// `None`: no protocol token, so no surplus and no debt auction. Bad debt then waits for fees.
    pub auctions: Option<AuctionTerms>,
}

impl SystemTerms {
    #[must_use]
    pub const fn host_engine(&self) -> Actor {
        Actor::new(self.host_engine_id, self.host_program_id)
    }

    /// The only actor whose answer the ledger takes for the surplus.
    #[must_use]
    pub const fn surplus_holding(&self) -> Actor {
        Actor::new(self.surplus_holding_id, self.token_program_id)
    }
}

/// The terms of the two system auctions.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub struct AuctionTerms {
    /// The protocol token, of the same token program. `Message::Initialize` checks that the house
    /// (`compute_house_pda`) is its mint authority; this program never hands that on.
    pub protocol_token_definition_id: AccountId,
    /// Stablecoin that stays in the surplus holding as a cushion.
    pub surplus_threshold: u128,
    /// Stablecoin one surplus auction sells.
    pub surplus_lot: u128,
    /// Falls.
    pub surplus_price: PriceSchedule,
    /// Stablecoin one debt auction raises.
    pub debt_lot: u128,
    /// Rises. Its limit is the most one stablecoin ever buys, however small the bid. So an auction
    /// mints at most `debt_lot × limit`, and only for a `debt_lot` that was paid and burned.
    pub debt_price: PriceSchedule,
}

/// What the ledger does once the token program has answered.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub enum LedgerStep {
    /// The protocol token's definition has to name the house as its mint authority.
    CheckProtocolToken,
    // The surplus holding's balance decides what these do.
    Settle,
    StartSurplusAuction,
    StartDebtAuction,
}
