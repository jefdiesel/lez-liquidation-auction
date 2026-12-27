//! The engine actor: global parameters, fee accumulator, redemption price state, and the one
//! operation it is waiting on.

use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::account::AccountId;
use serde::{Deserialize, Serialize};

use crate::{ProtocolParameters, RedemptionPriceState, StabilityFeeAccumulator};

/// The engine's state, on one PDA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct Engine {
    pub parameters: ProtocolParameters,
    pub fee: StabilityFeeAccumulator,
    pub redemption: RedemptionPriceState,
    /// The operation waiting for a reply; `None` between transactions.
    pub pending: Option<Pending>,
}

/// An engine that accepts liquidations from one actor of another program.
///
/// A variant of its own, because stored layouts are append-only: an engine without a liquidation
/// actor keeps the encoding it always had.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct LiquidatableEngine {
    /// The only actor whose `Message::Liquidate` the engine accepts, as its account and
    /// its program. First, so that they can be read without decoding the engine.
    pub liquidation_account_id: AccountId,
    pub liquidation_program_id: AccountId,
    pub engine: Engine,
}

/// What the engine is waiting on. One at a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub enum Pending {
    // Waiting for the clock.
    Initialize,
    AccrueStabilityFee,
    UpdateRedemptionRate,
    RefreshGlobals {
        consult_oracle: bool,
    },
    SetStabilityFee {
        new_rate: u128,
    },
    ResetController,
    GenerateDebt {
        position: AccountId,
        amount: u128,
        to: AccountId,
        collateral_amount: u128,
        normalized_debt_amount: u128,
    },
    RepayDebt {
        position: AccountId,
        maximum_amount: u128,
        normalized_debt_amount: u128,
    },
    Withdraw {
        position: AccountId,
        amount: u128,
        to: AccountId,
        collateral_after: u128,
        normalized_debt_amount: u128,
    },
    // Waiting for the oracle; the clock time is already known.
    OraclePrice {
        now: u64,
        hard: bool,
    },
    // Waiting for the clock.
    Liquidate {
        position: AccountId,
        collateral_to: AccountId,
        collateral_amount: u128,
        normalized_debt_amount: u128,
    },
}
