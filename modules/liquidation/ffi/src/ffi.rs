use std::{
    ffi::{c_char, CStr, CString},
    panic::{catch_unwind, AssertUnwindSafe},
};

use sequencer_reads::{NoncesRequest, ReceiptRequest};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::{
    BidRequest, ClaimRequest, CloseRequest, DeploymentRequest, HoldingsRequest, LiquidateRequest,
    LiquidationResult, MoveRequest, OverviewRequest, OwnAuctionsRequest, PrepareRequest,
    PriceRequest, ProgramRequest, ProgramsRequest, StartRequest, SyncRequest, SystemRequest,
};

/// `{"ok":true,"value":…}` or `{"ok":false,"error":"code"}`.
///
/// # Safety
/// `request` must be null or point to a live NUL-terminated byte string.
unsafe fn call<T: DeserializeOwned>(
    request: *const c_char,
    operation: fn(T) -> LiquidationResult,
) -> *mut c_char {
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<Value, &'static str> {
        if request.is_null() {
            return Err("bad_request");
        }
        // SAFETY: Not null, and live and NUL-terminated by this function's contract.
        let text = unsafe { CStr::from_ptr(request) };
        let request = text
            .to_str()
            .ok()
            .and_then(|text| serde_json::from_str(text).ok())
            .ok_or("bad_request")?;
        operation(request).map_err(|error| error.0)
    }))
    .unwrap_or(Err("backend_error"));
    let reply = match result {
        Ok(value) => json!({"ok": true, "value": value}),
        Err(error) => json!({"ok": false, "error": error}),
    };
    // JSON text has no NUL.
    CString::new(reply.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}

#[unsafe(no_mangle)]
/// Reads the deployment's addresses, settings and what stops liquidations now.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_deployment(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<DeploymentRequest>(request_json, crate::deployment) }
}

#[unsafe(no_mangle)]
/// Reads blocks from where the cursor stands and returns the new cursor.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_sync(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<SyncRequest>(request_json, crate::sync) }
}

#[unsafe(no_mangle)]
/// Reads every listed position and auction at one block.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_overview(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<OverviewRequest>(request_json, crate::overview) }
}

#[unsafe(no_mangle)]
/// Reads every auction of some positions, the finished ones too.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_own_auctions(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<OwnAuctionsRequest>(request_json, crate::own_auctions) }
}

#[unsafe(no_mangle)]
/// Previews `Liquidate` and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_liquidate(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<LiquidateRequest>(request_json, crate::preview_liquidate) }
}

#[unsafe(no_mangle)]
/// Previews `Bid` and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_bid(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<BidRequest>(request_json, crate::preview_bid) }
}

#[unsafe(no_mangle)]
/// Previews `Claim` and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_claim(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<ClaimRequest>(request_json, crate::preview_claim) }
}

#[unsafe(no_mangle)]
/// Reads the ledger and the latest surplus and debt auction.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_system(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<SystemRequest>(request_json, crate::system) }
}

#[unsafe(no_mangle)]
/// Previews `Settle` and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_settle(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<SystemRequest>(request_json, crate::preview_settle) }
}

#[unsafe(no_mangle)]
/// Previews the start of a surplus or a debt auction and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_start(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<StartRequest>(request_json, crate::preview_start) }
}

#[unsafe(no_mangle)]
/// Previews `Close` and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_close(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<CloseRequest>(request_json, crate::preview_close) }
}

#[unsafe(no_mangle)]
/// Previews a record of the price or its publication and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_price(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<PriceRequest>(request_json, crate::preview_price) }
}

#[unsafe(no_mangle)]
/// Previews an empty holding of one of the tokens and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_prepare(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<PrepareRequest>(request_json, crate::preview_prepare) }
}

#[unsafe(no_mangle)]
/// Previews a transfer between two holdings and builds its submission plan.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_preview_move(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<MoveRequest>(request_json, crate::preview_move) }
}

#[unsafe(no_mangle)]
/// Reads the code of a deployed program from the chain.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_program(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<ProgramRequest>(request_json, crate::program) }
}

#[unsafe(no_mangle)]
/// Says whether a public transaction may name these programs of a deployment.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_programs(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<ProgramsRequest>(request_json, crate::known) }
}

#[unsafe(no_mangle)]
/// Reads what became of a transaction: pending, applied or reverted.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_receipt(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<ReceiptRequest>(request_json, crate::receipt) }
}

#[unsafe(no_mangle)]
/// Reads the nonces of accounts and the chain's height.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_nonces(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<NoncesRequest>(request_json, crate::nonces) }
}

#[unsafe(no_mangle)]
/// Reads which accounts hold the deployment's tokens.
///
/// # Safety
/// `request_json` must be null or point to a live NUL-terminated byte string.
pub unsafe extern "C" fn liquidation_holdings(request_json: *const c_char) -> *mut c_char {
    // SAFETY: Forwarded from this function's caller contract.
    unsafe { call::<HoldingsRequest>(request_json, crate::holdings) }
}

#[unsafe(no_mangle)]
/// Frees a string returned by any function of this library.
///
/// # Safety
/// `value` must be null or a string this library returned, not freed before.
pub unsafe extern "C" fn liquidation_free(value: *mut c_char) {
    if !value.is_null() {
        // SAFETY: The caller passes a pointer `CString::into_raw` gave out, once.
        drop(unsafe { CString::from_raw(value) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(pointer: *mut c_char) -> Value {
        // SAFETY: `call` returned it, and it is freed once.
        let text = unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .expect("utf-8")
            .to_owned();
        // SAFETY: As above.
        unsafe { liquidation_free(pointer) };
        serde_json::from_str(&text).expect("json")
    }

    #[test]
    fn bad_requests_and_panics_come_back_as_codes() {
        // SAFETY: Null is allowed.
        let null = reply(unsafe { liquidation_deployment(std::ptr::null()) });
        assert_eq!(null, json!({"ok": false, "error": "bad_request"}));
        let unknown = cr#"{"sequencer":"http://127.0.0.1:1","liquidationProgramId":"1","extra":1}"#;
        // SAFETY: A literal.
        let unknown = reply(unsafe { liquidation_deployment(unknown.as_ptr()) });
        assert_eq!(unknown["error"], "bad_request");
        // SAFETY: A literal.
        let panicked = reply(unsafe { call::<Value>(c"{}".as_ptr(), |_| panic!("on purpose")) });
        assert_eq!(panicked["error"], "backend_error");
        // SAFETY: Null is allowed.
        unsafe { liquidation_free(std::ptr::null_mut()) };
    }
}
