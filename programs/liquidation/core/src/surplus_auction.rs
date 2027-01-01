//! The surplus auction: stablecoin fees for protocol tokens, which are burned.

use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::account::AccountId;
use serde::{Deserialize, Serialize};

use crate::{price::PriceSchedule, AuctionStep};

/// One lot of stablecoin on sale, at a price in protocol tokens that falls. It ends when the lot is
/// sold, or when it is closed at the floor and what is left goes back to the surplus.
///
/// Its account is also the stablecoin holding of the lot, and its proceeds holding
/// (`compute_proceeds_pda`) takes the protocol tokens on their way to the burn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct SurplusAuction {
    pub id: u64,
    pub token_program_id: AccountId,
    pub protocol_token_definition_id: AccountId,
    /// Where an unsold rest goes back to.
    pub surplus_holding_id: AccountId,
    pub price: PriceSchedule,
    /// The clock's time of the start, in Unix milliseconds.
    pub opened_at: u64,
    /// Stablecoin it started with.
    pub lot: u128,
    pub sold: u128,
    /// Protocol tokens paid and burned.
    pub raised: u128,
    /// Stablecoin that went back to the surplus when it was closed.
    pub returned: u128,
    /// What waits for the clock; `None` between transactions.
    pub pending: Option<AuctionStep>,
}

impl SurplusAuction {
    /// Stablecoin still on sale. Zero: the auction is over.
    ///
    /// # Panics
    /// If more went out than came in, which no message does.
    #[must_use]
    pub fn remaining(&self) -> u128 {
        self.lot
            .checked_sub(self.sold)
            .and_then(|left| left.checked_sub(self.returned))
            .expect("a surplus auction gives out at most its lot")
    }
}
