//! Private accounts beside the public chain.
//!
//! Nobody but the wallet can read a private account, so the adapter hands over what the wallet has.
//! A read must never ask the sequencer for one either: that would tell it whose account it is.

use std::collections::BTreeMap;

use lee_core::{
    account::{Account, AccountId, Actor, ActorState},
    native_token::{self, NATIVE_TOKEN_PROGRAM_ID},
};
use liquidation_core::{House, Ledger};
use serde::Deserialize;
use serde_json::{json, Value};
use token_core::{Message, TokenState};

use crate::{
    chain::{Chain, Rpc},
    deployment::{read_house_and_ledger, Refusal},
    ids::{parse_amount, parse_id, with_ids},
    plan::{attach, Plan},
    LiquidationError, LiquidationResult,
};

/// An account as the wallet gives it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivateAccount {
    pub id: String,
    /// By program, both in hex.
    #[serde(default)]
    pub actor_states: Vec<PrivateState>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PrivateState {
    pub program: String,
    pub data: String,
}

/// A chain that answers for some accounts itself, and passes on the rest.
pub struct WithPrivate<'chain> {
    chain: &'chain dyn Chain,
    accounts: BTreeMap<AccountId, Account>,
}

impl<'chain> WithPrivate<'chain> {
    /// # Errors
    /// `invalid_private_account` if one can't be used.
    pub fn new(chain: &'chain dyn Chain, accounts: Vec<PrivateAccount>) -> LiquidationResult<Self> {
        let invalid = LiquidationError("invalid_private_account");
        let accounts = accounts
            .into_iter()
            .map(|private| {
                let mut account = Account::default();
                for state in private.actor_states {
                    let data = hex::decode(&state.data).map_err(|_| invalid)?;
                    let data = ActorState::from(data);
                    // The native token's program is the zero id, which `parse_id` refuses.
                    let mut program = [0_u8; 32];
                    hex::decode_to_slice(&state.program, &mut program).map_err(|_| invalid)?;
                    account.data.set_actor_state(AccountId::new(program), data);
                }
                Ok((parse_id(&private.id)?, account))
            })
            .collect::<LiquidationResult<_>>()?;
        Ok(Self { chain, accounts })
    }

    #[must_use]
    pub fn holds(&self, id: AccountId) -> bool {
        self.accounts.contains_key(&id)
    }
}

impl Chain for WithPrivate<'_> {
    fn last_block(&self) -> LiquidationResult<u64> {
        self.chain.last_block()
    }

    fn blocks(&self, first: u64, last: u64) -> LiquidationResult<Vec<Vec<u8>>> {
        self.chain.blocks(first, last)
    }

    fn accounts(&self, ids: &[AccountId]) -> LiquidationResult<Vec<Account>> {
        let asked: Vec<AccountId> = ids.iter().copied().filter(|id| !self.holds(*id)).collect();
        let mut public = if asked.is_empty() {
            Vec::new()
        } else {
            self.chain.accounts(&asked)?
        }
        .into_iter();
        ids.iter()
            .map(|id| {
                self.accounts
                    .get(id)
                    .cloned()
                    .or_else(|| public.next())
                    .ok_or(LiquidationError("sequencer_bad_reply"))
            })
            .collect()
    }

    fn device_time(&self) -> u64 {
        self.chain.device_time()
    }
}

/// What a holding or a transfer is of: one of the tokens the auctions trade, or the network's own,
/// which pays the fees.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Asset {
    Collateral,
    Stablecoins,
    ProtocolTokens,
    Native,
}

impl Asset {
    /// Every account can hold the native token, which has no definition.
    ///
    /// # Errors
    /// `no_protocol_token` where the deployment has none.
    fn definition(
        self,
        house: &House,
        ledger: Option<&Ledger>,
    ) -> LiquidationResult<Option<AccountId>> {
        match self {
            Self::Collateral => Ok(Some(house.collateral_definition_id)),
            Self::Stablecoins => Ok(Some(house.stablecoin_definition_id)),
            Self::ProtocolTokens => protocol_token(ledger)
                .map(Some)
                .ok_or(LiquidationError("no_protocol_token")),
            Self::Native => Ok(None),
        }
    }
}

/// The token the system auctions trade for stablecoins, where there is one.
pub(crate) fn protocol_token(ledger: Option<&Ledger>) -> Option<AccountId> {
    Some(ledger?.terms.auctions?.protocol_token_definition_id)
}

fn token_state(
    chain: &dyn Chain,
    house: &House,
    id: AccountId,
) -> LiquidationResult<Option<TokenState>> {
    let accounts = chain.accounts(&[id])?;
    let state = accounts
        .first()
        .map(|account| account.data.actor_state(house.token_program_id).as_ref())
        .unwrap_or_default();
    if state.is_empty() {
        return Ok(None);
    }
    borsh::from_slice(state)
        .map(Some)
        .map_err(|_| LiquidationError("invalid_private_account"))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub account_id: String,
    pub asset: Asset,
    #[serde(default)]
    pub private_accounts: Vec<PrivateAccount>,
}

/// Previews an empty holding of one of the tokens on an account of the wallet.
pub fn preview_prepare(request: PrepareRequest) -> LiquidationResult {
    let rpc = Rpc::new(&request.sequencer)?;
    prepare(
        &WithPrivate::new(&rpc, request.private_accounts)?,
        parse_id(&request.liquidation_program_id)?,
        parse_id(&request.account_id)?,
        request.asset,
    )
}

/// [`preview_prepare`] on any chain.
pub fn prepare(
    chain: &dyn Chain,
    program: AccountId,
    account: AccountId,
    asset: Asset,
) -> LiquidationResult {
    let (house, ledger) = read_house_and_ledger(chain, program)?;
    let definition = asset
        .definition(&house, ledger.as_ref())?
        .ok_or(LiquidationError("bad_request"))?;
    let found = token_state(chain, &house, account)?.map(|_| {
        Refusal(
            "holding_exists",
            "this account already holds a token; a holding is of one token only",
        )
    });
    let token = |id| Actor::new(id, house.token_program_id);
    let plan = Plan::root(token(account), true)
        .reaches(token(definition))
        .encoded(&Message::InitializeHolding { definition })?;
    Ok(attach(outcome(found, account), plan))
}

fn outcome(found: Option<Refusal>, account: AccountId) -> Value {
    with_ids(
        json!({
            "accepted": found.is_none(),
            "refusals": found.map(Refusal::json).into_iter().collect::<Vec<_>>(),
        }),
        [("accountId", account)],
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveRequest {
    pub sequencer: String,
    pub liquidation_program_id: String,
    pub from_id: String,
    pub to_id: String,
    pub asset: Asset,
    pub amount: String,
    #[serde(default)]
    pub private_accounts: Vec<PrivateAccount>,
}

/// Previews a transfer between two holdings, which may be public or the wallet's private ones.
pub fn preview_move(request: MoveRequest) -> LiquidationResult {
    let rpc = Rpc::new(&request.sequencer)?;
    move_tokens(
        &WithPrivate::new(&rpc, request.private_accounts)?,
        parse_id(&request.liquidation_program_id)?,
        parse_id(&request.from_id)?,
        parse_id(&request.to_id)?,
        request.asset,
        parse_amount(&request.amount)?,
    )
}

/// [`preview_move`] on any chain.
pub fn move_tokens(
    chain: &dyn Chain,
    program: AccountId,
    from: AccountId,
    to: AccountId,
    asset: Asset,
    amount: u128,
) -> LiquidationResult {
    let (house, ledger) = read_house_and_ledger(chain, program)?;
    let definition = asset.definition(&house, ledger.as_ref())?;
    // What an account holds of it; nothing if it couldn't receive any.
    let held = |id| -> LiquidationResult<Option<u128>> {
        let Some(definition) = definition else {
            let accounts = chain.accounts(&[id])?;
            let state = accounts
                .first()
                .map(|account| account.data.actor_state(NATIVE_TOKEN_PROGRAM_ID).as_ref())
                .unwrap_or_default();
            return native_token::decode_balance(state)
                .map(Some)
                .map_err(|_| LiquidationError("invalid_private_account"));
        };
        Ok(match token_state(chain, &house, id)? {
            Some(TokenState::Holding(holding)) if holding.definition_id == definition => {
                Some(holding.balance)
            }
            _ => None,
        })
    };
    let found = if from == to || amount == 0 {
        Some(Refusal("nothing_moved", "this moves nothing"))
    } else if held(from)?.is_none_or(|balance| balance < amount) {
        Some(Refusal("insufficient_balance", "insufficient balance"))
    } else if held(to)?.is_none() {
        Some(Refusal(
            "recipient_not_ready",
            "recipient has no token holding; initialize it first",
        ))
    } else {
        None
    };
    let token = definition.map_or(NATIVE_TOKEN_PROGRAM_ID, |_| house.token_program_id);
    let plan = Plan::root(Actor::new(from, token), true).reaches(Actor::new(to, token));
    let plan = if definition.is_some() {
        plan.encoded(&Message::Transfer { to, amount })?
    } else {
        plan.encoded(&native_token::Message::Transfer { to, amount })?
    };
    let mut preview = with_ids(outcome(found, from), [("fromId", from), ("toId", to)]);
    preview["amount"] = json!(amount.to_string());
    Ok(attach(preview, plan))
}
