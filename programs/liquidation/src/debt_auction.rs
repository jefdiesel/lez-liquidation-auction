//! The debt auction: newly minted protocol tokens for stablecoin, at a rate that rises.
//!
//! A bid is the collateral auction's ([`crate::bid`]): the bidder's seat pays into the proceeds
//! holding and nothing answers it. On the clock's reply the auction burns what it takes, sends the
//! change back and has the protocol token minted to the bidder. The house is the token's mint
//! authority; this program signs for it with the house's seed.

use clock_core::Reply;
use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    auction::{fill_bid, BidRefusal, Lot, Offer},
    compute_debt_auction_pda, compute_debt_auction_pda_seed, compute_house_pda,
    compute_house_pda_seed, compute_proceeds_pda, compute_proceeds_pda_seed,
    event::{DebtAuctionClosed, DebtAuctionOpened, DebtCovered, LiquidationEvent as _},
    AuctionStep, AuctionTerms, Bid, DebtAuction, Internal, LiquidationState, SystemTerms,
};
use program_revert::{require, revert, UnwrapOrRevert as _, ARITHMETIC, INVALID_INPUT};

use crate::{ledger_actor, own_actor, program_id};

/// The previous block's timestamp in milliseconds, unrounded.
const GRANULARITY: u64 = 1;

/// At the ledger, which has checked that there is enough bad debt: add to `response`
/// what starts the auction `id`.
pub(crate) fn start(
    input: &ReceiveInput,
    response: Response,
    terms: &SystemTerms,
    auctions: &AuctionTerms,
    id: u64,
) -> Response {
    let auction = compute_debt_auction_pda(program_id(input), id);
    response
        .send(
            SyncMessage::new(
                Actor::new(
                    compute_proceeds_pda(program_id(input), auction),
                    terms.token_program_id,
                ),
                &token_core::Message::InitializeHolding {
                    definition: terms.stablecoin_definition_id,
                },
            )
            .with_pda_seeds([compute_proceeds_pda_seed(auction)]),
        )
        .send(
            SyncMessage::new(
                own_actor(input, auction),
                &Internal::OpenDebtAuction(DebtAuction {
                    id,
                    token_program_id: terms.token_program_id,
                    protocol_token_definition_id: auctions.protocol_token_definition_id,
                    price: auctions.debt_price,
                    opened_at: 0,
                    debt_to_cover: auctions.debt_lot,
                    debt_covered: 0,
                    minted: 0,
                    debt_returned: 0,
                    pending: None,
                }),
            )
            .with_pda_seeds([compute_debt_auction_pda_seed(id)]),
        )
}

/// At the new auction, from the ledger: note it and ask for the time.
///
/// # Failures
/// - `"only the ledger may send this"`.
/// - `"this auction already exists"`.
pub(crate) fn open(input: &ReceiveInput, auction: DebtAuction) -> Response {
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
    wait_for_clock(auction, AuctionStep::Open)
}

/// At the auction, from a bidder's seat: park the bid and ask for the time.
///
/// # Failures
/// - `"this auction is over"`.
/// - `"the bid must be paid through the auction's token program"`: another program may have moved
///   nothing.
/// - `"the change cannot go to the proceeds holding"`: it would stay there for good.
/// - `"this auction is waiting for the clock"`.
pub(crate) fn bid(
    input: &ReceiveInput,
    auction: DebtAuction,
    token_program_id: AccountId,
    bid: Bid,
) -> Response {
    assert_open(&auction);
    require!(
        INVALID_INPUT,
        token_program_id == auction.token_program_id,
        "the bid must be paid through the auction's token program"
    );
    require!(
        INVALID_INPUT,
        bid.change_to != compute_proceeds_pda(program_id(input), input.receiver.account_id),
        "the change cannot go to the proceeds holding"
    );
    wait_for_clock(auction, AuctionStep::Bid(bid))
}

/// At the auction, from anyone: ask for the time, to end it.
///
/// # Failures
/// - `"this auction is over"`.
/// - `"this auction is waiting for the clock"`.
pub(crate) fn close(_input: &ReceiveInput, auction: DebtAuction) -> Response {
    assert_open(&auction);
    wait_for_clock(auction, AuctionStep::Close)
}

/// At the auction, from the clock: do what was parked.
///
/// # Failures
/// - `"this auction is not waiting for the clock"`.
/// - Those of [`settle`] and [`end`].
pub(crate) fn on_clock(input: &ReceiveInput, mut auction: DebtAuction) -> Response {
    let Reply::Timestamp(now) = Reply::from_message(&input.message) else {
        panic!("an auction reads only the clock's timestamp");
    };
    let step = auction
        .pending
        .take()
        .unwrap_or_revert(INVALID_INPUT, "this auction is not waiting for the clock");
    match step {
        AuctionStep::Open => {
            auction.opened_at = now;
            let event = DebtAuctionOpened {
                auction: input.receiver.account_id,
                id: auction.id,
                debt_to_cover: auction.debt_to_cover,
                opened_at: now,
            };
            save(auction).event(event.to_program_event())
        }
        AuctionStep::Bid(bid) => settle(input, auction, &bid, now),
        AuctionStep::Close => end(input, auction, now),
    }
}

/// # Failures
/// - The [`BidRefusal`]s, as [`reason`] words them.
/// - The token program's, for a holding that is not of the right token.
fn settle(input: &ReceiveInput, mut auction: DebtAuction, bid: &Bid, now: u64) -> Response {
    let price = auction
        .price
        .price_at(now.saturating_sub(auction.opened_at));
    // The collateral auction's rule, for a lot that never runs out: `Message::Initialize` checks
    // that the tokens for the whole debt fit.
    let lot = Lot {
        collateral: u128::MAX,
        debt: auction.remaining(),
    };
    let offer = Offer {
        pay: bid.pay,
        minimum_collateral: bid.minimum_collateral,
    };
    let fill = match fill_bid(lot, offer, price, 0) {
        Ok(fill) => fill,
        Err(refusal) => revert!(INVALID_INPUT, "{}", reason(refusal)),
    };
    auction.debt_covered = auction
        .debt_covered
        .checked_add(fill.paid)
        .expect("a bid pays at most the debt left");
    auction.minted = auction
        .minted
        .checked_add(fill.collateral)
        .unwrap_or_revert(ARITHMETIC, "minted tokens overflow");
    let change = bid
        .pay
        .checked_sub(fill.paid)
        .expect("a bid pays at most its offer");

    let account = input.receiver.account_id;
    let token = auction.token_program_id;
    let definition = auction.protocol_token_definition_id;
    let id = auction.id;
    let remaining = auction.remaining();
    let proceeds = Actor::new(compute_proceeds_pda(program_id(input), account), token);
    let proceeds_seed = compute_proceeds_pda_seed(account);
    let mut response = save(auction).send(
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
                Actor::new(compute_house_pda(program_id(input)), token),
                &token_core::Message::Mint {
                    definition,
                    to: bid.collateral_to,
                    amount: fill.collateral,
                },
            )
            .with_pda_seeds([compute_house_pda_seed()]),
        );
    }
    if remaining == 0 {
        response = response.send_sync(
            ledger_actor(input),
            &Internal::DebtAuctionEnded {
                id,
                debt_returned: 0,
            },
        );
    }
    response.event(
        DebtCovered {
            auction: account,
            stablecoin_burned: fill.paid,
            tokens_minted: fill.collateral,
            remaining,
        }
        .to_program_event(),
    )
}

/// # Failures
/// - `"this auction still has time"`: the price has not been at the cap for a whole step.
fn end(input: &ReceiveInput, mut auction: DebtAuction, now: u64) -> Response {
    require!(
        INVALID_INPUT,
        auction
            .price
            .is_exhausted(now.saturating_sub(auction.opened_at)),
        "this auction still has time"
    );
    let debt_returned = auction.remaining();
    let id = auction.id;
    auction.debt_returned = debt_returned;
    save(auction)
        .send_sync(
            ledger_actor(input),
            &Internal::DebtAuctionEnded { id, debt_returned },
        )
        .event(
            DebtAuctionClosed {
                auction: input.receiver.account_id,
                debt_returned,
            }
            .to_program_event(),
        )
}

fn wait_for_clock(mut auction: DebtAuction, step: AuctionStep) -> Response {
    require!(
        INVALID_INPUT,
        auction.pending.is_none(),
        "this auction is waiting for the clock"
    );
    auction.pending = Some(step);
    save(auction).send_sync(
        clock_core::clock_actor(),
        &clock_core::Message::ReadTimestamp {
            granularity: GRANULARITY,
        },
    )
}

fn assert_open(auction: &DebtAuction) {
    require!(
        INVALID_INPUT,
        auction.remaining() > 0,
        "this auction is over"
    );
}

fn save(auction: DebtAuction) -> Response {
    Response::set_state(LiquidationState::DebtAuction(auction).encode())
}

const fn reason(refusal: BidRefusal) -> &'static str {
    match refusal {
        BidRefusal::AuctionOver => "this auction is over",
        BidRefusal::NothingOffered => "the bid offers nothing",
        BidRefusal::BuysNothing => "the bid is worth less than one protocol token unit",
        BidRefusal::BelowMinimum => "the bid would get fewer protocol tokens than its minimum",
    }
}

#[cfg(test)]
mod tests {
    use liquidation_core::auction::ONE;

    use super::*;
    use crate::test_utils::{ledger_actor, *};

    const BID: Bid = Bid {
        pay: 20,
        minimum_collateral: 0,
        collateral_to: KEEPER,
        change_to: BIDDER,
    };

    fn id() -> AccountId {
        compute_debt_auction_pda(LIQUIDATION, 3)
    }

    fn proceeds() -> Actor {
        token(compute_proceeds_pda(LIQUIDATION, id()))
    }

    /// 50 to raise, opened at 1,000 ms at 1 protocol token for each.
    fn open_auction() -> DebtAuction {
        DebtAuction {
            id: 3,
            token_program_id: TOKEN,
            protocol_token_definition_id: PROTOCOL_TOKEN,
            price: auction_terms().debt_price,
            opened_at: 1_000,
            debt_to_cover: 50,
            debt_covered: 0,
            minted: 0,
            debt_returned: 0,
            pending: None,
        }
    }

    fn send<M: BorshSerialize>(
        from: Option<Actor>,
        auction: &DebtAuction,
        message: &M,
    ) -> Response {
        let state = LiquidationState::DebtAuction(auction.clone());
        run(own(id()), from, false, Some(&state), message)
    }

    fn tick(auction: &DebtAuction, step: AuctionStep, now: u64) -> Response {
        let waiting = DebtAuction {
            pending: Some(step),
            ..auction.clone()
        };
        send(
            Some(clock_core::clock_actor()),
            &waiting,
            &Reply::Timestamp(now),
        )
    }

    fn saved(response: &Response) -> DebtAuction {
        let state = response.post_state.clone().expect("state is set");
        let Some(LiquidationState::DebtAuction(auction)) = LiquidationState::decode(&state) else {
            panic!("expected a debt auction");
        };
        auction
    }

    fn placed(auction: &DebtAuction, token_program_id: AccountId, bid: Bid) -> Response {
        send(
            Some(own(BIDDER)),
            auction,
            &Internal::Bid {
                token_program_id,
                bid,
            },
        )
    }

    #[test]
    fn a_new_auction_gets_its_time_from_the_clock() {
        let new = DebtAuction {
            opened_at: 0,
            ..open_auction()
        };
        let message = Internal::OpenDebtAuction(new.clone());
        let noted = run(own(id()), Some(ledger_actor()), false, None, &message);
        assert_eq!(
            noted,
            save(DebtAuction {
                pending: Some(AuctionStep::Open),
                ..new.clone()
            })
            .send_sync(
                clock_core::clock_actor(),
                &clock_core::Message::ReadTimestamp { granularity: 1 }
            )
        );
        assert_eq!(saved(&tick(&new, AuctionStep::Open, 1_000)), open_auction());
        for (from, state, text) in [
            (house_actor(), None, "only the ledger may send this"),
            (
                ledger_actor(),
                Some(LiquidationState::DebtAuction(open_auction())),
                "this auction already exists",
            ),
        ] {
            let said = refusal(|| run(own(id()), Some(from), false, state.as_ref(), &message));
            assert!(said.contains(text), "{said}");
        }
    }

    /// A whole second after the start the offer is 2 for each.
    #[test]
    fn a_bid_burns_the_payment_and_mints_at_the_rate_of_the_moment() {
        let response = tick(&open_auction(), AuctionStep::Bid(BID), 2_500);
        assert_eq!(
            response,
            save(DebtAuction {
                debt_covered: 20,
                minted: 40,
                ..open_auction()
            })
            .send(
                SyncMessage::new(proceeds(), &token_core::Message::Burn { amount: 20 })
                    .with_pda_seeds([compute_proceeds_pda_seed(id())])
            )
            .send(
                SyncMessage::new(
                    token(house_actor().account_id),
                    &token_core::Message::Mint {
                        definition: PROTOCOL_TOKEN,
                        to: KEEPER,
                        amount: 40,
                    }
                )
                .with_pda_seeds([compute_house_pda_seed()])
            )
            .event(
                DebtCovered {
                    auction: id(),
                    stablecoin_burned: 20,
                    tokens_minted: 40,
                    remaining: 30,
                }
                .to_program_event()
            )
        );
    }

    #[test]
    fn the_last_bid_gets_change_and_tells_the_ledger() {
        let auction = DebtAuction {
            debt_covered: 35,
            minted: 35,
            ..open_auction()
        };
        let response = tick(&auction, AuctionStep::Bid(BID), 1_000);
        assert_eq!(saved(&response).remaining(), 0);
        assert_eq!(saved(&response).minted, 50);
        assert!(response.sync_messages.contains(
            &SyncMessage::new(
                proceeds(),
                &token_core::Message::Transfer {
                    to: BIDDER,
                    amount: 5,
                }
            )
            .with_pda_seeds([compute_proceeds_pda_seed(id())])
        ));
        assert_eq!(
            response.sync_messages.last(),
            Some(&SyncMessage::new(
                ledger_actor(),
                &Internal::DebtAuctionEnded {
                    id: 3,
                    debt_returned: 0,
                }
            ))
        );
    }

    /// A rest worth less than one protocol token can still be covered, and then nothing is minted.
    #[test]
    fn a_rest_worth_less_than_a_token_is_covered_for_nothing() {
        let mut auction = DebtAuction {
            debt_covered: 49,
            minted: 49,
            ..open_auction()
        };
        auction.price.initial_price = ONE / 10;
        let bid = Bid {
            pay: 1,
            minimum_collateral: 0,
            ..BID
        };
        let response = tick(&auction, AuctionStep::Bid(bid), 1_000);
        assert_eq!(saved(&response).remaining(), 0);
        assert_eq!(saved(&response).minted, 49);
        // The payment is burned and the ledger told.
        assert_eq!(response.sync_messages.len(), 2);
    }

    /// However late, one unit buys no more than the cap.
    #[test]
    fn a_tiny_bid_never_gets_more_than_the_cap() {
        let bid = Bid { pay: 1, ..BID };
        for (now, minted) in [(1_000, 1), (3_000, 4), (4_000, 8), (u64::MAX, 8)] {
            let auction = saved(&tick(&open_auction(), AuctionStep::Bid(bid), now));
            assert_eq!((auction.debt_covered, auction.minted), (1, minted));
        }
    }

    #[test]
    fn bids_that_cannot_settle_are_refused() {
        let over = DebtAuction {
            debt_covered: 50,
            ..open_auction()
        };
        let waiting = DebtAuction {
            pending: Some(AuctionStep::Close),
            ..open_auction()
        };
        let back = Bid {
            change_to: proceeds().account_id,
            ..BID
        };
        for (auction, program, bid, text) in [
            (&over, TOKEN, BID, "this auction is over"),
            (&open_auction(), HOST, BID, "through the auction's token"),
            (&open_auction(), TOKEN, back, "the change cannot go"),
            (&waiting, TOKEN, BID, "waiting for the clock"),
        ] {
            let said = refusal(|| placed(auction, program, bid));
            assert!(said.contains(text), "{said}");
        }
        let nothing = Bid { pay: 0, ..BID };
        let greedy = Bid {
            minimum_collateral: 21,
            ..BID
        };
        for (bid, text) in [
            (nothing, "offers nothing"),
            (greedy, "fewer protocol tokens than its minimum"),
        ] {
            let said = refusal(|| tick(&open_auction(), AuctionStep::Bid(bid), 1_000));
            assert!(said.contains(text), "{said}");
        }
    }

    /// The offer reaches its cap at 4,000 ms; a step later it may end.
    #[test]
    fn it_closes_a_step_after_the_cap_and_gives_the_rest_back() {
        let auction = DebtAuction {
            debt_covered: 20,
            minted: 20,
            ..open_auction()
        };
        let said = refusal(|| tick(&auction, AuctionStep::Close, 4_999));
        assert!(said.contains("this auction still has time"), "{said}");
        let closed = DebtAuction {
            debt_returned: 30,
            ..auction.clone()
        };
        assert_eq!(
            tick(&auction, AuctionStep::Close, 5_000),
            save(closed.clone())
                .send_sync(
                    ledger_actor(),
                    &Internal::DebtAuctionEnded {
                        id: 3,
                        debt_returned: 30,
                    }
                )
                .event(
                    DebtAuctionClosed {
                        auction: id(),
                        debt_returned: 30,
                    }
                    .to_program_event()
                )
        );
        let said = refusal(|| send(None, &closed, &Message::Close));
        assert!(said.contains("this auction is over"), "{said}");
    }
}
