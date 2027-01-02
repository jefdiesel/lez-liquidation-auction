//! Account ids and amounts as the module's callers write them.

use lee_core::account::AccountId;
use serde_json::{json, Map, Value};

use crate::{LiquidationError, LiquidationResult};

/// 64 hex characters or base58; never the zero id. The module's own reading of an id (`cleanId`)
/// drops the same characters around it. If it dropped fewer, it would miss a private account.
pub fn parse_id(value: &str) -> LiquidationResult<AccountId> {
    let value = value.trim_matches(|character: char| character.is_ascii_whitespace());
    let mut bytes = [0_u8; 32];
    let id = if hex::decode_to_slice(value, &mut bytes).is_ok() {
        AccountId::new(bytes)
    } else {
        value
            .parse()
            .map_err(|_| LiquidationError("invalid_account_id"))?
    };
    if id == AccountId::default() {
        return Err(LiquidationError("invalid_account_id"));
    }
    Ok(id)
}

pub fn parse_amount(value: &str) -> LiquidationResult<u128> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(LiquidationError("invalid_amount"));
    }
    value
        .parse()
        .map_err(|_| LiquidationError("invalid_amount"))
}

#[must_use]
pub fn hex_id(id: AccountId) -> String {
    hex::encode(id.into_value())
}

/// `key` in base58 and `keyHex` in hex.
pub(crate) fn insert_id(object: &mut Map<String, Value>, key: &str, id: AccountId) {
    object.insert(key.to_owned(), json!(id.to_string()));
    object.insert(format!("{key}Hex"), json!(hex_id(id)));
}

/// `json!` object plus ids.
pub(crate) fn with_ids<const N: usize>(mut value: Value, ids: [(&str, AccountId); N]) -> Value {
    if let Some(object) = value.as_object_mut() {
        for (key, id) in ids {
            insert_id(object, key, id);
        }
    }
    value
}
