//! Every listed position and auction at one block.

use std::cmp::Reverse;

use alloy_primitives::U512;
use lee_core::account::{AccountId, Actor};
use liquidation_core::{
    auction::{fill_bid, liquidator_reward, Offer},
    Auction, LiquidationState,
};
use serde::Deserialize;
use serde_json::{json, Value};
use stablecoin_core::{
    collateralization::collateralization_values,
    math::{mul_div, mul_div_ceil},
    Position, StablecoinState, FIXED_POINT_ONE,
};

use crate::{
    chain::{Chain, Rpc},
    deployment::{read_house, Deployment, Snapshot},
    ids::{parse_id, with_ids},
    scan::{Cursor, Seen},
    LiquidationError, LiquidationResult,
};

/// `health` of a position exactly at the liquidation ratio.
const HEALTH_ONE: u64 = 1_000_000_000;

/// A position as the engine would judge it now.
pub(crate) struct Loan {
    pub owner: AccountId,
    pub position: Position,
    /// Rounded up, as a liquidation counts it.
    pub debt: u128,
    /// The collateral over what the liquidation ratio asks for, in billionths; `None` when nothing
    /// is asked for.
    pub health: Option<U512>,
    pub liquidatable: bool,
}

impl Loan {
    pub fn new(deployment: &Deployment, owner: AccountId, position: Position) -> Self {
        let accumulator = deployment.accumulator();
        let values = deployment.liquidation_ratio().map(|ratio| {
            collateralization_values(
                position.collateral_amount,
                position.normalized_debt_amount,
                U512::from(accumulator),
                deployment.redemption_price(),
                ratio,
            )
        });
        Self {
            owner,
            debt: mul_div_ceil(
                position.normalized_debt_amount,
                accumulator,
                FIXED_POINT_ONE,
            ),
            health: values.as_ref().and_then(|values| {
                values
                    .collateral_value
                    .checked_mul(U512::from(HEALTH_ONE))?
                    .checked_div(values.required_collateral_value)
            }),
            liquidatable: values.is_some_and(|values| !values.is_collateralized()),
            position,
        }
    }

    /// Whether a later block, as far as previews look, can only find it under the line as well: the
    /// debt never shrinks by itself, so only a falling redemption price could lift it.
    pub fn stays_liquidatable(&self, deployment: &Deployment) -> bool {
        self.liquidatable
            && deployment.liquidation_ratio().is_some_and(|ratio| {
                !collateralization_values(
                    self.position.collateral_amount,
                    self.position.normalized_debt_amount,
                    U512::from(deployment.accumulator()),
                    deployment.lowest_redemption_price(),
                    ratio,
                )
                .is_collateralized()
            })
    }

    /// The most debt a later block can find, as far as previews look. One unit is for the
    /// rounding of an accrual in between.
    pub fn highest_debt(&self, deployment: &Deployment) -> u128 {
        mul_div_ceil(
            self.position.normalized_debt_amount,
            deployment.highest_accumulator(),
            FIXED_POINT_ONE,
        )
        .saturating_add(1)
    }

    /// Of an account's state for the stablecoin program.
    pub fn decode(deployment: &Deployment, owner: AccountId, state: &[u8]) -> Option<Self> {
        match borsh::from_slice(state) {
            Ok(StablecoinState::Position(position)) => Some(Self::new(deployment, owner, position)),
            Ok(StablecoinState::Engine(_) | StablecoinState::LiquidatableEngine(_)) | Err(_) => {
                None
            }
        }
    }

    fn json(&self, deployment: &Deployment) -> Value {
        let ratio = deployment
            .liquidation_ratio()
            .zip(self.health)
            .and_then(|(ratio, health)| {
                health
                    .checked_mul(U512::from(ratio))?
                    .checked_div(U512::from(HEALTH_ONE))
            });
        with_ids(
            json!({
                "collateral": self.position.collateral_amount.to_string(),
                "debt": self.debt.to_string(),
                "health": self.health.map(|health| health.to_string()),
                "collateralizationRatio": ratio.map(|ratio| ratio.to_string()),
                "liquidatable": self.liquidatable,
                "estimatedReward": liquidator_reward(
                    self.position.collateral_amount,
                    deployment.house.reward_ratio,
                )
                .to_string(),
            }),
            [("positionId", self.owner)],
        )
    }
}

/// How long after opening the discount reaches its maximum.
fn milliseconds_to_maximum(auction: &Auction) -> u64 {
    let schedule = &auction.discount;
    schedule
        .maximum_discount
        .saturating_sub(schedule.initial_discount)
        .div_ceil(schedule.discount_per_millisecond.max(1))
        .try_into()
        .unwrap_or(u64::MAX)
}

pub(crate) fn auction_status(auction: &Auction) -> &'static str {
    if auction.lot().is_open() {
        "open"
    } else if auction.remaining_collateral() > 0 {
        "claimable"
    } else {
        "finished"
    }
}

pub(crate) fn discount_now(auction: &Auction, now: u64) -> u128 {
    auction
        .discount
        .discount_at(now.saturating_sub(auction.opened_at))
}

pub(crate) fn auction_json(id: AccountId, auction: &Auction, now: u64) -> Value {
    let age = now.saturating_sub(auction.opened_at);
    let discount = discount_now(auction, now);
    let kept = FIXED_POINT_ONE.saturating_sub(discount);
    // What clearing the debt, or buying all that is left, costs and gives now.
    let everything = fill_bid(
        auction.lot(),
        Offer {
            pay: auction.remaining_debt(),
            minimum_collateral: 0,
        },
        auction.starting_price,
        discount,
    )
    .ok();
    with_ids(
        json!({
            "status": auction_status(auction),
            "nonce": auction.nonce.to_string(),
            "openedAt": auction.opened_at.to_string(),
            "collateralSeized": auction.collateral_seized.to_string(),
            "reward": auction.reward.to_string(),
            "collateralSold": auction.collateral_sold.to_string(),
            "collateralClaimed": auction.collateral_claimed.to_string(),
            "collateralLeft": auction.remaining_collateral().to_string(),
            "debtToCover": auction.debt_to_cover.to_string(),
            "debtCovered": auction.debt_covered.to_string(),
            "debtLeft": auction.remaining_debt().to_string(),
            "shortfall": auction.shortfall.to_string(),
            "discount": discount.to_string(),
            "discountPerMillisecond": auction.discount.discount_per_millisecond.to_string(),
            "maximumDiscount": auction.discount.maximum_discount.to_string(),
            "millisecondsToMaximumDiscount":
                milliseconds_to_maximum(auction).saturating_sub(age).to_string(),
            // For display. A bid's own amounts come from its preview.
            "openingPrice": mul_div(
                FIXED_POINT_ONE,
                FIXED_POINT_ONE,
                auction.starting_price.max(1),
            )
            .to_string(),
            "price": mul_div(kept, FIXED_POINT_ONE, auction.starting_price.max(1)).to_string(),
            "costOfRest": everything.map(|fill| json!({
                "pay": fill.paid.to_string(),
                "collateral": fill.collateral.to_string(),
            })),
        }),
        [("auctionId", id), ("positionId", auction.position)],
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OverviewRequest {
    pub sequencer: String,
    /// From `sync`.
    pub cursor: Value,
}

pub fn overview(request: OverviewRequest) -> LiquidationResult {
    let cursor =
        serde_json::from_value(request.cursor).map_err(|_| LiquidationError("not_scanned_yet"))?;
    read_overview(&Rpc::new(&request.sequencer)?, cursor)
}

fn ids(seen: &Seen) -> LiquidationResult<Vec<AccountId>> {
    seen.keys()
        // The scan also stores what only looks like an account.
        .filter(|id| id.bytes().any(|byte| byte != b'0'))
        .map(|id| parse_id(id))
        .collect()
}

/// The overview of any chain; [`overview`] is this one on the sequencer's endpoint.
pub fn read_overview(chain: &dyn Chain, mut cursor: Cursor) -> LiquidationResult {
    let program = parse_id(&cursor.liquidation_program)?;
    let house = read_house(chain, program)?;
    let (owners, lots) = (ids(&cursor.positions)?, ids(&cursor.auctions)?);
    let mut listed_accounts: Vec<AccountId> = owners.iter().chain(&lots).copied().collect();
    listed_accounts.sort_unstable();
    listed_accounts.dedup();
    let snapshot = Snapshot::read_with(chain, &Deployment::accounts(&house), &listed_accounts)?;
    let unread = listed_accounts
        .iter()
        .filter(|id| !snapshot.has(**id))
        .count();
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    let host = deployment.house.host_program_id;

    let mut loans: Vec<Loan> = owners
        .iter()
        .filter_map(|owner| {
            Loan::decode(
                &deployment,
                *owner,
                snapshot.state(Actor::new(*owner, host)),
            )
        })
        .collect();
    let listed = loans.iter().fold(0_u128, |sum, loan| {
        sum.saturating_add(loan.position.normalized_debt_amount)
    });
    let positions = loans.len();
    loans.retain(|loan| loan.position.normalized_debt_amount > 0);
    let with_debt = loans.len();
    loans.sort_by_key(|loan| {
        (
            loan.health.unwrap_or(U512::MAX),
            Reverse(loan.debt),
            loan.owner,
        )
    });

    let mut auctions: Vec<(AccountId, Auction)> = lots
        .iter()
        .filter_map(
            |id| match borsh::from_slice(snapshot.state(deployment.own(*id))) {
                Ok(LiquidationState::Auction(auction)) => Some((*id, auction)),
                _ => None,
            },
        )
        .collect();
    auctions
        .sort_by_key(|(id, auction)| (!auction.lot().is_open(), Reverse(auction.opened_at), *id));

    // An account with no state now is read again only after a later block declares it: that is the
    // only way it can get one.
    let forget = |seen: &mut Seen, program: AccountId| {
        seen.retain(|id, last| {
            *last > snapshot.block
                || parse_id(id).is_ok_and(|id| {
                    !snapshot.has(id) || !snapshot.state(Actor::new(id, program)).is_empty()
                })
        });
    };
    forget(&mut cursor.positions, host);
    forget(&mut cursor.auctions, program);

    let total = deployment.engine.fee.total_normalized_debt;
    let unlisted = total.saturating_sub(listed);
    let accumulator = deployment.accumulator();
    let up_to_date = cursor.next_block > snapshot.block;
    let coverage = if !up_to_date {
        "scanning"
    } else if unread > 0 {
        "accounts_unread"
    } else if listed == total {
        "complete"
    } else {
        "debt_unlisted"
    };
    Ok(json!({
        "block": snapshot.block,
        "chainTime": deployment.now.to_string(),
        "scannedTo": cursor.scanned_to(),
        "coverage": coverage,
        "unread": unread,
        "totalDebt": mul_div_ceil(total, accumulator, FIXED_POINT_ONE).to_string(),
        "unlistedDebt": mul_div_ceil(unlisted, accumulator, FIXED_POINT_ONE).to_string(),
        "positionsWithoutDebt": positions.saturating_sub(with_debt),
        "deployment": deployment.json(),
        "loans": loans.iter().map(|loan| loan.json(&deployment)).collect::<Vec<_>>(),
        "auctions": auctions
            .iter()
            .map(|(id, auction)| auction_json(*id, auction, deployment.now))
            .collect::<Vec<_>>(),
        "cursor": cursor,
    }))
}

#[cfg(test)]
mod tests {
    use liquidation_core::auction::DiscountSchedule;

    use super::*;

    fn auction(discount: DiscountSchedule) -> Auction {
        Auction {
            position: AccountId::new([1; 32]),
            nonce: 0,
            host_program_id: AccountId::new([2; 32]),
            token_program_id: AccountId::new([3; 32]),
            discount,
            starting_price: FIXED_POINT_ONE / 4 * 5,
            opened_at: 1_000,
            collateral_seized: 1_500,
            reward: 75,
            collateral_sold: 0,
            collateral_claimed: 0,
            debt_to_cover: 1_000,
            debt_covered: 0,
            shortfall: 0,
            pending: None,
        }
    }

    #[test]
    fn the_maximum_discount_is_reached_at_the_time_given_and_not_a_moment_before() {
        for per_millisecond in [FIXED_POINT_ONE / 20_000_000, 7, FIXED_POINT_ONE / 3] {
            let auction = auction(DiscountSchedule {
                initial_discount: FIXED_POINT_ONE / 50,
                discount_per_millisecond: per_millisecond,
                maximum_discount: FIXED_POINT_ONE / 10,
            });
            let time = milliseconds_to_maximum(&auction);
            if time == u64::MAX {
                continue;
            }
            let at = |age| auction.discount.discount_at(age);
            assert_eq!(at(time), auction.discount.maximum_discount);
            assert!(at(time - 1) < auction.discount.maximum_discount);
        }
    }

    #[test]
    fn an_auction_is_shown_at_the_chains_time() {
        let auction = auction(DiscountSchedule {
            initial_discount: FIXED_POINT_ONE / 50,
            discount_per_millisecond: FIXED_POINT_ONE / 1_000_000,
            maximum_discount: FIXED_POINT_ONE / 10,
        });
        // 30 seconds: 5 % off a market price of 0.8.
        let shown = auction_json(AccountId::new([9; 32]), &auction, 31_000);
        assert_eq!(shown["status"], "open");
        assert_eq!(shown["discount"], (FIXED_POINT_ONE / 20).to_string());
        assert_eq!(shown["openingPrice"], (FIXED_POINT_ONE / 5 * 4).to_string());
        assert_eq!(shown["price"], (FIXED_POINT_ONE / 100 * 76).to_string());
        assert_eq!(shown["millisecondsToMaximumDiscount"], "50000");
        assert_eq!(shown["collateralLeft"], "1425");
        // 1000 / 0.76, rounded down.
        assert_eq!(
            shown["costOfRest"],
            json!({"pay": "1000", "collateral": "1315"})
        );
        // Before it opened, as a lagging clock would say.
        let early = auction_json(AccountId::new([9; 32]), &auction, 0);
        assert_eq!(early["discount"], (FIXED_POINT_ONE / 50).to_string());
    }
}
