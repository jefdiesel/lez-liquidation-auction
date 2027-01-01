//! `Initialize`: the program account writes the house, once.

use lee_core::{
    account::AccountId,
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    auction::ONE, compute_house_pda_seed, compute_ledger_pda_seed, AuctionTerms, House, Internal,
    LiquidationState, PriceSchedule, SystemTerms,
};
use program_revert::{require, INVALID_INPUT};
use stablecoin_core::compute_surplus_holding_pda;

use crate::{house_actor, ledger_actor, own_actor, program_id};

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
/// - The refusals of [`assert_usable`].
/// - `"auction terms need a protocol token"`: a forgotten token must not silently switch both
///   auctions off for good.
/// - The ledger's, when the house isn't the protocol token's mint authority.
pub(crate) fn initialize(
    input: &ReceiveInput,
    house: House,
    protocol_token: Option<AccountId>,
    auctions: AuctionTerms,
) -> Response {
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
    if protocol_token.is_some() {
        assert_usable(&house, &auctions);
    } else {
        require!(
            INVALID_INPUT,
            auctions == NO_AUCTIONS,
            "auction terms need a protocol token"
        );
    }
    let ledger = SystemTerms {
        host_engine_id: house.host_engine_id,
        host_program_id: house.host_program_id,
        token_program_id: house.token_program_id,
        stablecoin_definition_id: house.stablecoin_definition_id,
        surplus_holding_id: compute_surplus_holding_pda(house.host_program_id),
        auctions: protocol_token.map(|_| auctions),
    };
    Response::keep_state()
        .send(
            SyncMessage::new(house_actor(input), &Internal::InitializeHouse(house))
                .with_pda_seeds([compute_house_pda_seed()]),
        )
        .send(
            SyncMessage::new(ledger_actor(input), &Internal::InitializeLedger(ledger))
                .with_pda_seeds([compute_ledger_pda_seed()]),
        )
}

/// In milliseconds.
const ONE_YEAR: u64 = 365 * 24 * 60 * 60 * 1_000;

const NO_SCHEDULE: PriceSchedule = PriceSchedule {
    initial_price: 0,
    step_ratio: 0,
    step_milliseconds: 0,
    limit: 0,
};

const NO_AUCTIONS: AuctionTerms = AuctionTerms {
    protocol_token_definition_id: AccountId::new([0; 32]),
    surplus_threshold: 0,
    surplus_lot: 0,
    surplus_price: NO_SCHEDULE,
    debt_lot: 0,
    debt_price: NO_SCHEDULE,
};

/// # Failures
/// - `"the protocol token must be a third token"`.
/// - `"a lot must hold something"`.
/// - `"the surplus must leave room for the threshold and a lot"`: their sum would not fit.
/// - `"the surplus price must fall to a floor above zero"`.
/// - `"the debt auction's offer must rise to a cap"`.
/// - `"an auction's price must reach its limit within a year"`: until then nobody can close it, and
///   only one of each kind is open.
/// - `"the tokens for a whole debt auction must fit"`.
fn assert_usable(house: &House, terms: &AuctionTerms) {
    let token = terms.protocol_token_definition_id;
    require!(
        INVALID_INPUT,
        token != house.collateral_definition_id
            && token != house.stablecoin_definition_id
            && token != AccountId::new([0; 32]),
        "the protocol token must be a third token"
    );
    require!(
        INVALID_INPUT,
        terms.surplus_lot > 0 && terms.debt_lot > 0,
        "a lot must hold something"
    );
    require!(
        INVALID_INPUT,
        terms
            .surplus_threshold
            .checked_add(terms.surplus_lot)
            .is_some(),
        "the surplus must leave room for the threshold and a lot"
    );
    require!(
        INVALID_INPUT,
        terms.surplus_price.is_falling(),
        "the surplus price must fall to a floor above zero"
    );
    require!(
        INVALID_INPUT,
        terms.debt_price.is_rising(),
        "the debt auction's offer must rise to a cap"
    );
    require!(
        INVALID_INPUT,
        terms.surplus_price.is_exhausted(ONE_YEAR) && terms.debt_price.is_exhausted(ONE_YEAR),
        "an auction's price must reach its limit within a year"
    );
    require!(
        INVALID_INPUT,
        terms.debt_price.at_limit(terms.debt_lot).is_some(),
        "the tokens for a whole debt auction must fit"
    );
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
    use super::PriceSchedule;
    use crate::test_utils::*;

    fn message(house: House, auctions: Option<AuctionTerms>) -> Message {
        let terms = auctions.unwrap_or(super::NO_AUCTIONS);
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
            protocol_token_definition_id: auctions.map(|terms| terms.protocol_token_definition_id),
            surplus_threshold: terms.surplus_threshold,
            surplus_lot: terms.surplus_lot,
            surplus_initial_price: terms.surplus_price.initial_price,
            surplus_step_ratio: terms.surplus_price.step_ratio,
            surplus_step_milliseconds: terms.surplus_price.step_milliseconds,
            surplus_price_floor: terms.surplus_price.limit,
            debt_lot: terms.debt_lot,
            debt_initial_price: terms.debt_price.initial_price,
            debt_step_ratio: terms.debt_price.step_ratio,
            debt_step_milliseconds: terms.debt_price.step_milliseconds,
            debt_price_cap: terms.debt_price.limit,
        }
    }

    fn initialize(house: House) -> Response {
        initialize_with(house, Some(auction_terms()))
    }

    fn initialize_with(house: House, auctions: Option<AuctionTerms>) -> Response {
        run(
            own(LIQUIDATION),
            None,
            true,
            None,
            &message(house, auctions),
        )
    }

    #[test]
    fn the_program_account_creates_the_house_and_the_ledger() {
        for auctions in [Some(auction_terms()), None] {
            assert_eq!(
                initialize_with(house(), auctions),
                Response::keep_state()
                    .send(
                        SyncMessage::new(house_actor(), &Internal::InitializeHouse(house()))
                            .with_pda_seeds([compute_house_pda_seed()]),
                    )
                    .send(
                        SyncMessage::new(
                            ledger_actor(),
                            &Internal::InitializeLedger(SystemTerms {
                                auctions,
                                ..system_terms()
                            })
                        )
                        .with_pda_seeds([compute_ledger_pda_seed()]),
                    )
            );
        }
    }

    #[test]
    #[should_panic(expected = "auction terms need a protocol token")]
    fn auction_terms_without_a_token_panic() {
        let mut message = message(house(), Some(auction_terms()));
        if let Message::Initialize {
            protocol_token_definition_id,
            ..
        } = &mut message
        {
            *protocol_token_definition_id = None;
        }
        let _ = run(own(LIQUIDATION), None, true, None, &message);
    }

    #[test]
    #[should_panic(expected = "the protocol token must be a third token")]
    fn the_stablecoin_as_protocol_token_panics() {
        let _ = initialize_with(
            house(),
            Some(AuctionTerms {
                protocol_token_definition_id: STABLECOIN_DEFINITION,
                ..auction_terms()
            }),
        );
    }

    #[test]
    #[should_panic(expected = "a lot must hold something")]
    fn an_empty_lot_panics() {
        let _ = initialize_with(
            house(),
            Some(AuctionTerms {
                debt_lot: 0,
                ..auction_terms()
            }),
        );
    }

    #[test]
    #[should_panic(expected = "the surplus must leave room for the threshold and a lot")]
    fn a_threshold_no_surplus_can_reach_panics() {
        let _ = initialize_with(
            house(),
            Some(AuctionTerms {
                surplus_threshold: u128::MAX,
                ..auction_terms()
            }),
        );
    }

    #[test]
    #[should_panic(expected = "the surplus price must fall to a floor above zero")]
    fn a_surplus_price_that_rises_panics() {
        let terms = auction_terms();
        let _ = initialize_with(
            house(),
            Some(AuctionTerms {
                surplus_price: terms.debt_price,
                ..terms
            }),
        );
    }

    #[test]
    #[should_panic(expected = "the debt auction's offer must rise to a cap")]
    fn a_debt_offer_that_falls_panics() {
        let terms = auction_terms();
        let _ = initialize_with(
            house(),
            Some(AuctionTerms {
                debt_price: terms.surplus_price,
                ..terms
            }),
        );
    }

    /// A debt offer that hardly moves, and a surplus price that is at its floor after one step of
    /// half a year and may be closed a step later: after a year exactly, or a moment too late.
    #[test]
    fn a_price_must_reach_its_limit_within_a_year() {
        let terms = auction_terms();
        let slow = AuctionTerms {
            debt_price: PriceSchedule {
                step_ratio: ONE + 1,
                ..terms.debt_price
            },
            ..terms
        };
        let one_step = |step_milliseconds| {
            let price = terms.surplus_price;
            let limit = price.price_at(price.step_milliseconds);
            AuctionTerms {
                surplus_price: PriceSchedule {
                    step_milliseconds,
                    limit,
                    ..price
                },
                ..terms
            }
        };
        let half_a_year = 15_768_000_000;
        let _ = initialize_with(house(), Some(one_step(half_a_year)));
        for bad in [slow, one_step(half_a_year + 1)] {
            let said = refusal(|| initialize_with(house(), Some(bad)));
            assert!(
                said.contains("must reach its limit within a year"),
                "{said}"
            );
        }
    }

    #[test]
    #[should_panic(expected = "the tokens for a whole debt auction must fit")]
    fn a_debt_lot_worth_too_many_tokens_panics() {
        let _ = initialize_with(
            house(),
            Some(AuctionTerms {
                debt_lot: u128::MAX / 8 + 1,
                ..auction_terms()
            }),
        );
    }

    /// With a protocol token it first asks who may mint: see the ledger's own tests.
    #[test]
    fn without_a_protocol_token_the_ledger_starts_at_once() {
        let terms = SystemTerms {
            auctions: None,
            ..system_terms()
        };
        let response = run(
            ledger_actor(),
            Some(own(LIQUIDATION)),
            true,
            None,
            &Internal::InitializeLedger(terms.clone()),
        );
        assert_eq!(
            response,
            Response::set_state(LiquidationState::Ledger(Ledger { terms, ..ledger() }).encode())
        );
    }

    #[test]
    #[should_panic(expected = "the ledger is already initialized")]
    fn a_second_ledger_panics() {
        let _ = run(
            ledger_actor(),
            Some(own(LIQUIDATION)),
            true,
            Some(&LiquidationState::Ledger(ledger())),
            &Internal::InitializeLedger(system_terms()),
        );
    }

    #[test]
    #[should_panic(expected = "only the program account may send this")]
    fn a_ledger_from_a_seat_panics() {
        let _ = run(
            ledger_actor(),
            Some(own(BIDDER)),
            true,
            None,
            &Internal::InitializeLedger(system_terms()),
        );
    }

    #[test]
    #[should_panic(expected = "only the program's own account may initialize it")]
    fn an_unsigned_initialize_panics() {
        let _ = run(own(LIQUIDATION), None, false, None, &message(house(), None));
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

    use liquidation_core::{
        auction::ONE, compute_house_pda_seed, compute_ledger_pda_seed, AuctionTerms, Ledger,
        SystemTerms,
    };
}
