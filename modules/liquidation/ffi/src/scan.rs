//! Finding positions and auctions without an account list.
//!
//! A public account's state only changes in a transaction that declares the actor (the account and
//! the program) in its public context, private transactions included. Every block is public, so the
//! 32 bytes in front of each occurrence of a program's id cover every account that ever held a
//! state of that program. Occurrences that are not actors only add accounts with no such state,
//! which reading the account shows: `found.rs`.
//!
//! A private account is never declared: only commitments of it are in a block. Its position is not
//! found here; `overview` shows the debt that no listed position accounts for.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use lee_core::account::AccountId;
use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    chain::{Chain, Rpc, TOO_BIG, TOO_SLOW, UNREACHABLE},
    deployment::read_house,
    found::{check, Kind, Unchecked},
    ids::{hex_id, parse_id},
    LiquidationError, LiquidationResult,
};

const BROKEN_BLOCK: LiquidationError = LiquidationError("block_unavailable");
const FIRST_RANGE: u64 = 16;
const MAXIMUM_RANGE: u64 = 512;
/// A range that took longer isn't followed by a larger one: it might not come in time, and then
/// everything it brought is thrown away.
const COMFORTABLE: Duration = Duration::from_secs(4);
/// The newest anchors are all kept, older ones ever further apart, and the first one always.
const NEWEST_ANCHORS: usize = 16;
/// With so many accounts to look at first, no more blocks are read.
const MAXIMUM_WAITING: usize = 10_000;
const DEFAULT_SECONDS: u64 = 8;

/// Accounts named with a program, each with the last block that declared it. By hex id.
pub type Seen = BTreeMap<String, u64>;

/// How far the blocks were read, and what was in them.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub liquidation_program: String,
    pub stablecoin_program: String,
    pub start_block: u64,
    /// The next block to read.
    pub next_block: u64,
    /// Ids and hashes of read blocks, to notice a chain that changed.
    anchors: Vec<(u64, String)>,
    /// Loans: every overview reads these.
    pub positions: Seen,
    /// Auctions with something left to sell or to claim, the same.
    pub auctions: Seen,
    /// Accounts named for a position or an auction that were not read yet.
    #[serde(default)]
    pub(crate) unchecked: [Unchecked; 2],
    /// Accounts that seemed to have nothing when they were read, soon after the block here, the
    /// last one that named them.
    #[serde(default)]
    pub(crate) doubtful: [Seen; 2],
    /// Positions without debt, finished auctions and closed accounts, each with the block it was
    /// seen in. Only a block that names one again makes it worth another read.
    #[serde(default)]
    pub(crate) settled: [Seen; 2],
    /// The newest finished auctions, as they will always be.
    #[serde(default)]
    pub(crate) finished: BTreeMap<String, String>,
    /// How large each listed debt or auction is, in bits.
    #[serde(default)]
    pub(crate) sizes: BTreeMap<String, u32>,
    /// How many blocks to ask for next, found out by asking; 0 for the first time.
    #[serde(default)]
    pace: u64,
}

impl Cursor {
    #[must_use]
    pub fn new(liquidation: AccountId, stablecoin: AccountId, start_block: u64) -> Self {
        Self {
            liquidation_program: hex_id(liquidation),
            stablecoin_program: hex_id(stablecoin),
            start_block: start_block.max(1),
            next_block: start_block.max(1),
            ..Self::default()
        }
    }

    /// The last block read; 0 before the first.
    #[must_use]
    pub fn scanned_to(&self) -> u64 {
        if self.next_block <= self.start_block {
            0
        } else {
            self.next_block.saturating_sub(1)
        }
    }

    /// Back to the newest anchor the chain still has, or to the start. `false` if that is the
    /// newest one there is.
    fn rewind(&mut self, chain: &dyn Chain, head: u64) -> LiquidationResult<bool> {
        let mut kept = self.anchors.len();
        while let Some((id, hash)) = kept.checked_sub(1).and_then(|last| self.anchors.get(last)) {
            if *id <= head && has_block(chain, *id, hash)? {
                break;
            }
            kept = kept.saturating_sub(1);
        }
        if kept == self.anchors.len() {
            return Ok(false);
        }
        self.anchors.truncate(kept);
        if let Some((id, _)) = self.anchors.last() {
            self.next_block = id.saturating_add(1);
            self.unsettle(*id);
        } else {
            // Another chain altogether, such as a testnet that was reset.
            self.next_block = self.start_block;
            self.forget_everything();
        }
        Ok(true)
    }

    fn anchor(&mut self, id: u64, hash: String) {
        self.anchors.push((id, hash));
        // One goes if the gap it leaves is at most an eighth of the way to the newest block.
        let mut at = self.anchors.len().saturating_sub(NEWEST_ANCHORS);
        while at > 1 {
            at -= 1;
            if let Some([(older, _), _, (newer, _)]) = self.anchors.get(at - 1..at + 2) {
                if newer.saturating_sub(*older) <= id.saturating_sub(*newer) / 8 {
                    self.anchors.remove(at);
                }
            }
        }
    }

    fn read(&mut self, first: u64, blocks: &[Vec<u8>], programs: &[AccountId; 2]) -> Outcome {
        let mut previous = self.anchors.last().map(|(_, hash)| hash.clone());
        // The first block of all is an anchor too: any later head can be held against it.
        let mut start = None;
        let mut found = Vec::new();
        for (id, bytes) in (first..).zip(blocks) {
            let Some(header) = Header::parse(bytes) else {
                return Outcome::Broken;
            };
            if header.id != id {
                return Outcome::Broken;
            }
            if previous.is_some_and(|hash| hash != header.previous) {
                return Outcome::ChainChanged;
            }
            if self.anchors.is_empty() && id == first {
                start = Some(header.hash.clone());
            }
            previous = Some(header.hash);
            for (kind, program) in [Kind::Position, Kind::Auction].iter().zip(programs) {
                found.extend(accounts_before(bytes, *program).map(|account| (*kind, account, id)));
            }
        }
        let Some(hash) = previous else {
            return Outcome::Broken;
        };
        for (kind, account, id) in found {
            self.name(kind, account, id);
        }
        let count = u64::try_from(blocks.len()).unwrap_or(u64::MAX);
        self.next_block = first.saturating_add(count);
        if let Some(start) = start.filter(|_| count > 1) {
            self.anchor(first, start);
        }
        self.anchor(self.next_block.saturating_sub(1), hash);
        Outcome::Read
    }
}

enum Outcome {
    Read,
    ChainChanged,
    Broken,
}

struct Header {
    id: u64,
    previous: String,
    hash: String,
}

impl Header {
    /// `BlockHeader` in Borsh: the id, the hash before, the hash, the timestamp.
    fn parse(block: &[u8]) -> Option<Self> {
        let (id, rest) = block.split_first_chunk::<8>()?;
        let (previous, rest) = rest.split_first_chunk::<32>()?;
        let (hash, _) = rest.split_first_chunk::<32>()?;
        Some(Self {
            id: u64::from_le_bytes(*id),
            previous: hex::encode(previous),
            hash: hex::encode(hash),
        })
    }
}

/// The 32 bytes in front of each occurrence of `program`: an `Actor` is its account id, then its
/// program's.
fn accounts_before(block: &[u8], program: AccountId) -> impl Iterator<Item = String> + '_ {
    let program = program.into_value();
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(at) = block
            .get(from..)
            .and_then(|rest| memmem::find(rest, &program))
        {
            let at = from.checked_add(at)?;
            from = at.checked_add(1)?;
            if let Some(account) = at.checked_sub(32).and_then(|start| block.get(start..at)) {
                return Some(hex::encode(account));
            }
        }
        None
    })
}

fn has_block(chain: &dyn Chain, id: u64, hash: &str) -> LiquidationResult<bool> {
    match chain.blocks(id, id)?.as_slice() {
        [block] => Header::parse(block)
            .filter(|header| header.id == id)
            .map(|header| header.hash == hash)
            .ok_or(BROKEN_BLOCK),
        _ => Err(BROKEN_BLOCK),
    }
}

/// Reads blocks up to the chain's last one while `more` allows, and returns that last block. At
/// least one range is read, unless there are too many accounts to look at first, so repeated calls
/// with [`crate::check`] in between always finish. The cursor stays usable when this fails: it only
/// moves over blocks that were read whole.
///
/// A last block before the ones already read is the answer of a node that is behind. Only a block
/// that is another one than before says that the chain itself went back.
pub fn advance(
    chain: &dyn Chain,
    cursor: &mut Cursor,
    mut more: impl FnMut() -> bool,
) -> LiquidationResult<u64> {
    let head = chain.last_block()?;
    if cursor.start_block > head {
        // A wrong setting, or a testnet that was reset.
        return Err(LiquidationError("start_block_ahead_of_chain"));
    }
    let programs = [
        parse_id(&cursor.stablecoin_program)?,
        parse_id(&cursor.liquidation_program)?,
    ];
    if cursor.next_block > head.saturating_add(1) {
        let known = cursor.anchors.iter().rev().find(|(id, _)| *id <= head);
        match known {
            Some((id, hash)) if !has_block(chain, *id, hash)? => {
                cursor.rewind(chain, head)?;
            }
            _ => return Ok(head),
        }
    }
    if cursor.pace == 0 {
        cursor.pace = FIRST_RANGE;
    }
    while cursor.next_block <= head && cursor.waiting() < MAXIMUM_WAITING {
        let first = cursor.next_block;
        let last = first
            .saturating_add(cursor.pace)
            .saturating_sub(1)
            .min(head);
        let asked = Instant::now();
        match chain.blocks(first, last) {
            Ok(blocks) => {
                let slow = asked.elapsed() > COMFORTABLE;
                let expected = last.saturating_sub(first).saturating_add(1);
                if u64::try_from(blocks.len()) != Ok(expected) {
                    return Err(BROKEN_BLOCK);
                }
                match cursor.read(first, &blocks, &programs) {
                    Outcome::Read if slow => cursor.pace = (cursor.pace / 2).max(1),
                    Outcome::Read => cursor.pace = cursor.pace.saturating_mul(2).min(MAXIMUM_RANGE),
                    Outcome::ChainChanged if cursor.anchors.is_empty() => return Err(BROKEN_BLOCK),
                    Outcome::ChainChanged => {
                        // Its blocks don't follow each other, or this node has yet others.
                        if !cursor.rewind(chain, head)? {
                            return Err(BROKEN_BLOCK);
                        }
                    }
                    Outcome::Broken => return Err(BROKEN_BLOCK),
                }
            }
            Err(TOO_BIG) if last > first => {
                cursor.pace = last.saturating_sub(first).saturating_add(1) / 2;
                continue;
            }
            // A slow connection, or blocks with whole programs in them. Straight to one block: each
            // try takes as long as the last.
            Err(TOO_SLOW) if last > first => {
                cursor.pace = 1;
                continue;
            }
            Err(TOO_SLOW) => return Err(UNREACHABLE),
            // One block that can't be read is a hole, never skipped.
            Err(TOO_BIG) => return Err(BROKEN_BLOCK),
            Err(error) => return Err(error),
        }
        if !more() {
            break;
        }
    }
    Ok(head)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub start_block: u64,
    /// What the previous call returned, `null` for the first.
    #[serde(default)]
    pub cursor: Option<Value>,
    /// About how long to read blocks before returning, and then accounts they name. 8 by default.
    #[serde(default)]
    pub seconds: Option<u64>,
}

/// Continues the scan. An error after some progress is reported beside the new cursor, so that
/// nothing is read twice.
pub fn sync(request: SyncRequest) -> LiquidationResult {
    let chain = Rpc::new(&request.sequencer)?;
    let program = parse_id(&request.liquidation_program_id)?;
    let fresh = |stablecoin| Cursor::new(program, stablecoin, request.start_block);
    // A cursor of another deployment, or one that doesn't parse, starts over.
    let saved = request
        .cursor
        .and_then(|cursor| serde_json::from_value::<Cursor>(cursor).ok())
        .filter(|cursor| {
            cursor.liquidation_program == hex_id(program)
                && cursor.start_block == request.start_block.max(1)
        });
    let mut cursor = match saved {
        Some(cursor) => cursor,
        None => fresh(read_house(&chain, program)?.host_program_id),
    };
    let budget = Duration::from_secs(request.seconds.unwrap_or(DEFAULT_SECONDS));
    let before = cursor.clone();
    let started = Instant::now();
    let read = advance(&chain, &mut cursor, || started.elapsed() < budget);
    let started = Instant::now();
    // The accounts are worth a try also when a block can't be read.
    let checked = check(&chain, &mut cursor, || started.elapsed() < budget);
    let (head, error) = match (read, checked) {
        (Ok(head), Ok(())) => (head, ""),
        (Err(error), _) | (_, Err(error)) if cursor == before => return Err(error),
        (Ok(head), Err(error)) => (head, error.0),
        (Err(error), _) => (cursor.scanned_to(), error.0),
    };
    let behind = head < cursor.scanned_to();
    Ok(json!({
        "startBlock": cursor.start_block,
        "scannedTo": cursor.scanned_to(),
        "lastBlock": head,
        "upToDate": error.is_empty() && !behind && cursor.next_block > head,
        "behind": behind,
        "unchecked": cursor.waiting(),
        "scanError": error,
        "cursor": cursor,
    }))
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use lee_core::account::{Account, Actor};

    use super::*;

    const STABLECOIN: AccountId = AccountId::new([0xA1; 32]);
    const LIQUIDATION: AccountId = AccountId::new([0xB2; 32]);

    /// Blocks from 1 up. The first hash byte tells forks apart.
    struct Blocks {
        fork: Cell<u8>,
        forked_at: Cell<u64>,
        actors: RefCell<BTreeMap<u64, Vec<Actor>>>,
        head: Cell<u64>,
        largest: u64,
        unreadable: Option<u64>,
        /// More blocks than this take too long.
        quick: u64,
        requests: RefCell<Vec<(u64, u64)>>,
    }

    impl Blocks {
        fn new(head: u64) -> Self {
            Self {
                fork: Cell::new(0),
                forked_at: Cell::new(u64::MAX),
                actors: RefCell::default(),
                head: Cell::new(head),
                largest: u64::MAX,
                unreadable: None,
                quick: u64::MAX,
                requests: RefCell::default(),
            }
        }

        fn declare(&self, block: u64, actor: Actor) {
            self.actors
                .borrow_mut()
                .entry(block)
                .or_default()
                .push(actor);
        }

        fn hash(&self, id: u64) -> [u8; 32] {
            let mut hash = [0; 32];
            hash[..8].copy_from_slice(&id.to_le_bytes());
            hash[31] = if id >= self.forked_at.get() {
                self.fork.get()
            } else {
                0
            };
            hash
        }
    }

    impl Chain for Blocks {
        fn last_block(&self) -> LiquidationResult<u64> {
            Ok(self.head.get())
        }

        fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
            self.requests.borrow_mut().push((first, last));
            if last - first + 1 > self.quick {
                return Err(TOO_SLOW);
            }
            if last - first + 1 > self.largest
                || self
                    .unreadable
                    .is_some_and(|id| (first..=last).contains(&id))
            {
                return Err(TOO_BIG);
            }
            Ok((first..=last)
                .map(|id| {
                    let mut block = id.to_le_bytes().to_vec();
                    block.extend(self.hash(id - 1));
                    block.extend(self.hash(id));
                    block.extend([7; 13]);
                    for actor in self.actors.borrow().get(&id).into_iter().flatten() {
                        block.extend(borsh::to_vec(actor).expect("an actor encodes"));
                    }
                    block
                })
                .collect())
        }

        fn accounts(&self, _: &[AccountId]) -> LiquidationResult<Vec<Account>> {
            unreachable!("the scan of the blocks reads no account")
        }
    }

    fn id(byte: u8) -> AccountId {
        AccountId::new([byte; 32])
    }

    fn cursor() -> Cursor {
        Cursor::new(LIQUIDATION, STABLECOIN, 1)
    }

    /// What the blocks named and nobody read yet, with the last block that named it.
    fn named(cursor: &Cursor, kind: usize) -> Seen {
        cursor.unchecked[kind]
            .iter()
            .map(|(id, (_, last, _))| (id.clone(), *last))
            .collect()
    }

    fn all(chain: &Blocks, cursor: &mut Cursor) -> LiquidationResult<u64> {
        advance(chain, cursor, || true)
    }

    #[test]
    fn a_slow_connection_is_asked_for_fewer_blocks() {
        let mut chain = Blocks::new(40);
        chain.quick = 3;
        let mut cursor = cursor();
        // One range a call, as when the time is up: it still gets on.
        for _ in 0..20 {
            advance(&chain, &mut cursor, || false).expect("the blocks can be read");
        }
        assert_eq!(cursor.scanned_to(), 30);
        let first = [(1, 16), (1, 1), (2, 3), (4, 7), (4, 4), (5, 6)];
        assert_eq!(chain.requests.borrow()[..6], first);
        all(&chain, &mut cursor).expect("the blocks can be read");
        assert_eq!(cursor.scanned_to(), 40);

        chain.quick = 0;
        chain.head.set(41);
        assert_eq!(all(&chain, &mut cursor), Err(UNREACHABLE));
        assert_eq!(cursor.scanned_to(), 40);
    }

    #[test]
    fn declared_actors_of_both_programs_are_found_with_their_last_block() {
        let chain = Blocks::new(100);
        chain.declare(3, Actor::new(id(1), STABLECOIN));
        chain.declare(90, Actor::new(id(1), STABLECOIN));
        chain.declare(50, Actor::new(id(2), LIQUIDATION));
        chain.declare(51, Actor::new(id(3), id(9)));
        let mut cursor = cursor();
        assert_eq!(all(&chain, &mut cursor), Ok(100));
        assert_eq!(named(&cursor, 0), Seen::from([(hex_id(id(1)), 90)]));
        assert_eq!(named(&cursor, 1), Seen::from([(hex_id(id(2)), 50)]));
        assert_eq!(cursor.scanned_to(), 100);
        // Every block was asked for once.
        let requests = chain.requests.borrow();
        assert_eq!(requests.first(), Some(&(1, 16)));
        assert!(requests.windows(2).all(|pair| pair[1].0 == pair[0].1 + 1));
    }

    #[test]
    fn an_oversized_range_is_halved_and_no_block_is_missed() {
        let mut chain = Blocks::new(40);
        chain.largest = 3;
        for block in 1..=40 {
            chain.declare(block, Actor::new(id(block as u8), STABLECOIN));
        }
        let mut cursor = cursor();
        assert_eq!(all(&chain, &mut cursor), Ok(40));
        assert_eq!(cursor.waiting(), 40);
    }

    #[test]
    fn a_block_that_cannot_be_read_stops_the_scan_in_front_of_it() {
        let mut chain = Blocks::new(40);
        chain.unreadable = Some(21);
        let mut cursor = cursor();
        assert_eq!(all(&chain, &mut cursor), Err(BROKEN_BLOCK));
        assert_eq!(cursor.scanned_to(), 20);
    }

    #[test]
    fn it_stops_when_told_and_continues_where_it_was() {
        let chain = Blocks::new(100);
        let mut cursor = cursor();
        assert_eq!(advance(&chain, &mut cursor, || false), Ok(100));
        assert_eq!(cursor.scanned_to(), 16);
        // Through JSON, as the adapter keeps it.
        let text = serde_json::to_string(&cursor).expect("it encodes");
        let mut cursor: Cursor = serde_json::from_str(&text).expect("it decodes");
        assert_eq!(all(&chain, &mut cursor), Ok(100));
        assert_eq!(cursor.scanned_to(), 100);
    }

    #[test]
    fn a_fork_is_read_again_from_before_it() {
        let chain = Blocks::new(20);
        let mut cursor = cursor();
        all(&chain, &mut cursor).expect("the first scan");
        chain.head.set(30);
        all(&chain, &mut cursor).expect("the second scan");
        // Blocks 25 and up are replaced, and one now opens a position.
        chain.fork.set(1);
        chain.forked_at.set(25);
        chain.declare(26, Actor::new(id(5), STABLECOIN));
        chain.head.set(31);
        assert_eq!(all(&chain, &mut cursor), Ok(31));
        assert_eq!(cursor.scanned_to(), 31);
        assert_eq!(named(&cursor, 0), Seen::from([(hex_id(id(5)), 26)]));
    }

    #[test]
    fn a_reset_chain_starts_over_without_the_old_accounts() {
        let chain = Blocks::new(100);
        chain.declare(60, Actor::new(id(1), STABLECOIN));
        let mut cursor = cursor();
        all(&chain, &mut cursor).expect("the first scan");
        chain.fork.set(1);
        chain.forked_at.set(0);
        chain.actors.borrow_mut().clear();
        chain.declare(2, Actor::new(id(6), STABLECOIN));
        chain.head.set(5);
        assert_eq!(all(&chain, &mut cursor), Ok(5));
        assert_eq!(named(&cursor, 0), Seen::from([(hex_id(id(6)), 2)]));
        assert_eq!(cursor.scanned_to(), 5);
    }

    #[test]
    fn a_node_that_is_behind_costs_nothing_that_was_found() {
        for (behind, per_sync) in [
            (1, 1),
            (5, 1),
            (31, 1),
            (33, 1),
            (900, 1),
            (1_000, 7),
            (1_099, 100),
        ] {
            let chain = Blocks::new(1_000);
            chain.declare(60, Actor::new(id(1), STABLECOIN));
            let mut cursor = cursor();
            all(&chain, &mut cursor).expect("the first scan");
            for head in (1_001..=1_100).filter(|head| head % per_sync == 0) {
                chain.head.set(head);
                all(&chain, &mut cursor).expect("a later scan");
            }
            let before = cursor.clone();
            chain.head.set(1_100 - behind);
            chain.requests.borrow_mut().clear();
            assert_eq!(all(&chain, &mut cursor), Ok(1_100 - behind));
            assert!(cursor == before, "{behind} blocks behind");
            // One block tells it from a chain that went back.
            assert!(chain.requests.borrow().iter().all(|(a, b)| a == b));
            assert!(chain.requests.borrow().len() <= 1);
            chain.head.set(1_103);
            assert_eq!(all(&chain, &mut cursor), Ok(1_103));
            assert_eq!(
                chain.requests.borrow().last(),
                Some(&(before.next_block, 1_103))
            );
        }
    }

    #[test]
    fn an_old_fork_is_found_from_the_anchors_that_are_left() {
        let chain = Blocks::new(1);
        let mut cursor = cursor();
        for head in 1..=3_000 {
            chain.head.set(head);
            all(&chain, &mut cursor).expect("a scan");
        }
        assert!(cursor.anchors.len() < 90, "{}", cursor.anchors.len());
        assert_eq!(cursor.anchors.first().map(|(id, _)| *id), Some(1));
        // However far back it is, at most about an eighth more than what changed is read again.
        for back in [3_u64, 100, 1_000, 2_900] {
            let mut cursor = cursor.clone();
            chain.fork.set(1);
            chain.forked_at.set(3_000 - back);
            chain.head.set(3_001);
            chain.requests.borrow_mut().clear();
            assert_eq!(all(&chain, &mut cursor), Ok(3_001));
            let read = chain.requests.borrow();
            let first = read.iter().filter(|(a, b)| a < b).map(|(a, _)| *a);
            let lowest = first.min().expect("blocks were read again");
            assert!(lowest <= 3_000 - back);
            assert!(
                lowest + back * 5 / 4 + 20 > 3_000 - back,
                "{lowest}, {back}"
            );
        }
    }

    /// A cursor saved before the accounts were read apart from the overview.
    #[test]
    fn an_older_cursor_is_continued() {
        let saved = json!({
            "liquidationProgram": hex_id(LIQUIDATION), "stablecoinProgram": hex_id(STABLECOIN),
            "startBlock": 1, "nextBlock": 101,
            "anchors": [[100, hex::encode(Blocks::new(1).hash(100))]],
            "positions": {hex_id(id(1)): 90}, "auctions": {hex_id(id(2)): 50},
        });
        let mut cursor: Cursor = serde_json::from_value(saved).expect("it decodes");
        let chain = Blocks::new(120);
        assert_eq!(all(&chain, &mut cursor), Ok(120));
        assert_eq!(chain.requests.borrow().as_slice(), [(101, 116), (117, 120)]);
        assert_eq!(cursor.positions, Seen::from([(hex_id(id(1)), 90)]));
        // With no anchor low enough to tell, it waits.
        chain.head.set(60);
        assert_eq!(all(&chain, &mut cursor), Ok(60));
        assert_eq!(cursor.scanned_to(), 120);
    }

    #[test]
    fn no_more_blocks_are_read_while_too_many_accounts_wait() {
        let chain = Blocks::new(60);
        for block in 1..=60_u8 {
            for n in 0..500_u32 {
                let mut bytes = [block; 32];
                bytes[..4].copy_from_slice(&n.to_le_bytes());
                chain.declare(
                    u64::from(block),
                    Actor::new(AccountId::new(bytes), STABLECOIN),
                );
            }
        }
        let mut cursor = cursor();
        assert_eq!(all(&chain, &mut cursor), Ok(60));
        assert_eq!(cursor.scanned_to(), 48);
        assert!(cursor.waiting() >= 24_000);
        cursor.unchecked[0].clear();
        assert_eq!(all(&chain, &mut cursor), Ok(60));
        assert_eq!(cursor.scanned_to(), 60);
    }

    #[test]
    fn a_program_id_at_the_very_start_has_no_account_before_it() {
        let bytes = STABLECOIN.into_value();
        assert_eq!(accounts_before(&bytes, STABLECOIN).count(), 0);
    }
}
