//! `CancelBadDebt` and `ReleaseSurplus`: what the configured liquidation actor may do with the
//! protocol's surplus, the stability fees in the surplus holding.
//!
//! The engine keeps no number for the surplus: the holding's balance is the number, and the token
//! program refuses more than it has. Fees that have accrued but are not minted yet are not in it;
//! anybody can have them minted first with `AccrueStabilityFee`. So neither message needs the clock
//! or changes the engine.
//!
//! Repaid debt passes through the same holding, but is burned in the message that follows it in
//! the same conversation, which calls no program but the token's. No message from here can come
//! between the two.
//!
//! Cancelling bad debt works while the protocol is frozen, as repaying does. Releasing surplus
//! doesn't: whoever freezes wants nothing to leave.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use program_revert::{require, INVALID_INPUT};
use stablecoin_core::{
    compute_surplus_holding_pda, compute_surplus_holding_pda_seed,
    event::{BadDebtCancelled, StablecoinEvent as _, SurplusReleased},
    Engine,
};

use crate::{engine_state, liquidate::assert_from_liquidation_actor, program_id};

/// At the engine, from the liquidation actor: burn surplus, so that stablecoin no position owes any
/// more leaves circulation.
///
/// # Failures
/// - `"this actor is not the engine"`.
/// - `"only the liquidation actor may send this"`.
/// - The token program's, for more than the surplus.
pub(crate) fn cancel_bad_debt(input: &ReceiveInput, amount: u128) -> Response {
    let holding = surplus_holding(input, &asked_by_liquidation(input));
    Response::keep_state()
        .send(
            SyncMessage::new(holding, &token_core::Message::Burn { amount })
                .with_pda_seeds([compute_surplus_holding_pda_seed()]),
        )
        .event(BadDebtCancelled { amount }.to_program_event())
}

/// At the engine, from the liquidation actor: send surplus to the stablecoin holding `to`.
///
/// # Failures
/// - `"this actor is not the engine"`.
/// - `"only the liquidation actor may send this"`.
/// - `"Protocol is frozen"` while frozen.
/// - `"the surplus cannot be released to its own holding"`: nothing would move.
/// - The token program's, for more than the surplus and for a `to` that holds another token.
pub(crate) fn release(input: &ReceiveInput, to: AccountId, amount: u128) -> Response {
    let engine = asked_by_liquidation(input);
    require!(
        INVALID_INPUT,
        !engine.parameters.is_frozen,
        "Protocol is frozen"
    );
    let holding = surplus_holding(input, &engine);
    require!(
        INVALID_INPUT,
        to != holding.account_id,
        "the surplus cannot be released to its own holding"
    );
    Response::keep_state()
        .send(
            SyncMessage::new(holding, &token_core::Message::Transfer { to, amount })
                .with_pda_seeds([compute_surplus_holding_pda_seed()]),
        )
        .event(SurplusReleased { to, amount }.to_program_event())
}

/// The engine, for a message that only the liquidation actor may send.
fn asked_by_liquidation(input: &ReceiveInput) -> Engine {
    let engine = engine_state(input);
    assert_from_liquidation_actor(input);
    engine
}

fn surplus_holding(input: &ReceiveInput, engine: &Engine) -> Actor {
    Actor::new(
        compute_surplus_holding_pda(program_id(input)),
        engine.parameters.token_program_id,
    )
}

#[cfg(test)]
mod tests {
    use lee_core::{
        account::{AccountId, Actor},
        program::{Response, SyncMessage},
    };
    use stablecoin_core::{
        compute_surplus_holding_pda_seed,
        event::{BadDebtCancelled, StablecoinEvent as _, SurplusReleased},
        LiquidatableEngine, LiquidationConfig, FIXED_POINT_ONE,
    };

    use crate::test_utils::*;

    const LIQUIDATION: AccountId = AccountId::new([0x11; 32]);

    fn state(is_frozen: bool) -> StablecoinState {
        let mut engine = engine_at(1_000);
        engine.parameters.is_frozen = is_frozen;
        StablecoinState::LiquidatableEngine(LiquidatableEngine {
            config: LiquidationConfig {
                liquidation_account_id: LIQUIDATION,
                liquidation_program_id: OTHER_PROGRAM,
                liquidation_ratio: FIXED_POINT_ONE / 10 * 14,
            },
            engine,
        })
    }

    fn ask(from: Option<Actor>, state: &StablecoinState, message: &Message) -> Response {
        run(engine(), from, false, Some(state), message)
    }

    fn holding() -> Actor {
        token(surplus_id())
    }

    const CANCEL: Message = Message::CancelBadDebt { amount: 7 };
    const RELEASE: Message = Message::ReleaseSurplus {
        to: RECIPIENT,
        amount: 7,
    };

    #[test]
    fn bad_debt_is_burned_out_of_the_surplus_also_while_frozen() {
        for is_frozen in [false, true] {
            assert_eq!(
                ask(Some(outsider(LIQUIDATION)), &state(is_frozen), &CANCEL),
                Response::keep_state()
                    .send(
                        SyncMessage::new(holding(), &token_core::Message::Burn { amount: 7 })
                            .with_pda_seeds([compute_surplus_holding_pda_seed()])
                    )
                    .event(BadDebtCancelled { amount: 7 }.to_program_event())
            );
        }
    }

    #[test]
    fn surplus_goes_where_the_liquidation_actor_says() {
        assert_eq!(
            ask(Some(outsider(LIQUIDATION)), &state(false), &RELEASE),
            Response::keep_state()
                .send(
                    SyncMessage::new(
                        holding(),
                        &token_core::Message::Transfer {
                            to: RECIPIENT,
                            amount: 7
                        }
                    )
                    .with_pda_seeds([compute_surplus_holding_pda_seed()])
                )
                .event(
                    SurplusReleased {
                        to: RECIPIENT,
                        amount: 7
                    }
                    .to_program_event()
                )
        );
    }

    #[test]
    #[should_panic(expected = "Protocol is frozen")]
    fn no_surplus_leaves_while_frozen() {
        let _ = ask(Some(outsider(LIQUIDATION)), &state(true), &RELEASE);
    }

    #[test]
    #[should_panic(expected = "the surplus cannot be released to its own holding")]
    fn a_release_to_the_surplus_holding_panics() {
        let _ = ask(
            Some(outsider(LIQUIDATION)),
            &state(false),
            &Message::ReleaseSurplus {
                to: holding().account_id,
                amount: 7,
            },
        );
    }

    /// A root message, another account of the liquidation program, the same account under another
    /// program, and an engine that has no liquidation actor.
    #[test]
    fn nobody_else_may_touch_the_surplus() {
        let configured = state(false);
        let plain = StablecoinState::Engine(engine_at(1_000));
        for (from, state) in [
            (None, &configured),
            (Some(outsider(RECIPIENT)), &configured),
            (Some(token(LIQUIDATION)), &configured),
            (Some(outsider(LIQUIDATION)), &plain),
        ] {
            for message in [CANCEL, RELEASE] {
                let refused = std::panic::catch_unwind(|| ask(from, state, &message))
                    .expect_err("only the liquidation actor is heard");
                let text = refused
                    .downcast_ref::<&str>()
                    .expect("a refusal has a text");
                assert!(
                    text.contains("only the liquidation actor may send this"),
                    "{text}"
                );
            }
        }
    }
}
