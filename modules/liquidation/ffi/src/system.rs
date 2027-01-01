//! The ledger of bad debt, and what anybody may do with it: settle it with surplus, start one of
//! the two system auctions, and close one that nobody buys from any more.
//!
//! Nobody signs these but the fee payer. As in `preview.rs`, the refusals are the programs' own.

use lee_core::account::AccountId;
use liquidation_core::{
    compute_debt_auction_pda, compute_ledger_pda, compute_surplus_auction_pda, AuctionTerms, House,
    Ledger,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{
    chain::{Chain, Rpc},
    deployment::{
        read_house_and_ledger, refusals, Deployment, Refusal, Snapshot, LATER_MILLISECONDS,
    },
    ids::{insert_id, parse_id, with_ids},
    overview::{row, scaled},
    plan::{self, attach},
    sale::{schedule_json, Sale},
    LiquidationError, LiquidationResult,
};

/// A deployment from before the ledger. It can't get one.
const NO_LEDGER: LiquidationError = LiquidationError("no_system_auctions");

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SystemAuction {
    /// Sells surplus stablecoins for protocol tokens, and burns those.
    Surplus,
    /// Mints protocol tokens for stablecoins, and burns those against bad debt.
    Debt,
}

impl SystemAuction {
    fn id(self, program: AccountId, number: u64) -> AccountId {
        match self {
            Self::Surplus => compute_surplus_auction_pda(program, number),
            Self::Debt => compute_debt_auction_pda(program, number),
        }
    }

    const fn next(self, ledger: &Ledger) -> u64 {
        match self {
            Self::Surplus => ledger.next_surplus_auction,
            Self::Debt => ledger.next_debt_auction,
        }
    }
}

/// The accounts that [`json`] and the previews need besides the deployment's own. Of each kind the
/// latest auction, and the one after it: it can start between this read and the next.
pub(crate) fn accounts(program: AccountId, ledger: Option<&Ledger>) -> Vec<AccountId> {
    let Some(ledger) = ledger else {
        return Vec::new();
    };
    let mut ids = vec![ledger.terms.surplus_holding_id];
    for kind in [SystemAuction::Surplus, SystemAuction::Debt] {
        let next = kind.next(ledger);
        ids.extend(next.checked_sub(1).map(|last| kind.id(program, last)));
        ids.push(kind.id(program, next));
    }
    ids
}

/// The ledger, with what the surplus holding has for it.
struct Books<'a> {
    deployment: &'a Deployment,
    ledger: &'a Ledger,
    /// Stablecoins in the surplus holding.
    minted: u128,
}

impl<'a> Books<'a> {
    fn new(deployment: &'a Deployment, snapshot: &Snapshot) -> Option<Self> {
        let ledger = deployment.ledger.as_ref()?;
        Some(Self {
            deployment,
            ledger,
            minted: snapshot
                .holding(ledger.terms.surplus_holding())
                .map_or(0, |holding| holding.balance),
        })
    }

    /// What a message to the ledger finds in the surplus holding: it has the fees that have accrued
    /// minted first.
    fn surplus_at(&self, accumulator: u128) -> u128 {
        self.minted
            .saturating_add(self.deployment.fees_at(accumulator))
    }

    fn surplus(&self) -> u128 {
        self.surplus_at(self.deployment.accumulator())
    }

    /// The surplus that is burned against bad debt before anything else.
    fn settled(&self) -> u128 {
        self.surplus().min(self.ledger.bad_debt)
    }

    fn terms(&self) -> Result<&AuctionTerms, Refusal> {
        self.ledger.terms.auctions.as_ref().ok_or(Refusal(
            "no_protocol_token",
            "without a protocol token there are no such auctions",
        ))
    }

    /// The host listens to one house only, and gives its surplus to nobody else.
    fn stranger(&self) -> Option<Refusal> {
        self.deployment
            .liquidation_ratio()
            .is_none()
            .then_some(Refusal(
                "liquidation_not_configured",
                "only the liquidation actor may send this",
            ))
    }

    fn settle_refusals(&self) -> Vec<Refusal> {
        if self.ledger.bad_debt == 0 {
            return vec![Refusal("no_bad_debt", "there is no bad debt to settle")];
        }
        if self.surplus() == 0 {
            return vec![Refusal("no_surplus", "there is no surplus to settle with")];
        }
        self.stranger().into_iter().collect()
    }

    fn start_refusals(&self, kind: SystemAuction) -> Vec<Refusal> {
        let terms = match self.terms() {
            Ok(terms) => terms,
            Err(refusal) => return vec![refusal],
        };
        let mut found = Vec::new();
        match kind {
            SystemAuction::Surplus => {
                if self.ledger.bad_debt > 0 || self.ledger.debt_on_auction > 0 {
                    found.push(Refusal("bad_debt_first", "bad debt comes first"));
                }
                if self.ledger.surplus_on_auction > 0 {
                    found.push(Refusal("auction_open", "another surplus auction is open"));
                }
                if terms
                    .surplus_threshold
                    .checked_add(terms.surplus_lot)
                    .is_none_or(|needed| self.surplus() < needed)
                {
                    found.push(Refusal(
                        "surplus_too_small",
                        "the surplus is below the threshold and a lot",
                    ));
                }
                found.extend(self.stranger());
                if self.deployment.engine.parameters.is_frozen {
                    found.push(Refusal("protocol_frozen", "Protocol is frozen"));
                }
            }
            SystemAuction::Debt => {
                if self.ledger.debt_on_auction > 0 {
                    found.push(Refusal("auction_open", "another debt auction is open"));
                }
                if self.ledger.bad_debt.saturating_sub(self.settled()) < terms.debt_lot {
                    found.push(TOO_LITTLE_BAD_DEBT);
                }
                if self.settled() > 0 {
                    found.extend(self.stranger());
                }
            }
        }
        found
    }

    /// What can refuse it in a later block although nothing does now. Fees only add to the surplus:
    /// that helps a surplus auction, and takes debt from a debt auction.
    fn later_start_refusals(&self, kind: SystemAuction) -> Vec<Refusal> {
        let Ok(terms) = self.terms() else {
            return Vec::new();
        };
        let most = self.surplus_at(self.deployment.highest_accumulator());
        let shrinks = kind == SystemAuction::Debt
            && self.start_refusals(kind).is_empty()
            && self.ledger.bad_debt.saturating_sub(most) < terms.debt_lot;
        shrinks.then_some(TOO_LITTLE_BAD_DEBT).into_iter().collect()
    }
}

const TOO_LITTLE_BAD_DEBT: Refusal = Refusal("bad_debt_too_small", "the bad debt is below a lot");

/// The ledger and the latest auction of each kind, or why there is none.
pub(crate) fn json(deployment: &Deployment, snapshot: &Snapshot) -> Value {
    let Some(books) = Books::new(deployment, snapshot) else {
        return json!({
            "available": false,
            "reason": "no_ledger",
            "auctionsAvailable": false,
        });
    };
    let ledger = books.ledger;
    let latest = |kind: SystemAuction| -> Value {
        kind.next(ledger)
            .checked_sub(1)
            .map(|last| kind.id(deployment.program, last))
            .and_then(|id| {
                let sale = Sale::decode(snapshot.state(deployment.own(id)))?;
                row(|| sale.json(id, deployment.now))
            })
            .unwrap_or_default()
    };
    let terms = ledger.terms.auctions.as_ref();
    let mut shown = with_ids(
        json!({
            "available": true,
            "auctionsAvailable": terms.is_some(),
            "reason": terms.is_none().then_some("no_protocol_token"),
            "badDebt": ledger.bad_debt.to_string(),
            "debtOnAuction": ledger.debt_on_auction.to_string(),
            "surplusOnAuction": ledger.surplus_on_auction.to_string(),
            "surplus": books.surplus().to_string(),
            "surplusMinted": books.minted.to_string(),
            "surplusAuctions": ledger.next_surplus_auction.to_string(),
            "debtAuctions": ledger.next_debt_auction.to_string(),
            "surplusAuction": latest(SystemAuction::Surplus),
            "debtAuction": latest(SystemAuction::Debt),
            "settleRefusals": refusals(&books.settle_refusals()),
            "startSurplusRefusals": refusals(&books.start_refusals(SystemAuction::Surplus)),
            "startDebtRefusals": refusals(&books.start_refusals(SystemAuction::Debt)),
            "terms": terms.map(|terms| json!({
                "surplusThreshold": terms.surplus_threshold.to_string(),
                "surplusLot": terms.surplus_lot.to_string(),
                "surplusPrice": schedule_json(&terms.surplus_price),
                "debtLot": terms.debt_lot.to_string(),
                "debtPrice": schedule_json(&terms.debt_price),
            })),
        }),
        [
            ("ledgerId", compute_ledger_pda(deployment.program)),
            ("surplusHoldingId", ledger.terms.surplus_holding_id),
        ],
    );
    if let (Some(shown), Some(terms)) = (shown.as_object_mut(), terms) {
        insert_id(
            shown,
            "protocolTokenDefinitionId",
            terms.protocol_token_definition_id,
        );
    }
    shown
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
}

/// The ledger and both auctions, without reading any blocks.
pub fn system(request: SystemRequest) -> LiquidationResult {
    read_system(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
    )
}

/// [`system`] on any chain.
pub fn read_system(chain: &dyn Chain, program: AccountId) -> LiquidationResult {
    let (deployment, snapshot) = read(chain, program)?;
    Ok(json!({
        "block": snapshot.block,
        "chainTime": deployment.now.to_string(),
        "system": json(&deployment, &snapshot),
    }))
}

fn read(chain: &dyn Chain, program: AccountId) -> LiquidationResult<(Deployment, Snapshot)> {
    let (house, ledger) = read_house_and_ledger(chain, program)?;
    let snapshot = Snapshot::read(chain, &wanted(program, &house, ledger.as_ref()))?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    Ok((deployment, snapshot))
}

fn wanted(program: AccountId, house: &House, ledger: Option<&Ledger>) -> Vec<AccountId> {
    let mut ids = Deployment::accounts(program, house).to_vec();
    ids.extend(accounts(program, ledger));
    ids
}

fn outcome(snapshot: &Snapshot, deployment: &Deployment, found: &[Refusal]) -> Map<String, Value> {
    let mut preview = Map::new();
    preview.insert("block".into(), json!(snapshot.block));
    preview.insert("chainTime".into(), json!(deployment.now.to_string()));
    preview.insert("accepted".into(), json!(found.is_empty()));
    preview.insert("refusals".into(), refusals(found));
    preview
}

fn with(mut preview: Map<String, Value>, more: Value) -> Value {
    if let Value::Object(more) = more {
        preview.extend(more);
    }
    Value::Object(preview)
}

pub fn preview_settle(request: SystemRequest) -> LiquidationResult {
    settle(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
    )
}

/// [`preview_settle`] on any chain: burn surplus against bad debt, as much as there is of both.
pub fn settle(chain: &dyn Chain, program: AccountId) -> LiquidationResult {
    let (deployment, snapshot) = read(chain, program)?;
    let books = Books::new(&deployment, &snapshot).ok_or(NO_LEDGER)?;
    let settled = books.settled();
    let preview = with(
        outcome(&snapshot, &deployment, &books.settle_refusals()),
        json!({
            "settled": settled.to_string(),
            "badDebt": books.ledger.bad_debt.to_string(),
            "badDebtAfter": books.ledger.bad_debt.saturating_sub(settled).to_string(),
            "surplus": books.surplus().to_string(),
            "surplusAfter": books.surplus().saturating_sub(settled).to_string(),
        }),
    );
    Ok(attach(preview, plan::settle(&deployment, books.ledger)?))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub kind: SystemAuction,
}

pub fn preview_start(request: StartRequest) -> LiquidationResult {
    start(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
        request.kind,
    )
}

/// [`preview_start`] on any chain.
pub fn start(chain: &dyn Chain, program: AccountId, kind: SystemAuction) -> LiquidationResult {
    let (deployment, snapshot) = read(chain, program)?;
    let books = Books::new(&deployment, &snapshot).ok_or(NO_LEDGER)?;
    let ledger = books.ledger;
    // Without a token there is no transaction to build either.
    let terms = books
        .terms()
        .map_err(|refusal| LiquidationError(refusal.0))?;
    let number = kind.next(ledger);
    let id = kind.id(program, number);
    let about = match kind {
        SystemAuction::Surplus => json!({
            "kind": "surplus",
            "lot": terms.surplus_lot.to_string(),
            "price": terms.surplus_price.initial_price.to_string(),
            "schedule": schedule_json(&terms.surplus_price),
            "surplus": books.surplus().to_string(),
            "surplusNeeded":
                terms.surplus_threshold.saturating_add(terms.surplus_lot).to_string(),
        }),
        SystemAuction::Debt => json!({
            "kind": "debt",
            "lot": terms.debt_lot.to_string(),
            "price": terms.debt_price.initial_price.to_string(),
            "schedule": schedule_json(&terms.debt_price),
            "settled": books.settled().to_string(),
            "badDebt": ledger.bad_debt.to_string(),
            "badDebtAfter": ledger
                .bad_debt
                .saturating_sub(books.settled())
                .saturating_sub(terms.debt_lot)
                .to_string(),
            // At the cap, for the whole lot: no auction mints more.
            "protocolTokensAtMost": scaled(
                terms.debt_lot,
                terms.debt_price.limit,
                liquidation_core::auction::ONE,
            )
            .to_string(),
        }),
    };
    let mut preview = with(
        outcome(&snapshot, &deployment, &books.start_refusals(kind)),
        with_ids(about, [("auctionId", id)]),
    );
    preview["number"] = json!(number.to_string());
    preview["laterMilliseconds"] = json!(LATER_MILLISECONDS.to_string());
    preview["laterRefusals"] = refusals(&books.later_start_refusals(kind));
    Ok(attach(
        preview,
        plan::start(&deployment, ledger, terms, kind, id)?,
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloseRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub auction_id: String,
}

pub fn preview_close(request: CloseRequest) -> LiquidationResult {
    close(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
        parse_id(&request.auction_id)?,
    )
}

/// [`preview_close`] on any chain: what is left goes back where it came from.
pub fn close(chain: &dyn Chain, program: AccountId, id: AccountId) -> LiquidationResult {
    let (house, ledger) = read_house_and_ledger(chain, program)?;
    if ledger.is_none() {
        return Err(NO_LEDGER);
    }
    let mut wanted = Deployment::accounts(program, &house).to_vec();
    wanted.push(id);
    let snapshot = Snapshot::read(chain, &wanted)?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    let sale = Sale::decode(snapshot.state(deployment.own(id)))
        .ok_or(LiquidationError("auction_not_found"))?;
    let (schedule, opened_at, left) = match &sale {
        // It ends by itself, and its owner claims what is left.
        Sale::Collateral(_) => return Err(LiquidationError("collateral_auction_not_closable")),
        Sale::Surplus(auction) => (auction.price, auction.opened_at, auction.remaining()),
        Sale::Debt(auction) => (auction.price, auction.opened_at, auction.remaining()),
    };
    let mut found = Vec::new();
    if left == 0 {
        found.push(Refusal("auction_over", "this auction is over"));
    } else if !schedule.is_exhausted(deployment.now.saturating_sub(opened_at)) {
        found.push(Refusal(
            "auction_has_time",
            match sale {
                Sale::Surplus(_) => "the price has not been at its floor for a whole step",
                Sale::Collateral(_) | Sale::Debt(_) => "this auction still has time",
            },
        ));
    }
    let preview = with(
        outcome(&snapshot, &deployment, &found),
        with_ids(
            json!({
                "kind": sale.kind(),
                "returned": left.to_string(),
                "auction": sale.json(id, deployment.now),
            }),
            [("auctionId", id)],
        ),
    );
    Ok(attach(preview, plan::close(&deployment, id, &sale)?))
}
