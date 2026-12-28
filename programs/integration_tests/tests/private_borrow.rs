//! Can a private account borrow from the stablecoin, and can anyone else reach that loan?
//!
//! First run on the unmodified stablecoin, at lez-programs `22305f1`: the loan goes bad and only
//! its owner can touch it, and a private transaction settles only while the public reply it
//! predicted still holds.
#[expect(dead_code, reason = "shared harness")]
#[path = "stablecoin/harness.rs"]
mod harness;
use clock_core::{clock_account_id, clock_actor};
use harness::*;
use integration_test_methods::PRICE_SOURCE_ELF;
use integration_tests::{
    key,
    private::{PrivateAccount, PrivateCall},
    tick,
};
use lee::V03State;
use lee_core::account::AccountId;
use stablecoin_core::{
    collateralization::collateralization_values, math::mul_div_ceil, Message, Position,
    StablecoinState, FIXED_POINT_ONE,
};
use stablecoin_methods::STABLECOIN_ELF;
use token_methods::TOKEN_ELF;
use twap_oracle_methods::TWAP_ORACLE_ELF;
type U512 = alloy_primitives::U512;
const COLLATERAL: u128 = 150_000_000;
const DAY: u64 = 86_400_000;

fn catalog(w: &World) -> Vec<(AccountId, &'static [u8])> {
    let clock: &'static [u8] = Box::leak(programs::clock().elf().to_vec().into_boxed_slice());
    vec![
        (w.stablecoin, STABLECOIN_ELF),
        (w.token, TOKEN_ELF),
        (w.oracle, TWAP_ORACLE_ELF),
        (SOURCE, PRICE_SOURCE_ELF),
        (clock_account_id(), clock),
    ]
}
fn pos(w: &World, debt: u128) -> Position {
    Position {
        token_program_id: TOKEN,
        collateral_definition_id: w.collateral_definition,
        collateral_amount: COLLATERAL,
        normalized_debt_amount: debt,
        pending_burn: None,
    }
}
fn opened() -> (World, User, PrivateAccount) {
    let mut w = world();
    initialize(&mut w);
    let funds = user(&mut w, 30, 400_000_000);
    let mut owner = PrivateAccount::new(110);
    let programs = catalog(&w);
    let vault = vault_id(&w, owner.id());
    PrivateCall::to(
        stablecoin(&w, owner.id()),
        &Message::OpenPosition {
            collateral_holding: funds.collateral_id(),
            initial_collateral_amount: COLLATERAL,
        },
    )
    .authorized(&owner)
    .public(stablecoin(&w, engine_id(&w)))
    .public(token(&w, vault))
    .public(token(&w, w.collateral_definition))
    .public(token(&w, funds.collateral_id()))
    .signer(&funds.collateral)
    .submit(&mut w.state, &programs)
    .expect("a private account opens a position");
    owner.settle(
        &w.state,
        w.stablecoin,
        StablecoinState::Position(pos(&w, 0)).encode(),
    );
    (w, funds, owner)
}
fn borrow(
    w: &World,
    state: &mut V03State,
    funds: &User,
    owner: &PrivateAccount,
    prover: &PrivateAccount,
    amount: u128,
    settle_at: Option<u64>,
) -> Result<(), lee::error::LeeError> {
    let mut call = PrivateCall::to(
        stablecoin(w, owner.id()),
        &Message::GenerateDebt {
            to: funds.stable_id(),
            amount,
        },
    )
    .authorized(prover)
    .public(stablecoin(w, engine_id(w)))
    .public(clock_actor())
    .public(token(w, definition_id(w)))
    .public(token(w, surplus_id(w)))
    .public(token(w, funds.stable_id()));
    call.settle_at = settle_at;
    call.submit(state, &catalog(w))
}
fn short<T: std::fmt::Debug>(r: &Result<T, lee::error::LeeError>) -> String {
    match r {
        Ok(_) => "ACCEPTED".into(),
        Err(e) => format!(
            "refused: {}",
            format!("{e:?}").chars().take(170).collect::<String>()
        ),
    }
}

#[test]
fn a_private_loan_goes_bad_and_only_its_owner_can_touch_it() {
    let (mut w, funds, mut owner) = opened();
    let debt = 100_000_000;
    let mut state = w.state.clone();
    borrow(&w, &mut state, &funds, &owner, &owner, debt, None).expect("a private position borrows");
    w.state = state;
    owner.settle(
        &w.state,
        w.stablecoin,
        StablecoinState::Position(pos(&w, debt)).encode(),
    );
    println!(
        "RESULT private loan: ACCEPTED, paid out {}",
        holding_balance(&w, funds.stable_id())
    );
    for days in [6, 12, 60] {
        tick(&mut w.state, T0 + days * DAY);
        accrue(&mut w).expect("fees accrue");
        let e = engine(&w);
        let acc = e.fee.accumulated_rate_at_last_accrual;
        let h = collateralization_values(
            COLLATERAL,
            debt,
            U512::from(acc),
            U512::from(e.redemption.redemption_price_at_last_update),
            e.parameters.minimum_collateralization_ratio,
        );
        println!(
            "RESULT day {days}: owes {}, meets the ratio: {}, still in the total: {}",
            mul_div_ceil(debt, acc, FIXED_POINT_ONE),
            h.is_collateralized(),
            e.fee.total_normalized_debt
        );
        assert!(!h.is_collateralized());
    }
    // A stranger, publicly, with the position's id and their own signature.
    let stranger = key(77);
    let message = Message::WithdrawCollateral {
        to: funds.collateral_id(),
        amount: 1,
    };
    let (target, declared) = (
        stablecoin(&w, owner.id()),
        [
            stablecoin(&w, owner.id()),
            stablecoin(&w, engine_id(&w)),
            clock_actor(),
        ],
    );
    let r = integration_tests::submit(&mut w.state, target, &declared, &[&stranger], &message);
    println!("RESULT stranger, public: {}", short(&r));
    assert!(r.is_err());
    // A stranger, privately, proving with their own keys.
    let other = PrivateAccount::new(140);
    let mut state = w.state.clone();
    let r = borrow(&w, &mut state, &funds, &owner, &other, 1, None);
    println!("RESULT stranger, private: {}", short(&r));
    assert!(r.is_err());
    // What the chain itself stores under the owner's id.
    println!(
        "RESULT public state under the owner's id: {} bytes",
        w.state
            .get_account_by_id(owner.id())
            .data
            .actor_state(w.stablecoin)
            .as_ref()
            .len()
    );
}

/// The engine's reply carries the normalized debt that the loan adds: its amount divided by the fee
/// accumulator, rounded up. The accumulator only grows, so the same loan adds less the later it
/// settles; what is already recorded for a position does not change. For these loans the rounded
/// number is still the predicted one while the fees of the wait are worth less than one unit. After
/// that LEZ refuses the loan as a mispredicted reply.
#[test]
fn a_private_loan_when_time_passes_before_settlement() {
    let (w, funds, owner) = opened();
    let fee = engine(&w).parameters.stability_fee_per_millisecond - FIXED_POINT_ONE;
    println!("RESULT fee per ms: {fee} above 1.0");
    for (base, label) in [
        (T0, "proved right after the last accrual"),
        (T0 + 6 * DAY, "proved 6 days after it"),
    ] {
        for amount in [1_000_000_u128, 90_000_000] {
            for wait in [0_u64, 1_000, 12_000, 60_000, 600_000] {
                let mut state = w.state.clone();
                if base > T0 {
                    tick(&mut state, base);
                }
                let r = borrow(
                    &w,
                    &mut state,
                    &funds,
                    &owner,
                    &owner,
                    amount,
                    Some(base + wait),
                );
                println!(
                    "RESULT {label}, loan {amount}, settled {:>3}s later: {}",
                    wait / 1000,
                    short(&r)
                );
                if amount * u128::from(wait) * fee < FIXED_POINT_ONE {
                    r.expect("the reply is still the predicted one");
                } else {
                    let refusal = format!("{:?}", r.expect_err("the reply has changed"));
                    assert!(refusal.contains("CrossMessageMismatch"), "{refusal}");
                }
            }
        }
    }
}
