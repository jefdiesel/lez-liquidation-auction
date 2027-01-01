//! `Bid`: stablecoin for discounted collateral, in the bidder's transaction, depth first:
//!
//! 1. The bidder's seat (this program's actor on the account of its stablecoin holding) sends the
//!    whole payment from the holding to the auction's proceeds holding, then tells the auction.
//! 2. The auction parks the bid and asks the clock for the time.
//! 3. On the reply it settles the bid at the discount of that moment: it burns what it takes from
//!    the proceeds holding, sends the change back and the collateral out.
//!
//! Paying first keeps the bidder's authority at its own account. The seat is this program's code,
//! so the auction believes it about the token program it paid through and refuses any but its own.
//! With that one, the whole payment is in the proceeds holding or the transaction has failed, and
//! what is burned plus the change is exactly the payment. Stablecoin a stranger sends to the
//! proceeds holding pays for nothing and never leaves it.
//!
//! Nothing answers the seat, so a private account bids with the same message.

use clock_core::Reply;
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    auction::{fill_bid, BidRefusal, Offer},
    compute_auction_pda_seed, compute_proceeds_pda, compute_proceeds_pda_seed, Auction, Bid,
    Internal,
};
use program_revert::{require, revert, UnwrapOrRevert as _, INVALID_INPUT};

use crate::{auction_state, ledger_actor, own_actor, program_id, save_auction};

/// The previous block's timestamp in milliseconds, unrounded.
const GRANULARITY: u64 = 1;

/// At the bidder's stablecoin holding's account, authorized by it: pay, then bid.
///
/// `token_program_id` is the bidder's word, which the auction checks: the seat has no state to
/// compare it with.
///
/// What is bought and what is paid are different tokens, and an account holds one. A payout to a
/// public account of the wrong token fails the bid. One to a private account only leaves a message
/// there, which can never be received, after the payment is burned. So the two cases that can be
/// seen from here are refused; what another private account holds, nobody else can see.
///
/// # Failures
/// - `"the bidder must authorize the bid"`.
/// - `"what is bought cannot go to the account that pays"`.
/// - `"what is bought and the change cannot go to the same account"`, even when there is no change
///   yet: how much there is, is only known when the bid settles.
pub(crate) fn pay_and_bid(
    input: &ReceiveInput,
    auction: AccountId,
    token_program_id: AccountId,
    bid: Bid,
) -> Response {
    require!(
        INVALID_INPUT,
        input.is_authorized(),
        "the bidder must authorize the bid"
    );
    require!(
        INVALID_INPUT,
        bid.collateral_to != input.receiver.account_id,
        "what is bought cannot go to the account that pays"
    );
    require!(
        INVALID_INPUT,
        bid.collateral_to != bid.change_to,
        "what is bought and the change cannot go to the same account"
    );
    let holding = Actor::new(input.receiver.account_id, token_program_id);
    Response::keep_state()
        .send(
            SyncMessage::new(
                holding,
                &token_core::Message::Transfer {
                    to: compute_proceeds_pda(program_id(input), auction),
                    amount: bid.pay,
                },
            )
            .with_grants([holding]),
        )
        .send_sync(
            own_actor(input, auction),
            &Internal::Bid {
                token_program_id,
                bid,
            },
        )
}

/// At the auction, from a bidder's seat: park the bid and ask for the time.
///
/// # Failures
/// - `"this account has no auction"`.
/// - `"this auction is over"`.
/// - `"the bid must be paid through the auction's token program"`: another program may have moved
///   nothing.
/// - `"the collateral cannot go to the auction itself"`: it would leave and come back, and the
///   auction would count it as sold.
/// - `"the change cannot go to the proceeds holding"`: it would stay there for good.
/// - `"another bid is waiting for the clock"`.
pub(crate) fn bid(input: &ReceiveInput, token_program_id: AccountId, bid: Bid) -> Response {
    let mut auction = auction_state(input);
    require!(
        INVALID_INPUT,
        auction.lot().is_open(),
        "this auction is over"
    );
    require!(
        INVALID_INPUT,
        token_program_id == auction.token_program_id,
        "the bid must be paid through the auction's token program"
    );
    let id = input.receiver.account_id;
    require!(
        INVALID_INPUT,
        bid.collateral_to != id,
        "the collateral cannot go to the auction itself"
    );
    require!(
        INVALID_INPUT,
        bid.change_to != compute_proceeds_pda(program_id(input), id),
        "the change cannot go to the proceeds holding"
    );
    require!(
        INVALID_INPUT,
        auction.pending.is_none(),
        "another bid is waiting for the clock"
    );
    auction.pending = Some(bid);
    save_auction(auction).send_sync(
        clock_core::clock_actor(),
        &clock_core::Message::ReadTimestamp {
            granularity: GRANULARITY,
        },
    )
}

/// At the auction, from the clock: settle the parked bid.
///
/// # Failures
/// - `"this auction is not waiting for the clock"`.
/// - The [`BidRefusal`]s, as [`reason`] words them.
pub(crate) fn on_clock(input: &ReceiveInput, mut auction: Auction) -> Response {
    let Reply::Timestamp(now) = Reply::from_message(&input.message) else {
        panic!("an auction reads only the clock's timestamp");
    };
    let bid = auction
        .pending
        .take()
        .unwrap_or_revert(INVALID_INPUT, "this auction is not waiting for the clock");
    let discount = auction
        .discount
        .discount_at(now.saturating_sub(auction.opened_at));
    let offer = Offer {
        pay: bid.pay,
        minimum_collateral: bid.minimum_collateral,
    };
    let fill = match fill_bid(auction.lot(), offer, auction.starting_price, discount) {
        Ok(fill) => fill,
        Err(refusal) => revert!(INVALID_INPUT, "{}", reason(refusal)),
    };
    auction.debt_covered = auction
        .debt_covered
        .checked_add(fill.paid)
        .expect("a bid pays at most the debt left");
    auction.collateral_sold = auction
        .collateral_sold
        .checked_add(fill.collateral)
        .expect("a bid takes at most the collateral left");
    if auction.remaining_collateral() == 0 {
        auction.shortfall = auction.remaining_debt();
    }
    let change = bid
        .pay
        .checked_sub(fill.paid)
        .expect("a bid pays at most its offer");

    let report = shortfall_report(&auction);
    let token = auction.token_program_id;
    let lot_seed = compute_auction_pda_seed(auction.position, auction.nonce);
    let id = input.receiver.account_id;
    let proceeds = Actor::new(compute_proceeds_pda(program_id(input), id), token);
    let proceeds_seed = compute_proceeds_pda_seed(id);
    let mut response = save_auction(auction).send(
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
    if fill.collateral > 0 {
        response = response.send(
            SyncMessage::new(
                Actor::new(input.receiver.account_id, token),
                &token_core::Message::Transfer {
                    to: bid.collateral_to,
                    amount: fill.collateral,
                },
            )
            .with_pda_seeds([lot_seed]),
        );
    }
    match report {
        Some(report) => response.send_sync(ledger_actor(input), &report),
        None => response,
    }
}

/// What an auction that has just ended tells the ledger, if it leaves debt uncovered. An ended
/// auction takes no more bids, so this is sent once.
pub(crate) fn shortfall_report(auction: &Auction) -> Option<Internal> {
    (auction.shortfall > 0).then_some(Internal::ReportShortfall {
        position: auction.position,
        nonce: auction.nonce,
        shortfall: auction.shortfall,
    })
}

const fn reason(refusal: BidRefusal) -> &'static str {
    match refusal {
        BidRefusal::AuctionOver => "this auction is over",
        BidRefusal::NothingOffered => "the bid offers nothing",
        BidRefusal::BuysNothing => "the bid is worth less than one unit of collateral",
        BidRefusal::BelowMinimum => "the bid would get less collateral than its minimum",
    }
}

#[cfg(test)]
mod tests {
    use crate::test_utils::*;

    const BID: Bid = Bid {
        pay: 200,
        minimum_collateral: 250,
        collateral_to: KEEPER,
        change_to: BIDDER,
    };

    fn waiting(bid: Bid) -> LiquidationState {
        LiquidationState::Auction(Auction {
            pending: Some(bid),
            ..auction()
        })
    }

    fn internal(bid: Bid) -> Internal {
        Internal::Bid {
            token_program_id: TOKEN,
            bid,
        }
    }

    fn settle(state: &LiquidationState, now: u64) -> Response {
        run(
            auction_actor(),
            Some(clock_core::clock_actor()),
            false,
            Some(state),
            &Reply::Timestamp(now),
        )
    }

    fn burn(amount: u128) -> SyncMessage {
        SyncMessage::new(proceeds(), &token_core::Message::Burn { amount })
            .with_pda_seeds([compute_proceeds_pda_seed(auction_id())])
    }

    fn change(amount: u128) -> SyncMessage {
        SyncMessage::new(
            proceeds(),
            &token_core::Message::Transfer { to: BIDDER, amount },
        )
        .with_pda_seeds([compute_proceeds_pda_seed(auction_id())])
    }

    fn collateral(amount: u128) -> SyncMessage {
        SyncMessage::new(
            token(auction_id()),
            &token_core::Message::Transfer { to: KEEPER, amount },
        )
        .with_pda_seeds([compute_auction_pda_seed(OWNER, NONCE)])
    }

    fn message(pay: u128) -> Message {
        Message::Bid {
            auction: auction_id(),
            token_program_id: TOKEN,
            pay,
            minimum_collateral: BID.minimum_collateral,
            collateral_to: KEEPER,
            change_to: BIDDER,
        }
    }

    #[test]
    fn the_seat_pays_and_then_bids() {
        let response = run_granted(
            own(BIDDER),
            None,
            &[own(BIDDER), token(BIDDER)],
            None,
            &message(200),
        );
        assert_eq!(
            response,
            Response::keep_state()
                .send(
                    SyncMessage::new(
                        token(BIDDER),
                        &token_core::Message::Transfer {
                            to: proceeds().account_id,
                            amount: 200
                        }
                    )
                    .with_grants([token(BIDDER)])
                )
                .send_sync(auction_actor(), &internal(BID))
        );
    }

    #[test]
    #[should_panic(expected = "the bidder must authorize the bid")]
    fn an_unsigned_bid_panics() {
        let _ = run(own(BIDDER), None, false, None, &message(200));
    }

    #[test]
    fn a_payout_that_could_never_arrive_is_refused() {
        for (collateral_to, change_to, expected) in [
            (
                BIDDER,
                KEEPER,
                "what is bought cannot go to the account that pays",
            ),
            (
                KEEPER,
                KEEPER,
                "what is bought and the change cannot go to the same account",
            ),
        ] {
            let message = Message::Bid {
                auction: auction_id(),
                token_program_id: TOKEN,
                pay: 200,
                minimum_collateral: 0,
                collateral_to,
                change_to,
            };
            let granted = [own(BIDDER), token(BIDDER)];
            let said = refusal(|| run_granted(own(BIDDER), None, &granted, None, &message));
            assert!(said.contains(expected), "{said}");
        }
    }

    #[test]
    fn the_auction_parks_the_bid_and_asks_for_the_time() {
        let response = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Auction(auction())),
            &internal(BID),
        );
        assert_eq!(
            response,
            Response::set_state(waiting(BID).encode()).send_sync(
                clock_core::clock_actor(),
                &clock_core::Message::ReadTimestamp { granularity: 1 }
            )
        );
    }

    /// 200 × 1.25 = 250 at 2 %, 255.1; at the 10 % cap, 277.7.
    #[test]
    fn the_same_bid_buys_more_as_time_passes() {
        for (now, bought) in [(1_000, 255), (9_000, 277), (1_000_000, 277)] {
            let response = settle(&waiting(BID), now);
            assert_eq!(response.sync_messages, vec![burn(200), collateral(bought)]);
            let after = saved_auction(&response);
            assert_eq!((after.debt_covered, after.collateral_sold), (200, bought));
            assert_eq!(after.remaining_collateral(), 950 - bought);
            assert_eq!((after.shortfall, after.pending), (0, None));
        }
    }

    #[test]
    fn the_last_bid_gets_its_change_back() {
        let response = settle(&waiting(Bid { pay: 700, ..BID }), 1_000);
        // 600 × 1.25 / 0.98 = 765.3
        assert_eq!(
            response.sync_messages,
            vec![burn(600), change(100), collateral(765)]
        );
        let after = saved_auction(&response);
        assert!(!after.lot().is_open());
        assert_eq!((after.remaining_debt(), after.shortfall), (0, 0));
        assert_eq!(after.remaining_collateral(), 185);
    }

    /// One unit of debt buys a tenth of a unit of collateral: nothing is sent to the bidder.
    #[test]
    fn the_last_unit_of_debt_can_be_covered_for_nothing() {
        let state = LiquidationState::Auction(Auction {
            starting_price: ONE / 10,
            debt_to_cover: 1,
            pending: Some(Bid {
                pay: 1,
                minimum_collateral: 0,
                ..BID
            }),
            ..auction()
        });
        let response = settle(&state, 1_000);
        assert_eq!(response.sync_messages, vec![burn(1)]);
        let after = saved_auction(&response);
        assert_eq!((after.debt_covered, after.collateral_sold), (1, 0));
        assert!(!after.lot().is_open());
    }

    #[test]
    fn selling_the_last_collateral_records_the_shortfall() {
        let state = LiquidationState::Auction(Auction {
            debt_to_cover: 2_000,
            pending: Some(Bid { pay: 1_000, ..BID }),
            ..auction()
        });
        let response = settle(&state, 1_000);
        // 950 × 0.98 / 1.25 = 744.8
        assert_eq!(
            response.sync_messages,
            vec![
                burn(745),
                change(255),
                collateral(950),
                SyncMessage::new(
                    ledger_actor(),
                    &Internal::ReportShortfall {
                        position: OWNER,
                        nonce: NONCE,
                        shortfall: 1_255,
                    }
                )
            ]
        );
        let after = saved_auction(&response);
        assert_eq!(after.remaining_collateral(), 0);
        assert_eq!(after.shortfall, 1_255);
    }

    #[test]
    #[should_panic(expected = "the bid would get less collateral than its minimum")]
    fn a_bid_above_the_price_panics() {
        let bid = Bid {
            minimum_collateral: 256,
            ..BID
        };
        let _ = settle(&waiting(bid), 1_000);
    }

    #[test]
    #[should_panic(expected = "this auction is over")]
    fn a_bid_after_the_debt_is_covered_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Auction(ended())),
            &internal(BID),
        );
    }

    #[test]
    #[should_panic(expected = "another bid is waiting for the clock")]
    fn a_second_bid_while_one_waits_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&waiting(BID)),
            &internal(BID),
        );
    }

    #[test]
    #[should_panic(expected = "this account has no auction")]
    fn a_bid_on_an_auction_still_opening_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Opening(opening(None))),
            &internal(BID),
        );
    }

    #[test]
    #[should_panic(expected = "the collateral cannot go to the auction itself")]
    fn a_bid_paying_the_auction_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Auction(auction())),
            &internal(Bid {
                collateral_to: auction_id(),
                ..BID
            }),
        );
    }

    #[test]
    #[should_panic(expected = "the change cannot go to the proceeds holding")]
    fn a_bid_leaving_its_change_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Auction(auction())),
            &internal(Bid {
                change_to: proceeds().account_id,
                ..BID
            }),
        );
    }

    #[test]
    #[should_panic(expected = "the bid must be paid through the auction's token program")]
    fn a_bid_paid_through_another_token_program_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Auction(auction())),
            &Internal::Bid {
                token_program_id: HOST,
                bid: BID,
            },
        );
    }

    #[test]
    fn only_the_clock_tells_the_time() {
        for from in [
            None,
            Some(own(BIDDER)),
            Some(token(BIDDER)),
            Some(Actor::new(clock_core::clock_actor().account_id, HOST)),
        ] {
            let _ = refusal(|| {
                run(
                    auction_actor(),
                    from,
                    false,
                    Some(&waiting(BID)),
                    &Reply::Timestamp(1_000),
                )
            });
        }
    }

    #[test]
    #[should_panic(expected = "this auction is not waiting for the clock")]
    fn a_clock_reply_nobody_asked_for_panics() {
        let _ = settle(&LiquidationState::Auction(auction()), 1_000);
    }

    use clock_core::Reply;
    use liquidation_core::{auction::ONE, compute_auction_pda_seed, compute_proceeds_pda_seed};
}
