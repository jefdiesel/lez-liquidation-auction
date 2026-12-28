//! Finding positions and auctions without an account list.
//!
//! A public account's state only changes in a transaction that declares the actor (the account and
//! the program) in its public context, private transactions included. Every block is public, so the
//! 32 bytes in front of each occurrence of a program's id cover every account that ever held a
//! state of that program. Occurrences that are not actors only add accounts with no such state,
//! which reading the account shows.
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
    chain::{Chain, Rpc, TOO_BIG},
    deployment::read_house,
    ids::{hex_id, parse_id},
    LiquidationError, LiquidationResult,
};

const BROKEN_BLOCK: LiquidationError = LiquidationError("block_unavailable");
const MAXIMUM_RANGE: u64 = 512;
const ANCHORS: usize = 32;
const DEFAULT_SECONDS: u64 = 8;

/// Accounts seen with a program, each with the last block that declared it. By hex id.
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
    /// Accounts that may hold a position.
    pub positions: Seen,
    /// Accounts that may hold an auction.
    pub auctions: Seen,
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

    /// Back to the anchor before the last one, or to the start.
    fn rewind(&mut self) {
        self.anchors.pop();
        match self.anchors.last() {
            Some((id, _)) => self.next_block = id.saturating_add(1),
            None => {
                self.next_block = self.start_block;
                // Another chain altogether, such as a testnet that was reset.
                self.positions.clear();
                self.auctions.clear();
            }
        }
    }

    fn read(&mut self, first: u64, blocks: &[Vec<u8>], programs: &[AccountId; 2]) -> Outcome {
        let mut previous = self.anchors.last().map(|(_, hash)| hash.clone());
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
            previous = Some(header.hash);
            for (which, program) in programs.iter().enumerate() {
                found.extend(accounts_before(bytes, *program).map(|account| (which, account, id)));
            }
        }
        let Some(hash) = previous else {
            return Outcome::Broken;
        };
        for (which, account, id) in found {
            let seen = if which == 0 {
                &mut self.positions
            } else {
                &mut self.auctions
            };
            seen.insert(account, id);
        }
        let count = u64::try_from(blocks.len()).unwrap_or(u64::MAX);
        self.next_block = first.saturating_add(count);
        self.anchors.push((self.next_block.saturating_sub(1), hash));
        if self.anchors.len() > ANCHORS {
            self.anchors.remove(0);
        }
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

/// Reads blocks up to the chain's last one while `more` allows, and returns that last block. At
/// least one range is read, so repeated calls always finish. The cursor stays usable when this
/// fails: it only moves over blocks that were read whole.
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
    while cursor.anchors.last().is_some_and(|(id, _)| *id > head) {
        cursor.rewind();
    }
    let mut range = 16;
    while cursor.next_block <= head {
        let first = cursor.next_block;
        let last = first.saturating_add(range).saturating_sub(1).min(head);
        match chain.blocks(first, last) {
            Ok(blocks) => {
                let expected = last.saturating_sub(first).saturating_add(1);
                if u64::try_from(blocks.len()) != Ok(expected) {
                    return Err(BROKEN_BLOCK);
                }
                match cursor.read(first, &blocks, &programs) {
                    Outcome::Read => range = range.saturating_mul(2).min(MAXIMUM_RANGE),
                    Outcome::ChainChanged if cursor.anchors.is_empty() => return Err(BROKEN_BLOCK),
                    Outcome::ChainChanged => cursor.rewind(),
                    Outcome::Broken => return Err(BROKEN_BLOCK),
                }
            }
            Err(TOO_BIG) if last > first => {
                range = last.saturating_sub(first).saturating_add(1) / 2;
                continue;
            }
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
    /// About how long to read before returning. 8 by default.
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
    let started = Instant::now();
    let before = cursor.next_block;
    let outcome = advance(&chain, &mut cursor, || started.elapsed() < budget);
    let (head, error) = match outcome {
        Ok(head) => (head, ""),
        Err(error) if cursor.next_block == before => return Err(error),
        Err(error) => (0, error.0),
    };
    Ok(json!({
        "startBlock": cursor.start_block,
        "scannedTo": cursor.scanned_to(),
        "lastBlock": head,
        "upToDate": error.is_empty() && cursor.next_block > head,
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
            unreachable!("the scan reads no account")
        }
    }

    fn id(byte: u8) -> AccountId {
        AccountId::new([byte; 32])
    }

    fn cursor() -> Cursor {
        Cursor::new(LIQUIDATION, STABLECOIN, 1)
    }

    fn all(chain: &Blocks, cursor: &mut Cursor) -> LiquidationResult<u64> {
        advance(chain, cursor, || true)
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
        assert_eq!(cursor.positions, Seen::from([(hex_id(id(1)), 90)]));
        assert_eq!(cursor.auctions, Seen::from([(hex_id(id(2)), 50)]));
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
        assert_eq!(cursor.positions.len(), 40);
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
        assert_eq!(cursor.positions, Seen::from([(hex_id(id(5)), 26)]));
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
        assert_eq!(cursor.positions, Seen::from([(hex_id(id(6)), 2)]));
        assert_eq!(cursor.scanned_to(), 5);
    }

    #[test]
    fn a_program_id_at_the_very_start_has_no_account_before_it() {
        let bytes = STABLECOIN.into_value();
        assert_eq!(accounts_before(&bytes, STABLECOIN).count(), 0);
    }
}
