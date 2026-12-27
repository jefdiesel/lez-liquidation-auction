//! `Claim`: the position's owner takes the collateral that covering the debt did not need, to a
//! holding it names. It is never sent back by itself: the position's vault would strand it, since
//! the position no longer counts it.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{compute_auction_pda_seed, Internal};
use program_revert::{require, INVALID_INPUT};
use stablecoin_core::compute_position_vault_pda;

use crate::{auction_state, own_actor, save_auction};

/// At the position's account, authorized by it: pass the claim on to the auction, which knows the
/// owner by this account.
///
/// # Failures
/// - `"the owner must authorize the claim"`.
pub(crate) fn claim(input: &ReceiveInput, auction: AccountId, to: AccountId) -> Response {
    require!(
        INVALID_INPUT,
        input.is_authorized(),
        "the owner must authorize the claim"
    );
    Response::keep_state().send_sync(own_actor(input, auction), &Internal::Claim { to })
}

/// At the auction, from a seat: send all that is left to `to`.
///
/// # Failures
/// - `"this account has no auction"`.
/// - `"only the position's owner may claim"`.
/// - `"this auction is still running"`, a bid waiting for the clock included.
/// - `"nothing is left to claim"`, after a claim or when everything was sold.
/// - `"the collateral cannot go to the position's vault or the auction itself"`.
pub(crate) fn claimed(input: &ReceiveInput, to: AccountId) -> Response {
    let mut auction = auction_state(input);
    let position = auction.position;
    require!(
        INVALID_INPUT,
        input.from == Some(own_actor(input, position)),
        "only the position's owner may claim"
    );
    require!(
        INVALID_INPUT,
        !auction.lot().is_open() && auction.pending.is_none(),
        "this auction is still running"
    );
    let amount = auction.remaining_collateral();
    require!(INVALID_INPUT, amount > 0, "nothing is left to claim");
    require!(
        INVALID_INPUT,
        to != input.receiver.account_id
            && to != compute_position_vault_pda(auction.host_program_id, position),
        "the collateral cannot go to the position's vault or the auction itself"
    );
    auction.collateral_claimed = amount;
    let holding = Actor::new(input.receiver.account_id, auction.token_program_id);
    let seed = compute_auction_pda_seed(position, auction.nonce);
    save_auction(auction).send(
        SyncMessage::new(holding, &token_core::Message::Transfer { to, amount })
            .with_pda_seeds([seed]),
    )
}

#[cfg(test)]
mod tests {
    use crate::test_utils::*;

    fn claim_from(seat: AccountId, state: Auction, to: AccountId) -> Response {
        run(
            auction_actor(),
            Some(own(seat)),
            false,
            Some(&LiquidationState::Auction(state)),
            &Internal::Claim { to },
        )
    }

    #[test]
    fn the_seat_passes_an_authorized_claim_on() {
        let message = Message::Claim {
            auction: auction_id(),
            to: KEEPER,
        };
        assert_eq!(
            run(own(OWNER), None, true, None, &message),
            Response::keep_state().send_sync(auction_actor(), &Internal::Claim { to: KEEPER })
        );
    }

    #[test]
    #[should_panic(expected = "the owner must authorize the claim")]
    fn an_unsigned_claim_panics() {
        let message = Message::Claim {
            auction: auction_id(),
            to: KEEPER,
        };
        let _ = run(own(OWNER), None, false, None, &message);
    }

    #[test]
    fn the_owner_takes_everything_left_once() {
        let response = claim_from(OWNER, ended(), KEEPER);
        assert_eq!(
            response.sync_messages,
            vec![SyncMessage::new(
                token(auction_id()),
                &token_core::Message::Transfer {
                    to: KEEPER,
                    amount: 185
                }
            )
            .with_pda_seeds([compute_auction_pda_seed(OWNER, NONCE)])]
        );
        let after = saved_auction(&response);
        assert_eq!(after.collateral_claimed, 185);
        assert_eq!(after.remaining_collateral(), 0);
        assert_eq!(after.shortfall, 0);
    }

    #[test]
    #[should_panic(expected = "nothing is left to claim")]
    fn a_second_claim_panics() {
        let claimed = Auction {
            collateral_claimed: 185,
            ..ended()
        };
        let _ = claim_from(OWNER, claimed, KEEPER);
    }

    #[test]
    #[should_panic(expected = "this auction is still running")]
    fn a_claim_during_the_auction_panics() {
        let _ = claim_from(OWNER, auction(), KEEPER);
    }

    #[test]
    #[should_panic(expected = "only the position's owner may claim")]
    fn a_claim_from_another_seat_panics() {
        let _ = claim_from(BIDDER, ended(), KEEPER);
    }

    #[test]
    #[should_panic(expected = "the collateral cannot go to the position's vault")]
    fn a_claim_to_the_vault_panics() {
        let _ = claim_from(
            OWNER,
            ended(),
            stablecoin_core::compute_position_vault_pda(HOST, OWNER),
        );
    }

    #[test]
    #[should_panic(expected = "the collateral cannot go to the position's vault")]
    fn a_claim_to_the_auction_panics() {
        let _ = claim_from(OWNER, ended(), auction_id());
    }

    use liquidation_core::compute_auction_pda_seed;
}
