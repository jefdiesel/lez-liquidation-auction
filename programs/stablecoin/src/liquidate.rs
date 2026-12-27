//! `Liquidate`: the liquidation hook. One configured actor of another program asks the engine to
//! take the whole collateral of a position that is under the minimum ratio and to remove its debt.
//!
//! The conversation, in the transaction of whoever triggered the liquidation, depth first:
//!
//! 1. The liquidation actor sends the engine `Liquidate`. The engine checks the sender and asks the
//!    position what it holds and owes (`LiquidationQuery`): it cannot read the position.
//! 2. The position answers (`LiquidationRequest`); the engine parks the request and reads the
//!    clock.
//! 3. On the clock's reply the engine accrues fees, refuses a position that meets the ratio,
//!    removes the debt from the total and tells the position to give everything up (`Seize`).
//! 4. The position clears its amounts and transfers the vault to `collateral_to`.
//! 5. The engine replies to the liquidation actor with what was seized and what is owed.
//!
//! The debt that leaves the position stays in circulation as stablecoin until the liquidation
//! program burns as much: the reply's `debt_to_cover` says how much that is.
//!
//! The health check is the one a withdrawal or a mint must pass (`checks`), with the redemption
//! price. No market price is read here; a liquidation program that wants one checks it before it
//! asks.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use program_revert::{require, INVALID_INPUT};
use stablecoin_core::{
    collateralization::collateralization_values,
    compute_position_vault_pda, compute_position_vault_pda_seed,
    event::{LiquidationActorChanged, PositionLiquidated, StablecoinEvent as _},
    math::{compute_current_redemption_price_wide, mul_div_ceil, FIXED_POINT_ONE},
    Engine, Internal, LiquidatableEngine, LiquidationReply, Pending, StablecoinState,
};

use crate::{
    accrue_stability_fee::accrue, checks, clock, engine_actor, engine_state, position_state,
    program_id, save_engine, save_position, stablecoin_actor,
};

/// At the engine, from the admin's seat (the caller checks the role): store the only actor whose
/// `Liquidate` is accepted.
///
/// # Failures
/// - `"Liquidation program must be another program"` for the all-zero id or this program's own: a
///   message from this program is decoded as an [`Internal`].
pub(crate) fn set_liquidation_actor(
    input: &ReceiveInput,
    engine: Engine,
    liquidation: Actor,
) -> Response {
    let program = liquidation.program_account_id;
    require!(
        INVALID_INPUT,
        program != AccountId::new([0; 32]) && program != program_id(input),
        "Liquidation program must be another program"
    );
    Response::set_state(
        StablecoinState::LiquidatableEngine(LiquidatableEngine {
            liquidation_account_id: liquidation.account_id,
            liquidation_program_id: liquidation.program_account_id,
            engine,
        })
        .encode(),
    )
    .event(
        LiquidationActorChanged {
            liquidation_account_id: liquidation.account_id,
            liquidation_program_id: liquidation.program_account_id,
        }
        .to_program_event(),
    )
}

/// At the engine, from the liquidation actor: ask the position what it holds and owes.
///
/// # Failures
/// - `"this actor is not the engine"` when the receiver holds no engine state.
/// - `"only the liquidation actor may send this"` when the sender is anyone else, or none is
///   configured.
/// - `"Protocol is frozen"` while frozen.
pub(crate) fn liquidate(
    input: &ReceiveInput,
    position: AccountId,
    collateral_to: AccountId,
) -> Response {
    let engine = engine_state(input);
    require!(
        INVALID_INPUT,
        input.from.is_some() && input.from == StablecoinState::liquidation_actor(&input.pre_state),
        "only the liquidation actor may send this"
    );
    require!(
        INVALID_INPUT,
        !engine.parameters.is_frozen,
        "Protocol is frozen"
    );
    Response::keep_state().send_sync(
        stablecoin_actor(input, position),
        &Internal::LiquidationQuery { collateral_to },
    )
}

/// At the owner's actor, from the engine: report the position. It is not changed in this run.
///
/// # Failures
/// - `"only the engine may send this"` when the sender is anyone else.
/// - `"this account has no position"` when the receiver holds no position.
pub(crate) fn report(input: &ReceiveInput, collateral_to: AccountId) -> Response {
    checks::assert_from_engine(input);
    let position = position_state(input);
    Response::keep_state().send_sync(
        engine_actor(input),
        &Internal::LiquidationRequest {
            collateral_to,
            collateral_amount: position.collateral_amount,
            normalized_debt_amount: position.normalized_debt_amount,
        },
    )
}

/// At the engine, from the position's actor: park the request and ask the clock for the time. Only
/// the program's own code, asked by the engine, sends `LiquidationRequest`.
///
/// # Failures
/// - `"the engine is already waiting for a reply"` when another operation is parked.
pub(crate) fn request(
    input: &ReceiveInput,
    from: Actor,
    collateral_to: AccountId,
    collateral_amount: u128,
    normalized_debt_amount: u128,
) -> Response {
    clock::read_clock(
        input,
        engine_state(input),
        Pending::Liquidate {
            position: from.account_id,
            collateral_to,
            collateral_amount,
            normalized_debt_amount,
        },
    )
}

/// At the engine, on the clock's reply: accrue, refuse a healthy position, take its debt off the
/// total, have the position give up its collateral and reply to the liquidation actor. The surplus
/// mint (if any) goes first.
///
/// # Failures
/// - `"Redemption price projected to zero"` when the projected price is zero.
/// - `"Position is not undercollateralized"` when the position meets the ratio, which one without
///   debt always does.
pub(crate) fn finish(
    input: &ReceiveInput,
    mut engine: Engine,
    position: AccountId,
    collateral_to: AccountId,
    collateral_amount: u128,
    normalized_debt_amount: u128,
    now: u64,
) -> Response {
    let accrued = accrue(input, &mut engine, now);
    let current_accumulator = engine.fee.accumulated_rate_at_last_accrual;
    let redemption_price = compute_current_redemption_price_wide(
        engine.redemption.redemption_price_at_last_update,
        engine.redemption.redemption_rate_per_millisecond,
        engine.redemption.last_updated_at,
        now,
    );
    require!(
        INVALID_INPUT,
        !redemption_price.is_zero(),
        "Redemption price projected to zero"
    );
    let health = collateralization_values(
        collateral_amount,
        normalized_debt_amount,
        alloy_primitives::U512::from(current_accumulator),
        redemption_price,
        engine.parameters.minimum_collateralization_ratio,
    );
    require!(
        INVALID_INPUT,
        !health.is_collateralized(),
        "Position is not undercollateralized"
    );
    let debt_to_cover = mul_div_ceil(normalized_debt_amount, current_accumulator, FIXED_POINT_ONE);
    engine.fee.total_normalized_debt = engine
        .fee
        .total_normalized_debt
        .checked_sub(normalized_debt_amount)
        .expect("Total normalized debt underflow");
    let liquidation = StablecoinState::liquidation_actor(&input.pre_state)
        .expect("only a configured liquidation actor starts a liquidation");
    accrued
        .attach(save_engine(input, engine))
        .send_sync(
            stablecoin_actor(input, position),
            &Internal::Seize {
                collateral_to,
                collateral_amount,
                normalized_debt_amount,
            },
        )
        .send_sync(
            liquidation,
            &LiquidationReply {
                position,
                collateral_to,
                collateral_seized: collateral_amount,
                debt_to_cover,
                normalized_debt_removed: normalized_debt_amount,
                redemption_price: redemption_price.saturating_to(),
                now,
            },
        )
        .event(
            PositionLiquidated {
                owner: position,
                collateral_to,
                collateral_seized: collateral_amount,
                debt_to_cover,
                normalized_debt_removed: normalized_debt_amount,
            }
            .to_program_event(),
        )
}

/// At the owner's actor, from the engine: clear the collateral and the debt, and transfer the
/// vault to `collateral_to`. The position stays, empty, for its owner to close or use again.
///
/// # Failures
/// - `"only the engine may send this"` when the sender is anyone else.
/// - `"this account has no position"` when the receiver holds no position.
/// - `"Collateral cannot be seized into the position's own vault"` when `collateral_to` is the
///   vault, where the token would move nothing.
pub(crate) fn seize(
    input: &ReceiveInput,
    collateral_to: AccountId,
    collateral_amount: u128,
    normalized_debt_amount: u128,
) -> Response {
    checks::assert_from_engine(input);
    let mut position = position_state(input);
    let owner = input.receiver.account_id;
    let vault = compute_position_vault_pda(program_id(input), owner);
    require!(
        INVALID_INPUT,
        collateral_to != vault,
        "Collateral cannot be seized into the position's own vault"
    );
    // The position reported these amounts earlier in this transaction, and nothing ran between
    // that could change them.
    assert!(
        position.collateral_amount == collateral_amount
            && position.normalized_debt_amount == normalized_debt_amount
            && position.pending_burn.is_none(),
        "the position changed during its liquidation"
    );
    position.collateral_amount = 0;
    position.normalized_debt_amount = 0;
    let vault_holding = Actor::new(vault, position.token_program_id);
    save_position(position).send(
        SyncMessage::new(
            vault_holding,
            &token_core::Message::Transfer {
                to: collateral_to,
                amount: collateral_amount,
            },
        )
        .with_pda_seeds([compute_position_vault_pda_seed(owner)]),
    )
}

#[cfg(test)]
mod tests {
    use crate::test_utils::*;

    const LIQUIDATION: AccountId = AccountId::new([0x11; 32]);

    fn liquidation() -> Actor {
        outsider(LIQUIDATION)
    }

    fn engine_state(pending: Option<Pending>, debt: u128) -> StablecoinState {
        let mut engine = engine_at(1_000);
        engine.fee.total_normalized_debt = debt;
        engine.pending = pending;
        StablecoinState::LiquidatableEngine(LiquidatableEngine {
            liquidation_account_id: LIQUIDATION,
            liquidation_program_id: OTHER_PROGRAM,
            engine,
        })
    }

    /// A request on 100 of debt, out of a total of 150.
    fn parked(collateral_amount: u128) -> StablecoinState {
        engine_state(
            Some(Pending::Liquidate {
                position: OWNER,
                collateral_to: RECIPIENT,
                collateral_amount,
                normalized_debt_amount: 100,
            }),
            150,
        )
    }

    fn position(collateral_amount: u128, normalized_debt_amount: u128) -> StablecoinState {
        StablecoinState::Position(Position {
            token_program_id: TOKEN,
            collateral_definition_id: COLLATERAL_DEFINITION,
            collateral_amount,
            normalized_debt_amount,
            pending_burn: None,
        })
    }

    const REQUEST: Message = Message::Liquidate {
        position: OWNER,
        collateral_to: RECIPIENT,
    };

    #[test]
    fn the_engine_asks_the_position() {
        let response = run(
            engine(),
            Some(liquidation()),
            false,
            Some(&engine_state(None, 100)),
            &REQUEST,
        );
        assert_eq!(
            response,
            Response::keep_state().send_sync(
                stablecoin(OWNER),
                &Internal::LiquidationQuery {
                    collateral_to: RECIPIENT
                }
            )
        );
    }

    /// Without a liquidation actor, a root message (which has no sender) is refused too.
    #[test]
    #[should_panic(expected = "only the liquidation actor may send this")]
    fn a_root_message_to_an_unconfigured_engine_panics() {
        let _ = run(
            engine(),
            None,
            true,
            Some(&StablecoinState::Engine(engine_at(1_000))),
            &REQUEST,
        );
    }

    /// The right account under another program is another actor.
    #[test]
    #[should_panic(expected = "only the liquidation actor may send this")]
    fn the_same_account_under_another_program_panics() {
        let _ = run(
            engine(),
            Some(token(LIQUIDATION)),
            false,
            Some(&engine_state(None, 100)),
            &REQUEST,
        );
    }

    #[test]
    #[should_panic(expected = "Position is not undercollateralized")]
    fn a_position_exactly_at_the_ratio_is_healthy() {
        let _ = run(
            engine(),
            Some(clock()),
            false,
            Some(&parked(150)),
            &clock_reply(1_000),
        );
    }

    #[test]
    fn one_unit_under_the_ratio_is_seized_and_keeps_the_liquidation_actor() {
        let response = run(
            engine(),
            Some(clock()),
            false,
            Some(&parked(149)),
            &clock_reply(1_000),
        );
        let bytes = response.post_state.clone().expect("state is set");
        assert_eq!(
            StablecoinState::liquidation_actor(&bytes),
            Some(liquidation())
        );
        assert_eq!(saved_engine(&response).fee.total_normalized_debt, 50);
        assert_eq!(saved_engine(&response).pending, None);
        assert_eq!(
            response.sync_messages,
            vec![
                SyncMessage::new(
                    stablecoin(OWNER),
                    &Internal::Seize {
                        collateral_to: RECIPIENT,
                        collateral_amount: 149,
                        normalized_debt_amount: 100,
                    }
                ),
                SyncMessage::new(
                    liquidation(),
                    &LiquidationReply {
                        position: OWNER,
                        collateral_to: RECIPIENT,
                        collateral_seized: 149,
                        debt_to_cover: 100,
                        normalized_debt_removed: 100,
                        redemption_price: FIXED_POINT_ONE,
                        now: 1_000,
                    }
                ),
            ]
        );
    }

    #[test]
    #[should_panic(expected = "Collateral cannot be seized into the position's own vault")]
    fn a_seizure_into_the_vault_panics() {
        let _ = run(
            stablecoin(OWNER),
            Some(engine()),
            false,
            Some(&position(149, 100)),
            &Internal::Seize {
                collateral_to: vault_id(OWNER),
                collateral_amount: 149,
                normalized_debt_amount: 100,
            },
        );
    }

    #[test]
    #[should_panic(expected = "only the engine may send this")]
    fn a_seizure_from_another_position_panics() {
        let _ = run(
            stablecoin(OWNER),
            Some(stablecoin(RECIPIENT)),
            false,
            Some(&position(149, 100)),
            &Internal::Seize {
                collateral_to: RECIPIENT,
                collateral_amount: 149,
                normalized_debt_amount: 100,
            },
        );
    }

    use stablecoin_core::{LiquidatableEngine, LiquidationReply};
}
