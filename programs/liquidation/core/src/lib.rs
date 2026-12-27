//! Core types for the liquidation program (RFP-014 spike): actor state, messages and addresses.
//!
//! Two actors carry state: the house (the configuration, on one PDA, and the only actor the host
//! accepts liquidations from) and an auction (on a PDA of the position and a nonce the caller
//! picks). An auction's account is also the collateral holding of its lot, under the token
//! program, so each lot is held apart.
//!
//! State and messages are Borsh, and every enum is append-only.

use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::{
    account::{AccountId, Actor},
    program::PdaSeed,
};
use risc0_zkvm::sha::{Impl, Sha256 as _};
use serde::{Deserialize, Serialize};

const HOUSE_PDA_DOMAIN: &[u8] = b"LIQUIDATION__HOUSE______________";
const AUCTION_PDA_DOMAIN: &[u8] = b"LIQUIDATION__AUCTION____________";

/// The liquidation program's state on one account. Empty bytes mean "nothing here yet".
#[cfg_attr(feature = "idl", spel_attrs::state)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub enum LiquidationState {
    House(House),
    Auction(Auction),
}

impl House {
    #[must_use]
    pub const fn host_engine(&self) -> Actor {
        Actor::new(self.host_engine_id, self.host_program_id)
    }
}

impl LiquidationState {
    /// Decodes an actor state; `None` for an empty one.
    ///
    /// # Panics
    /// If the bytes are not a `LiquidationState`. Only this program writes its actors' state.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.is_empty() {
            return None;
        }
        Some(borsh::from_slice(bytes).expect("liquidation state must decode"))
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        borsh::to_vec(self).expect("borsh serialization is infallible")
    }
}

/// The host this instance liquidates for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct House {
    /// The host's engine actor: it receives `Liquidate`, and only its reply opens an auction.
    pub host_engine_id: AccountId,
    pub host_program_id: AccountId,
    /// The token program of the host's collateral.
    pub token_program_id: AccountId,
    pub collateral_definition_id: AccountId,
}

/// One seized lot. The spike opens it and takes no bids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct Auction {
    /// The position's account in the host.
    pub position: AccountId,
    /// Collateral seized into this auction's holding.
    pub collateral_amount: u128,
    /// Stablecoin the auction has to raise and burn.
    pub debt_to_cover: u128,
    /// Collateral per stablecoin at the liquidation, on the host's fixed-point scale.
    pub redemption_price: u128,
    /// The clock's time of the liquidation, in Unix milliseconds.
    pub opened_at: u64,
}

/// Messages anyone may send.
#[cfg_attr(feature = "idl", spel_attrs::message)]
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum Message {
    /// At the program account, signed by it, root only: create the house.
    Initialize {
        host_engine_id: AccountId,
        host_program_id: AccountId,
        token_program_id: AccountId,
        collateral_definition_id: AccountId,
    },
    /// At the house, from anyone, no signature: liquidate the host's `position` into the auction
    /// `compute_auction_pda(position, nonce)`, which must not exist yet.
    Liquidate { position: AccountId, nonce: u64 },
}

/// Messages only this program's actors send each other.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum Internal {
    /// Program account to house.
    InitializeHouse(House),
    /// House to auction.
    OpenAuction(Auction),
}

#[must_use]
pub fn compute_house_pda_seed() -> PdaSeed {
    hash_seed(&[HOUSE_PDA_DOMAIN])
}

#[must_use]
pub fn compute_house_pda(program_id: AccountId) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_house_pda_seed())
}

/// Hash input: domain (32 bytes) || position (32 bytes) || nonce (8 bytes, little-endian).
#[must_use]
pub fn compute_auction_pda_seed(position: AccountId, nonce: u64) -> PdaSeed {
    hash_seed(&[
        AUCTION_PDA_DOMAIN,
        &position.to_bytes(),
        &nonce.to_le_bytes(),
    ])
}

#[must_use]
pub fn compute_auction_pda(program_id: AccountId, position: AccountId, nonce: u64) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_auction_pda_seed(position, nonce))
}

fn hash_seed(parts: &[&[u8]]) -> PdaSeed {
    PdaSeed::new(
        *Impl::hash_bytes(&parts.concat())
            .as_bytes()
            .first_chunk::<32>()
            .expect("a sha256 digest has 32 bytes"),
    )
}
