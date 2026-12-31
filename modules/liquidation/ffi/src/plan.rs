//! The wallet's submission: every actor a transaction reaches, the root first, and who authorizes.

use borsh::BorshSerialize;
use clock_core::clock_actor;
use lee_core::account::{AccountId, Actor};
use liquidation_core::{compute_house_pda, compute_proceeds_pda, Auction, Message};
use serde_json::{json, Value};
use stablecoin_core::{compute_position_vault_pda, compute_surplus_holding_pda};

use crate::{deployment::Deployment, ids::hex_id, LiquidationError, LiquidationResult};

/// A signature attaches to an (account, program) pair, even when two actors share an account.
pub(crate) struct Plan(Vec<(Actor, bool)>);

impl Plan {
    pub fn root(actor: Actor, signs: bool) -> Self {
        Self(vec![(actor, signs)])
    }

    fn signs(self, actor: Actor) -> Self {
        self.add(actor, true)
    }

    pub fn reaches(self, actor: Actor) -> Self {
        self.add(actor, false)
    }

    fn add(mut self, actor: Actor, signs: bool) -> Self {
        match self.0.iter_mut().find(|(known, _)| *known == actor) {
            Some((_, grant)) => *grant |= signs,
            None => self.0.push((actor, signs)),
        }
        self
    }

    fn message(self, message: &Message) -> LiquidationResult {
        self.encoded(message)
    }

    /// A message of any program: also the token's.
    pub fn encoded(self, message: &impl BorshSerialize) -> LiquidationResult {
        let bytes = borsh::to_vec(message).map_err(|_| LiquidationError("backend_error"))?;
        let ids = |id: fn(&Actor) -> AccountId| -> Vec<String> {
            self.0.iter().map(|(actor, _)| hex_id(id(actor))).collect()
        };
        Ok(json!({
            "rootMention": 0,
            "accountIds": ids(|actor| actor.account_id),
            "actorProgramIds": ids(|actor| actor.program_account_id),
            "signingRequirements": self.0.iter().map(|(_, signs)| *signs).collect::<Vec<bool>>(),
            "message": bytes,
        }))
    }
}

/// Nobody signs but the fee payer: anyone may liquidate.
pub(crate) fn liquidate(
    deployment: &Deployment,
    auction: AccountId,
    position: AccountId,
    nonce: u64,
    reward_to: AccountId,
) -> LiquidationResult {
    let house = &deployment.house;
    let host = house.host_program_id;
    Plan::root(deployment.own(compute_house_pda(deployment.program)), false)
        .reaches(deployment.own(auction))
        .reaches(deployment.token(auction))
        .reaches(deployment.token(compute_proceeds_pda(deployment.program, auction)))
        .reaches(deployment.token(house.collateral_definition_id))
        .reaches(deployment.token(house.stablecoin_definition_id))
        .reaches(house.host_engine())
        .reaches(Actor::new(position, host))
        .reaches(clock_actor())
        .reaches(deployment.token(compute_surplus_holding_pda(host)))
        .reaches(deployment.token(compute_position_vault_pda(host, position)))
        .reaches(deployment.token(reward_to))
        .reaches(house.price_feed())
        .message(&Message::Liquidate {
            position,
            nonce,
            reward_to,
        })
}

pub(crate) struct BidPlan {
    pub auction: AccountId,
    pub bidder: AccountId,
    pub pay: u128,
    pub minimum_collateral: u128,
    pub collateral_to: AccountId,
    pub change_to: AccountId,
}

/// The bidder's stablecoin holding signs, for its seat at the program and for the payment.
pub(crate) fn bid(deployment: &Deployment, bid: &BidPlan) -> LiquidationResult {
    Plan::root(deployment.own(bid.bidder), true)
        .signs(deployment.token(bid.bidder))
        .reaches(deployment.token(compute_proceeds_pda(deployment.program, bid.auction)))
        .reaches(deployment.own(bid.auction))
        .reaches(clock_actor())
        .reaches(deployment.token(deployment.house.stablecoin_definition_id))
        .reaches(deployment.token(bid.auction))
        .reaches(deployment.token(bid.collateral_to))
        .reaches(deployment.token(bid.change_to))
        .message(&Message::Bid {
            auction: bid.auction,
            token_program_id: deployment.house.token_program_id,
            pay: bid.pay,
            minimum_collateral: bid.minimum_collateral,
            collateral_to: bid.collateral_to,
            change_to: bid.change_to,
        })
}

/// The owner of the liquidated position signs.
pub(crate) fn claim(
    deployment: &Deployment,
    id: AccountId,
    auction: &Auction,
    to: AccountId,
) -> LiquidationResult {
    Plan::root(deployment.own(auction.position), true)
        .reaches(deployment.own(id))
        .reaches(deployment.token(id))
        .reaches(deployment.token(to))
        .message(&Message::Claim { auction: id, to })
}

/// Takes the plan out of a preview, for the adapter to send.
pub(crate) fn attach(mut preview: Value, plan: Value) -> Value {
    if let Some(object) = preview.as_object_mut() {
        object.insert(String::from("plan"), plan);
    }
    preview
}
