//! What became of a transaction, and the signers' nonces that tell when it can't be waiting any
//! more. The questions are the shared crate's; the errors are this module's codes.

use std::cmp::Reverse;

use lee_core::account::AccountId;
use sequencer_reads::{NoncesRequest, ReadError, ReceiptRequest};
use serde::Deserialize;
use serde_json::{json, Value};
use token_core::{TokenHolding, TokenState};

use crate::{
    chain::{readable_accounts, Chain, Rpc, UNREACHABLE},
    deployment::read_house,
    ids::parse_id,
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

/// `{nonces, block}`. The height is read after the nonces, so it is never below the state they
/// are from.
pub fn nonces(request: NoncesRequest) -> LiquidationResult {
    let mut read = sequencer_reads::read_nonces(&request, WALLET_CONFIG).map_err(code)?;
    let block = Rpc::new(&request.sequencer)?.last_block()?;
    read["block"] = json!(block);
    Ok(read)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HoldingsRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub ids: Vec<String>,
}

pub fn holdings(request: HoldingsRequest) -> LiquidationResult {
    let ids = request
        .ids
        .iter()
        .map(|id| parse_id(id))
        .collect::<LiquidationResult<Vec<_>>>()?;
    read_holdings(
        &Rpc::new(&request.sequencer)?,
        parse_id(&request.liquidation_program_id)?,
        &ids,
    )
}

/// Which of `ids` hold the deployment's collateral and its stablecoin, the largest first.
/// `unreadAccounts` names those that couldn't be read; any other that is left out holds neither.
pub fn read_holdings(
    chain: &dyn Chain,
    program: AccountId,
    ids: &[AccountId],
) -> LiquidationResult {
    let house = read_house(chain, program)?;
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
        "unreadAccounts": ids
            .iter()
            .zip(&accounts)
            .filter(|(_, account)| account.is_none())
            .map(|(id, _)| id.to_string())
            .collect::<Vec<_>>(),
        "block": block,
    }))
}
