//! The surplus auction: a lot of stablecoin fees for protocol tokens, at a price that falls.
//!
//! 1. The ledger starts it ([`start`]): it initializes the lot's and the proceeds holding, has the
//!    house release the lot from the host's surplus, and opens the auction, which asks the clock
//!    for the time its price starts to fall.
//! 2. A bid runs as on a collateral auction (`bid.rs`): the seat pays protocol tokens into the
//!    proceeds holding, and the auction settles at the price of the clock's time. It burns what it
//!    takes, sends the change back and the stablecoin out.
//! 3. It ends with the bid that buys the last of the lot, or when anyone closes it after a whole
//!    step at the floor, which sends the rest back to the surplus. Either tells the ledger, once.
//!
//! The record decides every amount, never a holding's balance: tokens a stranger sends to either
//! holding buy nothing, change nothing and never leave.

use clock_core::Reply;
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    AuctionStep, AuctionTerms, Bid, Internal, LiquidationState, SurplusAuction, SystemTerms,
    auction::{BidRefusal, Offer},
    compute_proceeds_pda, compute_proceeds_pda_seed, compute_surplus_auction_pda,
    compute_surplus_auction_pda_seed,
    event::{LiquidationEvent as _, SurplusAuctionClosed, SurplusAuctionOpened, SurplusSold},
    surplus_auction::fill_surplus_bid,
};
use program_revert::{INVALID_INPUT, UnwrapOrRevert as _, require, revert};

use crate::{house_actor, ledger_actor, own_actor, program_id};

/// The previous block's timestamp in milliseconds, unrounded.
const GRANULARITY: u64 = 1;

/// At the ledger, which has checked that there is no bad debt and enough surplus: add to `response`
/// what starts the auction `id`.
pub(crate) fn start(
    input: &ReceiveInput,
    response: Response,
    terms: &SystemTerms,
    auctions: &AuctionTerms,
    id: u64,
) -> Response {
    let token = terms.token_program_id;
    let auction = compute_surplus_auction_pda(program_id(input), id);
    let proceeds = compute_proceeds_pda(program_id(input), auction);
    // Sync messages to both holdings: the transaction must declare them, so the lot is credited in
    // this transaction.
    response
        .send(
            SyncMessage::new(
                Actor::new(auction, token),
                &token_core::Message::InitializeHolding {
                    definition: terms.stablecoin_definition_id,
                },
            )
            .with_pda_seeds([compute_surplus_auction_pda_seed(id)]),
        )
        .send(
            SyncMessage::new(
                Actor::new(proceeds, token),
                &token_core::Message::InitializeHolding {
                    definition: auctions.protocol_token_definition_id,
                },
            )
            .with_pda_seeds([compute_proceeds_pda_seed(auction)]),
        )
        .send_sync(
            house_actor(input),
            &Internal::ReleaseSurplus {
                to: auction,
                amount: auctions.surplus_lot,
            },
        )
        .send_sync(
            own_actor(input, auction),
            &Internal::OpenSurplusAuction(SurplusAuction {
                id,
                token_program_id: token,
                protocol_token_definition_id: auctions.protocol_token_definition_id,
                surplus_holding_id: terms.surplus_holding_id,
                price: auctions.surplus_price,
                opened_at: 0,
                lot: auctions.surplus_lot,
                sold: 0,
                raised: 0,
                returned: 0,
                pending: None,
            }),
        )
}

/// At the new auction, from the ledger: note it and ask for the time.
///
/// # Failures
/// - `"only the ledger may send this"`.
/// - `"this auction already exists"`.
pub(crate) fn open(input: &ReceiveInput, auction: SurplusAuction) -> Response {
    require!(
        INVALID_INPUT,
        input.from == Some(ledger_actor(input)),
        "only the ledger may send this"
    );
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "this auction already exists"
    );
    park(auction, AuctionStep::Open)
}

/// At the auction, from a bidder's seat: park the bid and ask for the time.
///
/// # Failures
/// - `"the bid must be paid through the auction's token program"`: another program may have moved
///   nothing.
/// - `"the stablecoin cannot go to the auction itself"`: it would leave and come back, and the
///   auction would count it as sold.
/// - `"the change cannot go to the proceeds holding"`: it would stay there for good.
/// - Those of [`park_if_open`].
pub(crate) fn bid(
    input: &ReceiveInput,
    auction: SurplusAuction,
    token_program_id: AccountId,
    bid: Bid,
) -> Response {
    let id = input.receiver.account_id;
    require!(
        INVALID_INPUT,
        token_program_id == auction.token_program_id,
        "the bid must be paid through the auction's token program"
    );
    require!(
        INVALID_INPUT,
        bid.collateral_to != id,
        "the stablecoin cannot go to the auction itself"
    );
    require!(
        INVALID_INPUT,
        bid.change_to != compute_proceeds_pda(program_id(input), id),
        "the change cannot go to the proceeds holding"
    );
    park_if_open(auction, AuctionStep::Bid(bid))
}

/// At the auction, from anyone: ask for the time, to end it.
pub(crate) fn close(_input: &ReceiveInput, auction: SurplusAuction) -> Response {
    park_if_open(auction, AuctionStep::Close)
}

/// At the auction, from the clock: do what was parked.
///
/// # Failures
/// - `"this auction is not waiting for the clock"`.
/// - Of a bid, the [`BidRefusal`]s, as [`reason`] words them.
/// - Of a close, `"the price has not been at its floor for a whole step"`.
pub(crate) fn on_clock(input: &ReceiveInput, mut auction: SurplusAuction) -> Response {
    let Reply::Timestamp(now) = Reply::from_message(&input.message) else {
        panic!("an auction reads only the clock's timestamp");
    };
    let step = auction
        .pending
        .take()
        .unwrap_or_revert(INVALID_INPUT, "this auction is not waiting for the clock");
    match step {
        AuctionStep::Open => opened(input, auction, now),
        AuctionStep::Bid(bid) => settle(input, auction, bid, now),
        AuctionStep::Close => closed(input, auction, now),
    }
}

fn opened(input: &ReceiveInput, mut auction: SurplusAuction, now: u64) -> Response {
    auction.opened_at = now;
    let event = SurplusAuctionOpened {
        auction: input.receiver.account_id,
        id: auction.id,
        lot: auction.lot,
        opened_at: now,
    };
    save(auction).event(event.to_program_event())
}

fn settle(input: &ReceiveInput, mut auction: SurplusAuction, bid: Bid, now: u64) -> Response {
    let price = auction.price.price_at(age(&auction, now));
    let offer = Offer {
        pay: bid.pay,
        minimum_collateral: bid.minimum_collateral,
    };
    let fill = match fill_surplus_bid(auction.remaining(), offer, price) {
        Ok(fill) => fill,
        Err(refusal) => revert!(INVALID_INPUT, "{}", reason(refusal)),
    };
    auction.sold = auction
        .sold
        .checked_add(fill.collateral)
        .expect("a bid takes at most what is left");
    // Only a record: a sum that does not fit must not stop the sale.
    auction.raised = auction.raised.saturating_add(fill.paid);
    let change = bid
        .pay
        .checked_sub(fill.paid)
        .expect("a bid pays at most its offer");

    let id = input.receiver.account_id;
    let event = SurplusSold {
        auction: id,
        stablecoin_sold: fill.collateral,
        tokens_burned: fill.paid,
        remaining: auction.remaining(),
    };
    let proceeds = Actor::new(
        compute_proceeds_pda(program_id(input), id),
        auction.token_program_id,
    );
    let proceeds_seed = compute_proceeds_pda_seed(id);
    let mut response = save(auction.clone()).event(event.to_program_event()).send(
        SyncMessage::new(proceeds, &token_core::Message::Burn { amount: fill.paid })
            .with_pda_seeds([proceeds_seed]),
    );
    if change > 0 {
        response = response.send(
            SyncMessage::new(
                proceeds,
                &token_core::Message::Transfer {
                    to: bid.change_to,
                    amount: change,
                },
            )
            .with_pda_seeds([proceeds_seed]),
        );
    }
    response = response.send(pay_out(input, &auction, bid.collateral_to, fill.collateral));
    if auction.remaining() == 0 {
        response = tell_ledger(input, response, auction.id);
    }
    response
}

fn closed(input: &ReceiveInput, mut auction: SurplusAuction, now: u64) -> Response {
    require!(
        INVALID_INPUT,
        auction.price.is_exhausted(age(&auction, now)),
        "the price has not been at its floor for a whole step"
    );
    auction.returned = auction.remaining();
    let event = SurplusAuctionClosed {
        auction: input.receiver.account_id,
        stablecoin_returned: auction.returned,
    };
    let rest = pay_out(
        input,
        &auction,
        auction.surplus_holding_id,
        auction.returned,
    );
    let id = auction.id;
    let response = save(auction).event(event.to_program_event()).send(rest);
    tell_ledger(input, response, id)
}

const fn age(auction: &SurplusAuction, now: u64) -> u64 {
    now.saturating_sub(auction.opened_at)
}

/// Stablecoin out of the lot.
fn pay_out(
    input: &ReceiveInput,
    auction: &SurplusAuction,
    to: AccountId,
    amount: u128,
) -> SyncMessage {
    SyncMessage::new(
        Actor::new(input.receiver.account_id, auction.token_program_id),
        &token_core::Message::Transfer { to, amount },
    )
    .with_pda_seeds([compute_surplus_auction_pda_seed(auction.id)])
}

/// The last message of the auction's life: nothing is left, so no later step gets this far.
fn tell_ledger(input: &ReceiveInput, response: Response, id: u64) -> Response {
    response.send_sync(ledger_actor(input), &Internal::SurplusAuctionEnded { id })
}

/// # Failures
/// - `"this auction is over"`.
/// - `"another step is waiting for the clock"`.
fn park_if_open(auction: SurplusAuction, step: AuctionStep) -> Response {
    require!(
        INVALID_INPUT,
        auction.remaining() > 0,
        "this auction is over"
    );
    require!(
        INVALID_INPUT,
        auction.pending.is_none(),
        "another step is waiting for the clock"
    );
    park(auction, step)
}

fn park(mut auction: SurplusAuction, step: AuctionStep) -> Response {
    auction.pending = Some(step);
    save(auction).send_sync(
        clock_core::clock_actor(),
        &clock_core::Message::ReadTimestamp {
            granularity: GRANULARITY,
        },
    )
}

fn save(auction: SurplusAuction) -> Response {
    Response::set_state(LiquidationState::SurplusAuction(auction).encode())
}

const fn reason(refusal: BidRefusal) -> &'static str {
    match refusal {
        BidRefusal::AuctionOver => "this auction is over",
        BidRefusal::NothingOffered => "the bid offers nothing",
        BidRefusal::BuysNothing => "the bid is worth less than one unit of stablecoin",
        BidRefusal::BelowMinimum => "the bid would get less stablecoin than its minimum",
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use liquidation_core::{auction::ONE, event::LiquidationEvent as _};

    use super::{
        AuctionStep, Reply, SurplusAuction, SurplusAuctionClosed, SurplusAuctionOpened,
        SurplusSold, compute_proceeds_pda, compute_proceeds_pda_seed, compute_surplus_auction_pda,
        compute_surplus_auction_pda_seed,
    };
    use crate::test_utils::*;

    const ID: u64 = 3;
    const OPENED_AT: u64 = 1_000;
    /// The price reaches the floor at 4,000 ms, and has been there for a step 1,000 later.
    const EXHAUSTED_AT: u64 = OPENED_AT + 4_000;

    const BID: Bid = Bid {
        pay: 80,
        minimum_collateral: 10,
        collateral_to: KEEPER,
        change_to: BIDDER,
    };

    fn id() -> AccountId {
        compute_surplus_auction_pda(LIQUIDATION, ID)
    }

    fn lot_holding() -> Actor {
        token(id())
    }

    fn proceeds_holding() -> Actor {
        token(compute_proceeds_pda(LIQUIDATION, id()))
    }

    /// 100 stablecoin, opened at 1,000 ms at 8 protocol tokens each, halving every second to 1.
    fn on_sale() -> SurplusAuction {
        SurplusAuction {
            id: ID,
            token_program_id: TOKEN,
            protocol_token_definition_id: PROTOCOL_TOKEN,
            surplus_holding_id: system_terms().surplus_holding_id,
            price: auction_terms().surplus_price,
            opened_at: OPENED_AT,
            lot: 100,
            sold: 0,
            raised: 0,
            returned: 0,
            pending: None,
        }
    }

    fn sold_out() -> SurplusAuction {
        SurplusAuction {
            sold: 100,
            raised: 300,
            ..on_sale()
        }
    }

    fn returned() -> SurplusAuction {
        SurplusAuction {
            sold: 40,
            raised: 300,
            returned: 60,
            ..on_sale()
        }
    }

    fn waiting(step: AuctionStep) -> SurplusAuction {
        SurplusAuction {
            pending: Some(step),
            ..on_sale()
        }
    }

    fn send<M: BorshSerialize>(
        from: Option<Actor>,
        state: Option<SurplusAuction>,
        message: &M,
    ) -> Response {
        let state = state.map(LiquidationState::SurplusAuction);
        run(own(id()), from, false, state.as_ref(), message)
    }

    fn internal_bid(bid: Bid) -> Internal {
        Internal::Bid {
            token_program_id: TOKEN,
            bid,
        }
    }

    fn bid(state: SurplusAuction, bid: Bid) -> Response {
        send(Some(own(BIDDER)), Some(state), &internal_bid(bid))
    }

    fn close(state: SurplusAuction) -> Response {
        send(None, Some(state), &Message::Close)
    }

    fn clock(state: SurplusAuction, now: u64) -> Response {
        send(
            Some(clock_core::clock_actor()),
            Some(state),
            &Reply::Timestamp(now),
        )
    }

    fn settle(offer: Bid, now: u64) -> Response {
        clock(waiting(AuctionStep::Bid(offer)), now)
    }

    fn saved(response: &Response) -> SurplusAuction {
        let state = response.post_state.as_ref().expect("state is set");
        match LiquidationState::decode(state) {
            Some(LiquidationState::SurplusAuction(auction)) => auction,
            other => panic!("expected a surplus auction, got {other:?}"),
        }
    }

    fn parked(state: SurplusAuction) -> Response {
        Response::set_state(LiquidationState::SurplusAuction(state).encode()).send_sync(
            clock_core::clock_actor(),
            &clock_core::Message::ReadTimestamp { granularity: 1 },
        )
    }

    fn burn(amount: u128) -> SyncMessage {
        SyncMessage::new(proceeds_holding(), &token_core::Message::Burn { amount })
            .with_pda_seeds([compute_proceeds_pda_seed(id())])
    }

    fn change(amount: u128) -> SyncMessage {
        SyncMessage::new(
            proceeds_holding(),
            &token_core::Message::Transfer { to: BIDDER, amount },
        )
        .with_pda_seeds([compute_proceeds_pda_seed(id())])
    }

    fn stablecoin(to: AccountId, amount: u128) -> SyncMessage {
        SyncMessage::new(lot_holding(), &token_core::Message::Transfer { to, amount })
            .with_pda_seeds([compute_surplus_auction_pda_seed(ID)])
    }

    fn ended() -> SyncMessage {
        SyncMessage::new(ledger_actor(), &Internal::SurplusAuctionEnded { id: ID })
    }

    /// Runs `call`, which has to fail with exactly `reason`.
    #[track_caller]
    fn assert_refused(call: impl FnOnce() -> Response, reason: &str) {
        let panic = catch_unwind(AssertUnwindSafe(call)).expect_err("it has to be refused");
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied());
        assert_eq!(message, Some(reason));
    }

    #[test]
    fn the_start_makes_both_holdings_then_releases_the_lot_and_opens() {
        let input = ReceiveInput {
            receiver: ledger_actor(),
            from: None,
            grants: std::collections::BTreeSet::new(),
            pre_state: ActorState::default(),
            message: Vec::new(),
        };
        let before = Response::set_state(vec![7]);
        let response = super::start(&input, before, &system_terms(), &auction_terms(), ID);
        assert_eq!(
            response,
            Response::set_state(vec![7])
                .send(
                    SyncMessage::new(
                        lot_holding(),
                        &token_core::Message::InitializeHolding {
                            definition: STABLECOIN_DEFINITION
                        }
                    )
                    .with_pda_seeds([compute_surplus_auction_pda_seed(ID)])
                )
                .send(
                    SyncMessage::new(
                        proceeds_holding(),
                        &token_core::Message::InitializeHolding {
                            definition: PROTOCOL_TOKEN
                        }
                    )
                    .with_pda_seeds([compute_proceeds_pda_seed(id())])
                )
                .send_sync(
                    house_actor(),
                    &Internal::ReleaseSurplus {
                        to: id(),
                        amount: 100
                    }
                )
                .send_sync(
                    own(id()),
                    &Internal::OpenSurplusAuction(SurplusAuction {
                        opened_at: 0,
                        ..on_sale()
                    })
                )
        );
    }

    #[test]
    fn it_opens_at_the_clocks_time() {
        let fresh = SurplusAuction {
            opened_at: 0,
            ..on_sale()
        };
        let response = send(
            Some(ledger_actor()),
            None,
            &Internal::OpenSurplusAuction(fresh.clone()),
        );
        let waiting = SurplusAuction {
            pending: Some(AuctionStep::Open),
            ..fresh
        };
        assert_eq!(response, parked(waiting.clone()));

        let event = SurplusAuctionOpened {
            auction: id(),
            id: ID,
            lot: 100,
            opened_at: OPENED_AT,
        };
        assert_eq!(
            clock(waiting, OPENED_AT),
            Response::set_state(LiquidationState::SurplusAuction(on_sale()).encode())
                .event(event.to_program_event())
        );
    }

    #[test]
    fn only_the_ledger_opens_an_auction() {
        for from in [own(BIDDER), house_actor(), own(LIQUIDATION), own(id())] {
            assert_refused(
                || send(Some(from), None, &Internal::OpenSurplusAuction(on_sale())),
                "only the ledger may send this",
            );
        }
    }

    #[test]
    fn an_auction_opens_once() {
        for state in [on_sale(), sold_out()] {
            assert_refused(
                || {
                    send(
                        Some(ledger_actor()),
                        Some(state),
                        &Internal::OpenSurplusAuction(on_sale()),
                    )
                },
                "this auction already exists",
            );
        }
    }

    /// Another program's actor on the ledger's or a bidder's account is a stranger too.
    #[test]
    fn a_stranger_can_send_no_internal_message() {
        for from in [
            None,
            Some(token(ledger_actor().account_id)),
            Some(Actor::new(BIDDER, HOST)),
            Some(clock_core::clock_actor()),
        ] {
            for (state, message) in [
                (None, Internal::OpenSurplusAuction(on_sale())),
                (Some(on_sale()), internal_bid(BID)),
            ] {
                let refused = catch_unwind(AssertUnwindSafe(|| send(from, state, &message)));
                assert!(refused.is_err(), "{from:?} sent {message:?}");
            }
        }
    }

    /// The time decides the price, so nobody but the clock may say it.
    #[test]
    fn only_the_clock_tells_the_time() {
        for from in [
            None,
            Some(own(BIDDER)),
            Some(ledger_actor()),
            Some(token(BIDDER)),
            Some(Actor::new(clock_core::clock_actor().account_id, HOST)),
        ] {
            let state = waiting(AuctionStep::Close);
            let refused = catch_unwind(AssertUnwindSafe(|| {
                send(from, Some(state), &Reply::Timestamp(u64::MAX))
            }));
            assert!(refused.is_err(), "{from:?} told the time");
        }
    }

    #[test]
    fn a_bid_and_a_close_wait_for_the_clock() {
        assert_eq!(bid(on_sale(), BID), parked(waiting(AuctionStep::Bid(BID))));
        assert_eq!(close(on_sale()), parked(waiting(AuctionStep::Close)));
    }

    #[test]
    fn the_same_bid_buys_more_as_the_price_falls() {
        for (now, bought) in [
            (0, 10),
            (1_000, 10),
            (1_999, 10),
            (2_000, 20),
            (3_500, 40),
            (4_000, 80),
            (u64::MAX, 80),
        ] {
            let response = settle(BID, now);
            assert_eq!(
                response.sync_messages,
                vec![burn(80), stablecoin(KEEPER, bought)],
                "at {now}"
            );
            assert_eq!(
                saved(&response),
                SurplusAuction {
                    sold: bought,
                    raised: 80,
                    ..on_sale()
                }
            );
            let event = SurplusSold {
                auction: id(),
                stablecoin_sold: bought,
                tokens_burned: 80,
                remaining: 100 - bought,
            };
            assert_eq!(response.events, vec![event.to_program_event()]);
        }
    }

    /// At 4 each: 200 buy 50, and of the next 300 only 200 are needed for the other 50.
    #[test]
    fn the_last_bid_gets_its_change_and_ends_the_auction() {
        let half = saved(&settle(Bid { pay: 200, ..BID }, 2_000));
        assert_eq!((half.sold, half.raised), (50, 200));
        let last = SurplusAuction {
            pending: Some(AuctionStep::Bid(Bid { pay: 300, ..BID })),
            ..half
        };
        let response = clock(last, 2_000);
        assert_eq!(
            response.sync_messages,
            vec![burn(200), change(100), stablecoin(KEEPER, 50), ended()]
        );
        let after = saved(&response);
        assert_eq!((after.sold, after.raised, after.returned), (100, 400, 0));
        assert_eq!(after.remaining(), 0);
    }

    #[test]
    fn a_bid_for_exactly_the_lot_ends_it_without_change() {
        let response = settle(Bid { pay: 800, ..BID }, 1_000);
        assert_eq!(
            response.sync_messages,
            vec![burn(800), stablecoin(KEEPER, 100), ended()]
        );
        // One unit short of it, the auction goes on.
        let response = settle(Bid { pay: 792, ..BID }, 1_000);
        assert_eq!(
            response.sync_messages,
            vec![burn(792), stablecoin(KEEPER, 99)]
        );
    }

    #[test]
    fn a_bid_the_price_does_not_allow_is_refused() {
        let nothing = Bid { pay: 0, ..BID };
        assert_refused(|| settle(nothing, 1_000), "the bid offers nothing");
        let small = Bid {
            pay: 7,
            minimum_collateral: 0,
            ..BID
        };
        assert_refused(
            || settle(small, 1_000),
            "the bid is worth less than one unit of stablecoin",
        );
        let patient = Bid {
            minimum_collateral: 11,
            ..BID
        };
        assert_refused(
            || settle(patient, 1_999),
            "the bid would get less stablecoin than its minimum",
        );
        // The same minimum is met a step later, and a single unit buys one at the floor.
        assert_eq!(saved(&settle(patient, 2_000)).sold, 20);
        let unit = Bid {
            pay: 1,
            minimum_collateral: 1,
            ..BID
        };
        assert_eq!(saved(&settle(unit, 4_000)).sold, 1);
    }

    #[test]
    fn closing_returns_the_rest_after_a_whole_step_at_the_floor() {
        let state = SurplusAuction {
            sold: 40,
            raised: 300,
            ..waiting(AuctionStep::Close)
        };
        for now in [0, OPENED_AT, OPENED_AT + 3_000, EXHAUSTED_AT - 1] {
            assert_refused(
                || clock(state.clone(), now),
                "the price has not been at its floor for a whole step",
            );
        }
        for now in [EXHAUSTED_AT, u64::MAX] {
            let response = clock(state.clone(), now);
            assert_eq!(
                response.sync_messages,
                vec![stablecoin(system_terms().surplus_holding_id, 60), ended()]
            );
            assert_eq!(saved(&response), returned());
            let event = SurplusAuctionClosed {
                auction: id(),
                stablecoin_returned: 60,
            };
            assert_eq!(response.events, vec![event.to_program_event()]);
        }
    }

    /// Until somebody closes it, the floor price stands.
    #[test]
    fn an_exhausted_auction_still_takes_bids() {
        let response = settle(BID, EXHAUSTED_AT + 1_000_000);
        assert_eq!(saved(&response).sold, 80);
    }

    #[test]
    fn nothing_happens_to_an_auction_that_is_over() {
        for state in [sold_out(), returned()] {
            assert_refused(|| bid(state.clone(), BID), "this auction is over");
            assert_refused(|| close(state.clone()), "this auction is over");
            assert_refused(
                || clock(state, EXHAUSTED_AT),
                "this auction is not waiting for the clock",
            );
        }
    }

    #[test]
    fn one_step_waits_at_a_time() {
        for step in [AuctionStep::Open, AuctionStep::Bid(BID), AuctionStep::Close] {
            let reason = "another step is waiting for the clock";
            assert_refused(|| bid(waiting(step), BID), reason);
            assert_refused(|| close(waiting(step)), reason);
        }
    }

    #[test]
    fn a_clock_reply_nobody_asked_for_is_refused() {
        assert_refused(
            || clock(on_sale(), EXHAUSTED_AT),
            "this auction is not waiting for the clock",
        );
    }

    #[test]
    fn a_bid_through_the_wrong_accounts_is_refused() {
        let elsewhere = Internal::Bid {
            token_program_id: HOST,
            bid: BID,
        };
        assert_refused(
            || send(Some(own(BIDDER)), Some(on_sale()), &elsewhere),
            "the bid must be paid through the auction's token program",
        );
        let to_itself = Bid {
            collateral_to: id(),
            ..BID
        };
        assert_refused(
            || bid(on_sale(), to_itself),
            "the stablecoin cannot go to the auction itself",
        );
        let stranded = Bid {
            change_to: proceeds_holding().account_id,
            ..BID
        };
        assert_refused(
            || bid(on_sale(), stranded),
            "the change cannot go to the proceeds holding",
        );
    }

    #[test]
    fn the_largest_numbers_settle() {
        let largest = |step| SurplusAuction {
            lot: u128::MAX,
            raised: u128::MAX,
            opened_at: 0,
            ..waiting(step)
        };
        let all = Bid {
            pay: u128::MAX,
            minimum_collateral: u128::MAX,
            ..BID
        };
        let response = clock(largest(AuctionStep::Bid(all)), u64::MAX);
        assert_eq!(
            response.sync_messages,
            vec![burn(u128::MAX), stablecoin(KEEPER, u128::MAX), ended()]
        );
        // What was raised is a record, and stops at the largest number instead of the sale.
        assert_eq!(saved(&response).raised, u128::MAX);

        let response = clock(largest(AuctionStep::Close), u64::MAX);
        assert_eq!(saved(&response).returned, u128::MAX);
    }

    /// The token program's side of an auction: what each holding has, moved only by the messages
    /// the auction sends.
    #[derive(Debug, Default)]
    struct Books {
        lot_holding: u128,
        proceeds: u128,
        bought: u128,
        change: u128,
        surplus: u128,
        burned: u128,
        ends: u32,
    }

    #[expect(
        clippy::arithmetic_side_effects,
        clippy::wildcard_enum_match_arm,
        reason = "a test panics on an overflow and on any other message"
    )]
    impl Books {
        /// Delivers what the auction sent after the clock's answer. Anything that no honest
        /// auction sends, and any overdraft, panics.
        fn deliver(&mut self, response: &Response) {
            assert!(response.async_messages.is_empty());
            for message in &response.sync_messages {
                if message.to == ledger_actor() {
                    assert_eq!(message, &ended());
                    self.ends += 1;
                    continue;
                }
                let sent: token_core::Message =
                    borsh::from_slice(&message.message).expect("a token message");
                let is_lot = message.to == lot_holding();
                let (holding, seed) = if is_lot {
                    (&mut self.lot_holding, compute_surplus_auction_pda_seed(ID))
                } else {
                    assert_eq!(message.to, proceeds_holding());
                    (&mut self.proceeds, compute_proceeds_pda_seed(id()))
                };
                assert!(message.pda_seeds.iter().eq([&seed]));
                let (amount, credited) = match sent {
                    token_core::Message::Burn { amount } if !is_lot => (amount, &mut self.burned),
                    token_core::Message::Transfer { to, amount } => {
                        let credited = if is_lot && to == KEEPER {
                            &mut self.bought
                        } else if is_lot && to == system_terms().surplus_holding_id {
                            &mut self.surplus
                        } else if !is_lot && to == BIDDER {
                            &mut self.change
                        } else {
                            panic!("tokens went to {to:?}")
                        };
                        (amount, credited)
                    }
                    other => panic!("the auction sent {other:?}"),
                };
                *holding = holding.checked_sub(amount).expect("no overdraft");
                *credited += amount;
            }
        }

        /// The record and the holdings agree, and strangers' tokens stay where they are.
        #[track_caller]
        fn assert_match(&self, auction: &SurplusAuction, paid: u128, strangers: [u128; 2]) {
            assert_eq!(auction.pending, None);
            assert_eq!(auction.sold, self.bought);
            assert_eq!(auction.returned, self.surplus);
            assert_eq!(auction.raised, self.burned);
            assert_eq!(self.burned + self.change, paid);
            assert_eq!(self.lot_holding, auction.remaining() + strangers[0]);
            assert_eq!(self.proceeds, strangers[1]);
            assert_eq!(self.ends, u32::from(auction.remaining() == 0));
        }
    }

    /// Random auctions from the first bid to the end, with strangers' tokens in both holdings,
    /// through the program's own handler. The seed is fixed: the same auctions every run. Every
    /// auction takes a bounded number of steps and nothing is kept between them.
    #[test]
    fn random_auctions_keep_their_books() {
        const SEED: u64 = 0x0014_2027_0101_0002;
        const AUCTIONS: u32 = 100_000;
        // A price in these, so that its product with a lot fits.
        const PARTS: u128 = 10_u128.pow(12);
        const PART: u128 = ONE / PARTS;
        println!("seed {SEED:#x}");
        let mut state = SEED;
        // SplitMix64.
        let mut next = |below: u64| {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            (z ^ (z >> 31)).checked_rem(below).expect("above zero")
        };
        let (mut bids, mut sold_out, mut closed) = (0_u32, 0_u32, 0_u32);
        for _ in 0..AUCTIONS {
            let scale = 10_u64.pow(u32::try_from(next(13)).unwrap());
            let lot = u128::from(1 + next(scale));
            let strangers = [u128::from(next(1_000)), u128::from(next(1_000))];
            let mut auction = SurplusAuction { lot, ..on_sale() };
            // From 0.01 to 10 protocol tokens, falling 1 to 50 % a step to a hundredth of it.
            auction.price.initial_price = ONE / 100 * u128::from(1 + next(1_000));
            auction.price.step_ratio = ONE / 100 * u128::from(50 + next(50));
            auction.price.limit = auction.price.initial_price / 100;
            let mut books = Books {
                lot_holding: lot + strangers[0],
                proceeds: strangers[1],
                ..Books::default()
            };
            let mut paid = 0_u128;
            let mut now = OPENED_AT;
            for _ in 0..next(10) {
                now += next(100_000);
                // At least what one unit costs, so that no bid is refused, and up to 0.6 lots.
                let price = auction.price.price_at(now - OPENED_AT);
                let unit = price.div_ceil(ONE);
                let most = lot * u128::from(next(600)) / 1_000 * (price / PART) / PARTS;
                let pay = unit + most;
                let offer = Bid {
                    pay,
                    minimum_collateral: 0,
                    ..BID
                };
                let before = books.bought;
                books.proceeds += pay;
                paid += pay;
                let response = clock(saved(&bid(auction, offer)), now);
                books.deliver(&response);
                auction = saved(&response);
                bids += 1;
                assert!(books.bought > before, "a bid buys something");
                books.assert_match(&auction, paid, strangers);
                if auction.remaining() == 0 {
                    break;
                }
            }
            if auction.remaining() == 0 {
                sold_out += 1;
            } else {
                let response = clock(saved(&close(auction)), u64::MAX);
                books.deliver(&response);
                auction = saved(&response);
                books.assert_match(&auction, paid, strangers);
                assert!(books.surplus > 0);
                closed += 1;
            }
            assert_eq!(books.ends, 1, "the ledger hears of the end once");
            assert_eq!(books.bought + books.surplus, lot);
        }
        println!("{AUCTIONS} auctions, {bids} bids, {sold_out} sold out, {closed} closed");
        assert!(
            sold_out > 10_000 && closed > 10_000,
            "both ends are reached"
        );
    }
}
