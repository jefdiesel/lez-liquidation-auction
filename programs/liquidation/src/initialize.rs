//! `Initialize`: the program account writes the house and creates the proceeds holding, once.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    auction::ONE, compute_house_pda_seed, compute_proceeds_pda, compute_proceeds_pda_seed, House,
    Internal, LiquidationState,
};
use program_revert::{require, INVALID_INPUT};

use crate::{house_actor, own_actor, program_id};

/// At the program account, signed by it as a root message.
///
/// # Failures
/// - `"only the program's own account may initialize it"`.
/// - `"the host and the price feed must be other programs"`: a message from this program is decoded
///   as an [`Internal`].
/// - `"the two tokens must differ"`.
/// - `"the discount must grow and stay below 100 %"`.
/// - `"the reward must be below 100 %"`.
/// - `"a price must be allowed some age"`: the clock may be a block ahead of any feed.
pub(crate) fn initialize(input: &ReceiveInput, house: House) -> Response {
    let program = program_id(input);
    require!(
        INVALID_INPUT,
        input.receiver.account_id == program && input.is_authorized() && input.from.is_none(),
        "only the program's own account may initialize it"
    );
    let is_other = |id: AccountId| id != program && id != AccountId::new([0; 32]);
    require!(
        INVALID_INPUT,
        is_other(house.host_program_id)
            && is_other(house.price_feed_program_id)
            && is_other(house.token_program_id),
        "the host and the price feed must be other programs"
    );
    require!(
        INVALID_INPUT,
        house.collateral_definition_id != house.stablecoin_definition_id,
        "the two tokens must differ"
    );
    require!(
        INVALID_INPUT,
        house.discount.is_valid(),
        "the discount must grow and stay below 100 %"
    );
    require!(
        INVALID_INPUT,
        house.reward_ratio < ONE,
        "the reward must be below 100 %"
    );
    require!(
        INVALID_INPUT,
        house.maximum_price_age_milliseconds > 0,
        "a price must be allowed some age"
    );
    let proceeds = Actor::new(compute_proceeds_pda(program), house.token_program_id);
    let definition = house.stablecoin_definition_id;
    Response::keep_state()
        .send(
            SyncMessage::new(house_actor(input), &Internal::InitializeHouse(house))
                .with_pda_seeds([compute_house_pda_seed()]),
        )
        .send(
            SyncMessage::new(
                proceeds,
                &token_core::Message::InitializeHolding { definition },
            )
            .with_pda_seeds([compute_proceeds_pda_seed()]),
        )
}

/// At the house, from the program account.
///
/// # Failures
/// - `"only the program account may send this"`.
/// - `"the house is already initialized"`.
pub(crate) fn initialize_house(input: &ReceiveInput, house: House) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, program_id(input)))
            && input.receiver == house_actor(input),
        "only the program account may send this"
    );
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "the house is already initialized"
    );
    Response::set_state(LiquidationState::House(house).encode())
}

#[cfg(test)]
mod tests {
    use crate::test_utils::*;

    fn message(house: House) -> Message {
        Message::Initialize {
            host_engine_id: house.host_engine_id,
            host_program_id: house.host_program_id,
            token_program_id: house.token_program_id,
            collateral_definition_id: house.collateral_definition_id,
            stablecoin_definition_id: house.stablecoin_definition_id,
            price_feed_id: house.price_feed_id,
            price_feed_program_id: house.price_feed_program_id,
            maximum_price_age_milliseconds: house.maximum_price_age_milliseconds,
            initial_discount: house.discount.initial_discount,
            discount_per_millisecond: house.discount.discount_per_millisecond,
            maximum_discount: house.discount.maximum_discount,
            reward_ratio: house.reward_ratio,
        }
    }

    fn initialize(house: House) -> Response {
        run(own(LIQUIDATION), None, true, None, &message(house))
    }

    #[test]
    fn the_program_account_creates_the_house_and_the_proceeds_holding() {
        assert_eq!(
            initialize(house()),
            Response::keep_state()
                .send(
                    SyncMessage::new(house_actor(), &Internal::InitializeHouse(house()))
                        .with_pda_seeds([compute_house_pda_seed()]),
                )
                .send(
                    SyncMessage::new(
                        proceeds(),
                        &token_core::Message::InitializeHolding {
                            definition: STABLECOIN_DEFINITION,
                        },
                    )
                    .with_pda_seeds([compute_proceeds_pda_seed()]),
                )
        );
    }

    #[test]
    #[should_panic(expected = "only the program's own account may initialize it")]
    fn an_unsigned_initialize_panics() {
        let _ = run(own(LIQUIDATION), None, false, None, &message(house()));
    }

    #[test]
    #[should_panic(expected = "the host and the price feed must be other programs")]
    fn a_feed_of_this_program_panics() {
        let _ = initialize(House {
            price_feed_program_id: LIQUIDATION,
            ..house()
        });
    }

    #[test]
    #[should_panic(expected = "the two tokens must differ")]
    fn one_token_for_both_sides_panics() {
        let _ = initialize(House {
            stablecoin_definition_id: COLLATERAL_DEFINITION,
            ..house()
        });
    }

    #[test]
    #[should_panic(expected = "the discount must grow and stay below 100 %")]
    fn a_full_discount_panics() {
        let mut house = house();
        house.discount.maximum_discount = ONE;
        let _ = initialize(house);
    }

    #[test]
    #[should_panic(expected = "the reward must be below 100 %")]
    fn a_full_reward_panics() {
        let _ = initialize(House {
            reward_ratio: ONE,
            ..house()
        });
    }

    #[test]
    #[should_panic(expected = "the house is already initialized")]
    fn a_second_house_panics() {
        let _ = run(
            house_actor(),
            Some(own(LIQUIDATION)),
            true,
            Some(&LiquidationState::House(house())),
            &Internal::InitializeHouse(house()),
        );
    }

    #[test]
    #[should_panic(expected = "only the program account may send this")]
    fn a_house_from_a_seat_panics() {
        let _ = run(
            house_actor(),
            Some(own(BIDDER)),
            true,
            None,
            &Internal::InitializeHouse(house()),
        );
    }

    use liquidation_core::{auction::ONE, compute_house_pda_seed, compute_proceeds_pda_seed};
}
