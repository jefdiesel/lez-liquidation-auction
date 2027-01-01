//! The auction's arithmetic: pure functions of numbers, with no LEZ type in them.
//!
//! # Units
//!
//! - Collateral and stablecoin amounts are raw token units, as the token program counts them.
//! - A price is raw collateral units per raw stablecoin unit, scaled by [`ONE`].
//! - A discount and a ratio are fractions scaled by [`ONE`]: `ONE / 20` is 5 %.
//! - Time is in milliseconds.
//!
//! # Rounding
//!
//! Every division rounds against whoever is paid: a bidder gets the collateral rounded down and
//! pays the cost rounded up, and the liquidator's reward rounds down. What rounding leaves stays
//! in the auction, for the position's owner.
//!
//! Products are taken in 256 bits: two `u128` factors always fit.

use alloy_primitives::U256;
use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

/// 1.0 for prices, discounts and ratios: 27 decimals, the stablecoin's `FIXED_POINT_ONE`.
pub const ONE: u128 = 10_u128.pow(27);

/// 1.0 for an oracle quote: Q64.64, `twap_oracle_core::PRICE_FRACTIONAL_BITS`.
pub const QUOTE_ONE: u128 = 1 << 64;

/// How the discount grows with the auction's age: a line from `initial_discount`, capped at
/// `maximum_discount`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub struct DiscountSchedule {
    /// The discount at age 0, scaled by [`ONE`].
    pub initial_discount: u128,
    /// Added for every millisecond of age, scaled by [`ONE`].
    pub discount_per_millisecond: u128,
    /// The discount stops here, scaled by [`ONE`].
    pub maximum_discount: u128,
}

impl DiscountSchedule {
    /// Whether the discount grows over time and stays below 100 %:
    /// `initial_discount < maximum_discount < ONE` and `discount_per_millisecond > 0`.
    #[must_use]
    pub const fn is_valid(&self) -> bool {
        self.initial_discount < self.maximum_discount
            && self.maximum_discount < ONE
            && self.discount_per_millisecond > 0
    }

    /// The discount at `age_milliseconds`, scaled by [`ONE`]:
    /// `min(initial_discount + discount_per_millisecond × age_milliseconds, maximum_discount)`.
    ///
    /// Exact: nothing is divided, and a sum past `u128` saturates above the cap.
    #[must_use]
    pub fn discount_at(&self, age_milliseconds: u64) -> u128 {
        self.discount_per_millisecond
            .saturating_mul(u128::from(age_milliseconds))
            .saturating_add(self.initial_discount)
            .min(self.maximum_discount)
    }
}

/// Which way round an oracle quotes the pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteDirection {
    /// Collateral per stablecoin: the stablecoin is the base asset.
    CollateralPerStablecoin,
    /// Stablecoin per collateral: the collateral is the base asset.
    StablecoinPerCollateral,
}

/// The auction's starting price in collateral per stablecoin, scaled by [`ONE`], from an oracle
/// quote in Q64.64 (raw quote-asset units per raw base-asset unit, times 2^64).
///
/// - `CollateralPerStablecoin`: `floor(quote × ONE / 2^64)`
/// - `StablecoinPerCollateral`: `floor(ONE × 2^64 / quote)`
///
/// Rounds down, against the bidder: a lower price is less collateral per stablecoin. `None` when
/// the quote is zero, or when the price is zero or above `u128::MAX`: such a quote is refused, not
/// bent into range.
#[must_use]
pub fn starting_price(quote: u128, direction: QuoteDirection) -> Option<u128> {
    let price = match direction {
        QuoteDirection::CollateralPerStablecoin => {
            floor_div(product(quote, ONE), U256::from(QUOTE_ONE))
        }
        QuoteDirection::StablecoinPerCollateral => {
            product(ONE, QUOTE_ONE).checked_div(U256::from(quote))?
        }
    };
    u128::try_from(price).ok().filter(|price| *price > 0)
}

/// What the liquidator is paid out of `collateral_seized`, in collateral units:
/// `floor(collateral_seized × reward_ratio / ONE)`.
///
/// Rounds down, against the liquidator. `reward_ratio` is scaled by [`ONE`]; at or above it the
/// result is the whole of `collateral_seized`.
#[must_use]
pub fn liquidator_reward(collateral_seized: u128, reward_ratio: u128) -> u128 {
    floor_div(
        product(collateral_seized, reward_ratio.min(ONE)),
        U256::from(ONE),
    )
    .try_into()
    .unwrap_or(collateral_seized)
}

/// What an auction still has to sell and still has to raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lot {
    /// Collateral units not sold yet.
    pub collateral: u128,
    /// Stablecoin units of debt not covered yet.
    pub debt: u128,
}

impl Lot {
    /// Whether the auction still takes bids: there is debt to cover and collateral to sell.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.collateral > 0 && self.debt > 0
    }
}

/// What a bidder puts up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    /// Stablecoin units, the most the bidder pays.
    pub pay: u128,
    /// Collateral units, the least the bidder takes for the whole of `pay`. A bid that is cut
    /// short has to give the same rate: `collateral / paid` of the fill is at least
    /// `minimum_collateral / pay`, without rounding.
    pub minimum_collateral: u128,
}

/// What a bid settles at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fill {
    /// Stablecoin units taken from the bidder and burned, at most the offer's `pay`. The rest of
    /// `pay` goes back.
    pub paid: u128,
    /// Collateral units the bidder receives.
    pub collateral: u128,
}

/// Why a bid is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BidRefusal {
    /// Nothing is left to sell or nothing is left to raise.
    AuctionOver,
    /// `pay` is zero.
    NothingOffered,
    /// `pay` is worth less than one unit of collateral and does not cover the last of the debt.
    BuysNothing,
    /// The rate is worse than the offer's minimum.
    BelowMinimum,
}

/// Settles `offer` against `lot` at `price` (collateral per stablecoin, scaled by [`ONE`]) less
/// `discount` (scaled by [`ONE`]).
///
/// 1. The payment is capped at the debt that is left: `payment = min(pay, debt)`.
/// 2. It buys `floor(payment × price / (ONE − discount))` collateral. A discount lowers the
///    collateral's price, so the bidder gets more for the same payment.
/// 3. When that is more than is left, the bidder gets all that is left and pays only its cost,
///    `ceil(collateral × (ONE − discount) / price)`, which is never above `payment`.
///
/// Both roundings go against the bidder. The payment that covers the last of the debt is accepted
/// even when it buys no collateral: otherwise a debt worth less than one collateral unit could
/// never be covered, and the owner's collateral would stay locked.
///
/// # Errors
/// The [`BidRefusal`]s, checked in the order they are declared.
///
/// # Panics
/// If `price` is zero or `discount` is not below [`ONE`]: [`starting_price`] and
/// [`DiscountSchedule::is_valid`] exclude both.
pub fn fill_bid(lot: Lot, offer: Offer, price: u128, discount: u128) -> Result<Fill, BidRefusal> {
    if !lot.is_open() {
        return Err(BidRefusal::AuctionOver);
    }
    if offer.pay == 0 {
        return Err(BidRefusal::NothingOffered);
    }
    assert!(price > 0, "a price is above zero");
    let kept = ONE
        .checked_sub(discount)
        .filter(|kept| *kept > 0)
        .expect("a discount is below 100 %");

    let payment = offer.pay.min(lot.debt);
    let bought = floor_div(product(payment, price), U256::from(kept));
    let fill = match u128::try_from(bought) {
        Ok(collateral) if collateral <= lot.collateral => Fill {
            paid: payment,
            collateral,
        },
        _ => Fill {
            // Below `payment`, because the collateral left costs less than what `payment` buys.
            paid: ceil_div(product(lot.collateral, kept), U256::from(price))
                .try_into()
                .expect("the cost of the collateral left is at most the payment"),
            collateral: lot.collateral,
        },
    };

    if fill.collateral == 0 && fill.paid < lot.debt {
        return Err(BidRefusal::BuysNothing);
    }
    if !is_rate_kept(offer, fill) {
        return Err(BidRefusal::BelowMinimum);
    }
    Ok(fill)
}

/// Whether `fill` gives at least the rate that `offer` asks for, in exact numbers. Rounding the
/// scaled minimum down instead could take a payment worth almost one unit of what is bought and
/// give nothing for it.
pub(crate) fn is_rate_kept(offer: Offer, fill: Fill) -> bool {
    product(fill.collateral, offer.pay) >= product(offer.minimum_collateral, fill.paid)
}

fn product(a: u128, b: u128) -> U256 {
    U256::from(a)
        .checked_mul(U256::from(b))
        .expect("two u128 factors fit 256 bits")
}

/// `floor(a / b)`; the callers' divisors are above zero.
fn floor_div(a: U256, b: U256) -> U256 {
    a.checked_div(b).expect("the divisor is above zero")
}

/// `ceil(a / b)`; the callers' divisors are above zero.
fn ceil_div(a: U256, b: U256) -> U256 {
    let quotient = floor_div(a, b);
    if a.checked_rem(b).is_some_and(|rest| rest.is_zero()) {
        quotient
    } else {
        quotient
            .checked_add(U256::ONE)
            .expect("a rounded quotient fits 256 bits")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERCENT: u128 = ONE / 100;
    /// 1.25 collateral per stablecoin.
    const PRICE: u128 = ONE / 4 * 5;

    const SCHEDULE: DiscountSchedule = DiscountSchedule {
        initial_discount: 2 * PERCENT,
        discount_per_millisecond: PERCENT / 1_000,
        maximum_discount: 10 * PERCENT,
    };

    fn offer(pay: u128, minimum_collateral: u128) -> Offer {
        Offer {
            pay,
            minimum_collateral,
        }
    }

    #[test]
    fn the_discount_is_a_line_up_to_its_cap() {
        assert_eq!(SCHEDULE.discount_at(0), 2 * PERCENT);
        assert_eq!(SCHEDULE.discount_at(3_000), 5 * PERCENT);
        assert_eq!(SCHEDULE.discount_at(8_000), 10 * PERCENT);
        assert_eq!(SCHEDULE.discount_at(8_001), 10 * PERCENT);
        assert_eq!(SCHEDULE.discount_at(u64::MAX), 10 * PERCENT);
        let steep = DiscountSchedule {
            discount_per_millisecond: u128::MAX,
            ..SCHEDULE
        };
        assert_eq!(steep.discount_at(u64::MAX), 10 * PERCENT);
    }

    #[test]
    fn a_schedule_grows_and_stays_below_all_of_it() {
        assert!(SCHEDULE.is_valid());
        for bad in [
            DiscountSchedule {
                maximum_discount: ONE,
                ..SCHEDULE
            },
            DiscountSchedule {
                initial_discount: SCHEDULE.maximum_discount,
                ..SCHEDULE
            },
            DiscountSchedule {
                discount_per_millisecond: 0,
                ..SCHEDULE
            },
        ] {
            assert!(!bad.is_valid(), "{bad:?}");
        }
    }

    #[test]
    fn a_quote_and_its_reciprocal_give_the_same_price() {
        use QuoteDirection::{CollateralPerStablecoin, StablecoinPerCollateral};
        assert_eq!(
            starting_price(QUOTE_ONE / 4 * 5, CollateralPerStablecoin),
            Some(PRICE)
        );
        // 0.8 is not exact in Q64.64: the reciprocal is a hair off, never inverted.
        let four_fifths = 4 * QUOTE_ONE / 5;
        let price = starting_price(four_fifths, StablecoinPerCollateral).expect("in range");
        assert!(price.abs_diff(PRICE) < 100_000_000, "{price}");
        for direction in [CollateralPerStablecoin, StablecoinPerCollateral] {
            assert_eq!(starting_price(0, direction), None);
        }
        assert_eq!(starting_price(u128::MAX, CollateralPerStablecoin), None);
        assert_eq!(starting_price(1, StablecoinPerCollateral), None);
    }

    #[test]
    fn the_reward_rounds_down() {
        assert_eq!(liquidator_reward(1_000, 5 * PERCENT), 50);
        assert_eq!(liquidator_reward(999, 5 * PERCENT), 49);
        assert_eq!(liquidator_reward(19, 5 * PERCENT), 0);
        assert_eq!(liquidator_reward(u128::MAX, ONE), u128::MAX);
    }

    #[test]
    fn a_discount_gives_more_collateral_for_the_same_payment() {
        let lot = Lot {
            collateral: 1_000_000,
            debt: 500_000,
        };
        let at = |discount| fill_bid(lot, offer(100_000, 0), PRICE, discount);
        let fill = |collateral| {
            Ok(Fill {
                paid: 100_000,
                collateral,
            })
        };
        assert_eq!(at(0), fill(125_000));
        // 125,000 / 0.98 = 127,551.02 and 125,000 / 0.9 = 138,888.9
        assert_eq!(at(2 * PERCENT), fill(127_551));
        assert_eq!(at(10 * PERCENT), fill(138_888));
    }

    /// A unit of collateral costs 1,000,000. The 900,000 that cover the debt buy none of it, which
    /// only a bidder who asks for nothing accepts.
    #[test]
    fn a_minimum_is_not_rounded_down_to_nothing() {
        let lot = Lot {
            collateral: 5,
            debt: 900_000,
        };
        let at = |minimum| fill_bid(lot, offer(1_000_000, minimum), ONE / 1_000_000, 0);
        assert_eq!(at(1), Err(BidRefusal::BelowMinimum));
        assert_eq!(
            at(0),
            Ok(Fill {
                paid: 900_000,
                collateral: 0
            })
        );
    }

    #[test]
    fn the_last_bid_pays_no_more_than_the_debt() {
        let lot = Lot {
            collateral: 1_000_000,
            debt: 60_000,
        };
        // The minimum was for the whole 100,000; the 60,000 taken keep its rate.
        assert_eq!(
            fill_bid(lot, offer(100_000, 125_000), PRICE, 0),
            Ok(Fill {
                paid: 60_000,
                collateral: 75_000
            })
        );
        assert_eq!(
            fill_bid(lot, offer(100_000, 125_001), PRICE, 0),
            Err(BidRefusal::BelowMinimum)
        );
    }

    #[test]
    fn a_bid_for_more_than_is_left_pays_only_for_what_is_left() {
        let lot = Lot {
            collateral: 101,
            debt: 500_000,
        };
        // 101 / 1.25 = 80.8
        assert_eq!(
            fill_bid(lot, offer(100_000, 0), PRICE, 0),
            Ok(Fill {
                paid: 81,
                collateral: 101
            })
        );
    }

    #[test]
    fn a_debt_worth_no_collateral_can_still_be_covered() {
        let half = ONE / 2;
        let lot = |debt| Lot {
            collateral: 1_000,
            debt,
        };
        assert_eq!(
            fill_bid(lot(2), offer(1, 0), half, 0),
            Err(BidRefusal::BuysNothing)
        );
        assert_eq!(
            fill_bid(lot(1), offer(1, 0), half, 0),
            Ok(Fill {
                paid: 1,
                collateral: 0
            })
        );
    }

    #[test]
    fn an_auction_that_is_over_and_an_empty_bid_are_refused() {
        for (collateral, debt) in [(0, 1), (1, 0), (0, 0)] {
            assert_eq!(
                fill_bid(Lot { collateral, debt }, offer(1, 0), PRICE, 0),
                Err(BidRefusal::AuctionOver)
            );
        }
        let lot = Lot {
            collateral: 1,
            debt: 1,
        };
        assert_eq!(
            fill_bid(lot, offer(0, 0), PRICE, 0),
            Err(BidRefusal::NothingOffered)
        );
    }

    /// Random bids on random lots until each is over. The seed is fixed: the same bids every run.
    #[test]
    fn random_bids_never_take_more_than_is_there_nor_beat_the_price() {
        const SEED: u64 = 0x0014_2026_1227_0001;
        println!("seed {SEED:#x}");
        let mut state = SEED;
        // SplitMix64.
        let mut next = |below: u128| {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            u128::from(z ^ (z >> 31))
                .checked_rem(below)
                .expect("above zero")
        };
        let (mut fills, mut sold_out, mut covered) = (0_u32, 0_u32, 0_u32);
        for _ in 0..2_000 {
            let start = Lot {
                collateral: 1 + next(1_000_000_000),
                debt: 1 + next(1_000_000_000),
            };
            // 0.01 to 10 collateral per stablecoin.
            let price = ONE / 100 * (1 + next(1_000));
            let mut lot = start;
            let (mut sold, mut burned) = (0_u128, 0_u128);
            while lot.is_open() {
                let discount = SCHEDULE.discount_at(u64::try_from(next(20_000)).unwrap());
                let pay = 1 + next(lot.debt + lot.debt / 4 + 1);
                let fill = match fill_bid(lot, offer(pay, 0), price, discount) {
                    Ok(fill) => fill,
                    Err(BidRefusal::BuysNothing) => continue,
                    Err(other) => panic!("{other:?} for {pay} on {lot:?}"),
                };
                assert!(fill.paid <= pay && fill.paid <= lot.debt);
                assert!(fill.collateral <= lot.collateral);
                // Never more collateral than the payment buys at the discounted price.
                let (cost, worth) = (
                    product(fill.collateral, ONE - discount),
                    product(fill.paid, price),
                );
                assert!(cost <= worth);
                // Nor a whole unit less: one more unit of collateral would cost more than was paid,
                // or, when the lot ran out, one unit less would not have paid for it.
                let full_payment = fill.paid == pay.min(lot.debt);
                let fair = full_payment && product(fill.collateral + 1, ONE - discount) > worth
                    || fill.collateral == lot.collateral && product(fill.paid - 1, price) < cost;
                assert!(fair, "{fill:?} for {pay} on {lot:?}");
                lot.collateral -= fill.collateral;
                lot.debt -= fill.paid;
                sold += fill.collateral;
                burned += fill.paid;
                fills += 1;
            }
            assert_eq!(sold + lot.collateral, start.collateral);
            assert_eq!(burned + lot.debt, start.debt);
            if lot.debt == 0 {
                covered += 1;
            } else {
                sold_out += 1;
            }
        }
        println!("{fills} bids, {covered} debts covered, {sold_out} lots sold out");
        assert!(covered > 100 && sold_out > 100, "both endings are reached");
    }

    #[test]
    fn the_largest_amounts_do_not_overflow() {
        let lot = Lot {
            collateral: u128::MAX,
            debt: u128::MAX,
        };
        let fill = fill_bid(lot, offer(u128::MAX, u128::MAX), u128::MAX, ONE - 1)
            .expect("the extremes settle");
        assert_eq!(fill.collateral, u128::MAX);
        assert_eq!(fill.paid, 1);
    }
}
