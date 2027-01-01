//! Every auction of some positions, the finished ones too: what a person's own liquidations came
//! to.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use lee_core::account::{AccountId, Actor};
use liquidation_core::{compute_auction_pda, Auction, LiquidationState};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    chain::{Chain, Rpc},
    deployment::{read_house, Deployment, Snapshot},
    ids::parse_id,
    overview::{auction_json, row},
    scan::Cursor,
    LiquidationError, LiquidationResult,
};

const MAXIMUM_SECONDS: u64 = 15;
const MAXIMUM_POSITIONS: usize = 200;
/// How many numbers of each position are tried without the blocks, and the most when they are used.
const FIRST_NUMBERS: u64 = 8;
const MAXIMUM_NUMBERS: u64 = 512;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnAuctionsRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    /// From `sync`, `null` before the first.
    #[serde(default)]
    pub cursor: Option<Value>,
    pub position_ids: Vec<String>,
}

pub fn own_auctions(request: OwnAuctionsRequest) -> LiquidationResult {
    let positions = request
        .position_ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<Result<BTreeSet<_>, _>>()?;
    let cursor = request
        .cursor
        .and_then(|cursor| serde_json::from_value(cursor).ok());
    read_own_auctions(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
        cursor.as_ref(),
        &positions,
    )
}

/// [`own_auctions`] on any chain.
///
/// An auction's address comes from the position and a number that the liquidator picks. This
/// repository's module takes the first free one, so those are found without any blocks. Somebody
/// else can pick another: only the blocks show that there is no more, and `coverage` says so.
pub fn read_own_auctions(
    chain: &dyn Chain,
    program: AccountId,
    cursor: Option<&Cursor>,
    positions: &BTreeSet<AccountId>,
) -> LiquidationResult {
    if positions.len() > MAXIMUM_POSITIONS {
        return Err(LiquidationError("too_many_positions"));
    }
    // A scan of another deployment says nothing about this one.
    let cursor = cursor.filter(|cursor| parse_id(&cursor.liquidation_program) == Ok(program));
    let house = read_house(chain, program)?;
    let started = Instant::now();
    let budget = Duration::from_secs(MAXIMUM_SECONDS);
    let mut numbers = FIRST_NUMBERS;
    let (known, snapshot) = loop {
        let mut ids = Vec::new();
        let mut once = BTreeSet::new();
        let guessed = positions.iter().flat_map(|position| {
            (0..numbers).map(|number| compute_auction_pda(program, *position, number))
        });
        ids.extend(guessed.filter(|id| once.insert(*id)));
        // The blocks don't say whose an auction is: each one that isn't known yet is read.
        let named = cursor.map(Cursor::auctions_to_read).unwrap_or_default();
        ids.extend(named.into_iter().filter(|id| once.insert(*id)));
        let snapshot =
            Snapshot::read_rows(chain, &Deployment::accounts(program, &house), &ids, || {
                started.elapsed() < budget
            })?;
        let full = positions.iter().any(|position| {
            (0..numbers).all(|number| {
                let id = compute_auction_pda(program, *position, number);
                decode(&snapshot, program, id).is_some()
            })
        });
        if !full || numbers >= MAXIMUM_NUMBERS || started.elapsed() >= budget {
            break (ids, snapshot);
        }
        numbers = numbers.saturating_mul(4);
    };
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;

    let mut unread = known.iter().filter(|id| !snapshot.has(**id)).count();
    let mut found: BTreeMap<AccountId, Auction> = cursor
        .into_iter()
        .flat_map(Cursor::finished_auctions)
        .collect();
    for id in known {
        if let Some(auction) = decode(&snapshot, program, id) {
            found.insert(id, auction);
        }
    }
    found.retain(|_, auction| positions.contains(&auction.position));
    let mut auctions = Vec::new();
    for (id, auction) in found {
        match row(|| auction_json(id, &auction, deployment.now)) {
            Some(shown) => auctions.push((auction.opened_at, auction.nonce, shown)),
            None => unread = unread.saturating_add(1),
        }
    }
    auctions.sort_by_key(|(opened_at, number, _)| (*opened_at, *number));

    let coverage = match cursor {
        None => "not_scanned",
        Some(cursor) if cursor.next_block <= snapshot.block.max(snapshot.ended) => "scanning",
        Some(cursor) if snapshot.block.min(snapshot.ended) < cursor.scanned_to() => "node_behind",
        Some(_) if unread > 0 => "accounts_unread",
        Some(cursor) if cursor.forgot_auctions() => "accounts_left_out",
        Some(_) => "complete",
    };
    Ok(json!({
        "block": snapshot.block,
        "chainTime": deployment.now.to_string(),
        "scannedTo": cursor.map(Cursor::scanned_to).unwrap_or_default(),
        "coverage": coverage,
        "unread": unread,
        "doubtful": cursor.map(Cursor::doubtful_auctions).unwrap_or_default(),
        // The newest first.
        "auctions": auctions.into_iter().rev().map(|(.., shown)| shown).collect::<Vec<_>>(),
    }))
}

fn decode(snapshot: &Snapshot, program: AccountId, id: AccountId) -> Option<Auction> {
    match borsh::from_slice(snapshot.state(Actor::new(id, program))) {
        Ok(LiquidationState::Auction(auction)) => Some(auction),
        _ => None,
    }
}
