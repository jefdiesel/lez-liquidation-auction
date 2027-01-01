//! Every listed position and auction at one block.

use std::{
    cmp::Reverse,
    collections::BTreeSet,
    panic::{catch_unwind, AssertUnwindSafe},
    time::{Duration, Instant},
};

use alloy_primitives::{U256, U512};
use lee_core::account::{AccountId, Actor};
use liquidation_core::{
    auction::{fill_bid, liquidator_reward, Offer},
    Auction, LiquidationState,
};
use serde::Deserialize;
use serde_json::{json, Value};
use stablecoin_core::{
    collateralization::collateralization_values, Position, StablecoinState, FIXED_POINT_ONE,
};

use crate::{
    chain::{Chain, Rpc},
    deployment::{read_house_and_ledger, Deployment, Snapshot},
    found::{check, Kind, Read},
    ids::{parse_id, with_ids},
    scan::{Cursor, Seen},
    system, LiquidationError, LiquidationResult,
};

/// `health` of a position exactly at the liquidation ratio.
const HEALTH_ONE: u64 = 1_000_000_000;
/// The longest an overview reads accounts.
const MAXIMUM_SECONDS: u64 = 15;
/// The most loans, and the most open auctions, that one overview lists.
const MAXIMUM_ROWS: usize = 200;

/// `a × b / c`, rounded down, in 256 bits: a price can be more than fits in 128. `c` is taken as
/// one if it is zero.
pub(crate) fn scaled(a: u128, b: u128, c: u128) -> U256 {
    U256::from(a)
        .saturating_mul(U256::from(b))
        .checked_div(U256::from(c.max(1)))
        .unwrap_or_default()
}

/// The stablecoins a normalized debt stands for, rounded up as the engine does. Past 128 bits,
/// where the engine refuses, it is the largest amount there is.
fn nominal(normalized: u128, accumulator: u128) -> u128 {
    U256::from(normalized)
        .saturating_mul(U256::from(accumulator))
        .div_ceil(U256::from(FIXED_POINT_ONE))
        .try_into()
        .unwrap_or(u128::MAX)
}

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
            debt: nominal(position.normalized_debt_amount, accumulator),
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
        nominal(
            self.position.normalized_debt_amount,
            deployment.highest_accumulator(),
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
            "kind": "collateral",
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
            "openingPrice":
                scaled(FIXED_POINT_ONE, FIXED_POINT_ONE, auction.starting_price).to_string(),
            "price": scaled(kept, FIXED_POINT_ONE, auction.starting_price).to_string(),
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
    /// Whose loans and auctions are listed however many there are.
    #[serde(default)]
    pub own: Vec<String>,
}

pub fn overview(request: OverviewRequest) -> LiquidationResult {
    let cursor =
        serde_json::from_value(request.cursor).map_err(|_| LiquidationError("not_scanned_yet"))?;
    let own = request
        .own
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<BTreeSet<_>, _>>()?;
    read_overview(&Rpc::new(&request.sequencer)?, cursor, &own)
}

/// One row of a list. A state the programs' own functions choke on costs that row and no other.
pub(crate) fn row<T>(make: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(make)).ok()
}

/// The first `count` of `ranked` and of `sized` in turn, so that neither many tiny rows nor a few
/// huge ones take every place.
fn choose(ranked: &[AccountId], sized: &[AccountId], count: usize) -> BTreeSet<AccountId> {
    let mut chosen = BTreeSet::new();
    for id in ranked.iter().zip(sized).flat_map(|(a, b)| [a, b]) {
        if chosen.len() == count {
            break;
        }
        chosen.insert(*id);
    }
    chosen
}

/// The overview of any chain; [`overview`] is this one on the sequencer's endpoint.
/// Loans of `own` and auctions of their collateral are always on the list.
pub fn read_overview(
    chain: &dyn Chain,
    mut cursor: Cursor,
    own: &BTreeSet<AccountId>,
) -> LiquidationResult {
    let program = parse_id(&cursor.liquidation_program)?;
    let (house, ledger) = read_house_and_ledger(chain, program)?;
    let started = Instant::now();
    // One round, for what the blocks named since the last call. Many more than that wait for
    // `sync`, and the list doesn't wait for them.
    if cursor.waiting() > 0 || cursor.unreadable() > 0 {
        check(chain, &mut cursor, || false)?;
    }
    let budget = Duration::from_secs(MAXIMUM_SECONDS);
    let rows = cursor.rows();
    let mut known = Deployment::accounts(program, &house).to_vec();
    known.extend(system::accounts(program, ledger.as_ref()));
    let snapshot = Snapshot::read_rows(chain, &known, &rows, || started.elapsed() < budget)?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    let host = deployment.house.host_program_id;
    let mut unread = rows
        .iter()
        .filter(|id| !snapshot.has(**id))
        .count()
        .saturating_add(cursor.unreadable());

    let named = |ids: &Seen| -> Vec<(String, AccountId)> {
        ids.keys()
            .filter_map(|name| Some((name.clone(), parse_id(name).ok()?)))
            .collect()
    };
    let (owners, lots) = (named(&cursor.positions), named(&cursor.auctions));
    let mut loans = Vec::new();
    for (_, owner) in &owners {
        match row(|| {
            Loan::decode(
                &deployment,
                *owner,
                snapshot.state(Actor::new(*owner, host)),
            )
        }) {
            Some(loan) => loans.extend(loan),
            None => unread = unread.saturating_add(1),
        }
    }
    loans.retain(|loan: &Loan| loan.position.normalized_debt_amount > 0);
    let listed = loans.iter().fold(0_u128, |sum, loan| {
        sum.saturating_add(loan.position.normalized_debt_amount)
    });
    loans.sort_by_key(|loan| {
        (
            loan.health.unwrap_or(U512::MAX),
            Reverse(loan.debt),
            loan.owner,
        )
    });
    let found = loans.len();
    if found > MAXIMUM_ROWS {
        let ranked: Vec<AccountId> = loans.iter().map(|loan| loan.owner).collect();
        let mut sized: Vec<&Loan> = loans.iter().collect();
        sized.sort_by_key(|loan| Reverse(loan.debt));
        let sized: Vec<AccountId> = sized.into_iter().map(|loan| loan.owner).collect();
        let chosen = choose(&ranked, &sized, MAXIMUM_ROWS);
        loans.retain(|loan| chosen.contains(&loan.owner) || own.contains(&loan.owner));
    }
    let loans_left_out = found.saturating_sub(loans.len());

    let mut auctions: Vec<(AccountId, bool, u64, u128, Value)> = Vec::new();
    let mut own_lots = BTreeSet::new();
    let show = |id: AccountId, auction: &Auction| {
        row(|| {
            (
                id,
                auction.lot().is_open(),
                auction.opened_at,
                auction.remaining_debt(),
                auction_json(id, auction, deployment.now),
            )
        })
    };
    for (_, id) in &lots {
        let Ok(LiquidationState::Auction(auction)) =
            borsh::from_slice(snapshot.state(deployment.own(*id)))
        else {
            // An auction stays for good, so it was read where it isn't known yet.
            unread = unread.saturating_add(usize::from(snapshot.has(*id)));
            continue;
        };
        if own.contains(&auction.position) {
            own_lots.insert(*id);
        }
        match show(*id, &auction) {
            Some(shown) => auctions.push(shown),
            None => unread = unread.saturating_add(1),
        }
    }
    let by_age = |(id, open, opened_at, ..): &(AccountId, bool, u64, u128, Value)| {
        (!open, Reverse(*opened_at), *id)
    };
    auctions.sort_by_key(by_age);
    let found = auctions.len();
    if found > MAXIMUM_ROWS {
        let ranked: Vec<AccountId> = auctions.iter().map(|(id, ..)| *id).collect();
        let mut sized: Vec<(u128, AccountId)> = auctions
            .iter()
            .map(|(id, _, _, debt, _)| (*debt, *id))
            .collect();
        sized.sort_unstable_by_key(|(debt, id)| (Reverse(*debt), *id));
        let sized: Vec<AccountId> = sized.into_iter().map(|(_, id)| id).collect();
        let chosen = choose(&ranked, &sized, MAXIMUM_ROWS);
        auctions.retain(|(id, ..)| chosen.contains(id) || own_lots.contains(id));
    }
    let auctions_left_out = found.saturating_sub(auctions.len());
    auctions.extend(
        cursor
            .finished_auctions()
            .filter_map(|(id, auction)| show(id, &auction)),
    );
    auctions.sort_by_key(by_age);

    // What this read shows to be over is not read again for the next one.
    for (kind, program, ids) in [
        (Kind::Position, host, &owners),
        (Kind::Auction, program, &lots),
    ] {
        for (name, id) in ids {
            let read = Read {
                began: snapshot.block,
                ended: snapshot.ended,
                state: snapshot
                    .has(*id)
                    .then(|| snapshot.state(Actor::new(*id, program))),
            };
            cursor.sort(kind, name, &read);
        }
    }
    cursor.trim();

    let total = deployment.engine.fee.total_normalized_debt;
    let unlisted = total.saturating_sub(listed);
    let accumulator = deployment.accumulator();
    let behind = snapshot.block < cursor.scanned_to();
    let coverage = if cursor.next_block <= snapshot.block {
        "scanning"
    } else if behind {
        "node_behind"
    } else if unread > 0 {
        "accounts_unread"
    } else if cursor.waiting() > 0 {
        "accounts_unchecked"
    } else if !snapshot.is_whole() {
        "several_blocks"
    } else if listed == total {
        "complete"
    } else {
        "debt_unlisted"
    };
    Ok(json!({
        "block": snapshot.block,
        "chainTime": deployment.now.to_string(),
        "scannedTo": cursor.scanned_to(),
        "behind": behind,
        "coverage": coverage,
        "unread": unread,
        "unchecked": cursor.waiting(),
        "doubtful": cursor.unsure(),
        "totalDebt": nominal(total, accumulator).to_string(),
        "unlistedDebt": nominal(unlisted, accumulator).to_string(),
        "loansLeftOut": loans_left_out,
        "auctionsLeftOut": auctions_left_out,
        "deployment": deployment.json(),
        "system": system::json(&deployment, &snapshot),
        "loans": loans.iter().map(|loan| loan.json(&deployment)).collect::<Vec<_>>(),
        "auctions": auctions.into_iter().map(|(.., shown)| shown).collect::<Vec<_>>(),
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

    /// A stablecoin of 18 decimals and a collateral of 6: 10^12 of one for one of the other.
    #[test]
    fn an_auction_at_any_price_the_program_takes_is_shown() {
        for exponent in [38_u32, 27, 16, 15, 14, 12, 1, 0] {
            let mut lot = auction(DiscountSchedule {
                initial_discount: FIXED_POINT_ONE / 50,
                discount_per_millisecond: 1,
                maximum_discount: FIXED_POINT_ONE / 10,
            });
            lot.starting_price = 10_u128.pow(exponent);
            let shown = auction_json(AccountId::new([9; 32]), &lot, 1_000);
            let price = shown["openingPrice"].as_str().expect("a price");
            let exact = if exponent > 54 {
                "0".into()
            } else {
                format!("1{}", "0".repeat(54 - exponent as usize))
            };
            assert_eq!(price, exact, "at 1e{exponent}");
        }
    }

    #[test]
    fn a_row_that_cannot_be_made_costs_nothing_but_itself() {
        let mut lot = auction(DiscountSchedule {
            initial_discount: 1,
            discount_per_millisecond: 1,
            maximum_discount: FIXED_POINT_ONE / 10,
        });
        lot.collateral_sold = lot.collateral_seized + 1;
        assert!(row(|| auction_json(AccountId::new([9; 32]), &lot, 1_000)).is_none());
        assert_eq!(row(|| 1), Some(1));
    }

    #[test]
    fn a_long_list_keeps_the_riskiest_and_the_largest() {
        let id = |n: u8| AccountId::new([n; 32]);
        let ranked: Vec<AccountId> = (1..=100).map(id).collect();
        let sized: Vec<AccountId> = (1..=100).rev().map(id).collect();
        let chosen = choose(&ranked, &sized, 10);
        assert_eq!(chosen.len(), 10);
        assert!((1..=5).chain(96..=100).all(|n| chosen.contains(&id(n))));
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
