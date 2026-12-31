//! What the module asks of a chain, and the sequencer's public endpoint as one.

use std::{
    sync::OnceLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{prelude::BASE64_STANDARD, Engine as _};
use lee_core::account::{Account, AccountId};
use reqwest::{blocking::Client, redirect::Policy, Url};
use serde::Deserialize;
use serde_json::{json, value::RawValue, Value};

use crate::{LiquidationError, LiquidationResult};

pub const UNREACHABLE: LiquidationError = LiquidationError("sequencer_unreachable");
pub const TOO_BIG: LiquidationError = LiquidationError("response_too_big");
/// The connection was there, but the answer didn't arrive in time.
pub const TOO_SLOW: LiquidationError = LiquidationError("sequencer_too_slow");
const BAD_REPLY: LiquidationError = LiquidationError("sequencer_bad_reply");

/// jsonrpsee's code for a response over its size limit.
const RESPONSE_TOO_BIG: i64 = -32_008;
const ACCOUNTS_PER_REQUEST: usize = 100;
const REQUESTS_AT_ONCE: usize = 4;

/// How many accounts to ask a chain for in one call when there are many: few enough to look at the
/// clock in between.
pub const ACCOUNTS_PER_ROUND: usize = ACCOUNTS_PER_REQUEST * REQUESTS_AT_ONCE;

/// Reads of a chain. Tests run the module against an in-process chain through it.
pub trait Chain {
    fn last_block(&self) -> LiquidationResult<u64>;
    /// The Borsh bytes of the blocks `first..=last`, in order. [`TOO_BIG`] or [`TOO_SLOW`] when a
    /// smaller range may work.
    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>>;
    /// The accounts of `ids`, in order; the default account for one that doesn't exist.
    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>>;
    /// This device's clock, in milliseconds. While no blocks come, the chain's stands still, and
    /// the block after the next one is judged by the real time. 0 when there is none to ask.
    fn device_time(&self) -> u64 {
        0
    }
}

/// [`Chain::accounts`], with `None` for one that can't be read: that one must not hide the others.
/// If none of them can be, it is the error.
pub fn readable_accounts(
    chain: &dyn Chain,
    ids: &[AccountId],
) -> LiquidationResult<Vec<Option<Account>>> {
    match chain.accounts(ids) {
        Ok(accounts) if accounts.len() == ids.len() => {
            return Ok(accounts.into_iter().map(Some).collect());
        }
        Ok(_) => return Err(BAD_REPLY),
        // Asking for fewer doesn't bring back a network that doesn't answer.
        Err(error) if error == UNREACHABLE || ids.len() < 2 => return Err(error),
        Err(_) => {}
    }
    let (first, second) = ids.split_at(ids.len().div_ceil(2));
    match (
        readable_accounts(chain, first),
        readable_accounts(chain, second),
    ) {
        (Err(error), Err(_)) => Err(error),
        (Err(UNREACHABLE), _) | (_, Err(UNREACHABLE)) => Err(UNREACHABLE),
        (found, other) => {
            let or_none = |read: LiquidationResult<Vec<Option<Account>>>, count| {
                read.unwrap_or_else(|_| vec![None; count])
            };
            let mut all = or_none(found, first.len());
            all.extend(or_none(other, second.len()));
            Ok(all)
        }
    }
}

/// The JSON-RPC endpoint of a sequencer. Credentials in the URL are sent as Basic Auth.
pub struct Rpc {
    endpoint: Url,
    client: Client,
}

#[derive(Deserialize)]
struct Reply {
    id: usize,
    result: Option<Box<RawValue>>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    code: i64,
}

impl Rpc {
    pub fn new(endpoint: &str) -> LiquidationResult<Self> {
        static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
        let endpoint = Url::parse(endpoint.trim())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https"))
            .ok_or(LiquidationError("invalid_sequencer_url"))?;
        let client = CLIENT
            .get_or_init(|| {
                Client::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .timeout(Duration::from_secs(20))
                    .redirect(Policy::none())
                    .build()
                    .ok()
            })
            .clone()
            .ok_or(LiquidationError("backend_error"))?;
        Ok(Self { endpoint, client })
    }

    fn post(&self, body: &Value) -> LiquidationResult<String> {
        self.exchange(body).map_err(|error| match error {
            // Only a range of blocks can be asked for in smaller parts.
            TOO_SLOW => UNREACHABLE,
            other => other,
        })
    }

    fn exchange(&self, body: &Value) -> LiquidationResult<String> {
        let failure = |error: reqwest::Error| {
            if error.is_timeout() && !error.is_connect() {
                TOO_SLOW
            } else {
                UNREACHABLE
            }
        };
        let response = self
            .client
            .post(self.endpoint.clone())
            .json(body)
            .send()
            .map_err(failure)?;
        if !response.status().is_success() {
            return Err(UNREACHABLE);
        }
        response.text().map_err(failure)
    }

    fn batch(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let calls: Vec<Value> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                json!({"jsonrpc": "2.0", "id": i, "method": "getAccount",
                       "params": [id.to_string()]})
            })
            .collect();
        accounts(&self.post(&json!(calls))?, ids.len())
    }

    fn call(&self, method: &str, params: Value) -> LiquidationResult<Box<RawValue>> {
        let body = json!({"jsonrpc": "2.0", "id": 0, "method": method, "params": params});
        result(serde_json::from_str(&self.post(&body)?).map_err(|_| BAD_REPLY)?)
    }
}

fn result(reply: Reply) -> LiquidationResult<Box<RawValue>> {
    match (reply.result, reply.error) {
        (_, Some(error)) if error.code == RESPONSE_TOO_BIG => Err(TOO_BIG),
        (Some(result), None) => Ok(result),
        _ => Err(BAD_REPLY),
    }
}

/// `null` is the endpoint's answer for an account that doesn't exist. The raw text keeps `u128`
/// nonces whole.
fn account(result: &RawValue) -> LiquidationResult<Account> {
    serde_json::from_str::<Option<Account>>(result.get())
        .map(Option::unwrap_or_default)
        .map_err(|_| BAD_REPLY)
}

fn accounts(body: &str, expected: usize) -> LiquidationResult<Vec<Account>> {
    let mut replies: Vec<Reply> = serde_json::from_str(body).map_err(|_| BAD_REPLY)?;
    // A batch may be answered in any order.
    replies.sort_by_key(|reply| reply.id);
    if replies.len() != expected || replies.iter().enumerate().any(|(i, reply)| reply.id != i) {
        return Err(BAD_REPLY);
    }
    replies
        .into_iter()
        .map(|reply| {
            // serde reads `"result":null` as `None`, like a missing one.
            match (reply.result, reply.error) {
                (Some(value), None) => account(&value),
                (None, None) => Ok(Account::default()),
                _ => Err(BAD_REPLY),
            }
        })
        .collect()
}

impl Chain for Rpc {
    fn last_block(&self) -> LiquidationResult<u64> {
        serde_json::from_str(self.call("getLastBlockId", json!([]))?.get()).map_err(|_| BAD_REPLY)
    }

    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        let body =
            json!({"jsonrpc": "2.0", "id": 0, "method": "getBlockRange", "params": [first, last]});
        let text = self.exchange(&body)?;
        let reply = result(serde_json::from_str(&text).map_err(|_| BAD_REPLY)?)?;
        let blocks: Vec<&str> = serde_json::from_str(reply.get()).map_err(|_| BAD_REPLY)?;
        blocks
            .into_iter()
            .map(|block| BASE64_STANDARD.decode(block).map_err(|_| BAD_REPLY))
            .collect()
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        let mut found = Vec::with_capacity(ids.len());
        for round in ids.chunks(ACCOUNTS_PER_ROUND) {
            let mut requests = round.chunks(ACCOUNTS_PER_REQUEST);
            let first = requests.next().unwrap_or_default();
            let replies = std::thread::scope(|scope| {
                let others: Vec<_> = requests
                    .map(|chunk| scope.spawn(|| self.batch(chunk)))
                    .collect();
                let mut replies = vec![self.batch(first)];
                replies.extend(others.into_iter().map(|request| {
                    request
                        .join()
                        .unwrap_or(Err(LiquidationError("backend_error")))
                }));
                replies
            });
            for reply in replies {
                found.extend(reply?);
            }
        }
        Ok(found)
    }

    fn device_time(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|time| time.as_millis().try_into().ok())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_is_matched_by_id_and_null_is_a_missing_account() {
        let body = r#"[
            {"jsonrpc":"2.0","id":1,"result":null},
            {"jsonrpc":"2.0","id":0,"result":{"nonce":340282366920938463463374607431768211455,"data":{"actor_states":{}}}}
        ]"#;
        let read = accounts(body, 2).expect("the batch parses");
        assert_eq!(read[0].nonce.0, u128::MAX);
        assert_eq!(read[1], Account::default());
    }

    #[test]
    fn a_short_or_failed_batch_is_an_error_and_never_an_empty_account() {
        let missing = r#"[{"jsonrpc":"2.0","id":0,"result":null}]"#;
        assert_eq!(accounts(missing, 2), Err(BAD_REPLY));
        let failed = r#"[{"jsonrpc":"2.0","id":0,"error":{"code":-32000,"message":"no"}}]"#;
        assert_eq!(accounts(failed, 1), Err(BAD_REPLY));
        // The whole batch refused.
        assert_eq!(
            accounts(r#"{"jsonrpc":"2.0","id":null,"error":{"code":-1}}"#, 1),
            Err(BAD_REPLY)
        );
    }

    #[test]
    fn an_oversized_response_is_told_apart() {
        let reply = |code| {
            serde_json::from_str(&format!(
                r#"{{"jsonrpc":"2.0","id":0,"error":{{"code":{code},"message":""}}}}"#
            ))
            .expect("a reply")
        };
        assert_eq!(result(reply(-32_008)).err(), Some(TOO_BIG));
        assert_eq!(result(reply(-32_000)).err(), Some(BAD_REPLY));
    }

    #[test]
    fn only_http_endpoints_are_accepted() {
        for url in ["", "file:///etc/passwd", "localhost:3040"] {
            assert_eq!(
                Rpc::new(url).err(),
                Some(LiquidationError("invalid_sequencer_url")),
                "{url}"
            );
        }
    }
}
