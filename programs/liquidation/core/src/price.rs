//! The price of the two system auctions: it starts at a configured extreme, where nobody would buy,
//! and moves by a fixed share every step until somebody does.
//!
//! Every auction starts at the same price. No past sale and no feed moves it, so nobody can. A
//! price that is a thousand times off costs time, not money: at 5 % a step it takes 142 steps.
//!
//! One unit for both: raw protocol tokens per raw stablecoin unit, scaled by [`ONE`]. A surplus
//! auction sells stablecoin, so its price starts high and falls. A debt auction sells protocol
//! tokens, so the number of them it gives for a stablecoin starts low and rises.

use alloy_primitives::U256;
use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

use crate::auction::ONE;

/// How a price starts, moves and ends.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
pub struct PriceSchedule {
    /// What every auction starts at. It should be far on the seller's side of any price the token
    /// may reach in the program's life.
    pub initial_price: u128,
    /// After every step the price is multiplied by this, scaled by [`ONE`].
    pub step_ratio: u128,
    pub step_milliseconds: u64,
    /// The price stops here: a floor when it falls, a cap when it rises. Never zero.
    pub limit: u128,
}

impl PriceSchedule {
    /// Whether the price falls: `step_ratio < ONE` and `limit < initial_price`.
    #[must_use]
    pub const fn is_falling(&self) -> bool {
        self.step_ratio > 0
            && self.step_ratio < ONE
            && self.step_milliseconds > 0
            && self.limit > 0
            && self.limit < self.initial_price
    }

    /// Whether the price rises: `step_ratio > ONE` and `limit > initial_price`.
    #[must_use]
    pub const fn is_rising(&self) -> bool {
        self.step_ratio > ONE
            && self.step_milliseconds > 0
            && self.initial_price > 0
            && self.limit > self.initial_price
    }

    /// The price of an auction that is `age_milliseconds` old:
    /// `initial_price × step_ratio ^ floor(age / step)`, rounded down, and not beyond the limit.
    #[must_use]
    pub fn price_at(&self, age_milliseconds: u64) -> u128 {
        let steps = age_milliseconds
            .checked_div(self.step_milliseconds)
            .expect("a step takes some time");
        let price =
            power(self.step_ratio, steps).and_then(|factor| scaled(self.initial_price, factor));
        self.within_limit(price)
    }

    /// Whether the price has been at its limit for a whole step, so that the auction may be closed.
    #[must_use]
    pub fn is_exhausted(&self, age_milliseconds: u64) -> bool {
        age_milliseconds
            .checked_sub(self.step_milliseconds)
            .is_some_and(|age| self.price_at(age) == self.limit)
    }

    /// What `amount` is worth at the limit; `None` above `u128::MAX`.
    #[must_use]
    pub fn at_limit(&self, amount: u128) -> Option<u128> {
        scaled(amount, self.limit)
    }

    /// `price`, or the limit when it is past it. `None` is a price above every `u128`.
    fn within_limit(&self, price: Option<u128>) -> u128 {
        if self.step_ratio < ONE {
            price.unwrap_or(u128::MAX).max(self.limit)
        } else {
            price.unwrap_or(u128::MAX).min(self.limit)
        }
    }
}

/// `floor(a × b / ONE)`; `None` above `u128::MAX`.
fn scaled(a: u128, b: u128) -> Option<u128> {
    U256::from(a)
        .checked_mul(U256::from(b))
        .and_then(|product| product.checked_div(U256::from(ONE)))
        .and_then(|quotient| quotient.try_into().ok())
}

/// `ratio ^ exponent`, scaled by [`ONE`], every multiplication rounded down; `None` above
/// `u128::MAX`. At most 64 rounds, whatever the exponent.
fn power(ratio: u128, mut exponent: u64) -> Option<u128> {
    let mut result = ONE;
    let mut square = Some(ratio);
    while exponent > 0 {
        if exponent & 1 == 1 {
            result = scaled(result, square?)?;
        }
        exponent >>= 1_u32;
        square = square.and_then(|square| scaled(square, square));
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FALLING: PriceSchedule = PriceSchedule {
        initial_price: 8 * ONE,
        step_ratio: ONE / 2,
        step_milliseconds: 1_000,
        limit: ONE,
    };
    const RISING: PriceSchedule = PriceSchedule {
        initial_price: ONE,
        step_ratio: 2 * ONE,
        step_milliseconds: 1_000,
        limit: 8 * ONE,
    };

    #[test]
    fn a_price_moves_by_a_share_and_stops_at_its_limit() {
        for (age, falling, rising) in [
            (0, 8, 1),
            (999, 8, 1),
            (1_000, 4, 2),
            (2_999, 2, 4),
            (3_000, 1, 8),
            (4_000, 1, 8),
            (u64::MAX, 1, 8),
        ] {
            assert_eq!(FALLING.price_at(age), falling * ONE, "{age}");
            assert_eq!(RISING.price_at(age), rising * ONE, "{age}");
        }
    }

    #[test]
    fn an_auction_may_be_closed_after_a_whole_step_at_the_limit() {
        for schedule in [FALLING, RISING] {
            assert!(!schedule.is_exhausted(0));
            assert!(!schedule.is_exhausted(3_999));
            assert!(schedule.is_exhausted(4_000));
            assert!(schedule.is_exhausted(u64::MAX));
        }
    }

    /// 5 % a step against the same steps in floating point, and never the wrong way.
    #[test]
    fn a_small_step_stays_true_over_many_steps() {
        let falling = PriceSchedule {
            initial_price: 1_000 * ONE,
            step_ratio: ONE / 100 * 95,
            step_milliseconds: 1,
            limit: 1,
        };
        let rising = PriceSchedule {
            initial_price: ONE / 1_000,
            step_ratio: ONE / 100 * 105,
            step_milliseconds: 1,
            limit: 1_000_000 * ONE,
        };
        for (schedule, start, ratio) in [(falling, 1_000.0, 0.95_f64), (rising, 0.001, 1.05)] {
            let mut last = schedule.price_at(0);
            let mut expected: f64 = start;
            for age in 1..=400 {
                expected *= ratio;
                let price = schedule.price_at(age);
                assert!(
                    price == last && price == schedule.limit
                        || (price < last) == (ratio < 1.0) && price != last,
                    "{age}"
                );
                if price != schedule.limit {
                    let wanted = mul_f64(expected);
                    assert!(price.abs_diff(wanted) <= wanted / 1_000_000_000, "{age}");
                }
                last = price;
            }
        }
    }

    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a test's reference value, always positive and in range"
    )]
    fn mul_f64(price: f64) -> u128 {
        (price * 1e27) as u128
    }

    #[test]
    fn a_schedule_goes_one_way() {
        assert!(FALLING.is_falling() && !FALLING.is_rising());
        assert!(RISING.is_rising() && !RISING.is_falling());
        for schedule in [FALLING, RISING] {
            for bad in [
                PriceSchedule {
                    step_ratio: ONE,
                    ..schedule
                },
                PriceSchedule {
                    step_milliseconds: 0,
                    ..schedule
                },
                PriceSchedule {
                    limit: schedule.initial_price,
                    ..schedule
                },
                PriceSchedule {
                    limit: 0,
                    ..schedule
                },
            ] {
                assert!(!bad.is_falling() && !bad.is_rising(), "{bad:?}");
            }
        }
        // Both would reach their limit at once, or never move.
        let to_nothing = PriceSchedule {
            step_ratio: 0,
            ..FALLING
        };
        let from_nothing = PriceSchedule {
            initial_price: 0,
            ..RISING
        };
        assert!(!to_nothing.is_falling() && !from_nothing.is_rising());
    }

    #[test]
    fn an_amount_at_the_limit_is_rounded_down_or_too_large() {
        let schedule = PriceSchedule {
            limit: ONE / 2 * 3,
            ..FALLING
        };
        assert_eq!(schedule.at_limit(0), Some(0));
        assert_eq!(schedule.at_limit(3), Some(4));
        assert_eq!(schedule.at_limit(100), Some(150));
        assert_eq!(schedule.at_limit(u128::MAX), None);
    }
}
