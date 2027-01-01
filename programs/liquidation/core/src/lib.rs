//! Core types for the liquidation program (RFP-014 demo): actor state, messages and addresses. The
//! auction's arithmetic is in [`auction`].
//!
//! Actors, all of this program:
//!
//! - the house, on one PDA: the configuration, and the only actor the host accepts liquidations
//!   from;
//! - an auction, on a PDA of the position and a nonce the caller picks. The account is also the
//!   collateral holding of its lot, under the token program, so each lot is held apart;
//! - the ledger, on one PDA: the bad debt the auctions leave, and the terms of the two system
//!   auctions ([`ledger`]);
//! - a surplus auction ([`surplus_auction`]) and a debt auction ([`debt_auction`]), each on a PDA
//!   of its number;
//! - a seat, on a bidder's or an owner's own account: it holds nothing and only passes a signed
//!   message on.
//!
//! Each auction has a second PDA, which holds stablecoin on its way from a bidder to the burn
//! (`compute_proceeds_pda`): an account holds one token per token program, and the auction's own
//! holds collateral.
//!
//! State and messages are Borsh, and every enum is append-only.

use auction::{DiscountSchedule, Lot};
use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::{
    account::{AccountId, Actor},
    program::PdaSeed,
};
use risc0_zkvm::sha::{Impl, Sha256 as _};
use serde::{Deserialize, Serialize};

pub mod auction;
pub mod debt_auction;
pub mod event;
pub mod ledger;
pub mod price;
pub mod surplus_auction;

pub use debt_auction::DebtAuction;
pub use ledger::{AuctionTerms, Ledger, LedgerStep, SystemTerms};
pub use price::PriceSchedule;
pub use surplus_auction::SurplusAuction;

const HOUSE_PDA_DOMAIN: &[u8] = b"LIQUIDATION__HOUSE______________";
const PROCEEDS_PDA_DOMAIN: &[u8] = b"LIQUIDATION__PROCEEDS___________";
const AUCTION_PDA_DOMAIN: &[u8] = b"LIQUIDATION__AUCTION____________";
const LEDGER_PDA_DOMAIN: &[u8] = b"LIQUIDATION__LEDGER_____________";
const SURPLUS_AUCTION_PDA_DOMAIN: &[u8] = b"LIQUIDATION__SURPLUS_AUCTION____";
const DEBT_AUCTION_PDA_DOMAIN: &[u8] = b"LIQUIDATION__DEBT_AUCTION_______";

/// The liquidation program's state on one account. Empty bytes mean "nothing here yet".
#[cfg_attr(feature = "idl", spel_attrs::state)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub enum LiquidationState {
    House(House),
    /// An auction whose liquidation is still running; never left behind by a transaction.
    Opening(Opening),
    Auction(Auction),
    Ledger(Ledger),
    SurplusAuction(SurplusAuction),
    DebtAuction(DebtAuction),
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

/// The host this instance liquidates for and the terms of its auctions. Written once, by
/// `Message::Initialize`: nothing changes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct House {
    /// The host's engine actor: it receives `Liquidate`, and only its reply opens an auction.
    pub host_engine_id: AccountId,
    pub host_program_id: AccountId,
    /// The token program of the host's collateral and of its stablecoin.
    pub token_program_id: AccountId,
    pub collateral_definition_id: AccountId,
    pub stablecoin_definition_id: AccountId,
    /// The actor that answers RFP-019's `ReadPrice` with the pair's price, either way round.
    pub price_feed_id: AccountId,
    pub price_feed_program_id: AccountId,
    /// A price older than this, in milliseconds, opens no auction.
    pub maximum_price_age_milliseconds: u64,
    pub discount: DiscountSchedule,
    /// The liquidator's share of the seized collateral, scaled by `auction::ONE`.
    pub reward_ratio: u128,
}

impl House {
    #[must_use]
    pub const fn host_engine(&self) -> Actor {
        Actor::new(self.host_engine_id, self.host_program_id)
    }

    #[must_use]
    pub const fn price_feed(&self) -> Actor {
        Actor::new(self.price_feed_id, self.price_feed_program_id)
    }
}

/// What an auction remembers between the steps of its liquidation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct Opening {
    pub house: House,
    pub position: AccountId,
    pub nonce: u64,
    /// The collateral holding the liquidator's reward goes to.
    pub reward_to: AccountId,
    /// What the host seized, once it has.
    pub seizure: Option<Seizure>,
}

/// What the host reports of a liquidation.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub struct Seizure {
    /// Collateral moved into the auction's holding.
    pub collateral: u128,
    /// Stablecoin in circulation that no position owes any more.
    pub debt: u128,
    /// The clock's time of the liquidation, in Unix milliseconds.
    pub at: u64,
}

/// One seized lot on sale. It ends, for good, when the debt is covered or the collateral is gone.
///
/// The collateral is always accounted for: `collateral_seized = reward + collateral_sold +
/// collateral_claimed + remaining_collateral()`, and the auction's holding holds at least the last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct Auction {
    /// The position's account in the host. Its owner claims what is left.
    pub position: AccountId,
    pub nonce: u64,
    pub host_program_id: AccountId,
    pub token_program_id: AccountId,
    pub discount: DiscountSchedule,
    /// Collateral per stablecoin when the auction opened, before any discount, scaled by
    /// `auction::ONE`.
    pub starting_price: u128,
    /// The clock's time of the liquidation, in Unix milliseconds: the discount's age 0.
    pub opened_at: u64,
    pub collateral_seized: u128,
    /// Collateral paid to the liquidator when the auction opened.
    pub reward: u128,
    pub collateral_sold: u128,
    /// Collateral the owner took back after the auction.
    pub collateral_claimed: u128,
    /// Stablecoin the auction has to raise and burn.
    pub debt_to_cover: u128,
    /// Stablecoin raised and burned.
    pub debt_covered: u128,
    /// Debt that was left when the last of the collateral was sold: stablecoin in circulation that
    /// nothing backs. Zero while the auction runs and when it covered the debt.
    pub shortfall: u128,
    /// The bid waiting for the clock; `None` between transactions.
    pub pending: Option<Bid>,
}

impl Auction {
    /// Collateral still in the auction: on sale, or the owner's to claim once the debt is covered.
    ///
    /// # Panics
    /// If more went out than came in, which no message does.
    #[must_use]
    pub fn remaining_collateral(&self) -> u128 {
        self.collateral_seized
            .checked_sub(self.reward)
            .and_then(|left| left.checked_sub(self.collateral_sold))
            .and_then(|left| left.checked_sub(self.collateral_claimed))
            .expect("an auction gives out at most what it seized")
    }

    /// # Panics
    /// If more was covered than owed, which no bid does.
    #[must_use]
    pub fn remaining_debt(&self) -> u128 {
        self.debt_to_cover
            .checked_sub(self.debt_covered)
            .expect("an auction covers at most its debt")
    }

    /// What the next bid is settled against.
    #[must_use]
    pub fn lot(&self) -> Lot {
        Lot {
            collateral: self.remaining_collateral(),
            debt: self.remaining_debt(),
        }
    }
}

/// What a surplus or a debt auction does once it knows the time.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub enum AuctionStep {
    Open,
    Bid(Bid),
    Close,
}

/// A bid, its payment already in the proceeds holding. The names are the collateral auction's; the
/// system auctions take the same bid:
///
/// | Auction | `pay` is | `minimum_collateral` and `collateral_to` are of |
/// | --- | --- | --- |
/// | collateral | stablecoin | the collateral |
/// | surplus | protocol tokens | the stablecoin |
/// | debt | stablecoin | the protocol token |
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub struct Bid {
    /// The most stablecoin the bidder pays, and what it sent to the proceeds holding.
    pub pay: u128,
    /// The least collateral it takes for the whole of `pay`; a bid cut short keeps the rate.
    pub minimum_collateral: u128,
    /// The collateral holding that receives what it buys.
    pub collateral_to: AccountId,
    /// The stablecoin holding that receives what is left of `pay`.
    pub change_to: AccountId,
}

/// Messages anyone may send.
#[cfg_attr(feature = "idl", spel_attrs::message)]
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[expect(
    clippy::large_enum_variant,
    reason = "decoded once per transaction; `Initialize` is flat so that `spel` can send it"
)]
pub enum Message {
    /// At the program account, signed by it, root only: create the house and the ledger. Once.
    Initialize {
        host_engine_id: AccountId,
        host_program_id: AccountId,
        token_program_id: AccountId,
        collateral_definition_id: AccountId,
        stablecoin_definition_id: AccountId,
        price_feed_id: AccountId,
        price_feed_program_id: AccountId,
        maximum_price_age_milliseconds: u64,
        initial_discount: u128,
        discount_per_millisecond: u128,
        maximum_discount: u128,
        reward_ratio: u128,
        /// `None`: no protocol token, so no surplus and no debt auction; the fields after it must
        /// then be zero. See `AuctionTerms` and `PriceSchedule` for what they mean.
        protocol_token_definition_id: Option<AccountId>,
        surplus_threshold: u128,
        surplus_lot: u128,
        surplus_initial_price: u128,
        surplus_step_ratio: u128,
        surplus_step_milliseconds: u64,
        surplus_price_floor: u128,
        debt_lot: u128,
        debt_initial_price: u128,
        debt_step_ratio: u128,
        debt_step_milliseconds: u64,
        debt_price_cap: u128,
    },
    /// At the house, from anyone, no signature: liquidate the host's `position` into the auction
    /// `compute_auction_pda(position, nonce)`, which must not exist yet, and pay the liquidator's
    /// reward to the collateral holding `reward_to`. Touches the ledger too when nothing is left
    /// to sell after the reward.
    Liquidate {
        position: AccountId,
        nonce: u64,
        reward_to: AccountId,
    },
    /// At the account of the holding the bidder pays from, authorized by it: pay up to `pay` at
    /// `auction`, of any of the three kinds ([`Bid`] says what is paid and bought). The part of
    /// `pay` the auction does not take goes to `change_to`, which may be the same holding. The bid
    /// that ends a surplus or a debt auction also reaches the ledger, and so does the one that
    /// ends a collateral auction with a shortfall: a transaction has to declare it.
    Bid {
        auction: AccountId,
        token_program_id: AccountId,
        pay: u128,
        minimum_collateral: u128,
        collateral_to: AccountId,
        change_to: AccountId,
    },
    /// At the position's account, authorized by it: send the collateral left in `auction`, whose
    /// debt is covered, to the collateral holding `to`.
    Claim { auction: AccountId, to: AccountId },
    /// At the ledger, from anyone, no signature: burn surplus against bad debt, as much as there
    /// is of both. Refused when there is none of one. This and the next two first have the host
    /// mint the fees that have accrued.
    Settle,
    /// At the ledger, from anyone, no signature: sell one lot of surplus in the auction
    /// `compute_surplus_auction_pda(ledger.next_surplus_auction)`. Needs no bad debt, on auction
    /// or not, no other surplus auction, and a surplus of at least the threshold and the lot. The
    /// host refuses it while it is frozen.
    StartSurplusAuction,
    /// At the ledger, from anyone, no signature: settle with all the surplus first, then raise one
    /// lot of what bad debt is left in the auction
    /// `compute_debt_auction_pda(ledger.next_debt_auction)`. Needs at least a lot of it, and no
    /// other debt auction.
    StartDebtAuction,
    /// At a surplus or a debt auction, from anyone, no signature: end it once its price has been
    /// at the limit for a whole step. What is left goes back where it came from, and the ledger is
    /// told.
    Close,
}

/// Messages only this program's actors send each other.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum Internal {
    /// Program account to house.
    InitializeHouse(House),
    /// House to auction, before it asks the host.
    Prepare(Opening),
    /// House to auction, on the host's reply.
    Seized {
        position: AccountId,
        seizure: Seizure,
    },
    /// House to auction, last: the host and the price feed must both have answered.
    AssertOpened,
    /// A bidder's seat to auction, after its payment through `token_program_id`.
    Bid {
        token_program_id: AccountId,
        bid: Bid,
    },
    /// An owner's seat to auction.
    Claim { to: AccountId },
    /// Program account to ledger.
    InitializeLedger(SystemTerms),
    /// A collateral auction to the ledger, once, when it ends without covering its debt. The
    /// ledger knows the auction by `compute_auction_pda(position, nonce)`.
    ReportShortfall {
        position: AccountId,
        nonce: u64,
        shortfall: u128,
    },
    /// Ledger to house, the only actor the host listens to: pass it on to the host's engine.
    CancelBadDebt { amount: u128 },
    /// The same.
    ReleaseSurplus { to: AccountId, amount: u128 },
    /// Ledger to a new auction, with `opened_at` still zero.
    OpenSurplusAuction(SurplusAuction),
    /// The same.
    OpenDebtAuction(DebtAuction),
    /// A surplus auction to the ledger, once, when it ends.
    SurplusAuctionEnded { id: u64 },
    /// A debt auction to the ledger, once, when it ends: `debt_returned` is bad debt again.
    DebtAuctionEnded { id: u64, debt_returned: u128 },
    /// Ledger to itself, last in its initialization: the protocol token must have answered.
    AssertTokenChecked,
}

#[must_use]
pub fn compute_house_pda_seed() -> PdaSeed {
    hash_seed(&[HOUSE_PDA_DOMAIN])
}

#[must_use]
pub fn compute_house_pda(program_id: AccountId) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_house_pda_seed())
}

/// Hash input: domain (32 bytes) || auction account id (32 bytes).
#[must_use]
pub fn compute_proceeds_pda_seed(auction: AccountId) -> PdaSeed {
    hash_seed(&[PROCEEDS_PDA_DOMAIN, &auction.to_bytes()])
}

/// The stablecoin holding the bids of `auction` are paid into and burned from. Between
/// transactions it holds nothing but what strangers send it.
///
/// Derived from the auction's id, which is itself derived from the position and the nonce, so a
/// bidder's seat finds it from the id the bid names.
#[must_use]
pub fn compute_proceeds_pda(program_id: AccountId, auction: AccountId) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_proceeds_pda_seed(auction))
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

#[must_use]
pub fn compute_ledger_pda_seed() -> PdaSeed {
    hash_seed(&[LEDGER_PDA_DOMAIN])
}

#[must_use]
pub fn compute_ledger_pda(program_id: AccountId) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_ledger_pda_seed())
}

/// Hash input: domain (32 bytes) || id (8 bytes, little-endian).
#[must_use]
pub fn compute_surplus_auction_pda_seed(id: u64) -> PdaSeed {
    hash_seed(&[SURPLUS_AUCTION_PDA_DOMAIN, &id.to_le_bytes()])
}

#[must_use]
pub fn compute_surplus_auction_pda(program_id: AccountId, id: u64) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_surplus_auction_pda_seed(id))
}

/// Hash input: domain (32 bytes) || id (8 bytes, little-endian).
#[must_use]
pub fn compute_debt_auction_pda_seed(id: u64) -> PdaSeed {
    hash_seed(&[DEBT_AUCTION_PDA_DOMAIN, &id.to_le_bytes()])
}

#[must_use]
pub fn compute_debt_auction_pda(program_id: AccountId, id: u64) -> AccountId {
    AccountId::for_public_pda(&program_id, &compute_debt_auction_pda_seed(id))
}

fn hash_seed(parts: &[&[u8]]) -> PdaSeed {
    PdaSeed::new(
        *Impl::hash_bytes(&parts.concat())
            .as_bytes()
            .first_chunk::<32>()
            .expect("a sha256 digest has 32 bytes"),
    )
}
