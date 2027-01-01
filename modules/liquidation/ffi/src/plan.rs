//! The wallet's submission: every actor a transaction reaches, the root first, and who authorizes.

use borsh::BorshSerialize;
use clock_core::clock_actor;
use lee_core::account::{AccountId, Actor};
use liquidation_core::{
    compute_house_pda, compute_ledger_pda, compute_proceeds_pda, Auction, AuctionTerms, Ledger,
    Message,
};
use serde_json::{json, Value};
use stablecoin_core::{compute_position_vault_pda, compute_surplus_holding_pda};

use crate::{
    deployment::Deployment, ids::hex_id, sale::Sale, system::SystemAuction, LiquidationError,
    LiquidationResult,
};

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

    /// The ledger, where there is one. An auction reports to it when it ends, and a transaction
    /// that doesn't declare it fails then. Whether this is the one that ends it is only known when
    /// it settles: others can bid first, and the price moves.
    fn reports(self, deployment: &Deployment) -> Self {
        if deployment.ledger.is_some() {
            self.reaches(deployment.own(compute_ledger_pda(deployment.program)))
        } else {
            self
        }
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
        // When nothing is left to sell.
        .reports(deployment)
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

/// The holding that pays signs, for its seat at the program and for the payment.
pub(crate) fn bid(deployment: &Deployment, sale: &Sale, bid: &BidPlan) -> LiquidationResult {
    let plan = Plan::root(deployment.own(bid.bidder), true)
        .signs(deployment.token(bid.bidder))
        .reaches(deployment.token(compute_proceeds_pda(deployment.program, bid.auction)))
        .reaches(deployment.own(bid.auction))
        .reaches(clock_actor())
        // The payment is burned.
        .reaches(deployment.token(sale.takes(deployment)));
    let plan = match sale {
        Sale::Collateral(_) | Sale::Surplus(_) => plan.reaches(deployment.token(bid.auction)),
        // The house is the protocol token's mint authority.
        Sale::Debt(_) => plan
            .reaches(deployment.token(compute_house_pda(deployment.program)))
            .reaches(deployment.token(sale.sells(deployment))),
    };
    plan.reaches(deployment.token(bid.collateral_to))
        .reaches(deployment.token(bid.change_to))
        .reports(deployment)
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

/// What the ledger reaches to have fees minted and surplus burned.
fn settling(deployment: &Deployment, ledger: &Ledger) -> Plan {
    let house = &deployment.house;
    Plan::root(
        deployment.own(compute_ledger_pda(deployment.program)),
        false,
    )
    .reaches(house.host_engine())
    .reaches(clock_actor())
    .reaches(deployment.token(house.stablecoin_definition_id))
    .reaches(ledger.terms.surplus_holding())
    .reaches(deployment.own(compute_house_pda(deployment.program)))
}

/// Nobody signs but the fee payer, as for the next two.
pub(crate) fn settle(deployment: &Deployment, ledger: &Ledger) -> LiquidationResult {
    settling(deployment, ledger).message(&Message::Settle)
}

pub(crate) fn start(
    deployment: &Deployment,
    ledger: &Ledger,
    terms: &AuctionTerms,
    kind: SystemAuction,
    auction: AccountId,
) -> LiquidationResult {
    let plan = settling(deployment, ledger)
        .reaches(deployment.own(auction))
        .reaches(deployment.token(compute_proceeds_pda(deployment.program, auction)));
    match kind {
        SystemAuction::Surplus => plan
            .reaches(deployment.token(auction))
            .reaches(deployment.token(terms.protocol_token_definition_id))
            .message(&Message::StartSurplusAuction),
        SystemAuction::Debt => plan.message(&Message::StartDebtAuction),
    }
}

pub(crate) fn close(deployment: &Deployment, id: AccountId, sale: &Sale) -> LiquidationResult {
    let plan = Plan::root(deployment.own(id), false)
        .reaches(clock_actor())
        .reports(deployment);
    match sale {
        Sale::Surplus(auction) => plan
            .reaches(deployment.token(id))
            .reaches(deployment.token(auction.surplus_holding_id)),
        Sale::Collateral(_) | Sale::Debt(_) => plan,
    }
    .message(&Message::Close)
}

/// Takes the plan out of a preview, for the adapter to send.
pub(crate) fn attach(mut preview: Value, plan: Value) -> Value {
    if let Some(object) = preview.as_object_mut() {
        object.insert(String::from("plan"), plan);
    }
    preview
}
