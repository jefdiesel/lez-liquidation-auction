//! `Liquidate`: from the keeper's message to an open auction. The steps are in the crate's docs.
//!
//! The price is read after the host has moved the collateral, because the host's reply brings the
//! clock's time that the price's age is measured against. The order costs nothing in safety: a
//! price that is refused reverts the seizure with everything else.

use lee_core::{
    account::{AccountId, Actor},
    program::{ReceiveInput, Response, SyncMessage},
};
use liquidation_core::{
    auction::{liquidator_reward, starting_price, QuoteDirection},
    compute_auction_pda, compute_auction_pda_seed, compute_proceeds_pda, compute_proceeds_pda_seed,
    Auction, House, Internal, LiquidationState, Opening, Seizure,
};
use program_revert::{require, revert, UnwrapOrRevert as _, INVALID_INPUT};
use stablecoin_core::LiquidationReply;
use twap_oracle_core::{OraclePrice, PriceReply, ReadPrice};

use crate::{
    bid::shortfall_report, house_actor, ledger_actor, own_actor, program_id, save_auction,
    save_opening,
};

/// At the house, from anyone.
///
/// # Failures
/// - `"the reward cannot go to the auction itself"`: it would leave and come back, and the auction
///   would count it as gone.
pub(crate) fn liquidate(
    input: &ReceiveInput,
    house: House,
    position: AccountId,
    nonce: u64,
    reward_to: AccountId,
) -> Response {
    let auction = compute_auction_pda(program_id(input), position, nonce);
    require!(
        INVALID_INPUT,
        reward_to != auction,
        "the reward cannot go to the auction itself"
    );
    let holding = Actor::new(auction, house.token_program_id);
    let engine = house.host_engine();
    let collateral = house.collateral_definition_id;
    let proceeds = Actor::new(
        compute_proceeds_pda(program_id(input), auction),
        house.token_program_id,
    );
    let stablecoin = house.stablecoin_definition_id;
    // The holding's message is a sync one, so the transaction must declare it and the collateral's
    // credit lands in this transaction, never in a mailbox. Its seed also admits the account.
    Response::keep_state()
        .send(
            SyncMessage::new(
                holding,
                &token_core::Message::InitializeHolding {
                    definition: collateral,
                },
            )
            .with_pda_seeds([compute_auction_pda_seed(position, nonce)]),
        )
        .send(
            SyncMessage::new(
                proceeds,
                &token_core::Message::InitializeHolding {
                    definition: stablecoin,
                },
            )
            .with_pda_seeds([compute_proceeds_pda_seed(auction)]),
        )
        .send_sync(
            own_actor(input, auction),
            &Internal::Prepare(Opening {
                house,
                position,
                nonce,
                reward_to,
                seizure: None,
            }),
        )
        .send_sync(
            engine,
            &stablecoin_core::Message::Liquidate {
                position,
                collateral_to: auction,
            },
        )
        .send_sync(own_actor(input, auction), &Internal::AssertOpened)
}

/// At the auction's account, from the house.
///
/// # Failures
/// - `"only the house may send this"`.
/// - `"this auction already exists"`.
pub(crate) fn prepare(input: &ReceiveInput, opening: Opening) -> Response {
    assert_from_house(input);
    require!(
        INVALID_INPUT,
        input.pre_state.is_empty(),
        "this auction already exists"
    );
    save_opening(opening)
}

/// At the house, from the host's engine: the collateral is in the auction's holding.
///
/// # Failures
/// - `"the host's reply must decode"`.
/// - `"the host uses other tokens than this program was initialized with"`: the auction would raise
///   and burn a token that is not the debt's.
pub(crate) fn on_host_reply(input: &ReceiveInput, house: &House) -> Response {
    let reply: LiquidationReply = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "the host's reply must decode");
    require!(
        INVALID_INPUT,
        reply.token_program_id == house.token_program_id
            && reply.collateral_definition_id == house.collateral_definition_id
            && reply.stablecoin_definition_id == house.stablecoin_definition_id,
        "the host uses other tokens than this program was initialized with"
    );
    Response::keep_state().send_sync(
        own_actor(input, reply.collateral_to),
        &Internal::Seized {
            position: reply.position,
            seizure: Seizure {
                collateral: reply.collateral_seized,
                debt: reply.debt_to_cover,
                at: reply.now,
            },
        },
    )
}

/// At the auction, from the house: note the seizure and ask the feed for the price.
///
/// # Failures
/// - `"only the house may send this"`.
/// - `"this auction is not waiting for a seizure"`, the second report of one included.
pub(crate) fn seized(input: &ReceiveInput, position: AccountId, seizure: Seizure) -> Response {
    assert_from_house(input);
    let mut opening = opening_state(input);
    require!(
        INVALID_INPUT,
        opening.position == position && opening.seizure.is_none(),
        "this auction is not waiting for a seizure"
    );
    opening.seizure = Some(seizure);
    let feed = opening.house.price_feed();
    save_opening(opening).send_sync(feed, &ReadPrice)
}

/// At the auction, from the price feed: open at its price and pay the liquidator.
///
/// The liquidator is paid here, once, out of the seized collateral: what is left is the lot, and no
/// later step has a reward to think of.
///
/// # Failures
/// - `"this auction is not waiting for a price"`.
/// - `"price feed reply must decode"`.
/// - The refusals of [`usable_price`].
pub(crate) fn on_price(input: &ReceiveInput, opening: &Opening) -> Response {
    let seizure = opening
        .seizure
        .unwrap_or_revert(INVALID_INPUT, "this auction is not waiting for a price");
    let reply: PriceReply = borsh::from_slice(&input.message)
        .unwrap_or_revert(INVALID_INPUT, "price feed reply must decode");
    let house = &opening.house;
    let starting_price = match usable_price(house, &reply.price, seizure.at) {
        Ok(price) => price,
        Err(reason) => revert!(INVALID_INPUT, "{reason}"),
    };
    let reward = liquidator_reward(seizure.collateral, house.reward_ratio);
    let mut auction = Auction {
        position: opening.position,
        nonce: opening.nonce,
        host_program_id: house.host_program_id,
        token_program_id: house.token_program_id,
        discount: house.discount,
        starting_price,
        opened_at: seizure.at,
        collateral_seized: seizure.collateral,
        reward,
        collateral_sold: 0,
        collateral_claimed: 0,
        debt_to_cover: seizure.debt,
        debt_covered: 0,
        shortfall: 0,
        pending: None,
    };
    // A position that held nothing leaves nothing to sell.
    if auction.remaining_collateral() == 0 {
        auction.shortfall = auction.remaining_debt();
    }
    let report = shortfall_report(&auction);
    let mut opened = save_auction(auction);
    if let Some(report) = report {
        opened = opened.send_sync(ledger_actor(input), &report);
    }
    if reward == 0 {
        return opened;
    }
    opened.send(
        SyncMessage::new(
            Actor::new(input.receiver.account_id, house.token_program_id),
            &token_core::Message::Transfer {
                to: opening.reward_to,
                amount: reward,
            },
        )
        .with_pda_seeds([compute_auction_pda_seed(opening.position, opening.nonce)]),
    )
}

/// The price in collateral per stablecoin, scaled by `auction::ONE`, or why the feed's quote opens
/// no auction.
fn usable_price(house: &House, quote: &OraclePrice, now: u64) -> Result<u128, &'static str> {
    let stablecoin = house.stablecoin_definition_id;
    let collateral = house.collateral_definition_id;
    let pair = (quote.base_asset, quote.quote_asset);
    let direction = if pair == (stablecoin, collateral) {
        QuoteDirection::CollateralPerStablecoin
    } else if pair == (collateral, stablecoin) {
        QuoteDirection::StablecoinPerCollateral
    } else {
        return Err("the price feed does not price the stablecoin/collateral pair");
    };
    let age = now
        .checked_sub(quote.timestamp)
        .ok_or("the feed's price is dated in the future")?;
    if age > house.maximum_price_age_milliseconds {
        return Err("the feed's price is stale");
    }
    starting_price(quote.price, direction).ok_or("the feed's price is zero or out of range")
}

/// At the auction, from the house, after everything else: a host or a feed that never answered
/// would leave the auction half open.
///
/// # Failures
/// - `"only the house may send this"`.
/// - `"the host or the price feed did not reply"`.
pub(crate) fn assert_opened(input: &ReceiveInput) -> Response {
    assert_from_house(input);
    require!(
        INVALID_INPUT,
        matches!(
            LiquidationState::decode(&input.pre_state),
            Some(LiquidationState::Auction(_))
        ),
        "the host or the price feed did not reply"
    );
    Response::keep_state()
}

fn opening_state(input: &ReceiveInput) -> Opening {
    match LiquidationState::decode(&input.pre_state) {
        Some(LiquidationState::Opening(opening)) => opening,
        Some(
            LiquidationState::House(_)
            | LiquidationState::Auction(_)
            | LiquidationState::Ledger(_)
            | LiquidationState::SurplusAuction(_)
            | LiquidationState::DebtAuction(_),
        )
        | None => revert!(INVALID_INPUT, "this auction is not waiting for a seizure"),
    }
}

fn assert_from_house(input: &ReceiveInput) {
    require!(
        INVALID_INPUT,
        input.from == Some(house_actor(input)),
        "only the house may send this"
    );
}

#[cfg(test)]
mod tests {
    use crate::test_utils::*;

    const NOW: u64 = 50_000;

    fn waiting_for_price() -> LiquidationState {
        LiquidationState::Opening(opening(Some(Seizure {
            collateral: 1_000,
            debt: 600,
            at: NOW,
        })))
    }

    fn quote(price: u128, timestamp: u64) -> OraclePrice {
        OraclePrice {
            base_asset: STABLECOIN_DEFINITION,
            quote_asset: COLLATERAL_DEFINITION,
            price,
            timestamp,
            source_id: FEED,
            confidence_interval: 0,
        }
    }

    /// 1.25 collateral per stablecoin.
    const QUOTE: u128 = QUOTE_ONE / 4 * 5;

    fn on_price(price: OraclePrice) -> Response {
        run(
            auction_actor(),
            Some(feed()),
            false,
            Some(&waiting_for_price()),
            &PriceReply { price },
        )
    }

    fn opened(response: &Response) -> Auction {
        saved_auction(response)
    }

    #[test]
    fn the_house_prepares_asks_the_host_and_checks_last() {
        let response = run(
            house_actor(),
            None,
            false,
            Some(&LiquidationState::House(house())),
            &Message::Liquidate {
                position: OWNER,
                nonce: NONCE,
                reward_to: KEEPER,
            },
        );
        assert_eq!(
            response,
            Response::keep_state()
                .send(
                    SyncMessage::new(
                        token(auction_id()),
                        &token_core::Message::InitializeHolding {
                            definition: COLLATERAL_DEFINITION
                        }
                    )
                    .with_pda_seeds([compute_auction_pda_seed(OWNER, NONCE)])
                )
                .send(
                    SyncMessage::new(
                        proceeds(),
                        &token_core::Message::InitializeHolding {
                            definition: STABLECOIN_DEFINITION
                        }
                    )
                    .with_pda_seeds([compute_proceeds_pda_seed(auction_id())])
                )
                .send_sync(auction_actor(), &Internal::Prepare(opening(None)))
                .send_sync(
                    host(),
                    &stablecoin_core::Message::Liquidate {
                        position: OWNER,
                        collateral_to: auction_id(),
                    }
                )
                .send_sync(auction_actor(), &Internal::AssertOpened)
        );
    }

    #[test]
    #[should_panic(expected = "the reward cannot go to the auction itself")]
    fn a_reward_to_the_auction_panics() {
        let _ = run(
            house_actor(),
            None,
            false,
            Some(&LiquidationState::House(house())),
            &Message::Liquidate {
                position: OWNER,
                nonce: NONCE,
                reward_to: auction_id(),
            },
        );
    }

    fn host_reply() -> LiquidationReply {
        LiquidationReply {
            position: OWNER,
            collateral_to: auction_id(),
            collateral_seized: 1_000,
            debt_to_cover: 600,
            normalized_debt_removed: 600,
            redemption_price: ONE,
            now: NOW,
            token_program_id: TOKEN,
            collateral_definition_id: COLLATERAL_DEFINITION,
            stablecoin_definition_id: STABLECOIN_DEFINITION,
        }
    }

    fn on_host_reply(reply: &LiquidationReply) -> Response {
        run(
            house_actor(),
            Some(host()),
            false,
            Some(&LiquidationState::House(house())),
            reply,
        )
    }

    #[test]
    fn the_house_passes_the_hosts_report_on() {
        assert_eq!(
            on_host_reply(&host_reply()),
            Response::keep_state().send_sync(
                auction_actor(),
                &Internal::Seized {
                    position: OWNER,
                    seizure: Seizure {
                        collateral: 1_000,
                        debt: 600,
                        at: NOW,
                    },
                }
            )
        );
    }

    #[test]
    #[should_panic(expected = "the host uses other tokens")]
    fn a_host_with_another_token_program_panics() {
        let _ = on_host_reply(&LiquidationReply {
            token_program_id: HOST,
            ..host_reply()
        });
    }

    #[test]
    #[should_panic(expected = "the host uses other tokens")]
    fn a_host_with_another_collateral_panics() {
        let _ = on_host_reply(&LiquidationReply {
            collateral_definition_id: STABLECOIN_DEFINITION,
            ..host_reply()
        });
    }

    #[test]
    #[should_panic(expected = "the host uses other tokens")]
    fn a_host_with_another_stablecoin_panics() {
        let _ = on_host_reply(&LiquidationReply {
            stablecoin_definition_id: OWNER,
            ..host_reply()
        });
    }

    #[test]
    fn the_seizure_is_noted_and_the_price_is_asked_for() {
        let seizure = Seizure {
            collateral: 1_000,
            debt: 600,
            at: NOW,
        };
        let response = run(
            auction_actor(),
            Some(house_actor()),
            false,
            Some(&LiquidationState::Opening(opening(None))),
            &Internal::Seized {
                position: OWNER,
                seizure,
            },
        );
        assert_eq!(
            response,
            Response::set_state(waiting_for_price().encode()).send_sync(feed(), &ReadPrice)
        );
    }

    /// 1.25 either way round, never 0.8.
    #[test]
    fn it_opens_at_the_price_and_pays_the_liquidator() {
        let response = on_price(quote(QUOTE, NOW));
        let auction = opened(&response);
        assert_eq!(auction.starting_price, ONE / 4 * 5);
        assert_eq!(auction.opened_at, NOW);
        assert_eq!((auction.collateral_seized, auction.reward), (1_000, 50));
        assert_eq!(auction.remaining_collateral(), 950);
        assert_eq!(auction.remaining_debt(), 600);
        assert_eq!(auction.shortfall, 0);
        assert_eq!(
            response.sync_messages,
            vec![SyncMessage::new(
                token(auction_id()),
                &token_core::Message::Transfer {
                    to: KEEPER,
                    amount: 50
                }
            )
            .with_pda_seeds([compute_auction_pda_seed(OWNER, NONCE)])]
        );

        let reciprocal = OraclePrice {
            base_asset: COLLATERAL_DEFINITION,
            quote_asset: STABLECOIN_DEFINITION,
            ..quote(QUOTE_ONE / 5 * 4, NOW)
        };
        let price = opened(&on_price(reciprocal)).starting_price;
        assert!(price.abs_diff(ONE / 4 * 5) < ONE / 1_000_000, "{price}");
    }

    #[test]
    fn a_price_of_exactly_the_maximum_age_is_used() {
        let _ = opened(&on_price(quote(QUOTE, NOW - 10_000)));
    }

    #[test]
    #[should_panic(expected = "the feed's price is stale")]
    fn an_older_price_panics() {
        let _ = on_price(quote(QUOTE, NOW - 10_001));
    }

    #[test]
    #[should_panic(expected = "the feed's price is dated in the future")]
    fn a_price_from_the_future_panics() {
        let _ = on_price(quote(QUOTE, NOW + 1));
    }

    #[test]
    #[should_panic(expected = "the feed's price is zero or out of range")]
    fn a_zero_price_panics() {
        let _ = on_price(quote(0, NOW));
    }

    #[test]
    #[should_panic(expected = "does not price the stablecoin/collateral pair")]
    fn a_price_of_another_pair_panics() {
        let _ = on_price(OraclePrice {
            base_asset: OWNER,
            ..quote(QUOTE, NOW)
        });
    }

    #[test]
    #[should_panic(expected = "this auction is not waiting for a price")]
    fn a_price_before_the_seizure_panics() {
        let _ = run(
            auction_actor(),
            Some(feed()),
            false,
            Some(&LiquidationState::Opening(opening(None))),
            &PriceReply {
                price: quote(QUOTE, NOW),
            },
        );
    }

    /// Anyone else's reply is read as a public message, and is not one.
    #[test]
    #[should_panic(expected = "liquidation message must decode")]
    fn a_price_from_another_actor_panics() {
        let _ = run(
            auction_actor(),
            Some(Actor::new(FEED, HOST)),
            false,
            Some(&waiting_for_price()),
            &PriceReply {
                price: quote(QUOTE, NOW),
            },
        );
    }

    #[test]
    #[should_panic(expected = "the host or the price feed did not reply")]
    fn an_auction_left_opening_panics() {
        let _ = run(
            auction_actor(),
            Some(house_actor()),
            false,
            Some(&waiting_for_price()),
            &Internal::AssertOpened,
        );
    }

    #[test]
    #[should_panic(expected = "this auction already exists")]
    fn preparing_an_auction_twice_panics() {
        let _ = run(
            auction_actor(),
            Some(house_actor()),
            false,
            Some(&LiquidationState::Auction(auction())),
            &Internal::Prepare(opening(None)),
        );
    }

    #[test]
    #[should_panic(expected = "only the house may send this")]
    fn a_seizure_reported_by_a_seat_panics() {
        let _ = run(
            auction_actor(),
            Some(own(BIDDER)),
            false,
            Some(&LiquidationState::Opening(opening(None))),
            &Internal::Seized {
                position: OWNER,
                seizure: Seizure {
                    collateral: 1,
                    debt: 1,
                    at: 1,
                },
            },
        );
    }

    use liquidation_core::{
        auction::{ONE, QUOTE_ONE},
        compute_auction_pda_seed, compute_proceeds_pda_seed, Seizure,
    };
    use stablecoin_core::LiquidationReply;
    use twap_oracle_core::{OraclePrice, PriceReply, ReadPrice};
}
