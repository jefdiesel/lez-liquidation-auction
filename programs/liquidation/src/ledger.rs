//! The ledger: bad debt in, and out again through the surplus or a debt auction.
//!
//! `Settle`, `StartSurplusAuction` and `StartDebtAuction` are one conversation, depth first:
//!
//! 1. The ledger parks the step, has the host's engine mint the fees that have accrued, and asks
//!    the surplus holding for its state.
//! 2. With the balance in the reply it burns surplus against bad debt, starts an auction, or both.
//!
//! The host hears only the house, so what the ledger wants done with the surplus goes through it.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, StateReply, SyncMessage},
};
use liquidation_core::{
    compute_auction_pda, compute_debt_auction_pda, compute_house_pda, compute_surplus_auction_pda,
    event::{BadDebtSettled, LiquidationEvent as _, ShortfallReported},
    AuctionTerms, House, Internal, Ledger, LedgerStep, LiquidationState, SystemTerms,
};
use program_revert::{require, revert, UnwrapOrRevert as _, ARITHMETIC, INVALID_INPUT};
use token_core::TokenState;

use crate::{debt_auction, house_actor, ledger_actor, own_actor, program_id, surplus_auction};

/// At the ledger, from the program account. With a protocol token it first asks the token's
/// definition who may mint.
///
/// # Failures
/// - `"only the program account may send this"`.
/// - `"the ledger is already initialized"`.
pub(crate) fn initialize_ledger(input: &ReceiveInput, terms: SystemTerms) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, program_id(input)))
            && input.receiver == ledger_actor(input),
        "only the program account may send this"
    );
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "the ledger is already initialized"
    );
    let definition = terms.auctions.map(|auctions| {
        Actor::new(
            auctions.protocol_token_definition_id,
            terms.token_program_id,
        )
    });
    let ledger = save(Ledger {
        terms,
        bad_debt: 0,
        debt_on_auction: 0,
        surplus_on_auction: 0,
        next_surplus_auction: 0,
        next_debt_auction: 0,
        pending: definition.map(|_| LedgerStep::CheckProtocolToken),
    });
    match definition {
        Some(definition) => ledger
            .send_sync(definition, &token_core::Message::ReadState)
            .send_sync(ledger_actor(input), &Internal::AssertTokenChecked),
        None => ledger,
    }
}

/// At the ledger, from itself: a token program that does not answer must not leave the mint
/// authority unchecked and the ledger waiting for ever.
///
/// # Failures
/// - `"only the ledger may send this"`.
/// - `"the ledger is waiting for an answer"`.
pub(crate) fn assert_token_checked(input: &ReceiveInput, ledger: &Ledger) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(ledger_actor(input)),
        "only the ledger may send this"
    );
    assert_idle(ledger);
    Response::keep_state()
}

/// Nothing changes the books between a question and its answer. The stablecoin and the token
/// program of this repository send nothing that could; another host might.
fn assert_idle(ledger: &Ledger) {
    require!(
        INVALID_INPUT,
        ledger.pending.is_none(),
        "the ledger is waiting for an answer"
    );
}

/// At the ledger, from anyone: park `step`, have the host mint its fees and ask the surplus holding
/// what it has.
///
/// # Failures
/// - `"the ledger is waiting for an answer"`.
/// - `"there is no bad debt to settle"`.
/// - `"bad debt comes first"`: no surplus is sold while there is any, on auction or not.
/// - `"another surplus auction is open"`, `"another debt auction is open"`.
/// - `"without a protocol token there are no such auctions"`.
pub(crate) fn begin(mut ledger: Ledger, step: LedgerStep) -> Response {
    assert_idle(&ledger);
    match step {
        LedgerStep::CheckProtocolToken => {
            revert!(INVALID_INPUT, "the token is checked at initialization")
        }
        LedgerStep::Settle => require!(
            INVALID_INPUT,
            ledger.bad_debt > 0,
            "there is no bad debt to settle"
        ),
        LedgerStep::StartSurplusAuction => {
            let _ = auction_terms(&ledger);
            require!(
                INVALID_INPUT,
                ledger.bad_debt == 0 && ledger.debt_on_auction == 0,
                "bad debt comes first"
            );
            require!(
                INVALID_INPUT,
                ledger.surplus_on_auction == 0,
                "another surplus auction is open"
            );
        }
        LedgerStep::StartDebtAuction => {
            let _ = auction_terms(&ledger);
            require!(
                INVALID_INPUT,
                ledger.debt_on_auction == 0,
                "another debt auction is open"
            );
        }
    }
    let engine = ledger.terms.host_engine();
    let holding = ledger.terms.surplus_holding();
    ledger.pending = Some(step);
    save(ledger)
        .send_sync(engine, &stablecoin_core::Message::AccrueStabilityFee)
        .send_sync(holding, &token_core::Message::ReadState)
}

/// At the ledger, from an account of the token program: the state that was asked for with
/// `token_core::Message::ReadState`.
///
/// # Failures
/// - `"the ledger is not waiting for an answer"`.
/// - `"this is not the account the ledger asked"`.
/// - `"the token program's reply must decode"`.
/// - Those of [`check_protocol_token`], [`settle`], [`start_surplus_auction`] and
///   [`start_debt_auction`].
pub(crate) fn on_token_reply(input: &ReceiveInput, mut ledger: Ledger) -> Response {
    let step = ledger
        .pending
        .take()
        .unwrap_or_revert(INVALID_INPUT, "the ledger is not waiting for an answer");
    let asked = match step {
        LedgerStep::CheckProtocolToken => Actor::new(
            auction_terms(&ledger).protocol_token_definition_id,
            ledger.terms.token_program_id,
        ),
        LedgerStep::Settle | LedgerStep::StartSurplusAuction | LedgerStep::StartDebtAuction => {
            ledger.terms.surplus_holding()
        }
    };
    require!(
        INVALID_INPUT,
        input.from == Some(asked),
        "this is not the account the ledger asked"
    );
    let reply: StateReply = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "the token program's reply must decode");
    let state = TokenState::decode(&reply.state);
    match step {
        LedgerStep::CheckProtocolToken => {
            check_protocol_token(input, state.as_ref());
            save(ledger)
        }
        LedgerStep::Settle => settle(input, ledger, balance(state)),
        LedgerStep::StartSurplusAuction => start_surplus_auction(input, ledger, balance(state)),
        LedgerStep::StartDebtAuction => start_debt_auction(input, ledger, balance(state)),
    }
}

/// # Failures
/// - `"the house must be the protocol token's mint authority"`: no debt auction could pay a bidder,
///   or somebody else could mint too.
fn check_protocol_token(input: &ReceiveInput, state: Option<&TokenState>) {
    let house = compute_house_pda(program_id(input));
    require!(
        INVALID_INPUT,
        matches!(state, Some(TokenState::Definition(token)) if token.authority == Some(house)),
        "the house must be the protocol token's mint authority"
    );
}

/// # Failures
/// - `"there is no surplus to settle with"`.
fn settle(input: &ReceiveInput, ledger: Ledger, surplus: u128) -> Response {
    require!(
        INVALID_INPUT,
        surplus > 0,
        "there is no surplus to settle with"
    );
    let (ledger, messages) = burn_surplus(input, ledger, surplus);
    attach(save(ledger), messages)
}

/// # Failures
/// - `"the surplus is below the threshold and a lot"`.
fn start_surplus_auction(input: &ReceiveInput, mut ledger: Ledger, surplus: u128) -> Response {
    let auctions = auction_terms(&ledger);
    require!(
        INVALID_INPUT,
        auctions
            .surplus_threshold
            .checked_add(auctions.surplus_lot)
            .is_some_and(|needed| surplus >= needed),
        "the surplus is below the threshold and a lot"
    );
    let id = ledger.next_surplus_auction;
    ledger.next_surplus_auction = following(id);
    ledger.surplus_on_auction = auctions.surplus_lot;
    let terms = ledger.terms.clone();
    surplus_auction::start(input, save(ledger), &terms, &auctions, id)
}

/// Settles first, so that neither fees that accrue meanwhile nor a unit from a stranger can keep a
/// debt auction from starting.
///
/// # Failures
/// - `"the bad debt is below a lot"`, after the surplus is burned.
fn start_debt_auction(input: &ReceiveInput, ledger: Ledger, surplus: u128) -> Response {
    let auctions = auction_terms(&ledger);
    let (mut ledger, messages) = burn_surplus(input, ledger, surplus);
    ledger.bad_debt = ledger
        .bad_debt
        .checked_sub(auctions.debt_lot)
        .unwrap_or_revert(INVALID_INPUT, "the bad debt is below a lot");
    ledger.debt_on_auction = auctions.debt_lot;
    let id = ledger.next_debt_auction;
    ledger.next_debt_auction = following(id);
    let terms = ledger.terms.clone();
    let response = attach(save(ledger), messages);
    debt_auction::start(input, response, &terms, &auctions, id)
}

/// Takes what `surplus` can pay off the bad debt, and the message that burns it, if there is any.
fn burn_surplus(
    input: &ReceiveInput,
    mut ledger: Ledger,
    surplus: u128,
) -> (Ledger, Option<(SyncMessage, BadDebtSettled)>) {
    let amount = surplus.min(ledger.bad_debt);
    ledger.bad_debt = ledger
        .bad_debt
        .checked_sub(amount)
        .expect("at most the bad debt is burned");
    let burned = (amount > 0).then(|| {
        (
            SyncMessage::new(house_actor(input), &Internal::CancelBadDebt { amount }),
            BadDebtSettled {
                amount,
                bad_debt: ledger.bad_debt,
            },
        )
    });
    (ledger, burned)
}

fn attach(response: Response, burned: Option<(SyncMessage, BadDebtSettled)>) -> Response {
    match burned {
        Some((message, event)) => response.send(message).event(event.to_program_event()),
        None => response,
    }
}

/// At the ledger, from a collateral auction that ended without covering its debt.
///
/// # Failures
/// - `"only the auction itself may report its shortfall"`.
/// - `"the ledger is waiting for an answer"`.
pub(crate) fn report_shortfall(
    input: &ReceiveInput,
    mut ledger: Ledger,
    position: AccountId,
    nonce: u64,
    shortfall: u128,
) -> Response {
    let auction = compute_auction_pda(program_id(input), position, nonce);
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, auction)),
        "only the auction itself may report its shortfall"
    );
    assert_idle(&ledger);
    ledger.bad_debt = ledger
        .bad_debt
        .checked_add(shortfall)
        .unwrap_or_revert(ARITHMETIC, "bad debt overflow");
    let event = ShortfallReported {
        auction,
        shortfall,
        bad_debt: ledger.bad_debt,
    };
    save(ledger).event(event.to_program_event())
}

/// At the ledger, from the open surplus auction.
///
/// # Failures
/// - `"only the open surplus auction may send this"`.
/// - `"the ledger is waiting for an answer"`.
pub(crate) fn surplus_auction_ended(input: &ReceiveInput, mut ledger: Ledger, id: u64) -> Response {
    let auction = compute_surplus_auction_pda(program_id(input), id);
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, auction))
            && ledger.surplus_on_auction > 0
            && following(id) == ledger.next_surplus_auction,
        "only the open surplus auction may send this"
    );
    assert_idle(&ledger);
    ledger.surplus_on_auction = 0;
    save(ledger)
}

/// At the ledger, from the open debt auction: what it did not raise is bad debt again.
///
/// # Failures
/// - `"only the open debt auction may send this"`.
/// - `"the ledger is waiting for an answer"`.
pub(crate) fn debt_auction_ended(
    input: &ReceiveInput,
    mut ledger: Ledger,
    id: u64,
    debt_returned: u128,
) -> Response {
    let auction = compute_debt_auction_pda(program_id(input), id);
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, auction))
            && ledger.debt_on_auction > 0
            && debt_returned <= ledger.debt_on_auction
            && following(id) == ledger.next_debt_auction,
        "only the open debt auction may send this"
    );
    assert_idle(&ledger);
    ledger.debt_on_auction = 0;
    ledger.bad_debt = ledger
        .bad_debt
        .checked_add(debt_returned)
        .unwrap_or_revert(ARITHMETIC, "bad debt overflow");
    save(ledger)
}

/// At the house, from its ledger: have the host burn surplus.
///
/// # Failures
/// - `"only the ledger may send this"`.
pub(crate) fn cancel_bad_debt(input: &ReceiveInput, amount: u128) -> Response {
    forward(input, &stablecoin_core::Message::CancelBadDebt { amount })
}

/// At the house, from its ledger: have the host send surplus to the holding `to`.
///
/// # Failures
/// - `"only the ledger may send this"`.
pub(crate) fn release_surplus(input: &ReceiveInput, to: AccountId, amount: u128) -> Response {
    forward(
        input,
        &stablecoin_core::Message::ReleaseSurplus { to, amount },
    )
}

fn forward(input: &ReceiveInput, message: &stablecoin_core::Message) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(ledger_actor(input)),
        "only the ledger may send this"
    );
    Response::keep_state().send_sync(house_state(input).host_engine(), message)
}

fn house_state(input: &ReceiveInput) -> House {
    let Some(LiquidationState::House(house)) = LiquidationState::decode(&input.pre_state) else {
        revert!(INVALID_INPUT, "this actor is not the house");
    };
    house
}

/// # Failures
/// - `"without a protocol token there are no such auctions"`.
fn auction_terms(ledger: &Ledger) -> AuctionTerms {
    ledger.terms.auctions.unwrap_or_revert(
        INVALID_INPUT,
        "without a protocol token there are no such auctions",
    )
}

/// # Failures
/// - `"the surplus holding has no balance"`: the host has not created it.
fn balance(state: Option<TokenState>) -> u128 {
    let Some(TokenState::Holding(holding)) = state else {
        revert!(INVALID_INPUT, "the surplus holding has no balance");
    };
    holding.balance
}

fn following(id: u64) -> u64 {
    id.checked_add(1)
        .unwrap_or_revert(ARITHMETIC, "auction ids are used up")
}

fn save(ledger: Ledger) -> Response {
    Response::set_state(LiquidationState::Ledger(ledger).encode())
}

#[cfg(test)]
mod tests {
    use liquidation_core::{compute_debt_auction_pda_seed, compute_proceeds_pda_seed, DebtAuction};
    use token_core::{TokenDefinition, TokenHolding};

    use super::*;
    use crate::test_utils::{auction_terms, house_actor, ledger_actor, *};

    fn state(ledger: Ledger) -> LiquidationState {
        LiquidationState::Ledger(ledger)
    }

    fn with(bad_debt: u128, pending: Option<LedgerStep>) -> Ledger {
        Ledger {
            bad_debt,
            pending,
            ..ledger()
        }
    }

    fn ask(ledger: Ledger, message: &Message) -> Response {
        run(ledger_actor(), None, false, Some(&state(ledger)), message)
    }

    fn surplus() -> Actor {
        system_terms().surplus_holding()
    }

    fn reply(token: &TokenState) -> StateReply {
        StateReply {
            state: ActorState::from(token.encode()),
        }
    }

    fn holds(balance: u128) -> StateReply {
        reply(&TokenState::Holding(TokenHolding {
            definition_id: STABLECOIN_DEFINITION,
            balance,
        }))
    }

    fn answered(ledger: Ledger, reply: &StateReply) -> Response {
        run(
            ledger_actor(),
            Some(surplus()),
            false,
            Some(&state(ledger)),
            reply,
        )
    }

    #[test]
    fn a_step_has_the_fees_minted_and_then_asks_for_the_surplus() {
        for (bad_debt, message, step) in [
            (7, Message::Settle, LedgerStep::Settle),
            (
                0,
                Message::StartSurplusAuction,
                LedgerStep::StartSurplusAuction,
            ),
            (7, Message::StartDebtAuction, LedgerStep::StartDebtAuction),
        ] {
            assert_eq!(
                ask(with(bad_debt, None), &message),
                save(with(bad_debt, Some(step)))
                    .send_sync(host(), &stablecoin_core::Message::AccrueStabilityFee)
                    .send_sync(surplus(), &token_core::Message::ReadState)
            );
        }
    }

    #[test]
    fn a_step_that_cannot_work_is_refused_at_once() {
        let open_debt = Ledger {
            debt_on_auction: 50,
            ..with(60, None)
        };
        let only_on_auction = Ledger {
            debt_on_auction: 50,
            ..ledger()
        };
        let open_surplus = Ledger {
            surplus_on_auction: 100,
            ..ledger()
        };
        let mut no_token = with(60, None);
        no_token.terms.auctions = None;
        for (ledger, message, text) in [
            (ledger(), Message::Settle, "there is no bad debt to settle"),
            (
                with(1, None),
                Message::StartSurplusAuction,
                "bad debt comes first",
            ),
            (
                only_on_auction,
                Message::StartSurplusAuction,
                "bad debt comes first",
            ),
            (
                open_surplus,
                Message::StartSurplusAuction,
                "another surplus auction is open",
            ),
            (
                open_debt,
                Message::StartDebtAuction,
                "another debt auction is open",
            ),
            (
                no_token.clone(),
                Message::StartDebtAuction,
                "without a protocol token",
            ),
            (
                no_token,
                Message::StartSurplusAuction,
                "without a protocol token",
            ),
            (
                with(1, Some(LedgerStep::Settle)),
                Message::Settle,
                "the ledger is waiting for an answer",
            ),
        ] {
            let said = refusal(|| ask(ledger.clone(), &message));
            assert!(said.contains(text), "{said}");
        }
    }

    #[test]
    fn settling_burns_the_smaller_of_the_two() {
        for (bad_debt, has, burned) in [(30, 100, 30), (100, 30, 30), (30, 30, 30)] {
            let left = bad_debt - burned;
            assert_eq!(
                answered(with(bad_debt, Some(LedgerStep::Settle)), &holds(has)),
                save(with(left, None))
                    .send_sync(house_actor(), &Internal::CancelBadDebt { amount: burned })
                    .event(
                        BadDebtSettled {
                            amount: burned,
                            bad_debt: left,
                        }
                        .to_program_event()
                    )
            );
        }
        let said = refusal(|| answered(with(30, Some(LedgerStep::Settle)), &holds(0)));
        assert!(
            said.contains("there is no surplus to settle with"),
            "{said}"
        );
    }

    /// 7 units of surplus are burned, a lot of 50 goes to the auction and 3 stay.
    #[test]
    fn a_debt_auction_starts_after_the_surplus_is_burned() {
        let id = compute_debt_auction_pda(LIQUIDATION, 0);
        let response = answered(with(60, Some(LedgerStep::StartDebtAuction)), &holds(7));
        let after = Ledger {
            bad_debt: 3,
            debt_on_auction: 50,
            next_debt_auction: 1,
            ..ledger()
        };
        assert_eq!(
            response,
            save(after)
                .send_sync(house_actor(), &Internal::CancelBadDebt { amount: 7 })
                .event(
                    BadDebtSettled {
                        amount: 7,
                        bad_debt: 53,
                    }
                    .to_program_event()
                )
                .send(
                    SyncMessage::new(
                        token(compute_proceeds(id)),
                        &token_core::Message::InitializeHolding {
                            definition: STABLECOIN_DEFINITION
                        }
                    )
                    .with_pda_seeds([compute_proceeds_pda_seed(id)])
                )
                .send(
                    SyncMessage::new(
                        own(id),
                        &Internal::OpenDebtAuction(DebtAuction {
                            id: 0,
                            token_program_id: TOKEN,
                            protocol_token_definition_id: PROTOCOL_TOKEN,
                            price: auction_terms().debt_price,
                            opened_at: 0,
                            debt_to_cover: 50,
                            debt_covered: 0,
                            minted: 0,
                            debt_returned: 0,
                            pending: None,
                        })
                    )
                    .with_pda_seeds([compute_debt_auction_pda_seed(0)])
                )
        );
    }

    fn compute_proceeds(auction: AccountId) -> AccountId {
        liquidation_core::compute_proceeds_pda(LIQUIDATION, auction)
    }

    #[test]
    fn a_debt_auction_needs_a_lot_of_debt_after_the_surplus() {
        for (bad_debt, has) in [(49, 0), (50, 1), (60, 11), (50, 1_000)] {
            let said = refusal(|| {
                answered(
                    with(bad_debt, Some(LedgerStep::StartDebtAuction)),
                    &holds(has),
                )
            });
            assert!(said.contains("the bad debt is below a lot"), "{said}");
        }
        // Without surplus there is nothing to burn, and no message that burns nothing.
        let response = answered(with(50, Some(LedgerStep::StartDebtAuction)), &holds(0));
        assert!(response.events.is_empty());
        assert!(response
            .sync_messages
            .iter()
            .all(|message| message.to != house_actor()));
        let _ = answered(with(61, Some(LedgerStep::StartDebtAuction)), &holds(11));
    }

    #[test]
    fn a_surplus_auction_needs_the_threshold_and_a_lot() {
        for has in [0, 100, 1_000, 1_099] {
            let said =
                refusal(|| answered(with(0, Some(LedgerStep::StartSurplusAuction)), &holds(has)));
            assert!(said.contains("below the threshold and a lot"), "{said}");
        }
    }

    #[test]
    fn only_the_account_it_asked_is_heard() {
        let waiting = with(30, Some(LedgerStep::Settle));
        for (from, ledger, text) in [
            (token(BIDDER), waiting, "this is not the account"),
            (
                surplus(),
                with(30, None),
                "the ledger is not waiting for an answer",
            ),
        ] {
            let said = refusal(|| {
                run(
                    ledger_actor(),
                    Some(from),
                    false,
                    Some(&state(ledger.clone())),
                    &holds(1_000),
                )
            });
            assert!(said.contains(text), "{said}");
        }
    }

    #[test]
    fn a_shortfall_is_added_and_only_its_own_auction_may_report_it() {
        let report = Internal::ReportShortfall {
            position: OWNER,
            nonce: NONCE,
            shortfall: 5,
        };
        let sent = |from| {
            run(
                ledger_actor(),
                Some(from),
                false,
                Some(&state(with(7, None))),
                &report,
            )
        };
        assert_eq!(
            sent(auction_actor()),
            save(with(12, None)).event(
                ShortfallReported {
                    auction: auction_id(),
                    shortfall: 5,
                    bad_debt: 12,
                }
                .to_program_event()
            )
        );
        let said = refusal(|| {
            let waiting = state(with(7, Some(LedgerStep::StartSurplusAuction)));
            let from = Some(auction_actor());
            run(ledger_actor(), from, false, Some(&waiting), &report)
        });
        assert!(said.contains("waiting for an answer"), "{said}");
        for from in [house_actor(), own(OWNER), ledger_actor()] {
            let said = refusal(|| sent(from));
            assert!(said.contains("only the auction itself"), "{said}");
        }
    }

    #[test]
    fn an_ended_auction_reports_once() {
        let open = Ledger {
            bad_debt: 7,
            debt_on_auction: 50,
            surplus_on_auction: 100,
            next_debt_auction: 4,
            next_surplus_auction: 2,
            ..ledger()
        };
        let sent = |ledger: &Ledger, from: AccountId, message: &Internal| {
            run(
                ledger_actor(),
                Some(own(from)),
                false,
                Some(&state(ledger.clone())),
                message,
            )
        };
        let debt = Internal::DebtAuctionEnded {
            id: 3,
            debt_returned: 20,
        };
        let surplus = Internal::SurplusAuctionEnded { id: 1 };
        let debt_auction = compute_debt_auction_pda(LIQUIDATION, 3);
        let surplus_auction = compute_surplus_auction_pda(LIQUIDATION, 1);
        let no_debt = Ledger {
            bad_debt: 27,
            debt_on_auction: 0,
            ..open.clone()
        };
        let no_surplus = Ledger {
            surplus_on_auction: 0,
            ..open.clone()
        };
        assert_eq!(sent(&open, debt_auction, &debt), save(no_debt.clone()));
        assert_eq!(
            sent(&open, surplus_auction, &surplus),
            save(no_surplus.clone())
        );
        let waiting = Ledger {
            pending: Some(LedgerStep::Settle),
            ..open.clone()
        };
        for (from, message) in [(debt_auction, &debt), (surplus_auction, &surplus)] {
            let said = refusal(|| sent(&waiting, from, message));
            assert!(said.contains("waiting for an answer"), "{said}");
        }
        let older = Internal::DebtAuctionEnded {
            id: 2,
            debt_returned: 20,
        };
        for (ledger, from, message) in [
            (&no_debt, debt_auction, &debt),
            (&no_surplus, surplus_auction, &surplus),
            (&open, surplus_auction, &debt),
            (&open, debt_auction, &surplus),
            (&open, compute_debt_auction_pda(LIQUIDATION, 2), &older),
        ] {
            let said = refusal(|| sent(ledger, from, message));
            assert!(said.contains("only the open"), "{said}");
        }
    }

    #[test]
    fn the_house_passes_on_what_its_ledger_wants_and_nobody_elses() {
        let house = LiquidationState::House(house());
        let cancel = Internal::CancelBadDebt { amount: 7 };
        let release = Internal::ReleaseSurplus {
            to: KEEPER,
            amount: 7,
        };
        for (message, host_message) in [
            (
                &cancel,
                stablecoin_core::Message::CancelBadDebt { amount: 7 },
            ),
            (
                &release,
                stablecoin_core::Message::ReleaseSurplus {
                    to: KEEPER,
                    amount: 7,
                },
            ),
        ] {
            let sent = |from| run(house_actor(), Some(from), false, Some(&house), message);
            assert_eq!(
                sent(ledger_actor()),
                Response::keep_state().send_sync(host(), &host_message)
            );
            for from in [auction_actor(), own(OWNER), own(LIQUIDATION)] {
                let said = refusal(|| sent(from));
                assert!(said.contains("only the ledger may send this"), "{said}");
            }
        }
    }

    #[test]
    fn the_ledger_asks_who_may_mint_the_protocol_token() {
        let definition = token(PROTOCOL_TOKEN);
        let created = run(
            ledger_actor(),
            Some(own(LIQUIDATION)),
            false,
            None,
            &Internal::InitializeLedger(system_terms()),
        );
        let checking = with(0, Some(LedgerStep::CheckProtocolToken));
        assert_eq!(
            created,
            save(checking.clone())
                .send_sync(definition, &token_core::Message::ReadState)
                .send_sync(ledger_actor(), &Internal::AssertTokenChecked)
        );
        let assert = |from, ledger| {
            let message = &Internal::AssertTokenChecked;
            run(
                ledger_actor(),
                Some(from),
                false,
                Some(&state(ledger)),
                message,
            )
        };
        assert_eq!(assert(ledger_actor(), ledger()), Response::keep_state());
        let said = refusal(|| assert(ledger_actor(), checking.clone()));
        assert!(said.contains("waiting for an answer"), "{said}");
        let said = refusal(|| assert(house_actor(), ledger()));
        assert!(said.contains("only the ledger may send this"), "{said}");
        let says = |authority| {
            run(
                ledger_actor(),
                Some(definition),
                false,
                Some(&state(checking.clone())),
                &reply(&TokenState::Definition(TokenDefinition {
                    name: "Protocol".to_owned(),
                    total_supply: 0,
                    authority,
                })),
            )
        };
        assert_eq!(says(Some(house_actor().account_id)), save(ledger()));
        for authority in [None, Some(OWNER), Some(PROTOCOL_TOKEN)] {
            let said = refusal(|| says(authority));
            assert!(said.contains("the house must be"), "{said}");
        }
    }
}
