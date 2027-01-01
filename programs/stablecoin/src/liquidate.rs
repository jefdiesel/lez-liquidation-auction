//! `Liquidate`: the liquidation hook. One configured actor of another program asks the engine to
//! take the whole collateral of a position that is under the liquidation ratio and to remove its
//! debt.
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
//! The health check has the arithmetic of the one a withdrawal or a mint must pass (`checks`), with
//! the redemption price, but its own, lower ratio: a position borrowed to the limit has a margin
//! before it can be liquidated. No market price is read here; a liquidation program that wants one
//! checks it before it asks.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use program_revert::{require, INVALID_INPUT};
use stablecoin_core::{
    collateralization::collateralization_values,
    compute_position_vault_pda, compute_position_vault_pda_seed,
    event::{LiquidationConfigured, PositionLiquidated, StablecoinEvent as _},
    math::{compute_current_redemption_price_wide, mul_div_ceil, FIXED_POINT_ONE},
    Engine, Internal, LiquidatableEngine, LiquidationConfig, LiquidationReply, Pending,
    StablecoinState,
};

use crate::{
    accrue_stability_fee::accrue, checks, clock, engine_actor, engine_state, position_state,
    program_id, save_engine, save_position, stablecoin_actor,
};

/// At the engine, from the admin's seat (the caller checks the role): store the only actor whose
/// `Liquidate` is accepted and the ratio under which it is. Once: the pair can never change, so an
/// admin cannot later point the hook at an actor of its own or move the line under open positions.
///
/// # Failures
/// - `"liquidation is already configured"` on any second call.
/// - `"Liquidation program must be another program"` for the all-zero id or this program's own: a
///   message from this program is decoded as an [`Internal`].
/// - `"liquidation_ratio must be above 1.0 and below the minimum collateralization ratio"`.
/// - The refusal of [`assert_oracle_is_another_actor`].
pub(crate) fn configure(
    input: &ReceiveInput,
    engine: Engine,
    config: LiquidationConfig,
) -> Response {
    require!(
        INVALID_INPUT,
        StablecoinState::liquidation_config(&input.pre_state).is_none(),
        "liquidation is already configured"
    );
    let program = config.liquidation_program_id;
    require!(
        INVALID_INPUT,
        program != AccountId::new([0; 32]) && program != program_id(input),
        "Liquidation program must be another program"
    );
    require!(
        INVALID_INPUT,
        config.liquidation_ratio > FIXED_POINT_ONE
            && config.liquidation_ratio < engine.parameters.minimum_collateralization_ratio,
        "liquidation_ratio must be above 1.0 and below the minimum collateralization ratio"
    );
    assert_oracle_is_another_actor(
        &config,
        Actor::new(
            engine.parameters.market_price_oracle_id,
            engine.parameters.market_price_oracle_program_id,
        ),
    );
    Response::set_state(
        StablecoinState::LiquidatableEngine(LiquidatableEngine { config, engine }).encode(),
    )
    .event(
        LiquidationConfigured {
            liquidation_account_id: config.liquidation_account_id,
            liquidation_program_id: config.liquidation_program_id,
            liquidation_ratio: config.liquidation_ratio,
        }
        .to_program_event(),
    )
}

/// The router reads every message from the market price oracle as a price, before it looks for a
/// public one, so an engine whose oracle is its liquidation actor could never be asked to
/// liquidate. Checked wherever either of the two is set.
///
/// # Failures
/// - `"the market price oracle cannot be the liquidation actor"`.
pub(crate) fn assert_oracle_is_another_actor(config: &LiquidationConfig, oracle: Actor) {
    require!(
        INVALID_INPUT,
        config.actor() != oracle,
        "the market price oracle cannot be the liquidation actor"
    );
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
    assert_from_liquidation_actor(input);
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

/// # Failures
/// - `"only the liquidation actor may send this"` when the sender is anyone else, or none is
///   configured.
pub(crate) fn assert_from_liquidation_actor(input: &ReceiveInput) {
    require!(
        INVALID_INPUT,
        input.from.is_some()
            && input.from
                == StablecoinState::liquidation_config(&input.pre_state)
                    .map(|config| config.actor()),
        "only the liquidation actor may send this"
    );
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
/// - `"Position is not undercollateralized"` when the position meets the liquidation ratio, which
///   one without debt always does.
pub(crate) fn finish(
    input: &ReceiveInput,
    mut engine: Engine,
    position: AccountId,
    collateral_to: AccountId,
    collateral_amount: u128,
    normalized_debt_amount: u128,
    now: u64,
) -> Response {
    let config = StablecoinState::liquidation_config(&input.pre_state)
        .expect("only a configured liquidation actor starts a liquidation");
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
        config.liquidation_ratio,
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
    let token_program_id = engine.parameters.token_program_id;
    let collateral_definition_id = engine.parameters.collateral_definition_id;
    let stablecoin_definition_id = engine.parameters.stablecoin_definition_id;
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
            config.actor(),
            &LiquidationReply {
                position,
                collateral_to,
                collateral_seized: collateral_amount,
                debt_to_cover,
                normalized_debt_removed: normalized_debt_amount,
                redemption_price: redemption_price.saturating_to(),
                now,
                token_program_id,
                collateral_definition_id,
                stablecoin_definition_id,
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

    /// Liquidated under 1.4, against the 1.5 that `parameters()` borrows at.
    const CONFIG: LiquidationConfig = LiquidationConfig {
        liquidation_account_id: LIQUIDATION,
        liquidation_program_id: OTHER_PROGRAM,
        liquidation_ratio: FIXED_POINT_ONE / 10 * 14,
    };

    fn liquidation() -> Actor {
        outsider(LIQUIDATION)
    }

    fn engine_state(pending: Option<Pending>, debt: u128) -> StablecoinState {
        let mut engine = engine_at(1_000);
        engine.fee.total_normalized_debt = debt;
        engine.pending = pending;
        StablecoinState::LiquidatableEngine(LiquidatableEngine {
            config: CONFIG,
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
            Some(&parked(140)),
            &clock_reply(1_000),
        );
    }

    #[test]
    fn one_unit_under_the_ratio_is_seized_and_keeps_the_configuration() {
        let response = run(
            engine(),
            Some(clock()),
            false,
            Some(&parked(139)),
            &clock_reply(1_000),
        );
        let bytes = response.post_state.clone().expect("state is set");
        assert_eq!(StablecoinState::liquidation_config(&bytes), Some(CONFIG));
        assert_eq!(saved_engine(&response).fee.total_normalized_debt, 50);
        assert_eq!(saved_engine(&response).pending, None);
        assert_eq!(
            response.sync_messages,
            vec![
                SyncMessage::new(
                    stablecoin(OWNER),
                    &Internal::Seize {
                        collateral_to: RECIPIENT,
                        collateral_amount: 139,
                        normalized_debt_amount: 100,
                    }
                ),
                SyncMessage::new(
                    liquidation(),
                    &LiquidationReply {
                        position: OWNER,
                        collateral_to: RECIPIENT,
                        collateral_seized: 139,
                        debt_to_cover: 100,
                        normalized_debt_removed: 100,
                        redemption_price: FIXED_POINT_ONE,
                        now: 1_000,
                        token_program_id: TOKEN,
                        collateral_definition_id: COLLATERAL_DEFINITION,
                        stablecoin_definition_id: parameters().stablecoin_definition_id,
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

    // ── Configuration ────────────────────────────────────────────────────────────

    fn configure(
        state: &StablecoinState,
        config: LiquidationConfig,
        signer: AccountId,
    ) -> Response {
        run(
            engine(),
            Some(stablecoin(signer)),
            false,
            Some(state),
            &Internal::Admin(AdminAction::ConfigureLiquidation {
                liquidation_account_id: config.liquidation_account_id,
                liquidation_program_id: config.liquidation_program_id,
                liquidation_ratio: config.liquidation_ratio,
            }),
        )
    }

    fn unconfigured() -> StablecoinState {
        StablecoinState::Engine(engine_at(1_000))
    }

    fn with_ratio(liquidation_ratio: u128) -> LiquidationConfig {
        LiquidationConfig {
            liquidation_ratio,
            ..CONFIG
        }
    }

    fn set_oracle(state: &StablecoinState, oracle: Actor) -> Response {
        run(
            engine(),
            Some(stablecoin(ADMIN)),
            false,
            Some(state),
            &Internal::Admin(AdminAction::SetMarketPriceOracle {
                oracle_account_id: oracle.account_id,
                oracle_program_id: oracle.program_account_id,
            }),
        )
    }

    #[test]
    #[should_panic(expected = "the market price oracle cannot be the liquidation actor")]
    fn the_liquidation_actor_as_the_oracle_panics() {
        let _ = set_oracle(&engine_state(None, 100), liquidation());
    }

    /// The other order: the oracle is named first, which `Initialize` allows too.
    #[test]
    #[should_panic(expected = "the market price oracle cannot be the liquidation actor")]
    fn the_oracle_as_the_liquidation_actor_panics() {
        let named = saved_engine(&set_oracle(&unconfigured(), liquidation()));
        let _ = configure(&StablecoinState::Engine(named), CONFIG, ADMIN);
    }

    /// The same account under another program, or another account of the same program, is another
    /// actor.
    #[test]
    fn an_oracle_next_to_the_liquidation_actor_is_accepted() {
        for oracle in [token(LIQUIDATION), outsider(OWNER)] {
            let after = saved_engine(&set_oracle(&engine_state(None, 100), oracle));
            assert_eq!(after.parameters.market_price_oracle_id, oracle.account_id);
        }
    }

    fn set_minimum_ratio(new_ratio: u128) -> Response {
        run(
            engine(),
            Some(stablecoin(ADMIN)),
            false,
            Some(&engine_state(None, 100)),
            &Internal::Admin(AdminAction::SetMinimumCollateralizationRatio { new_ratio }),
        )
    }

    #[test]
    fn the_admin_configures_an_unconfigured_engine() {
        for ratio in [FIXED_POINT_ONE + 1, FIXED_POINT_ONE / 2 * 3 - 1] {
            let response = configure(&unconfigured(), with_ratio(ratio), ADMIN);
            let bytes = response.post_state.clone().expect("state is set");
            assert_eq!(
                StablecoinState::liquidation_config(&bytes),
                Some(with_ratio(ratio))
            );
            assert_eq!(saved_engine(&response), engine_at(1_000));
        }
    }

    #[test]
    #[should_panic(expected = "Signer is not the protocol's admin")]
    fn anyone_else_configuring_panics() {
        let _ = configure(&unconfigured(), CONFIG, OWNER);
    }

    /// Not even the same configuration, and not even by the admin.
    #[test]
    #[should_panic(expected = "liquidation is already configured")]
    fn configuring_twice_panics() {
        let _ = configure(&engine_state(None, 100), CONFIG, ADMIN);
    }

    #[test]
    #[should_panic(expected = "liquidation_ratio must be above 1.0 and below")]
    fn a_liquidation_ratio_of_one_panics() {
        let _ = configure(&unconfigured(), with_ratio(FIXED_POINT_ONE), ADMIN);
    }

    #[test]
    #[should_panic(expected = "liquidation_ratio must be above 1.0 and below")]
    fn a_liquidation_ratio_equal_to_the_minimum_panics() {
        let _ = configure(&unconfigured(), with_ratio(FIXED_POINT_ONE / 2 * 3), ADMIN);
    }

    #[test]
    #[should_panic(expected = "Liquidation program must be another program")]
    fn the_stablecoin_itself_as_liquidation_program_panics() {
        let config = LiquidationConfig {
            liquidation_program_id: STABLECOIN,
            ..CONFIG
        };
        let _ = configure(&unconfigured(), config, ADMIN);
    }

    #[test]
    fn the_minimum_ratio_moves_freely_above_the_liquidation_ratio() {
        let ratio = CONFIG.liquidation_ratio + 1;
        let response = set_minimum_ratio(ratio);
        assert_eq!(
            saved_engine(&response)
                .parameters
                .minimum_collateralization_ratio,
            ratio
        );
        let bytes = response.post_state.expect("state is set");
        assert_eq!(StablecoinState::liquidation_config(&bytes), Some(CONFIG));
    }

    #[test]
    #[should_panic(expected = "must stay above the liquidation ratio")]
    fn the_minimum_ratio_cannot_reach_the_liquidation_ratio() {
        let _ = set_minimum_ratio(CONFIG.liquidation_ratio);
    }

    use stablecoin_core::{AdminAction, LiquidatableEngine, LiquidationConfig, LiquidationReply};
}
