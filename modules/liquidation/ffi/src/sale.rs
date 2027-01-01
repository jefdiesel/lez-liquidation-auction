//! The three kinds of auction as a bid sees them: what it pays with, what it buys, and what it
//! settles at.

use lee_core::account::AccountId;
use liquidation_core::{
    auction::{fill_bid, BidRefusal, Fill, Lot, Offer, ONE},
    Auction, DebtAuction, LiquidationState, PriceSchedule, SurplusAuction,
};
use serde_json::{json, Value};

use crate::{
    deployment::{Deployment, Refusal},
    ids::with_ids,
    overview::{auction_json, discount_now, scaled},
};

pub(crate) enum Sale {
    /// Seized collateral for stablecoins.
    Collateral(Auction),
    /// Surplus stablecoins for protocol tokens, which are burned.
    Surplus(SurplusAuction),
    /// New protocol tokens for stablecoins, which are burned.
    Debt(DebtAuction),
}

impl Sale {
    /// Of an account's state for the liquidation program.
    pub fn decode(state: &[u8]) -> Option<Self> {
        match borsh::from_slice(state) {
            Ok(LiquidationState::Auction(auction)) => Some(Self::Collateral(auction)),
            Ok(LiquidationState::SurplusAuction(auction)) => Some(Self::Surplus(auction)),
            Ok(LiquidationState::DebtAuction(auction)) => Some(Self::Debt(auction)),
            Ok(
                LiquidationState::House(_)
                | LiquidationState::Opening(_)
                | LiquidationState::Ledger(_),
            )
            | Err(_) => None,
        }
    }

    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Collateral(_) => "collateral",
            Self::Surplus(_) => "surplus",
            Self::Debt(_) => "debt",
        }
    }

    /// The token a bid pays with.
    pub const fn takes(&self, deployment: &Deployment) -> AccountId {
        match self {
            Self::Collateral(_) | Self::Debt(_) => deployment.house.stablecoin_definition_id,
            Self::Surplus(auction) => auction.protocol_token_definition_id,
        }
    }

    /// The token a bid buys.
    pub const fn sells(&self, deployment: &Deployment) -> AccountId {
        match self {
            Self::Collateral(_) => deployment.house.collateral_definition_id,
            Self::Surplus(_) => deployment.house.stablecoin_definition_id,
            Self::Debt(auction) => auction.protocol_token_definition_id,
        }
    }

    /// What is left: `collateral` of what is sold, and `debt` of what can still be paid. A system
    /// auction has a limit on one side only, and the largest number there is on the other.
    pub fn lot(&self) -> Lot {
        match self {
            Self::Collateral(auction) => auction.lot(),
            Self::Surplus(auction) => Lot {
                collateral: auction.remaining(),
                debt: u128::MAX,
            },
            Self::Debt(auction) => Lot {
                collateral: u128::MAX,
                debt: auction.remaining(),
            },
        }
    }

    /// [`Self::lot`] after a bid that settled at `fill`.
    pub fn lot_after(&self, fill: Fill) -> Lot {
        let lot = self.lot();
        let less = |left: u128, taken| {
            if left == u128::MAX {
                left
            } else {
                left.saturating_sub(taken)
            }
        };
        Lot {
            collateral: less(lot.collateral, fill.collateral),
            debt: less(lot.debt, fill.paid),
        }
    }

    /// What `offer` comes to at `now` against `lot`, which is this auction's or what somebody
    /// else's bid leaves of it.
    pub fn fill(&self, lot: Lot, offer: Offer, now: u64) -> Result<Fill, BidRefusal> {
        match self {
            Self::Collateral(auction) => fill_bid(
                lot,
                offer,
                auction.starting_price,
                discount_now(auction, now),
            ),
            Self::Surplus(auction) => {
                let price = price_now(&auction.price, auction.opened_at, now);
                fill_surplus_bid(lot.collateral, offer, price)
            }
            Self::Debt(auction) => fill_bid(
                lot,
                offer,
                price_now(&auction.price, auction.opened_at, now),
                0,
            ),
        }
    }

    /// The program's own words.
    pub const fn refusal(&self, refusal: BidRefusal) -> Refusal {
        match (refusal, self) {
            (BidRefusal::AuctionOver, _) => Refusal("auction_over", "this auction is over"),
            (BidRefusal::NothingOffered, _) => Refusal("nothing_offered", "the bid offers nothing"),
            (BidRefusal::BuysNothing, Self::Collateral(_)) => Refusal(
                "buys_nothing",
                "the bid is worth less than one unit of collateral",
            ),
            (BidRefusal::BuysNothing, Self::Surplus(_)) => Refusal(
                "buys_nothing",
                "the bid is worth less than one unit of stablecoin",
            ),
            (BidRefusal::BuysNothing, Self::Debt(_)) => Refusal(
                "buys_nothing",
                "the bid is worth less than one protocol token unit",
            ),
            (BidRefusal::BelowMinimum, Self::Collateral(_)) => Refusal(
                "below_minimum",
                "the bid would get less collateral than its minimum",
            ),
            (BidRefusal::BelowMinimum, Self::Surplus(_)) => Refusal(
                "below_minimum",
                "the bid would get less stablecoin than its minimum",
            ),
            (BidRefusal::BelowMinimum, Self::Debt(_)) => Refusal(
                "below_minimum",
                "the bid would get fewer protocol tokens than its minimum",
            ),
        }
    }

    pub fn json(&self, id: AccountId, now: u64) -> Value {
        match self {
            Self::Collateral(auction) => auction_json(id, auction, now),
            Self::Surplus(auction) => {
                let status = match (auction.remaining(), auction.returned) {
                    (0, 0) => "sold",
                    (0, _) => "closed",
                    _ => "open",
                };
                let mut shown = self.system_json(id, &auction.price, auction.opened_at, now);
                shown["status"] = json!(status);
                shown["number"] = json!(auction.id.to_string());
                shown["lot"] = json!(auction.lot.to_string());
                shown["left"] = json!(auction.remaining().to_string());
                shown["sold"] = json!(auction.sold.to_string());
                shown["protocolTokensBurned"] = json!(auction.raised.to_string());
                shown["returned"] = json!(auction.returned.to_string());
                shown
            }
            Self::Debt(auction) => {
                let status = match (auction.remaining(), auction.debt_returned) {
                    (0, 0) => "covered",
                    (0, _) => "closed",
                    _ => "open",
                };
                let mut shown = self.system_json(id, &auction.price, auction.opened_at, now);
                shown["status"] = json!(status);
                shown["number"] = json!(auction.id.to_string());
                shown["debtToCover"] = json!(auction.debt_to_cover.to_string());
                shown["left"] = json!(auction.remaining().to_string());
                shown["debtCovered"] = json!(auction.debt_covered.to_string());
                shown["protocolTokensMinted"] = json!(auction.minted.to_string());
                shown["returned"] = json!(auction.debt_returned.to_string());
                shown
            }
        }
    }

    /// What the two system auctions have in common. Every price is protocol tokens per stablecoin.
    fn system_json(
        &self,
        id: AccountId,
        schedule: &PriceSchedule,
        opened_at: u64,
        now: u64,
    ) -> Value {
        let lot = self.lot();
        let everything = Offer {
            pay: lot.debt,
            minimum_collateral: 0,
        };
        let price = price_now(schedule, opened_at, now);
        let next = next_price(schedule, opened_at, now);
        let age = now.saturating_sub(opened_at);
        with_ids(
            json!({
                "kind": self.kind(),
                "openedAt": opened_at.to_string(),
                "price": price.to_string(),
                "nextPrice": next.map(|(price, _)| price.to_string()),
                "nextPriceAt": next.map(|(_, at)| at.to_string()),
                "schedule": schedule_json(schedule),
                "closable": lot.is_open() && schedule.is_exhausted(age),
                "closableFrom": closable_from(schedule, opened_at).map(|time| time.to_string()),
                "costOfRest": self.fill(lot, everything, now).ok().map(|fill| json!({
                    "pay": fill.paid.to_string(),
                    "collateral": fill.collateral.to_string(),
                })),
            }),
            [("auctionId", id)],
        )
    }
}

pub(crate) fn schedule_json(schedule: &PriceSchedule) -> Value {
    json!({
        "initialPrice": schedule.initial_price.to_string(),
        "stepRatio": schedule.step_ratio.to_string(),
        "stepMilliseconds": schedule.step_milliseconds.to_string(),
        "limit": schedule.limit.to_string(),
    })
}

fn price_now(schedule: &PriceSchedule, opened_at: u64, now: u64) -> u128 {
    schedule.price_at(now.saturating_sub(opened_at))
}

/// The next step's price and when it comes; `None` at the limit, where no other comes.
fn next_price(schedule: &PriceSchedule, opened_at: u64, now: u64) -> Option<(u128, u64)> {
    if price_now(schedule, opened_at, now) == schedule.limit {
        return None;
    }
    let steps = now
        .saturating_sub(opened_at)
        .checked_div(schedule.step_milliseconds)?
        .checked_add(1)?;
    let age = steps.checked_mul(schedule.step_milliseconds)?;
    Some((schedule.price_at(age), opened_at.checked_add(age)?))
}

/// The moment from which on anybody may close the auction: a whole step after the first one at the
/// limit. `None` if that is past the end of time.
fn closable_from(schedule: &PriceSchedule, opened_at: u64) -> Option<u64> {
    let step = schedule.step_milliseconds;
    let at_limit = |steps: u64| schedule.price_at(steps.saturating_mul(step)) == schedule.limit;
    let (mut before, mut reached) = (0_u64, u64::MAX.checked_div(step)?);
    if !at_limit(reached) {
        return None;
    }
    // The first price is never the limit.
    while reached.saturating_sub(before) > 1 {
        let middle = before.saturating_add(reached.saturating_sub(before) / 2);
        if at_limit(middle) {
            reached = middle;
        } else {
            before = middle;
        }
    }
    opened_at.checked_add(reached.checked_add(1)?.checked_mul(step)?)
}

/// Stablecoins for protocol tokens, at `price` protocol tokens for one.
///
/// `bought = floor(pay × ONE / price)`; where that is more than is left, all that is left for
/// `ceil(left × price / ONE)`. Both roundings go against the bidder.
fn fill_surplus_bid(left: u128, offer: Offer, price: u128) -> Result<Fill, BidRefusal> {
    if left == 0 {
        return Err(BidRefusal::AuctionOver);
    }
    if offer.pay == 0 {
        return Err(BidRefusal::NothingOffered);
    }
    let fill = match u128::try_from(scaled(offer.pay, ONE, price)) {
        Ok(collateral) if collateral <= left => Fill {
            paid: offer.pay,
            collateral,
        },
        _ => Fill {
            paid: scaled_up(left, price, ONE),
            collateral: left,
        },
    };
    if fill.collateral == 0 {
        return Err(BidRefusal::BuysNothing);
    }
    if scaled(offer.minimum_collateral, fill.paid, offer.pay)
        > alloy_primitives::U256::from(fill.collateral)
    {
        return Err(BidRefusal::BelowMinimum);
    }
    Ok(fill)
}

/// `a × b / c`, rounded up, and the largest amount there is above 128 bits.
fn scaled_up(a: u128, b: u128, c: u128) -> u128 {
    alloy_primitives::U256::from(a)
        .saturating_mul(alloy_primitives::U256::from(b))
        .div_ceil(alloy_primitives::U256::from(c.max(1)))
        .try_into()
        .unwrap_or(u128::MAX)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const FALLING: PriceSchedule = PriceSchedule {
        initial_price: 8 * ONE,
        step_ratio: ONE / 2,
        step_milliseconds: 1_000,
        limit: ONE,
    };
    pub const RISING: PriceSchedule = PriceSchedule {
        initial_price: ONE,
        step_ratio: 2 * ONE,
        step_milliseconds: 1_000,
        limit: 8 * ONE,
    };
    const ID: AccountId = AccountId::new([9; 32]);

    pub fn surplus() -> SurplusAuction {
        SurplusAuction {
            id: 4,
            token_program_id: AccountId::new([3; 32]),
            protocol_token_definition_id: AccountId::new([7; 32]),
            surplus_holding_id: AccountId::new([5; 32]),
            price: FALLING,
            opened_at: 10_000,
            lot: 100,
            sold: 0,
            raised: 0,
            returned: 0,
            pending: None,
        }
    }

    pub fn debt() -> DebtAuction {
        DebtAuction {
            id: 2,
            token_program_id: AccountId::new([3; 32]),
            protocol_token_definition_id: AccountId::new([7; 32]),
            price: RISING,
            opened_at: 10_000,
            debt_to_cover: 100,
            debt_covered: 0,
            minted: 0,
            debt_returned: 0,
            pending: None,
        }
    }

    fn offer(pay: u128, minimum_collateral: u128) -> Offer {
        Offer {
            pay,
            minimum_collateral,
        }
    }

    #[test]
    fn the_price_its_next_step_and_the_end_are_told() {
        let sale = Sale::Surplus(surplus());
        for (now, price, next, next_at) in [
            (10_000, 8, Some(4), Some(11_000)),
            (12_999, 2, Some(1), Some(13_000)),
            (13_000, 1, None, None),
            // Before it opened, as a lagging clock would say.
            (1, 8, Some(4), Some(11_000)),
        ] {
            let shown = sale.json(ID, now);
            let price_of = |price: u128| json!((price * ONE).to_string());
            assert_eq!(shown["price"], price_of(price), "{now}");
            assert_eq!(shown["nextPrice"], next.map_or(Value::Null, price_of));
            assert_eq!(
                shown["nextPriceAt"],
                next_at.map_or(Value::Null, |at: u64| json!(at.to_string()))
            );
            assert_eq!(shown["closableFrom"], "14000");
            assert_eq!(shown["closable"], false);
        }
        assert_eq!(sale.json(ID, 13_999)["closable"], false);
        assert_eq!(sale.json(ID, 14_000)["closable"], true);
        assert_eq!(Sale::Debt(debt()).json(ID, 14_000)["closable"], true);
    }

    #[test]
    fn the_time_to_close_is_the_programs_for_any_schedule() {
        for schedule in [
            FALLING,
            RISING,
            PriceSchedule {
                initial_price: 1_000_000 * ONE,
                step_ratio: ONE / 100 * 95,
                step_milliseconds: 3_600_000,
                limit: ONE / 1_000,
            },
            PriceSchedule {
                initial_price: 1,
                step_ratio: ONE / 100 * 150,
                step_milliseconds: 7,
                limit: 2,
            },
        ] {
            match closable_from(&schedule, 0) {
                Some(at) => {
                    assert!(schedule.is_exhausted(at));
                    assert!(!schedule.is_exhausted(at - 1));
                }
                // Too small a price to move at all: rounding holds it where it is.
                None => assert!(!schedule.is_exhausted(u64::MAX)),
            }
        }
    }

    #[test]
    fn how_an_auction_ended_is_told() {
        let status = |sale: Sale| sale.json(ID, 20_000)["status"].clone();
        let mut lot = surplus();
        lot.sold = 30;
        assert_eq!(status(Sale::Surplus(lot.clone())), "open");
        lot.returned = 70;
        assert_eq!(status(Sale::Surplus(lot)), "closed");
        let mut lot = surplus();
        lot.sold = 100;
        assert_eq!(status(Sale::Surplus(lot.clone())), "sold");
        assert_eq!(Sale::Surplus(lot).json(ID, 1)["closable"], false);
        let mut lot = debt();
        lot.debt_covered = 100;
        assert_eq!(status(Sale::Debt(lot.clone())), "covered");
        lot.debt_covered = 99;
        lot.debt_returned = 1;
        assert_eq!(status(Sale::Debt(lot)), "closed");
    }

    #[test]
    fn a_debt_bid_mints_at_the_rate_and_never_pays_more_than_is_left() {
        let sale = Sale::Debt(debt());
        let fill = |pay, minimum, now| sale.fill(sale.lot(), offer(pay, minimum), now);
        let paid = |paid, collateral| Ok(Fill { paid, collateral });
        assert_eq!(fill(30, 30, 10_000), paid(30, 30));
        assert_eq!(fill(30, 31, 10_000), Err(BidRefusal::BelowMinimum));
        assert_eq!(fill(30, 31, 11_000), paid(30, 60));
        assert_eq!(fill(500, 2_000, 12_000), paid(100, 400));
        let mut small = debt();
        small.price.initial_price = ONE / 10;
        let sale = Sale::Debt(small);
        let lot = sale.lot();
        assert_eq!(
            sale.fill(lot, offer(9, 0), 10_000),
            Err(BidRefusal::BuysNothing)
        );
    }

    #[test]
    fn a_surplus_bid_rounds_against_the_bidder() {
        let price = ONE / 10 * 25;
        for (left, pay, result) in [
            (100, 25, Ok((25, 10))),
            (100, 24, Ok((24, 9))),
            (100, 2, Err(BidRefusal::BuysNothing)),
            (100, 250, Ok((250, 100))),
            // Not cut short: what rounding loses is under one stablecoin.
            (100, 251, Ok((251, 100))),
            (100, 253, Ok((250, 100))),
            (100, u128::MAX, Ok((250, 100))),
            // The last unit costs 2.5, so 3.
            (1, 3, Ok((3, 1))),
            (1, 9, Ok((3, 1))),
            (0, 9, Err(BidRefusal::AuctionOver)),
            (1, 0, Err(BidRefusal::NothingOffered)),
        ] {
            assert_eq!(
                fill_surplus_bid(left, offer(pay, 0), price),
                result.map(|(paid, collateral)| Fill { paid, collateral }),
                "{pay} for {left}"
            );
        }
        assert!(fill_surplus_bid(100, offer(25, 10), price).is_ok());
        assert_eq!(
            fill_surplus_bid(100, offer(25, 11), price),
            Err(BidRefusal::BelowMinimum)
        );
    }

    #[test]
    fn the_rest_after_somebody_elses_bid_is_what_is_sold_or_raised() {
        let sale = Sale::Surplus(surplus());
        let rival = sale
            .fill(sale.lot(), offer(80, 0), 10_000)
            .expect("it buys");
        assert_eq!(rival.collateral, 10);
        assert_eq!(sale.lot_after(rival).collateral, 90);
        let sale = Sale::Debt(debt());
        let rival = sale
            .fill(sale.lot(), offer(80, 0), 10_000)
            .expect("it buys");
        assert_eq!(sale.lot_after(rival).debt, 20);
        assert_eq!(sale.lot_after(rival).collateral, u128::MAX);
    }
}
