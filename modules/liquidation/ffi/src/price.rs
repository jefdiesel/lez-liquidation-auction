//! Keeping the price going: a record of the live tick, and the publication of the average, at the
//! TWAP oracle that the house names.
//!
//! Anyone may send either, and nobody signs. Each is a transaction of its own, because the oracle
//! takes them only as root messages. The oracle accepts some that do nothing and only cost a fee,
//! so those are refused here.

use clock_core::clock_actor;
use lee_core::account::{AccountId, Actor};
use serde::Deserialize;
use serde_json::{json, Value};
use twap_oracle_core::{
    compute_oracle_price_account_pda, compute_price_observations_pda, CurrentTickState, Message,
    OracleState, PriceObservations, PriceSource, MAX_TAIL_INTERVALS, OBSERVATIONS_CAPACITY,
};

use crate::{
    chain::{Chain, Rpc},
    deployment::{read_house, Deployment, Refusal, Snapshot},
    ids::{parse_id, with_ids},
    plan::{attach, Plan},
    LiquidationError, LiquidationResult,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PriceStep {
    /// Add the live tick to the window's records.
    Record,
    /// Publish the average of the records, with the time of now.
    Publish,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PriceRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub step: PriceStep,
    /// The feed's window in milliseconds. The house names the price's account, which doesn't say.
    pub price_window: String,
    /// The program of the feed's source, when that is a program's account such as a pool.
    #[serde(default)]
    pub price_source_program: Option<String>,
}

pub fn preview_price(request: PriceRequest) -> LiquidationResult {
    const INVALID: LiquidationError = LiquidationError("invalid_price_window");
    if !request
        .price_window
        .bytes()
        .all(|byte| byte.is_ascii_digit())
    {
        return Err(INVALID);
    }
    let window = request.price_window.parse().map_err(|_| INVALID)?;
    update_price(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
        request.step,
        window,
        request
            .price_source_program
            .as_deref()
            .map(parse_id)
            .transpose()?,
    )
}

/// What the program makes of the records at a time: `append` and `twap` of its `record_tick.rs`
/// and `publish_price.rs`.
#[derive(Debug, Eq, PartialEq)]
struct Records {
    /// Those not dated after the clock. The program drops the others.
    kept: usize,
    dropped: bool,
    newest: Option<u64>,
    interval: u64,
}

impl Records {
    fn at(observations: &PriceObservations, now: u64) -> Self {
        let stored = usize::try_from(observations.total_entries).unwrap_or(usize::MAX);
        let times: Vec<u64> = observations
            .entries
            .iter()
            .take(stored)
            .map(|entry| entry.timestamp)
            .collect();
        let kept: Vec<u64> = times.iter().copied().filter(|time| *time <= now).collect();
        Self {
            kept: kept.len(),
            dropped: kept.len() < times.len(),
            newest: kept.into_iter().max(),
            interval: observations
                .window_duration
                .checked_div(u64::from(OBSERVATIONS_CAPACITY))
                .unwrap_or_default()
                .max(1),
        }
    }

    /// From when on another record is taken.
    fn next(&self) -> u64 {
        self.newest
            .map_or(0, |newest| newest.saturating_add(self.interval))
    }

    /// Until when the average can be published without another record.
    fn publishable_until(&self) -> Option<u64> {
        self.newest
            .filter(|_| self.kept >= 2)
            .map(|newest| newest.saturating_add(self.interval.saturating_mul(MAX_TAIL_INTERVALS)))
    }

    fn refusal(&self, step: PriceStep, now: u64) -> Option<Refusal> {
        match (step, self.publishable_until()) {
            (PriceStep::Record, _) => (!self.dropped && now < self.next()).then_some(Refusal(
                "recorded_already",
                "the last record is too recent: another one now would change nothing",
            )),
            (PriceStep::Publish, None) => Some(Refusal(
                "too_few_records",
                "the average needs two records: publishing now would change nothing",
            )),
            (PriceStep::Publish, Some(until)) => (now > until).then_some(Refusal(
                "record_first",
                "observations are stale; call RecordTick before publishing",
            )),
        }
    }
}

/// The account of the source's live tick. That, the window and the oracle make the address of the
/// price, so a wrong window or program can't name this feed.
fn current_tick(
    oracle: Actor,
    source: AccountId,
    window: u64,
    source_program: Option<AccountId>,
) -> LiquidationResult<(AccountId, PriceSource)> {
    let program = source_program.map(|program| PriceSource::program(Actor::new(source, program)));
    [Some(PriceSource::Key(source)), program]
        .into_iter()
        .flatten()
        .map(|source| (source.current_tick_account_id(), source))
        .find(|(tick, _)| {
            compute_oracle_price_account_pda(oracle.program_account_id, *tick, window)
                == oracle.account_id
        })
        .ok_or(LiquidationError("price_window_differs"))
}

/// [`preview_price`] on any chain.
pub fn update_price(
    chain: &dyn Chain,
    program: AccountId,
    step: PriceStep,
    window: u64,
    source_program: Option<AccountId>,
) -> LiquidationResult {
    let house = read_house(chain, program)?;
    let feed = house.price_feed();
    let wanted = Deployment::accounts(program, &house);
    let first = Snapshot::read(chain, &wanted)?;
    let quote = Deployment::from_snapshot(program, house.clone(), &first)?
        .quote
        .ok_or(LiquidationError("price_unavailable"))?;
    // The source of a price never changes.
    let (tick, source) = current_tick(feed, quote.source_id, window, source_program)?;
    let oracle = feed.program_account_id;
    let observations = compute_price_observations_pda(oracle, tick, window);

    let mut wanted = wanted.to_vec();
    wanted.extend([tick, observations]);
    let snapshot = Snapshot::read(chain, &wanted)?;
    let deployment = Deployment::from_snapshot(program, house, &snapshot)?;
    let quote = deployment
        .quote
        .as_ref()
        .ok_or(LiquidationError("price_unavailable"))?;
    const INVALID: LiquidationError = LiquidationError("invalid_price_data");
    let state = |id| borsh::from_slice(snapshot.state(Actor::new(id, oracle))).map_err(|_| INVALID);
    let OracleState::CurrentTick(CurrentTickState {
        source: stored,
        last_updated,
        ..
    }) = state(tick)?
    else {
        return Err(INVALID);
    };
    let OracleState::PriceObservations(buffer) = state(observations)? else {
        return Err(INVALID);
    };
    if stored != source || buffer.current_tick != tick || buffer.window_duration != window {
        return Err(INVALID);
    }

    let now = deployment.now;
    let records = Records::at(&buffer, now);
    let refusal = records.refusal(step, now);
    let text = |time: u64| time.to_string();
    let preview = with_ids(
        json!({
            "block": snapshot.block,
            "chainTime": text(now),
            "accepted": refusal.is_none(),
            "refusals": refusal.into_iter().map(Refusal::json).collect::<Vec<Value>>(),
            "step": match step {
                PriceStep::Record => "record",
                PriceStep::Publish => "publish",
            },
            "windowMilliseconds": text(window),
            "intervalMilliseconds": text(records.interval),
            "records": records.kept.to_string(),
            "recordedAt": records.newest.map(text),
            "recordableFrom": text(if records.dropped { now } else { records.next() }),
            "publishableUntil": records.publishable_until().map(text),
            "publishedAt": text(quote.timestamp),
            "expiresAt": text(
                quote
                    .timestamp
                    .saturating_add(deployment.house.maximum_price_age_milliseconds),
            ),
            "maximumPriceAgeMilliseconds":
                text(deployment.house.maximum_price_age_milliseconds),
            // The oracle has zero until the source's first update.
            "sourceUpdatedAt": (last_updated > 0).then(|| text(last_updated)),
        }),
        [
            ("priceFeedId", feed.account_id),
            ("priceSourceId", quote.source_id),
        ],
    );
    let plan = Plan::root(Actor::new(tick, oracle), false)
        .reaches(clock_actor())
        .reaches(Actor::new(observations, oracle));
    let plan = match step {
        PriceStep::Record => plan.encoded(&Message::RecordTick {
            window_duration: window,
        }),
        PriceStep::Publish => plan.reaches(feed).encoded(&Message::PublishPrice {
            window_duration: window,
        }),
    }?;
    Ok(attach(preview, plan))
}

#[cfg(test)]
mod tests {
    use twap_oracle_core::ObservationEntry;

    use super::*;

    const ID: AccountId = AccountId::new([7; 32]);

    fn buffer(times: &[u64], total_entries: u64, window_duration: u64) -> PriceObservations {
        let mut entries = vec![ObservationEntry::default(); OBSERVATIONS_CAPACITY as usize];
        for (entry, time) in entries.iter_mut().zip(times) {
            entry.timestamp = *time;
        }
        PriceObservations {
            price_source_id: ID,
            current_tick: ID,
            window_duration,
            write_index: 0,
            total_entries,
            last_recorded_tick: 0,
            entries,
        }
    }

    fn code(records: &Records, step: PriceStep, now: u64) -> Option<&'static str> {
        records.refusal(step, now).map(|refusal| refusal.0)
    }

    #[test]
    fn a_step_that_would_change_nothing_or_revert_is_refused_to_the_millisecond() {
        // An interval of 1,000 ms.
        let two = buffer(&[1_000, 5_000], 2, 2_048_000);
        for (step, now, expected) in [
            (PriceStep::Record, 5_999, Some("recorded_already")),
            (PriceStep::Record, 6_000, None),
            (PriceStep::Publish, 5_000, None),
            (PriceStep::Publish, 9_000, None),
            (PriceStep::Publish, 9_001, Some("record_first")),
        ] {
            let records = Records::at(&two, now);
            assert_eq!(code(&records, step, now), expected, "{step:?} at {now}");
        }
        let one = Records::at(&buffer(&[1_000], 1, 2_048_000), 1_500);
        assert_eq!(
            code(&one, PriceStep::Publish, 1_500),
            Some("too_few_records")
        );
        assert_eq!(one.publishable_until(), None);
    }

    #[test]
    fn records_dated_after_the_clock_do_not_count() {
        let ahead = buffer(&[1_000, 5_000, 9_000], 3, 2_048_000);
        let records = Records::at(&ahead, 5_500);
        assert_eq!((records.kept, records.newest), (2, Some(5_000)));
        // Dropping them is a change, however recent the last one is.
        assert_eq!(code(&records, PriceStep::Record, 5_500), None);
        let all = Records::at(&ahead, 10);
        assert_eq!((all.kept, all.newest), (0, None));
        assert_eq!(code(&all, PriceStep::Record, 10), None);
        assert_eq!(code(&all, PriceStep::Publish, 10), Some("too_few_records"));
    }

    #[test]
    fn a_full_buffer_has_its_newest_record_anywhere() {
        let mut times: Vec<u64> = (1..=u64::from(OBSERVATIONS_CAPACITY)).collect();
        times.rotate_left(100);
        let records = Records::at(&buffer(&times, 5_000, 1), 9_999);
        assert_eq!(records.kept, times.len());
        assert_eq!(records.newest, Some(u64::from(OBSERVATIONS_CAPACITY)));
        assert_eq!(records.interval, 1);
    }

    #[test]
    fn only_the_feeds_own_window_and_source_name_it() {
        let (oracle, pool, amm) = (
            AccountId::new([1; 32]),
            AccountId::new([2; 32]),
            AccountId::new([3; 32]),
        );
        let feed = |tick| {
            Actor::new(
                compute_oracle_price_account_pda(oracle, tick, 5_000),
                oracle,
            )
        };
        let key = feed(pool);
        assert_eq!(
            current_tick(key, pool, 5_000, None),
            Ok((pool, PriceSource::Key(pool)))
        );
        // Naming a program where there is none does no harm.
        assert!(current_tick(key, pool, 5_000, Some(amm)).is_ok());
        let wrong = Err(LiquidationError("price_window_differs"));
        assert_eq!(current_tick(key, pool, 5_001, None), wrong);
        let source = PriceSource::program(Actor::new(pool, amm));
        let tick = source.current_tick_account_id();
        assert_eq!(
            current_tick(feed(tick), pool, 5_000, Some(amm)),
            Ok((tick, source))
        );
        assert_eq!(current_tick(feed(tick), pool, 5_000, None), wrong);
    }
}
