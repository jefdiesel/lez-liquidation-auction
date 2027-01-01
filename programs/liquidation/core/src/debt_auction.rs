//! The debt auction: newly minted protocol tokens for stablecoin, which is burned.

use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::account::AccountId;
use serde::{Deserialize, Serialize};

use crate::{price::PriceSchedule, AuctionStep};

/// A fixed amount of bad debt to raise, for a number of protocol tokens per stablecoin that rises.
/// It ends when the debt is covered, or when it is closed at the cap and what is left goes back to
/// the ledger's bad debt.
///
/// Tokens are minted to a bidder when the bid settles, never before. The proceeds holding
/// (`compute_proceeds_pda`) takes the stablecoin on its way to the burn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct DebtAuction {
    pub id: u64,
    pub token_program_id: AccountId,
    pub protocol_token_definition_id: AccountId,
    pub price: PriceSchedule,
    /// The clock's time of the start, in Unix milliseconds.
    pub opened_at: u64,
    pub debt_to_cover: u128,
    /// Stablecoin paid and burned.
    pub debt_covered: u128,
    /// Protocol tokens minted to bidders.
    pub minted: u128,
    /// Debt that went back to the ledger when it was closed.
    pub debt_returned: u128,
    /// What waits for the clock; `None` between transactions.
    pub pending: Option<AuctionStep>,
}

impl DebtAuction {
    /// Debt still to cover. Zero: the auction is over.
    ///
    /// # Panics
    /// If more was covered than owed, which no message does.
    #[must_use]
    pub fn remaining(&self) -> u128 {
        self.debt_to_cover
            .checked_sub(self.debt_covered)
            .and_then(|left| left.checked_sub(self.debt_returned))
            .expect("a debt auction covers at most its debt")
    }
}
