//! The surplus auction: stablecoin fees for protocol tokens, which are burned.
//!
//! Amounts are raw token units and a price is raw protocol tokens per raw stablecoin unit, scaled
//! by [`ONE`]. Both roundings of [`fill_surplus_bid`] go against the bidder.

use alloy_primitives::U256;
use borsh::{BorshDeserialize, BorshSerialize};
use lee_core::account::AccountId;
use serde::{Deserialize, Serialize};

use crate::{
    auction::{BidRefusal, Fill, Offer, ONE},
    price::PriceSchedule,
    AuctionStep,
};

/// One lot of stablecoin on sale, at a price in protocol tokens that falls. It ends when the lot is
/// sold, or when it is closed at the floor and what is left goes back to the surplus.
///
/// Its account is also the stablecoin holding of the lot, and its proceeds holding
/// (`compute_proceeds_pda`) takes the protocol tokens on their way to the burn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
pub struct SurplusAuction {
    pub id: u64,
    pub token_program_id: AccountId,
    pub protocol_token_definition_id: AccountId,
    /// Where an unsold rest goes back to.
    pub surplus_holding_id: AccountId,
    pub price: PriceSchedule,
    /// The clock's time of the start, in Unix milliseconds.
    pub opened_at: u64,
    /// Stablecoin it started with.
    pub lot: u128,
    pub sold: u128,
    /// Protocol tokens paid and burned.
    pub raised: u128,
    /// Stablecoin that went back to the surplus when it was closed.
    pub returned: u128,
    /// What waits for the clock; `None` between transactions.
    pub pending: Option<AuctionStep>,
}

impl SurplusAuction {
    /// Stablecoin still on sale. Zero: the auction is over.
    ///
    /// # Panics
    /// If more went out than came in, which no message does.
    #[must_use]
    pub fn remaining(&self) -> u128 {
        self.lot
            .checked_sub(self.sold)
            .and_then(|left| left.checked_sub(self.returned))
            .expect("a surplus auction gives out at most its lot")
    }
}

/// Settles `offer`, in protocol tokens, against the `stablecoin_left` at `price`
/// (`PriceSchedule::price_at`). In the [`Offer`] and the [`Fill`], "collateral" is the stablecoin
/// that is bought.
///
/// 1. `pay` buys `floor(pay × ONE / price)` stablecoin. All of `pay` is taken: what rounding leaves
///    is worth less than one unit of stablecoin, and sending it back would cost the bidder more.
/// 2. When that is more than is left, the bidder gets all that is left and pays only its cost,
///    `ceil(stablecoin_left × price / ONE)`, which is never above `pay`.
///
/// A bid that buys nothing is always refused, so it takes nothing: unlike a debt, an unsold unit
/// can wait for a price at which it is worth buying, or go back to the surplus.
///
/// # Errors
/// The [`BidRefusal`]s, checked in the order they are declared.
///
/// # Panics
/// If `price` is zero: [`PriceSchedule::is_falling`] excludes it.
pub fn fill_surplus_bid(
    stablecoin_left: u128,
    offer: Offer,
    price: u128,
) -> Result<Fill, BidRefusal> {
    if stablecoin_left == 0 {
        return Err(BidRefusal::AuctionOver);
    }
    if offer.pay == 0 {
        return Err(BidRefusal::NothingOffered);
    }
    let bought = product(offer.pay, ONE)
        .checked_div(U256::from(price))
        .expect("a price is above zero");
    let fill = match u128::try_from(bought) {
        Ok(stablecoin) if stablecoin <= stablecoin_left => Fill {
            paid: offer.pay,
            collateral: stablecoin,
        },
        _ => Fill {
            paid: product(stablecoin_left, price)
                .div_ceil(U256::from(ONE))
                .try_into()
                .expect("what is left costs at most the offer"),
            collateral: stablecoin_left,
        },
    };
    if fill.collateral == 0 {
        return Err(BidRefusal::BuysNothing);
    }
    // The minimum is for the whole offer, so a bid that is cut short has to give the same rate.
    let minimum = product(offer.minimum_collateral, fill.paid)
        .checked_div(U256::from(offer.pay))
        .expect("the offer is above zero");
    if U256::from(fill.collateral) < minimum {
        return Err(BidRefusal::BelowMinimum);
    }
    Ok(fill)
}

fn product(a: u128, b: u128) -> U256 {
    U256::from(a)
        .checked_mul(U256::from(b))
        .expect("two u128 factors fit 256 bits")
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn offer(pay: u128, minimum_collateral: u128) -> Offer {
        Offer {
            pay,
            minimum_collateral,
        }
    }

    const fn fill(paid: u128, collateral: u128) -> Result<Fill, BidRefusal> {
        Ok(Fill { paid, collateral })
    }

    #[test]
    fn a_lower_price_buys_more_for_the_same_payment() {
        let at = |price| fill_surplus_bid(1_000, offer(100, 0), price);
        assert_eq!(at(8 * ONE), fill(100, 12)); // 12.5
        assert_eq!(at(ONE), fill(100, 100));
        assert_eq!(at(ONE / 4), fill(100, 400));
    }

    #[test]
    fn a_bid_for_exactly_the_rest_pays_all_it_offers() {
        let at_eight = |pay| fill_surplus_bid(100, offer(pay, 0), 8 * ONE);
        assert_eq!(at_eight(799), fill(799, 99));
        assert_eq!(at_eight(800), fill(800, 100));
        // 807 buy 100 too, and all of it is taken, as in any bid that is not cut short.
        assert_eq!(at_eight(807), fill(807, 100));
        assert_eq!(at_eight(808), fill(800, 100));
    }

    #[test]
    fn a_bid_for_more_than_the_rest_pays_its_cost_rounded_up() {
        // 3 × 1.5 = 4.5
        let price = ONE / 2 * 3;
        assert_eq!(fill_surplus_bid(3, offer(1_000, 0), price), fill(5, 3));
        // A unit worth next to nothing still costs one.
        assert_eq!(fill_surplus_bid(1, offer(1_000, 0), 1), fill(1, 1));
    }

    #[test]
    fn a_single_unit_buys_what_it_is_worth_or_is_refused() {
        let one = offer(1, 0);
        assert_eq!(fill_surplus_bid(100, one, ONE), fill(1, 1));
        assert_eq!(fill_surplus_bid(100, one, ONE / 2), fill(1, 2));
        for stablecoin_left in [1, 100] {
            assert_eq!(
                fill_surplus_bid(stablecoin_left, one, ONE + 1),
                Err(BidRefusal::BuysNothing)
            );
        }
    }

    #[test]
    fn the_minimum_is_for_the_whole_offer_and_holds_at_its_rate() {
        let whole = |minimum| fill_surplus_bid(1_000, offer(100, minimum), 8 * ONE);
        assert_eq!(whole(12), fill(100, 12));
        assert_eq!(whole(13), Err(BidRefusal::BelowMinimum));
        // Cut short at 400 of 800: half of the minimum is enough, rounded down.
        let cut = |minimum| fill_surplus_bid(50, offer(800, minimum), 8 * ONE);
        assert_eq!(cut(101), fill(400, 50));
        assert_eq!(cut(102), Err(BidRefusal::BelowMinimum));
    }

    #[test]
    fn an_auction_that_is_over_and_an_empty_bid_are_refused() {
        assert_eq!(
            fill_surplus_bid(0, offer(0, 0), ONE),
            Err(BidRefusal::AuctionOver)
        );
        assert_eq!(
            fill_surplus_bid(1, offer(0, 0), ONE),
            Err(BidRefusal::NothingOffered)
        );
    }

    #[test]
    fn the_largest_amounts_do_not_overflow() {
        const MAX: u128 = u128::MAX;
        assert_eq!(fill_surplus_bid(MAX, offer(MAX, MAX), ONE), fill(MAX, MAX));
        let cheapest = MAX.div_ceil(ONE);
        assert_eq!(fill_surplus_bid(MAX, offer(MAX, 0), 1), fill(cheapest, MAX));
        assert_eq!(fill_surplus_bid(MAX, offer(MAX, 0), MAX), fill(MAX, ONE));
        assert_eq!(fill_surplus_bid(1, offer(MAX, 0), MAX), fill(cheapest, 1));
    }

    #[test]
    fn what_is_left_is_the_lot_less_what_was_sold_and_returned() {
        let auction = SurplusAuction {
            id: 0,
            token_program_id: AccountId::default(),
            protocol_token_definition_id: AccountId::default(),
            surplus_holding_id: AccountId::default(),
            price: PriceSchedule {
                initial_price: 2,
                step_ratio: 1,
                step_milliseconds: 1,
                limit: 1,
            },
            opened_at: 0,
            lot: 100,
            sold: 30,
            raised: 7,
            returned: 20,
            pending: None,
        };
        assert_eq!(auction.remaining(), 50);
    }

    /// Random offers at random prices, of every size up to the largest. The seed is fixed: the
    /// same bids every run.
    #[test]
    fn random_bids_never_beat_the_price_nor_lose_a_whole_unit() {
        const SEED: u64 = 0x0014_2027_0101_0001;
        println!("seed {SEED:#x}");
        let mut state = SEED;
        // SplitMix64.
        let mut draw = || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        // Two draws make a number, and a third says how long it is.
        let mut next = || {
            let number = (u128::from(draw()) << 64) | u128::from(draw());
            (number >> (draw() % 128)).max(1)
        };
        let (mut whole, mut cut, mut nothing) = (0_u32, 0_u32, 0_u32);
        for _ in 0..200_000 {
            let (left, pay, price) = (next(), next(), next());
            let fill = match fill_surplus_bid(left, offer(pay, 0), price) {
                Ok(fill) => fill,
                Err(refusal) => {
                    assert_eq!(refusal, BidRefusal::BuysNothing);
                    assert!(product(1, price) > product(pay, ONE), "{pay} at {price}");
                    nothing += 1;
                    continue;
                }
            };
            assert!(fill.paid > 0 && fill.paid <= pay);
            assert!(fill.collateral > 0 && fill.collateral <= left);
            // The bidder never pays less than the cost of what it gets.
            let cost = product(fill.collateral, price);
            assert!(cost <= product(fill.paid, ONE));
            if cost + U256::from(price) > product(pay, ONE) {
                // One more unit would have cost more than the offer.
                assert_eq!(fill.paid, pay);
                whole += 1;
            } else {
                // It was cut short, and one token less would not have paid for the rest.
                assert_eq!(fill.collateral, left);
                assert!(product(fill.paid - 1, ONE) < cost);
                cut += 1;
            }
        }
        println!("{whole} bids in full, {cut} cut short, {nothing} worth nothing");
        assert!(whole.min(cut).min(nothing) > 5_000);
    }
}
