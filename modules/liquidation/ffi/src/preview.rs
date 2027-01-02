//! What a liquidation, a bid or a claim would do if the chain's last block were the one it ran in,
//! and why it would be refused.
//!
//! The refusals are those the programs would give, in their order. The wallet's dry run, which
//! runs the deployed programs themselves, has the last word: the adapter adds it when it knows who
//! pays the fee.

use lee_core::account::AccountId;
use liquidation_core::{
    auction::{liquidator_reward, BidRefusal, Fill, Offer},
    compute_auction_pda, compute_proceeds_pda,
};
use serde::Deserialize;
use serde_json::{json, Value};
use stablecoin_core::compute_position_vault_pda;

use crate::{
    chain::{Chain, Rpc},
    deployment::{read_house, refusals, Deployment, Refusal, Snapshot, LATER_MILLISECONDS},
    ids::{parse_amount, parse_id, with_ids},
    overview::{scaled, Loan},
    plan::{self, attach, BidPlan},
    private::{PrivateAccount, WithPrivate},
    sale::Sale,
    LiquidationError, LiquidationResult,
};

const MAXIMUM_NONCE: u64 = 1_024;

/// A credit lands only on an existing holding of the same token.
fn check_holding(
    deployment: &Deployment,
    snapshot: &Snapshot,
    account: AccountId,
    definition: AccountId,
    code: &'static str,
) -> Option<Refusal> {
    match snapshot.holding(deployment.token(account)) {
        None => Some(Refusal(
            code,
            "recipient has no token holding; initialize it first",
        )),
        Some(holding) if holding.definition_id != definition => {
            Some(Refusal(code, "recipient holds another token"))
        }
        Some(_) => None,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LiquidateRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub position_id: String,
    /// The collateral holding that gets the reward.
    pub reward_to_id: String,
}

pub fn preview_liquidate(request: LiquidateRequest) -> LiquidationResult {
    liquidate(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
        parse_id(&request.position_id)?,
        parse_id(&request.reward_to_id)?,
    )
}

/// The first number no auction of this position has used. Each liquidation of a position needs its
/// own, and the program takes any.
fn free_nonce(
    chain: &dyn Chain,
    program: AccountId,
    position: AccountId,
) -> LiquidationResult<u64> {
    for first in (0..MAXIMUM_NONCE).step_by(8) {
        let nonces = first..first.saturating_add(8);
        let ids: Vec<AccountId> = nonces
            .clone()
            .map(|nonce| compute_auction_pda(program, position, nonce))
            .collect();
        let accounts = chain.accounts(&ids)?;
        let free = nonces
            .zip(accounts)
            .find(|(_, account)| account.data.actor_state(program).is_empty());
        if let Some((nonce, _)) = free {
            return Ok(nonce);
        }
    }
    Err(LiquidationError("too_many_auctions"))
}

/// [`preview_liquidate`] on any chain.
pub fn liquidate(
    chain: &dyn Chain,
    program: AccountId,
    position: AccountId,
    reward_to: AccountId,
) -> LiquidationResult {
    let house = read_house(chain, program)?;
    let nonce = free_nonce(chain, program, position)?;
    let auction = compute_auction_pda(program, position, nonce);
    let mut wanted = Deployment::accounts(program, &house).to_vec();
    wanted.extend([position, reward_to]);
    let snapshot = Snapshot::read(chain, &wanted)?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    let state = snapshot.state(lee_core::account::Actor::new(
        position,
        deployment.house.host_program_id,
    ));
    let loan = Loan::decode(&deployment, position, state);

    let mut found = Vec::new();
    if reward_to == auction {
        found.push(Refusal(
            "invalid_reward_holding",
            "the reward cannot go to the auction itself",
        ));
    }
    let (feed, mut engine): (Vec<_>, Vec<_>) = deployment
        .blockers()
        .into_iter()
        .partition(|blocker| Some(*blocker) == deployment.starting_price().err());
    match &loan {
        None => engine.push(Refusal(
            "position_not_found",
            "this account has no position",
        )),
        Some(loan) if !loan.liquidatable && deployment.liquidation_ratio().is_some() => engine
            .push(Refusal(
                "position_healthy",
                "Position is not undercollateralized",
            )),
        Some(_) => {}
    }
    found.extend(engine);
    found.extend(feed);
    let seized = loan
        .as_ref()
        .map_or(0, |loan| loan.position.collateral_amount);
    let reward = liquidator_reward(seized, deployment.house.reward_ratio);
    if reward > 0 {
        found.extend(check_holding(
            &deployment,
            &snapshot,
            reward_to,
            deployment.house.collateral_definition_id,
            "invalid_reward_holding",
        ));
    }
    // What could refuse it in a later block although nothing does now. A liquidation has no
    // minimum of its own, so this is said before it is sent.
    let mut later = Vec::new();
    if loan
        .as_ref()
        .is_some_and(|loan| loan.liquidatable && !loan.stays_liquidatable(&deployment))
    {
        later.push(Refusal(
            "position_healthy",
            "Position is not undercollateralized",
        ));
    }
    if deployment.price_expires_soon() {
        later.push(Refusal("price_stale", "the feed's price is stale"));
    }
    let preview = with_ids(
        json!({
            "block": snapshot.block,
            "chainTime": deployment.now.to_string(),
            "accepted": found.is_empty(),
            "refusals": refusals(&found),
            "laterMilliseconds": LATER_MILLISECONDS.to_string(),
            "laterRefusals": refusals(&later),
            "debtToCoverAtMost":
                loan.as_ref().map_or(0, |loan| loan.highest_debt(&deployment)).to_string(),
            "nonce": nonce.to_string(),
            "collateralSeized": seized.to_string(),
            "reward": reward.to_string(),
            "collateralForSale": seized.saturating_sub(reward).to_string(),
            "debtToCover": loan.as_ref().map_or(0, |loan| loan.debt).to_string(),
            "startingPrice": deployment.starting_price().ok().map(|price| price.to_string()),
        }),
        [
            ("positionId", position),
            ("auctionId", auction),
            ("rewardToId", reward_to),
        ],
    );
    let plan = plan::liquidate(&deployment, auction, position, nonce, reward_to)?;
    Ok(attach(preview, plan))
}

/// Reads the auction of any kind, its deployment and the accounts `with` names.
fn read_sale(
    chain: &dyn Chain,
    program: AccountId,
    id: AccountId,
    with: &[AccountId],
) -> LiquidationResult<(Deployment, Snapshot, Sale)> {
    let house = read_house(chain, program)?;
    let mut wanted = Deployment::accounts(program, &house).to_vec();
    wanted.push(id);
    wanted.extend(with);
    let snapshot = Snapshot::read(chain, &wanted)?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    let sale = Sale::decode(snapshot.state(deployment.own(id)))
        .ok_or(LiquidationError("auction_not_found"))?;
    Ok((deployment, snapshot, sale))
}

/// A bid at an auction of any kind. The names are the collateral auction's, as in the program's own
/// message: in a surplus auction `pay` is protocol tokens, and `collateral` is stablecoins; in a
/// debt auction `collateral` is protocol tokens.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BidRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub auction_id: String,
    /// The stablecoin holding that pays and signs.
    pub bidder_id: String,
    pub pay: String,
    /// The least collateral for the whole of `pay`. The preview suggests one when it is missing.
    #[serde(default)]
    pub minimum_collateral: Option<String>,
    pub collateral_to_id: String,
    /// The stablecoin holding that gets the change; the bidder's own when missing.
    #[serde(default)]
    pub change_to_id: Option<String>,
    /// Also say what this bid would get after someone else's bid of this much.
    #[serde(default)]
    pub rival_pay: Option<String>,
    /// The bidder's account, when it is a private one.
    #[serde(default)]
    pub private_accounts: Vec<PrivateAccount>,
}

/// A bid with its accounts and amounts parsed.
pub struct Bid {
    pub auction: AccountId,
    pub bidder: AccountId,
    pub pay: u128,
    pub minimum_collateral: Option<u128>,
    pub collateral_to: AccountId,
    pub change_to: AccountId,
    pub rival_pay: Option<u128>,
}

pub fn preview_bid(request: BidRequest) -> LiquidationResult {
    let bidder = parse_id(&request.bidder_id)?;
    let amount = |value: Option<String>| value.as_deref().map(parse_amount).transpose();
    let rpc = Rpc::new(&request.sequencer)?;
    let chain = WithPrivate::new(&rpc, request.private_accounts)?;
    // The change is worked out when the bid settles, minutes after its proof. A private holding can
    // only be credited an amount the proof knew.
    if chain.holds(bidder) && request.change_to_id.is_none() {
        return Err(LiquidationError("change_holding_missing"));
    }
    bid(
        &chain,
        parse_id(&request.liquidation_program_id)?,
        &Bid {
            auction: parse_id(&request.auction_id)?,
            bidder,
            pay: parse_amount(&request.pay)?,
            minimum_collateral: amount(request.minimum_collateral)?,
            collateral_to: parse_id(&request.collateral_to_id)?,
            change_to: request
                .change_to_id
                .as_deref()
                .map_or(Ok(bidder), parse_id)?,
            rival_pay: amount(request.rival_pay)?,
        },
    )
}

fn outcome(sale: &Sale, pay: u128, fill: Result<Fill, BidRefusal>) -> Value {
    match fill {
        Ok(fill) => json!({
            "accepted": true,
            "refusals": [],
            "paid": fill.paid.to_string(),
            "collateral": fill.collateral.to_string(),
            "change": pay.saturating_sub(fill.paid).to_string(),
        }),
        // The whole transaction fails: no stablecoins move, and only the fee is gone.
        Err(refusal) => json!({
            "accepted": false,
            "refusals": refusals(&[sale.refusal(refusal)]),
            "paid": "0",
            "collateral": "0",
            "change": "0",
        }),
    }
}

/// The programs take a minimum of 0, and somebody else's bid first could then leave the bidder with
/// a payment that buys nothing.
const MINIMUM_ZERO: Refusal = Refusal("minimum_zero", "a minimum of 0 can pay for nothing");

/// A minimum that waiting can't break, since every auction's price only moves the bidder's way. It
/// is 0.1 % under `fill`, for the rounding of a bid that someone else's cuts short. That one can
/// pay up to a unit too much or get up to a unit too little, and the programs compare the rate
/// exactly. So it can still be refused when it pays or buys less than 1,000 units: then the minimum
/// is all of `fill`. One that is lower would let a bid pay its last unit for nothing.
fn suggested_minimum(fill: Fill, pay: u128) -> u128 {
    if fill.paid == 0 {
        return 0;
    }
    // The minimum is for the whole of `pay`, the fill may be for less.
    // Past 128 bits it is an offer that no holding can pay, and the preview says so.
    let whole = u128::try_from(scaled(fill.collateral, pay, fill.paid)).unwrap_or(u128::MAX);
    whole - whole / 1_000
}

/// [`preview_bid`] on any chain.
pub fn bid(chain: &dyn Chain, program: AccountId, request: &Bid) -> LiquidationResult {
    let &Bid {
        auction: id,
        bidder,
        pay,
        collateral_to,
        change_to,
        ..
    } = request;
    let (deployment, snapshot, sale) =
        read_sale(chain, program, id, &[bidder, collateral_to, change_to])?;
    let (takes, sells) = (sale.takes(&deployment), sale.sells(&deployment));
    let fill = |lot, minimum_collateral| {
        let offer = Offer {
            pay,
            minimum_collateral,
        };
        sale.fill(lot, offer, deployment.now)
    };
    let suggested = fill(sale.lot(), 0)
        .ok()
        .map(|fill| suggested_minimum(fill, pay));
    let minimum = request.minimum_collateral.or(suggested).unwrap_or_default();
    let filled = fill(sale.lot(), minimum);

    let mut found = Vec::new();
    match snapshot.holding(deployment.token(bidder)) {
        Some(holding) if holding.definition_id != takes => found.push(Refusal(
            "invalid_bidder_holding",
            "recipient holds another token",
        )),
        Some(holding) if holding.balance < pay => {
            found.push(Refusal("insufficient_balance", "insufficient balance"));
        }
        Some(_) => {}
        None => found.push(Refusal(
            "invalid_bidder_holding",
            "receiver is not a token holding",
        )),
    }
    // One account holds one token, so neither could ever take both. The program refuses them
    // whatever the amounts are, also where nothing is bought or comes back.
    if collateral_to == bidder {
        found.push(Refusal(
            "invalid_collateral_holding",
            "what is bought cannot go to the account that pays",
        ));
    }
    if collateral_to == change_to {
        found.push(Refusal(
            "invalid_change_holding",
            "what is bought and the change cannot go to the same account",
        ));
    }
    if !sale.lot().is_open() {
        found.push(sale.refusal(BidRefusal::AuctionOver));
    } else {
        // A debt auction's account holds no token, which is found below.
        if collateral_to == id && !matches!(sale, Sale::Debt(_)) {
            found.push(Refusal(
                "invalid_collateral_holding",
                "what is bought cannot go to the auction itself",
            ));
        }
        if change_to == compute_proceeds_pda(program, id) {
            found.push(Refusal(
                "invalid_change_holding",
                "the change cannot go to the proceeds holding",
            ));
        }
        found.extend(filled.err().map(|refusal| sale.refusal(refusal)));
        // Only the last of a debt that is worth less than one unit may be paid for nothing.
        if minimum == 0 && suggested.is_some_and(|suggested| suggested > 0) {
            found.push(MINIMUM_ZERO);
        }
    }
    if let Ok(filled) = filled {
        // Said above, if it is the same account. An account of another token is refused also
        // where nothing comes back now: somebody else's bid can land first, and then something
        // does.
        let holds_another = snapshot
            .holding(deployment.token(change_to))
            .is_some_and(|holding| holding.definition_id != takes);
        if (filled.paid < pay || holds_another) && change_to != collateral_to {
            found.extend(check_holding(
                &deployment,
                &snapshot,
                change_to,
                takes,
                "invalid_change_holding",
            ));
        }
        if filled.collateral > 0 && collateral_to != bidder {
            found.extend(check_holding(
                &deployment,
                &snapshot,
                collateral_to,
                sells,
                "invalid_collateral_holding",
            ));
        }
    }

    let after_rival = request.rival_pay.map(|rival_pay| {
        let offer = Offer {
            pay: rival_pay,
            minimum_collateral: 0,
        };
        let rival = sale.fill(sale.lot(), offer, deployment.now);
        let left = rival.map_or(sale.lot(), |fill| sale.lot_after(fill));
        outcome(&sale, pay, fill(left, minimum))
    });

    let mut preview = with_ids(
        json!({
            "block": snapshot.block,
            "chainTime": deployment.now.to_string(),
            "pay": pay.to_string(),
            "minimumCollateral": minimum.to_string(),
            "suggestedMinimum": suggested.map(|minimum| minimum.to_string()),
            "afterRival": after_rival,
            "kind": sale.kind(),
            "auction": sale.json(id, deployment.now),
        }),
        [
            ("auctionId", id),
            ("bidderId", bidder),
            ("collateralToId", collateral_to),
            ("changeToId", change_to),
        ],
    );
    if let (Some(preview), Value::Object(outcome)) =
        (preview.as_object_mut(), outcome(&sale, pay, filled))
    {
        preview.extend(outcome);
        preview.insert(String::from("accepted"), json!(found.is_empty()));
        preview.insert(String::from("refusals"), refusals(&found));
    }
    let plan = plan::bid(
        &deployment,
        &sale,
        &BidPlan {
            auction: id,
            bidder,
            pay,
            minimum_collateral: minimum,
            collateral_to,
            change_to,
        },
    )?;
    Ok(attach(preview, plan))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub auction_id: String,
    /// The collateral holding that gets what was not sold.
    pub to_id: String,
    /// That account, when it is a private one.
    #[serde(default)]
    pub private_accounts: Vec<PrivateAccount>,
}

pub fn preview_claim(request: ClaimRequest) -> LiquidationResult {
    let rpc = Rpc::new(&request.sequencer)?;
    claim(
        &WithPrivate::new(&rpc, request.private_accounts)?,
        parse_id(&request.liquidation_program_id)?,
        parse_id(&request.auction_id)?,
        parse_id(&request.to_id)?,
    )
}

/// [`preview_claim`] on any chain.
pub fn claim(
    chain: &dyn Chain,
    program: AccountId,
    id: AccountId,
    to: AccountId,
) -> LiquidationResult {
    let (deployment, snapshot, sale) = read_sale(chain, program, id, &[to])?;
    // Nobody owns the rest of the others: closing them sends it back.
    let Sale::Collateral(auction) = sale else {
        return Err(LiquidationError("nothing_to_claim_here"));
    };
    let amount = auction.remaining_collateral();
    let mut found = Vec::new();
    if auction.lot().is_open() {
        found.push(Refusal("auction_running", "this auction is still running"));
    } else if amount == 0 {
        found.push(Refusal("nothing_to_claim", "nothing is left to claim"));
    } else if to == id
        || to == compute_position_vault_pda(auction.host_program_id, auction.position)
    {
        found.push(Refusal(
            "invalid_collateral_holding",
            "the collateral cannot go to the position's vault or the auction itself",
        ));
    } else {
        found.extend(check_holding(
            &deployment,
            &snapshot,
            to,
            deployment.house.collateral_definition_id,
            "invalid_collateral_holding",
        ));
    }
    let preview = with_ids(
        json!({
            "block": snapshot.block,
            "chainTime": deployment.now.to_string(),
            "accepted": found.is_empty(),
            "refusals": refusals(&found),
            "collateral": amount.to_string(),
        }),
        [
            ("auctionId", id),
            ("ownerId", auction.position),
            ("toId", to),
        ],
    );
    let plan = plan::claim(&deployment, id, &auction, to)?;
    Ok(attach(preview, plan))
}

#[cfg(test)]
mod tests {
    use liquidation_core::auction::{fill_bid, Lot, ONE};

    use super::*;

    #[test]
    fn an_absurd_offer_still_gets_a_minimum() {
        for pay in [3 * 10_u128.pow(38), u128::MAX] {
            let fill = Fill {
                paid: 1_000,
                collateral: 5_000,
            };
            assert!(suggested_minimum(fill, pay) > pay / 2);
        }
    }

    /// A token without decimals: one unit is a lot. What is left after somebody else's bid is worth
    /// less than one, and covering the last of a debt may buy nothing.
    #[test]
    fn a_bid_for_a_few_whole_units_never_pays_for_nothing() {
        let lot = Lot {
            collateral: 4,
            debt: 1_000,
        };
        // Rounded up: 300 buy one unit.
        let price = ONE / 300 + 1;
        let offer = |pay, minimum_collateral| Offer {
            pay,
            minimum_collateral,
        };
        let now = fill_bid(lot, offer(300, 0), price, 0).unwrap();
        assert_eq!((now.paid, now.collateral), (300, 1));
        let minimum = suggested_minimum(now, 300);
        assert_eq!(minimum, 1);
        let left = Lot {
            collateral: 1,
            debt: 100,
        };
        // With a minimum of 0 the program takes the 100 and gives nothing.
        let nothing = fill_bid(left, offer(300, 0), price, 0).unwrap();
        assert_eq!((nothing.paid, nothing.collateral), (100, 0));
        assert!(fill_bid(left, offer(300, minimum), price, 0).is_err());
    }

    /// A bid passes at the suggested minimum if nobody is first, and one that is cut short after
    /// somebody else's does when it pays and buys 1,000 units or more.
    #[test]
    fn the_suggested_minimum_survives_an_earlier_bid() {
        let lots = [
            (1_425, 1_000),
            (1_000_003, 7_919),
            (97, 1_000_000),
            (10_000_019, 5_000_011),
        ];
        let prices = [1, ONE / 1_000, ONE / 7, ONE, ONE / 4 * 5, ONE * 977];
        let (mut cut_by_collateral, mut cut_by_debt) = (0, 0);
        for (collateral, debt) in lots {
            let lot = Lot { collateral, debt };
            for (price, pay, rival) in prices.into_iter().flat_map(|price| {
                [1, 10, 999, 7_919, 9_000_000]
                    .into_iter()
                    .flat_map(move |pay| {
                        [0, 1, 7, 500, 990, 7_000, 3_000_000].map(|rival| (price, pay, rival))
                    })
            }) {
                let bid = |lot, pay, minimum_collateral, discount| {
                    let offer = Offer {
                        pay,
                        minimum_collateral,
                    };
                    fill_bid(lot, offer, price, discount)
                };
                let Ok(now) = bid(lot, pay, 0, ONE / 50) else {
                    continue;
                };
                let minimum = suggested_minimum(now, pay);
                assert!(minimum > 0 || now.collateral == 0, "it pays for nothing");
                assert_eq!(bid(lot, pay, minimum, ONE / 50), Ok(now));
                let left = bid(lot, rival, 0, ONE / 50).map_or(lot, |fill| Lot {
                    collateral: lot.collateral - fill.collateral,
                    debt: lot.debt - fill.paid,
                });
                for discount in [ONE / 50, ONE / 10] {
                    let Ok(free) = bid(left, pay, 0, discount) else {
                        continue;
                    };
                    let last = free.collateral == left.collateral;
                    let cut = free.paid < pay;
                    if (cut || last) && (free.paid < 1_000 || free.collateral < 1_000) {
                        continue;
                    }
                    cut_by_collateral += u32::from(last);
                    cut_by_debt += u32::from(cut && !last);
                    assert_eq!(
                        bid(left, pay, minimum, discount),
                        Ok(free),
                        "price {price}, {lot:?}, pay {pay}, rival {rival}"
                    );
                }
            }
        }
        assert!(cut_by_collateral > 10, "{cut_by_collateral}");
        assert!(cut_by_debt > 10, "{cut_by_debt}");
    }
}
