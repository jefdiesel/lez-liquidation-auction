//! One liquidation program, the stablecoin it was initialized for, and their state at one block.

use std::collections::BTreeMap;

use clock_core::{clock_actor, ClockAccountData};
use lee_core::account::{Account, AccountId, Actor};
use liquidation_core::{
    auction::{starting_price, QuoteDirection},
    compute_house_pda, compute_ledger_pda, House, Ledger, LiquidationState,
};
use serde::Deserialize;
use serde_json::{json, Value};
use stablecoin_core::{
    bound_redemption_price,
    controller::RATE_DELTA_CLAMP,
    math::{
        compute_current_accumulated_rate, compute_current_redemption_price_wide, FIXED_POINT_ONE,
    },
    Engine, LiquidationConfig, StablecoinState,
};
use token_core::{TokenHolding, TokenState};
use twap_oracle_core::{OraclePrice, OracleState};

use crate::{
    chain::{readable_accounts, Chain, Rpc, ACCOUNTS_PER_ROUND, UNREACHABLE},
    ids::{parse_id, with_ids},
    overview::scaled,
    LiquidationError, LiquidationResult,
};

/// How long from now a preview's bounds hold. Blocks can take ten minutes and more.
pub(crate) const LATER_MILLISECONDS: u64 = 60 * 60 * 1_000;

/// How far ahead of the last block this device's clock counts, as in the stablecoin module: a clock
/// that is wrong by years can't be told from a pause, and then widens every bound by a day only.
const MAXIMUM_DEVICE_LEAD_MILLISECONDS: u64 = 24 * 60 * 60 * 1_000;

/// Accounts read while no block was added, so that amounts of different accounts add up.
pub(crate) struct Snapshot {
    /// No account was read before this block.
    pub block: u64,
    /// The last block when the reading ended. The same one, unless it is [`Self::read_rows`]'s.
    pub ended: u64,
    device_time: u64,
    accounts: BTreeMap<AccountId, Account>,
}

/// How often a read starts again because a block came meanwhile.
const TRIES: usize = 4;

impl Snapshot {
    pub fn read(chain: &dyn Chain, ids: &[AccountId]) -> LiquidationResult<Self> {
        let mut before = chain.last_block()?;
        for _ in 0..TRIES {
            let accounts = chain.accounts(ids)?;
            let block = chain.last_block()?;
            if block == before {
                return Ok(Self {
                    block,
                    ended: block,
                    device_time: chain.device_time(),
                    accounts: ids.iter().copied().zip(accounts).collect(),
                });
            }
            before = block;
        }
        Err(LiquidationError("chain_moved_while_reading"))
    }

    /// `ids`, and as many of `rows` as can be read while `more` allows, the first ones first. Any
    /// number of rows gives a result: if blocks keep coming, one that is from several of them, and
    /// of all tries the one that read the most.
    pub fn read_rows(
        chain: &dyn Chain,
        ids: &[AccountId],
        rows: &[AccountId],
        mut more: impl FnMut() -> bool,
    ) -> LiquidationResult<Self> {
        let mut tries = 1;
        let mut best: Option<Self> = None;
        loop {
            let block = chain.last_block()?;
            let known = chain.accounts(ids)?;
            let mut accounts = BTreeMap::new();
            let mut in_time = true;
            for round in rows.chunks(ACCOUNTS_PER_ROUND) {
                in_time = in_time && more();
                if !in_time {
                    break;
                }
                // `ids` were just read, so an error is about these accounts, unless the network
                // has gone since.
                match readable_accounts(chain, round) {
                    Ok(read) => accounts.extend(
                        round
                            .iter()
                            .copied()
                            .zip(read)
                            .filter_map(|(id, account)| Some((id, account?))),
                    ),
                    Err(UNREACHABLE) => return Err(UNREACHABLE),
                    Err(_) => {}
                }
            }
            accounts.extend(ids.iter().copied().zip(known));
            let ended = chain.last_block()?;
            let read = Self {
                block,
                ended,
                device_time: chain.device_time(),
                accounts,
            };
            let fullest = match best.take() {
                Some(best) if best.accounts.len() > read.accounts.len() => best,
                _ => read,
            };
            if ended == block || tries == TRIES || !in_time || !more() {
                return Ok(fullest);
            }
            best = Some(fullest);
            tries += 1;
        }
    }

    /// Whether every account is from the same block.
    pub fn is_whole(&self) -> bool {
        self.block == self.ended
    }

    pub fn has(&self, id: AccountId) -> bool {
        self.accounts.contains_key(&id)
    }

    pub fn state(&self, actor: Actor) -> &[u8] {
        self.accounts.get(&actor.account_id).map_or(&[], |account| {
            account.data.actor_state(actor.program_account_id).as_ref()
        })
    }

    pub fn holding(&self, actor: Actor) -> Option<TokenHolding> {
        match borsh::from_slice(self.state(actor)) {
            Ok(TokenState::Holding(holding)) => Some(holding),
            Ok(TokenState::Definition(_)) | Err(_) => None,
        }
    }
}

/// The house never changes once it is initialized.
pub(crate) fn read_house(chain: &dyn Chain, program: AccountId) -> LiquidationResult<House> {
    let accounts = chain.accounts(&[compute_house_pda(program)])?;
    decode_house(state_of(accounts.first(), program))
}

/// The house and the ledger beside it. A deployment from before the ledger has none, and never
/// will: both are written by the same message, once.
pub(crate) fn read_house_and_ledger(
    chain: &dyn Chain,
    program: AccountId,
) -> LiquidationResult<(House, Option<Ledger>)> {
    let accounts = chain.accounts(&[compute_house_pda(program), compute_ledger_pda(program)])?;
    Ok((
        decode_house(state_of(accounts.first(), program))?,
        decode_ledger(state_of(accounts.get(1), program))?,
    ))
}

fn state_of(account: Option<&Account>, program: AccountId) -> &[u8] {
    account
        .map(|account| account.data.actor_state(program).as_ref())
        .unwrap_or_default()
}

fn decode_house(state: &[u8]) -> LiquidationResult<House> {
    if state.is_empty() {
        return Err(LiquidationError("not_initialized"));
    }
    match borsh::from_slice(state) {
        // The clock is a program of every network, and none for tokens.
        Ok(LiquidationState::House(house))
            if house.token_program_id == clock_actor().program_account_id =>
        {
            Err(crate::pins::NOT_KNOWN)
        }
        Ok(LiquidationState::House(house)) => Ok(house),
        _ => Err(LiquidationError("invalid_house_data")),
    }
}

/// One that can't be read is an error and not a missing one: a bid that ends short has to declare
/// it.
fn decode_ledger(state: &[u8]) -> LiquidationResult<Option<Ledger>> {
    if state.is_empty() {
        return Ok(None);
    }
    match borsh::from_slice(state) {
        Ok(LiquidationState::Ledger(ledger)) => Ok(Some(ledger)),
        _ => Err(LiquidationError("invalid_ledger_data")),
    }
}

/// Why no position can be liquidated, or a request would be refused: a stable code and the words
/// of the program where it has any.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Refusal(pub &'static str, pub &'static str);

impl Refusal {
    pub fn json(self) -> Value {
        json!({"code": self.0, "message": self.1})
    }
}

pub(crate) fn refusals(list: &[Refusal]) -> Value {
    list.iter().map(|refusal| refusal.json()).collect()
}

pub(crate) struct Deployment {
    pub program: AccountId,
    pub house: House,
    /// `None` in a deployment from before the surplus and debt auctions.
    pub ledger: Option<Ledger>,
    pub config: Option<LiquidationConfig>,
    pub engine: Engine,
    /// The chain's clock: the time of its last block.
    pub now: u64,
    /// The end of what previews look ahead: [`LATER_MILLISECONDS`] from now, also when the last
    /// block is old.
    pub later: u64,
    /// `None` when the feed's account holds no price in the TWAP oracle's layout.
    pub quote: Option<OraclePrice>,
}

impl Deployment {
    /// The accounts [`Self::from_snapshot`] needs.
    pub fn accounts(program: AccountId, house: &House) -> [AccountId; 4] {
        [
            compute_ledger_pda(program),
            house.host_engine_id,
            house.price_feed_id,
            clock_actor().account_id,
        ]
    }

    pub fn from_snapshot(
        program: AccountId,
        house: House,
        snapshot: &Snapshot,
    ) -> LiquidationResult<Self> {
        let (config, engine) = match borsh::from_slice(snapshot.state(house.host_engine())) {
            Ok(StablecoinState::LiquidatableEngine(state)) => (Some(state.config), state.engine),
            Ok(StablecoinState::Engine(engine)) => (None, engine),
            _ => return Err(LiquidationError("invalid_engine_data")),
        };
        let clock: ClockAccountData = borsh::from_slice(snapshot.state(clock_actor()))
            .map_err(|_| LiquidationError("invalid_clock"))?;
        let quote = match borsh::from_slice(snapshot.state(house.price_feed())) {
            Ok(OracleState::Price(price)) => Some(price),
            _ => None,
        };
        let ledger = Actor::new(compute_ledger_pda(program), program);
        Ok(Self {
            program,
            house,
            ledger: decode_ledger(snapshot.state(ledger))?,
            config,
            engine,
            now: clock.timestamp,
            later: snapshot
                .device_time
                .clamp(
                    clock.timestamp,
                    clock
                        .timestamp
                        .saturating_add(MAXIMUM_DEVICE_LEAD_MILLISECONDS),
                )
                .saturating_add(LATER_MILLISECONDS),
            quote,
        })
    }

    pub fn token(&self, account: AccountId) -> Actor {
        Actor::new(account, self.house.token_program_id)
    }

    pub fn own(&self, account: AccountId) -> Actor {
        Actor::new(account, self.program)
    }

    /// The fee accumulator the engine would accrue to now.
    pub fn accumulator(&self) -> u128 {
        compute_current_accumulated_rate(
            self.engine.fee.accumulated_rate_at_last_accrual,
            self.engine.parameters.stability_fee_per_millisecond,
            self.engine.fee.last_accrued_at,
            self.now,
        )
    }

    /// The fees a transaction that accrues at `accumulator` mints to the surplus holding:
    /// `accrue_fees` of the engine.
    pub fn fees_at(&self, accumulator: u128) -> u128 {
        let fee = &self.engine.fee;
        scaled(
            fee.total_normalized_debt,
            accumulator.saturating_sub(fee.accumulated_rate_at_last_accrual),
            FIXED_POINT_ONE,
        )
        .try_into()
        .unwrap_or(u128::MAX)
    }

    /// The highest accumulator a block until [`Self::later`] can find. The fee stops seven
    /// days after the last accrual and starts again as soon as anyone accrues, so it is projected
    /// from an accrual now.
    pub fn highest_accumulator(&self) -> u128 {
        compute_current_accumulated_rate(
            self.accumulator(),
            self.engine.parameters.stability_fee_per_millisecond,
            self.now,
            self.later,
        )
    }

    /// The lowest redemption price a block until [`Self::later`] can find. It stops like
    /// the fee, and anyone's update sets it moving at a new rate, which the controller keeps within
    /// [`RATE_DELTA_CLAMP`] of one.
    pub fn lowest_redemption_price(&self) -> alloy_primitives::U512 {
        let slowest = FIXED_POINT_ONE.saturating_sub(RATE_DELTA_CLAMP.unsigned_abs());
        compute_current_redemption_price_wide(
            bound_redemption_price(self.redemption_price()),
            slowest.min(self.engine.redemption.redemption_rate_per_millisecond),
            self.now,
            self.later,
        )
    }

    pub fn redemption_price(&self) -> alloy_primitives::U512 {
        compute_current_redemption_price_wide(
            self.engine.redemption.redemption_price_at_last_update,
            self.engine.redemption.redemption_rate_per_millisecond,
            self.engine.redemption.last_updated_at,
            self.now,
        )
    }

    /// The price an auction opened now would start at: `usable_price` of the program's
    /// `liquidate.rs`, on the price in the feed's account.
    pub fn starting_price(&self) -> Result<u128, Refusal> {
        let quote = self.quote.as_ref().ok_or(Refusal(
            "price_unavailable",
            "the price feed's account holds no price this module can read",
        ))?;
        let stablecoin = self.house.stablecoin_definition_id;
        let collateral = self.house.collateral_definition_id;
        let pair = (quote.base_asset, quote.quote_asset);
        let direction = if pair == (stablecoin, collateral) {
            QuoteDirection::CollateralPerStablecoin
        } else if pair == (collateral, stablecoin) {
            QuoteDirection::StablecoinPerCollateral
        } else {
            return Err(Refusal(
                "price_of_other_pair",
                "the price feed does not price the stablecoin/collateral pair",
            ));
        };
        let age = self.now.checked_sub(quote.timestamp).ok_or(Refusal(
            "price_in_future",
            "the feed's price is dated in the future",
        ))?;
        if age > self.house.maximum_price_age_milliseconds {
            return Err(Refusal("price_stale", "the feed's price is stale"));
        }
        starting_price(quote.price, direction).ok_or(Refusal(
            "price_out_of_range",
            "the feed's price is zero or out of range",
        ))
    }

    /// Whether a price that is usable now is too old at [`Self::later`], unless
    /// the feed is updated.
    pub fn price_expires_soon(&self) -> bool {
        self.starting_price().is_ok()
            && self.quote.as_ref().is_some_and(|quote| {
                self.later.saturating_sub(quote.timestamp)
                    > self.house.maximum_price_age_milliseconds
            })
    }

    /// The liquidation ratio, when the engine takes liquidations from this house.
    pub fn liquidation_ratio(&self) -> Option<u128> {
        self.config
            .filter(|config| config.actor() == self.own(compute_house_pda(self.program)))
            .map(|config| config.liquidation_ratio)
    }

    /// What stops every liquidation, in the order the programs would find it.
    pub fn blockers(&self) -> Vec<Refusal> {
        let mut blockers = Vec::new();
        if self.liquidation_ratio().is_none() {
            blockers.push(Refusal(
                "liquidation_not_configured",
                "only the liquidation actor may send this",
            ));
        }
        if self.engine.parameters.is_frozen {
            blockers.push(Refusal("protocol_frozen", "Protocol is frozen"));
        }
        if self.redemption_price().is_zero() {
            blockers.push(Refusal(
                "redemption_price_zero",
                "Redemption price projected to zero",
            ));
        }
        let parameters = &self.engine.parameters;
        if parameters.token_program_id != self.house.token_program_id
            || parameters.collateral_definition_id != self.house.collateral_definition_id
            || parameters.stablecoin_definition_id != self.house.stablecoin_definition_id
        {
            blockers.push(Refusal(
                "tokens_differ",
                "the host uses other tokens than this program was initialized with",
            ));
        }
        blockers.extend(self.starting_price().err());
        blockers
    }

    pub fn json(&self) -> Value {
        let house = &self.house;
        let parameters = &self.engine.parameters;
        let quote = self.quote.as_ref().map(|quote| {
            json!({
                "timestamp": quote.timestamp.to_string(),
                "expiresAt": quote
                    .timestamp
                    .saturating_add(house.maximum_price_age_milliseconds)
                    .to_string(),
            })
        });
        with_ids(
            json!({
                "liquidationRatio": self.liquidation_ratio().map(|ratio| ratio.to_string()),
                "minimumCollateralizationRatio":
                    parameters.minimum_collateralization_ratio.to_string(),
                "rewardRatio": house.reward_ratio.to_string(),
                "initialDiscount": house.discount.initial_discount.to_string(),
                "discountPerMillisecond": house.discount.discount_per_millisecond.to_string(),
                "maximumDiscount": house.discount.maximum_discount.to_string(),
                "maximumPriceAgeMilliseconds": house.maximum_price_age_milliseconds.to_string(),
                "price": quote,
                "startingPrice": self.starting_price().ok().map(|price| price.to_string()),
                "blockers": self.blockers().into_iter().map(Refusal::json).collect::<Vec<_>>(),
            }),
            [
                ("liquidationProgramId", self.program),
                ("houseId", compute_house_pda(self.program)),
                ("stablecoinProgramId", house.host_program_id),
                ("engineId", house.host_engine_id),
                ("tokenProgramId", house.token_program_id),
                ("collateralDefinitionId", house.collateral_definition_id),
                ("stablecoinDefinitionId", house.stablecoin_definition_id),
                ("priceFeedId", house.price_feed_id),
            ],
        )
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeploymentRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
}

/// The configured deployment: its addresses, settings and what stops liquidations now.
pub fn deployment(request: DeploymentRequest) -> LiquidationResult {
    let chain = Rpc::new(&request.sequencer)?;
    let program = parse_id(&request.liquidation_program_id)?;
    let house = read_house(&chain, program)?;
    let snapshot = Snapshot::read(&chain, &Deployment::accounts(program, &house))?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    Ok(json!({
        "block": snapshot.block,
        "chainTime": deployment.now.to_string(),
        "deployment": deployment.json(),
    }))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use liquidation_core::auction::DiscountSchedule;

    use super::*;

    #[test]
    fn a_house_whose_tokens_are_the_clocks_is_not_used() {
        let id = |byte| AccountId::new([byte; 32]);
        let mut house = House {
            host_engine_id: id(1),
            host_program_id: id(2),
            token_program_id: id(3),
            collateral_definition_id: id(4),
            stablecoin_definition_id: id(5),
            price_feed_id: id(6),
            price_feed_program_id: id(7),
            maximum_price_age_milliseconds: 1,
            discount: DiscountSchedule {
                initial_discount: 0,
                discount_per_millisecond: 0,
                maximum_discount: 0,
            },
            reward_ratio: 0,
        };
        let state = |house: &House| borsh::to_vec(&LiquidationState::House(house.clone())).unwrap();
        assert_eq!(decode_house(&state(&house)), Ok(house.clone()));
        house.token_program_id = clock_actor().program_account_id;
        assert_eq!(decode_house(&state(&house)), Err(crate::pins::NOT_KNOWN));
    }

    /// Every answer takes `latency`, and a block comes every `block`, both in milliseconds.
    struct Slow {
        now: Cell<u64>,
        latency: u64,
        block: u64,
    }

    impl Slow {
        fn answer<T>(&self, value: impl FnOnce() -> T) -> LiquidationResult<T> {
            self.now.set(self.now.get() + self.latency);
            Ok(value())
        }
    }

    impl Chain for Slow {
        fn last_block(&self) -> LiquidationResult<u64> {
            self.answer(|| 1 + self.now.get() / self.block)
        }

        fn blocks(&self, _: u64, _: u64) -> LiquidationResult<Vec<Vec<u8>>> {
            unreachable!("it reads accounts only")
        }

        fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
            self.answer(|| vec![Account::default(); ids.len()])
        }
    }

    /// The time runs out in a try that began because of a new block. What the one before it read
    /// is not lost, and is not called the state of one block.
    #[test]
    fn a_try_that_time_cuts_short_does_not_replace_a_fuller_one() {
        for (rows, latency, block) in [(3_u32, 1_200, 4_000), (2_000, 700, 5_000), (900, 10, 25)] {
            let ids: Vec<AccountId> = (1..=rows)
                .map(|n| {
                    let mut bytes = [0x77; 32];
                    bytes[..4].copy_from_slice(&n.to_le_bytes());
                    AccountId::new(bytes)
                })
                .collect();
            // Wherever in it the time runs out, once all were read.
            for budget in (15_000..45_000).step_by(100) {
                let chain = Slow {
                    now: Cell::new(0),
                    latency,
                    block,
                };
                let read = Snapshot::read_rows(&chain, &[], &ids, || chain.now.get() < budget)
                    .expect("it reads");
                assert!(ids.iter().all(|id| read.has(*id)), "{rows} rows, {budget}");
                let whole = read.is_whole();
                assert_eq!(whole, read.block == read.ended);
                assert!(!whole || latency * 2 < block);
            }
        }
    }
}
