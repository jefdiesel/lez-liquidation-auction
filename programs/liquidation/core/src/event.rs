//! Events of the ledger and the two system auctions, emitted by the actor whose state changed. The
//! indexer records the emitting program, not the account, so every event names its account.

use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::{account::AccountId, program::ProgramEvent};
use risc0_zkvm::sha::{Impl, Sha256 as _};

#[cfg_attr(feature = "idl", spel_attrs::event)]
pub trait LiquidationEvent: BorshSerialize {
    const NAME: &'static str;

    #[must_use]
    fn to_program_event(&self) -> ProgramEvent {
        ProgramEvent {
            selector: selector(Self::NAME),
            data: borsh::to_vec(self).expect("borsh serialization is infallible"),
        }
    }
}

/// `sha256("liquidation::<name>")[..8]`, the LEZ selector convention.
#[must_use]
pub fn selector(name: &str) -> [u8; 8] {
    *Impl::hash_bytes(format!("liquidation::{name}").as_bytes())
        .as_bytes()
        .first_chunk::<8>()
        .expect("a sha256 digest has 32 bytes")
}

/// Emitted by the ledger: a collateral auction ended without covering its debt.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ShortfallReported {
    pub auction: AccountId,
    pub shortfall: u128,
    /// The ledger's bad debt after it.
    pub bad_debt: u128,
}

impl LiquidationEvent for ShortfallReported {
    const NAME: &'static str = "ShortfallReported";
}

/// Emitted by the ledger: surplus was burned against bad debt.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct BadDebtSettled {
    pub amount: u128,
    pub bad_debt: u128,
}

impl LiquidationEvent for BadDebtSettled {
    const NAME: &'static str = "BadDebtSettled";
}

/// Emitted by a surplus auction once it has the time.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct SurplusAuctionOpened {
    pub auction: AccountId,
    pub id: u64,
    pub lot: u128,
    pub opened_at: u64,
}

impl LiquidationEvent for SurplusAuctionOpened {
    const NAME: &'static str = "SurplusAuctionOpened";
}

/// Emitted by a surplus auction for every bid.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct SurplusSold {
    pub auction: AccountId,
    pub stablecoin_sold: u128,
    pub tokens_burned: u128,
    pub remaining: u128,
}

impl LiquidationEvent for SurplusSold {
    const NAME: &'static str = "SurplusSold";
}

/// Emitted by a surplus auction that was closed at its floor.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct SurplusAuctionClosed {
    pub auction: AccountId,
    pub stablecoin_returned: u128,
}

impl LiquidationEvent for SurplusAuctionClosed {
    const NAME: &'static str = "SurplusAuctionClosed";
}

/// Emitted by a debt auction once it has the time.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DebtAuctionOpened {
    pub auction: AccountId,
    pub id: u64,
    pub debt_to_cover: u128,
    pub opened_at: u64,
}

impl LiquidationEvent for DebtAuctionOpened {
    const NAME: &'static str = "DebtAuctionOpened";
}

/// Emitted by a debt auction for every bid.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DebtCovered {
    pub auction: AccountId,
    pub stablecoin_burned: u128,
    pub tokens_minted: u128,
    pub remaining: u128,
}

impl LiquidationEvent for DebtCovered {
    const NAME: &'static str = "DebtCovered";
}

/// Emitted by a debt auction that was closed at its cap.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DebtAuctionClosed {
    pub auction: AccountId,
    pub debt_returned: u128,
}

impl LiquidationEvent for DebtAuctionClosed {
    const NAME: &'static str = "DebtAuctionClosed";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_has_its_own_selector() {
        let names = [
            ShortfallReported::NAME,
            BadDebtSettled::NAME,
            SurplusAuctionOpened::NAME,
            SurplusSold::NAME,
            SurplusAuctionClosed::NAME,
            DebtAuctionOpened::NAME,
            DebtCovered::NAME,
            DebtAuctionClosed::NAME,
        ];
        let selectors: std::collections::HashSet<_> = names.iter().map(|n| selector(n)).collect();
        assert_eq!(selectors.len(), names.len());
    }
}
