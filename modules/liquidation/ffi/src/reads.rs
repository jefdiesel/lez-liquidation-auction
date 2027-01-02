//! What became of a transaction, and the signers' nonces that tell when it can't be waiting any
//! more. The questions are the shared crate's; the errors are this module's codes.

use std::{cmp::Reverse, thread::sleep, time::Duration};

use lee_core::{
    account::AccountId,
    native_token::{self, NATIVE_TOKEN_PROGRAM_ID},
};
use sequencer_reads::{NoncesRequest, PublicAccountRequest, ReadError, ReceiptRequest};
use serde::Deserialize;
use serde_json::{json, Value};
use token_core::{TokenHolding, TokenState};

use crate::{
    chain::{readable_accounts, Chain, Rpc, UNREACHABLE},
    deployment::read_house_and_ledger,
    ids::parse_id,
    pins,
    private::{protocol_token, PrivateAccount, WithPrivate},
    LiquidationError, LiquidationResult,
};

/// Names the wallet's configuration, when it isn't in its usual place.
const WALLET_CONFIG: &str = "LIQUIDATION_WALLET_CONFIG";

fn code(error: ReadError) -> LiquidationError {
    match error {
        ReadError("account_read_failed") => UNREACHABLE,
        ReadError(code) => LiquidationError(code),
    }
}

pub fn receipt(request: ReceiptRequest) -> LiquidationResult {
    sequencer_reads::read_receipt(&request, WALLET_CONFIG).map_err(code)
}

/// `images` is the host's own list, `address=image id` in hex, separated by commas.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgramRequest {
    pub id: String,
    pub sequencer: String,
    #[serde(default)]
    pub images: String,
}

/// The code of a deployed program, for a private transaction to run on this device. Its image ID
/// must be known, from the host's list or [`crate::pins`]. That is settled before anything is read.
///
/// # Errors
/// `clock_not_known` when the network's clock is another build than the known ones.
pub fn program(request: ProgramRequest) -> LiquidationResult {
    let images = pins::images_to_run(&request.id, &request.images)?;
    let clock = pins::is_clock(&request.id)?;
    let account = PublicAccountRequest {
        id: request.id,
        sequencer: request.sequencer,
    };
    sequencer_reads::read_program_of(&account, &images, WALLET_CONFIG).map_err(
        |error| match error {
            ReadError("program_not_the_pinned_one") if clock => LiquidationError("clock_not_known"),
            error => code(error),
        },
    )
}

const PAUSE: Duration = Duration::from_secs(1);

/// Asks up to six times while no answer comes. The reader waits five seconds, which a name lookup
/// that got lost takes by itself, and nothing can be sent without these reads.
fn insist<T>(
    pause: Duration,
    mut read: impl FnMut() -> LiquidationResult<T>,
) -> LiquidationResult<T> {
    for _ in 0..5 {
        let answer = read();
        if answer.as_ref().err() != Some(&UNREACHABLE) {
            return answer;
        }
        sleep(pause);
    }
    read()
}

/// `{nonces, block}`. The height is read after the nonces, so it is never below the state they
/// are from.
pub fn nonces(request: NoncesRequest) -> LiquidationResult {
    let mut read = insist(PAUSE, || {
        sequencer_reads::read_nonces(&request, WALLET_CONFIG).map_err(code)
    })?;
    let rpc = Rpc::new(&request.sequencer)?;
    let block = insist(PAUSE, || rpc.last_block())?;
    read["block"] = json!(block);
    Ok(read)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HoldingsRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub ids: Vec<String>,
    /// Those of `ids` that are the wallet's private ones.
    #[serde(default)]
    pub private_accounts: Vec<PrivateAccount>,
}

pub fn holdings(request: HoldingsRequest) -> LiquidationResult {
    let ids = request
        .ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<LiquidationResult<Vec<_>>>()?;
    let rpc = Rpc::new(&request.sequencer)?;
    read_holdings(
        &WithPrivate::new(&rpc, request.private_accounts)?,
        parse_id(&request.liquidation_program_id)?,
        &ids,
    )
}

/// Which of `ids` hold the deployment's collateral, its stablecoin and its protocol token, the
/// largest first. `protocolTokens` is `null` where the deployment has no such token.
/// `native` has what each account that could be read holds of the network's own token.
/// `unreadAccounts` names those that couldn't be read; any other that is left out holds none.
pub fn read_holdings(
    chain: &dyn Chain,
    program: AccountId,
    ids: &[AccountId],
) -> LiquidationResult {
    let (house, ledger) = read_house_and_ledger(chain, program)?;
    let protocol = protocol_token(ledger.as_ref());
    let accounts = readable_accounts(chain, ids)?;
    let block = chain.last_block()?;
    let held: Vec<(AccountId, TokenHolding)> = ids
        .iter()
        .zip(&accounts)
        .filter_map(|(id, account)| {
            match borsh::from_slice(account.as_ref()?.data.actor_state(house.token_program_id)) {
                Ok(TokenState::Holding(holding)) => Some((*id, holding)),
                Ok(TokenState::Definition(_)) | Err(_) => None,
            }
        })
        .collect();
    let of = |definition: AccountId| -> Value {
        let mut rows: Vec<_> = held
            .iter()
            .filter(|(_, holding)| holding.definition_id == definition)
            .collect();
        rows.sort_by_key(|(_, holding)| Reverse(holding.balance));
        rows.into_iter()
            .map(|(id, holding)| {
                json!({"id": id.to_string(), "balance": holding.balance.to_string()})
            })
            .collect()
    };
    Ok(json!({
        "collateral": of(house.collateral_definition_id),
        "stablecoins": of(house.stablecoin_definition_id),
        "protocolTokens": protocol.map(of),
        "native": ids
            .iter()
            .zip(&accounts)
            .filter_map(|(id, account)| {
                let state = account.as_ref()?.data.actor_state(NATIVE_TOKEN_PROGRAM_ID).as_ref();
                let balance = native_token::decode_balance(state).ok()?;
                Some(json!({"id": id.to_string(), "balance": balance.to_string()}))
            })
            .collect::<Vec<_>>(),
        // They hold another token, and an account holds only one.
        "others": held
            .iter()
            .filter(|(_, holding)| {
                holding.definition_id != house.collateral_definition_id
                    && holding.definition_id != house.stablecoin_definition_id
                    && Some(holding.definition_id) != protocol
            })
            .map(|(id, _)| id.to_string())
            .collect::<Vec<_>>(),
        "unreadAccounts": ids
            .iter()
            .zip(&accounts)
            .filter(|(_, account)| account.is_none())
            .map(|(id, _)| id.to_string())
            .collect::<Vec<_>>(),
        "block": block,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_is_asked_again_only_while_no_answer_comes() {
        let asked = |answers: &[LiquidationResult<u64>]| {
            let mut count = 0;
            let last = insist(Duration::ZERO, || {
                count += 1;
                answers[count - 1]
            });
            (last, count)
        };
        let bad = Err(LiquidationError("sequencer_bad_reply"));
        assert_eq!(asked(&[Err(UNREACHABLE), Ok(7)]), (Ok(7), 2));
        assert_eq!(asked(&[bad]), (bad, 1));
        let silent = vec![Err(UNREACHABLE); 6];
        assert_eq!(asked(&silent), (Err(UNREACHABLE), 6));
    }
}
