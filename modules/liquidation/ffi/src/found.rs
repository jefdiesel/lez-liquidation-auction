//! What became of the accounts the blocks name.
//!
//! Anyone can name thousands of accounts next to a program's id for the price of the bytes, and
//! none of them has to exist. So a name counts for nothing until its account was read. That is
//! done apart from the overview, at a few accounts at a time, and what has no state is dropped.
//! The overview then reads only loans with debt and auctions with something left to sell or claim.

use std::collections::BTreeMap;

use lee_core::account::{AccountId, Actor};
use liquidation_core::{Auction, LiquidationState};
use stablecoin_core::StablecoinState;

use crate::{
    chain::{readable_accounts, Chain, ACCOUNTS_PER_ROUND, UNREACHABLE},
    ids::parse_id,
    overview::auction_status,
    scan::{Cursor, Seen},
    LiquidationResult,
};

/// Settled accounts are kept only in case the chain goes back to before they were.
const MAXIMUM_SETTLED: usize = 2_000;
/// Finished auctions that stay on the list. They never change, so none is read again.
const MAXIMUM_FINISHED: usize = 50;
/// An account that looks empty, or without debt, is believed this many blocks after the last one
/// that named it. The last block's number and the account can be from two nodes, and the second
/// one can be behind the first.
pub const SURE_AFTER: u64 = 10;
/// So many wait for that at most; the ones named first are believed earlier.
const MAXIMUM_DOUBTFUL: usize = 10_000;

/// Which program's states an account was named for.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Kind {
    Position,
    Auction,
}

impl Kind {
    const fn index(self) -> usize {
        match self {
            Self::Position => 0,
            Self::Auction => 1,
        }
    }
}

/// An account the blocks name that was not read since: the first block that named it, the last
/// one, and how many times it could not be read.
pub type Unchecked = BTreeMap<String, (u64, u64, u32)>;

enum Fate {
    /// Nothing of the program is in it.
    Empty,
    /// Something else of the program is, such as the engine, and always will be.
    Other,
    /// Nothing is left to do with it, unless a later block names it again.
    Settled,
    /// The same, and no block can change that.
    Final,
    /// To be read for every overview. The larger ones are read first.
    Listed(u32),
}

/// A state the programs would not have written may panic their own functions. It stays listed, so
/// that the overview counts it.
fn fate(kind: Kind, state: &[u8]) -> Fate {
    std::panic::catch_unwind(|| judge(kind, state)).unwrap_or(Fate::Listed(0))
}

fn judge(kind: Kind, state: &[u8]) -> Fate {
    let size = |amount: u128| amount.checked_ilog2().unwrap_or_default();
    match kind {
        Kind::Position => match borsh::from_slice(state) {
            Ok(StablecoinState::Position(position)) if position.normalized_debt_amount > 0 => {
                Fate::Listed(size(position.normalized_debt_amount))
            }
            Ok(StablecoinState::Position(_)) => Fate::Settled,
            Ok(_) => Fate::Other,
            Err(_) => Fate::Empty,
        },
        Kind::Auction => match borsh::from_slice(state) {
            Ok(LiquidationState::Auction(auction)) => match auction_status(&auction) {
                "finished" => Fate::Final,
                _ => Fate::Listed(size(
                    auction.remaining_debt().max(auction.remaining_collateral()),
                )),
            },
            Ok(
                LiquidationState::House(_)
                | LiquidationState::Ledger(_)
                | LiquidationState::SurplusAuction(_)
                | LiquidationState::DebtAuction(_),
            ) => Fate::Other,
            _ => Fate::Empty,
        },
    }
}

/// What a read found, and between which blocks it was made.
pub(crate) struct Read<'a> {
    pub began: u64,
    pub ended: u64,
    /// `None` when the account could not be read.
    pub state: Option<&'a [u8]>,
}

fn keep_newest(seen: &mut Seen, count: usize) {
    if let Some(excess) = seen.len().checked_sub(count).filter(|excess| *excess > 0) {
        let mut oldest: Vec<(u64, String)> = seen
            .iter()
            .map(|(id, block)| (*block, id.clone()))
            .collect();
        oldest.sort_unstable();
        for (_, id) in oldest.into_iter().take(excess) {
            seen.remove(&id);
        }
    }
}

impl Cursor {
    fn listed(&mut self, kind: Kind) -> &mut Seen {
        match kind {
            Kind::Position => &mut self.positions,
            Kind::Auction => &mut self.auctions,
        }
    }

    /// A block names this account.
    pub(crate) fn name(&mut self, kind: Kind, id: String, block: u64) {
        if let Some(last) = self.listed(kind).get_mut(&id) {
            *last = block;
            return;
        }
        // What only looks like an account.
        if id.bytes().all(|byte| byte == b'0') {
            return;
        }
        let at = kind.index();
        self.settled[at].remove(&id);
        self.doubtful[at].remove(&id);
        if kind == Kind::Auction {
            self.finished.remove(&id);
        }
        self.unchecked[at]
            .entry(id)
            .and_modify(|(_, last, _)| *last = block)
            .or_insert((block, block, 0));
    }

    /// How many named accounts wait for their first read.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.count_unchecked(|tries| tries == 0)
    }

    /// How many named accounts could not be read yet.
    pub(crate) fn unreadable(&self) -> usize {
        self.count_unchecked(|tries| tries > 0)
    }

    /// How many seemed to have nothing and are to be read once more. While there are any, one of
    /// them can be a loan or an auction after all.
    pub(crate) fn unsure(&self) -> usize {
        self.doubtful.iter().map(BTreeMap::len).sum()
    }

    fn count_unchecked(&self, which: impl Fn(u32) -> bool) -> usize {
        self.unchecked
            .iter()
            .flat_map(BTreeMap::values)
            .filter(|(_, _, tries)| which(*tries))
            .count()
    }

    /// Sorts an account by what a read of it found.
    pub(crate) fn sort(&mut self, kind: Kind, id: &str, read: &Read) {
        let at = kind.index();
        let listed = self.listed(kind).get(id).copied();
        let waiting = self.unchecked[at].get(id).map(|(_, last, _)| *last);
        let doubtful = self.doubtful[at].get(id).copied();
        let Some(last) = listed.or(waiting).or(doubtful) else {
            return;
        };
        let Some(state) = read.state else {
            if let Some((_, _, tries)) = self.unchecked[at].get_mut(id) {
                *tries = tries.saturating_add(1);
            }
            return;
        };
        let fate = fate(kind, state);
        // A state can only come with a block that names the account. If the read was from before
        // that block, as from a node that is behind, it says nothing about it. Which node gave the
        // number of the block is not known either, so soon after it there is a second read.
        let read_at = read.began.min(read.ended);
        if matches!(fate, Fate::Empty | Fate::Settled) && read_at < last.saturating_add(SURE_AFTER)
        {
            if listed.is_none() && read_at >= last {
                self.unchecked[at].remove(id);
                self.doubtful[at].insert(id.to_owned(), last);
            }
            return;
        }
        self.unchecked[at].remove(id);
        self.doubtful[at].remove(id);
        self.listed(kind).remove(id);
        self.sizes.remove(id);
        match fate {
            Fate::Listed(size) => {
                self.listed(kind).insert(id.to_owned(), last);
                self.sizes.insert(id.to_owned(), size);
            }
            Fate::Empty | Fate::Other if listed.is_none() => {}
            Fate::Empty | Fate::Other | Fate::Settled | Fate::Final => {
                self.settled[at].insert(id.to_owned(), read_at);
                if matches!(fate, Fate::Final) {
                    self.finished.insert(id.to_owned(), hex::encode(state));
                }
            }
        }
    }

    pub(crate) fn trim(&mut self) {
        for settled in &mut self.settled {
            keep_newest(settled, MAXIMUM_SETTLED);
        }
        for doubtful in &mut self.doubtful {
            keep_newest(doubtful, MAXIMUM_DOUBTFUL);
        }
        let settled = &self.settled[Kind::Auction.index()];
        let mut kept: Seen = self
            .finished
            .keys()
            .map(|id| (id.clone(), settled.get(id).copied().unwrap_or_default()))
            .collect();
        keep_newest(&mut kept, MAXIMUM_FINISHED);
        self.finished.retain(|id, _| kept.contains_key(id));
    }

    /// The blocks after this one are not the chain's any more, nor is what was read from them.
    pub(crate) fn unsettle(&mut self, block: u64) {
        for kind in [Kind::Position, Kind::Auction] {
            let at = kind.index();
            let undone: Vec<String> = self.settled[at]
                .iter()
                .filter(|(_, seen)| **seen > block)
                .map(|(id, _)| id.clone())
                .collect();
            for id in undone {
                self.name(kind, id, block);
            }
            for (first, last, _) in self.unchecked[at].values_mut() {
                *first = block.min(*first);
                *last = block.min(*last);
            }
            for last in self.doubtful[at].values_mut() {
                *last = block.min(*last);
            }
            for last in self.listed(kind).values_mut() {
                *last = block.min(*last);
            }
        }
    }

    pub(crate) fn forget_everything(&mut self) {
        self.positions.clear();
        self.auctions.clear();
        self.unchecked = Default::default();
        self.settled = Default::default();
        self.doubtful = Default::default();
        self.finished.clear();
        self.sizes.clear();
    }

    /// The accounts an overview reads, the largest first.
    pub(crate) fn rows(&self) -> Vec<AccountId> {
        let size = |id: &str| self.sizes.get(id).copied().unwrap_or_default();
        let mut ids: Vec<&String> = self.positions.keys().chain(self.auctions.keys()).collect();
        ids.sort_unstable_by(|a, b| size(b).cmp(&size(a)).then(a.cmp(b)));
        ids.dedup();
        ids.into_iter().filter_map(|id| parse_id(id).ok()).collect()
    }

    /// Every account known as an auction, or that could be one, but for the finished ones whose
    /// state is here. The likely ones first.
    pub(crate) fn auctions_to_read(&self) -> Vec<AccountId> {
        let at = Kind::Auction.index();
        self.auctions
            .keys()
            .chain(self.settled[at].keys())
            .chain(self.unchecked[at].keys())
            .chain(self.doubtful[at].keys())
            .filter(|id| !self.finished.contains_key(*id))
            .filter_map(|id| parse_id(id).ok())
            .collect()
    }

    /// Whether so many were named that some are not known any more.
    pub(crate) fn forgot_auctions(&self) -> bool {
        let at = Kind::Auction.index();
        self.settled[at].len() >= MAXIMUM_SETTLED || self.doubtful[at].len() >= MAXIMUM_DOUBTFUL
    }

    /// As [`Self::unsure`], of the ones named for an auction.
    pub(crate) fn doubtful_auctions(&self) -> usize {
        self.doubtful[Kind::Auction.index()].len()
    }

    pub(crate) fn finished_auctions(&self) -> impl Iterator<Item = (AccountId, Auction)> + '_ {
        self.finished.iter().filter_map(|(id, state)| {
            match borsh::from_slice(&hex::decode(state).ok()?) {
                Ok(LiquidationState::Auction(auction)) => Some((parse_id(id).ok()?, auction)),
                _ => None,
            }
        })
    }
}

/// Reads accounts the blocks name, the ones named first before the others, and then again the ones
/// that seemed to have nothing, while `more` allows, and at least one round of them. What was found
/// is in the cursor, also when this fails.
pub fn check(
    chain: &dyn Chain,
    cursor: &mut Cursor,
    mut more: impl FnMut() -> bool,
) -> LiquidationResult<()> {
    let programs = [
        parse_id(&cursor.stablecoin_program)?,
        parse_id(&cursor.liquidation_program)?,
    ];
    let mut queue: Vec<(u32, u64, Kind, String, AccountId)> = Vec::new();
    for kind in [Kind::Position, Kind::Auction] {
        queue.extend(cursor.unchecked[kind.index()].iter().filter_map(
            |(id, (first, _, tries))| Some((*tries, *first, kind, id.clone(), parse_id(id).ok()?)),
        ));
    }
    queue.sort_unstable();
    if cursor.doubtful.iter().any(|doubtful| !doubtful.is_empty()) {
        let head = chain.last_block()?;
        let mut again: Vec<(u64, Kind, String, AccountId)> = Vec::new();
        for kind in [Kind::Position, Kind::Auction] {
            again.extend(
                cursor.doubtful[kind.index()]
                    .iter()
                    .filter_map(|(id, last)| Some((*last, kind, id.clone(), parse_id(id).ok()?))),
            );
        }
        again.sort_unstable();
        // The ones it is time for, and the newest of the others where there is room: they may
        // have something after all.
        let (due, early): (Vec<_>, Vec<_>) = again
            .into_iter()
            .partition(|(last, ..)| head >= last.saturating_add(SURE_AFTER));
        let room = ACCOUNTS_PER_ROUND.saturating_sub(queue.len().saturating_add(due.len()));
        queue.extend(
            due.into_iter()
                .chain(early.into_iter().rev().take(room))
                .map(|(last, kind, id, account)| (0, last, kind, id, account)),
        );
    }
    for round in queue.chunks(ACCOUNTS_PER_ROUND) {
        let ids: Vec<AccountId> = round.iter().map(|(.., id)| *id).collect();
        let began = chain.last_block()?;
        let accounts = match readable_accounts(chain, &ids) {
            Err(UNREACHABLE) => return Err(UNREACHABLE),
            read => read.unwrap_or_else(|_| vec![None; ids.len()]),
        };
        let ended = chain.last_block()?;
        for ((_, _, kind, name, id), account) in round.iter().zip(&accounts) {
            let actor = Actor::new(*id, programs[kind.index()]);
            cursor.sort(
                *kind,
                name,
                &Read {
                    began,
                    ended,
                    state: account
                        .as_ref()
                        .map(|account| account.data.actor_state(actor.program_account_id).as_ref()),
                },
            );
        }
        cursor.trim();
        if !more() {
            break;
        }
    }
    Ok(())
}
