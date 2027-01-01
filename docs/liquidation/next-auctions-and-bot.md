# Plan: surplus auctions, debt auctions and the bot

This is the plan as it was written first. The bot of section 6 is built: [its README](../../modules/liquidation/bot/README.md). The two auctions are now being built, and [DECISIONS.md](../../programs/liquidation/DECISIONS.md), sections 10 to 13, says where they differ from it: the starting price, the cap on minting, the reply, the freeze and the balance formula. Where the two disagree, DECISIONS.md holds. It says what each part does, what the stablecoin program has to offer for it, and in which order to build them. RFP-014 asks for the two auctions in items 03 to 05 and for the bot in item 12.

## What is there now

- Stability fees are minted to the stablecoin's surplus holding. Nothing can take them out. Repaid debt passes through the same holding and is burned there in the same transaction, so a balance read between transactions is fees, and whatever strangers sent there.
- A collateral auction that ends with debt left writes it down as its `shortfall`. That stablecoin stays in circulation and nobody owes it. No total of the shortfalls is kept anywhere.
- The liquidation program's house is set once and has no surplus threshold and no protocol token.
- There is one stablecoin, one collateral and one house to a deployment.

## What each part needs from the stablecoin program

| Part | The stablecoin has to offer | Why the liquidation program can't do it alone |
| --- | --- | --- |
| Bad debt, for both auctions | Nothing new. The auctions report to our own house. | |
| Burning surplus against bad debt | `CancelBadDebt { amount }` at the engine, from the configured liquidation actor only: burns that much from the surplus holding. | The holding is a PDA of the stablecoin program. Only that program can sign for it. |
| Surplus auction | `ReleaseSurplus { amount, to }` at the engine, from the configured liquidation actor only: accrues the fee, then transfers from the surplus holding. It replies with the amount and what is left in the holding. | The same |
| Debt auction | Nothing new. Bidders pay stablecoin into the auction's own holding, which burns it, as collateral bids do today. | |
| Both auctions | `ConfigureLiquidation` stays as it is: once, by the admin. The actor that may liquidate is the actor that may take the surplus. | |
| The bot | Nothing new. It uses messages that anybody can send today. | |

So the stablecoin needs two messages and one reply. Both are refused for any sender but the configured liquidation actor, and both keep working while the protocol is frozen, as bids and claims do. Neither may take out more than the holding has. The reply has to carry the balance after the release, because the house can't read another program's account.

**This changes the stablecoin's program file, so it needs a new deployment.** Program accounts that exist today can't gain these messages unless their program can be replaced. The stablecoin Logos deployed has no liquidation at all, so nothing there works with this until Logos takes the change into its own program. That should be offered as its own small pull request, before either auction is built on it.

**What the admin gets.** Today a bad liquidation program can take collateral of loans under the ratio, and delay liquidations. With `ReleaseSurplus` it can also take all the fees. That belongs in the text of the `ConfigureLiquidation` check.

## 1. Keep count of bad debt

A new account of the liquidation program, the **ledger**, one per house:

- `bad_debt`: shortfalls that no auction covers yet.
- `on_auction`: the part of it that an open debt auction is raising.
- `surplus_on_auction`: stablecoin released and not sold yet.
- counters for the ids of the two kinds of auction.

When a collateral auction ends with a shortfall it sends the ledger that number, once, in the same transaction. The last bid then declares one more actor; the measured cost of an extra actor so far is about 1,000 to 47,000 cycles of the 2,000,000 a transaction may use.

The ledger's message is accepted only from an auction of the same program, checked by its address, as the house does now.

**Private bids.** A bidder's own account starts the bid and nothing answers it. The message to the ledger goes out from the auction, so that stays true: a private bid can still settle minutes after its proof.

Anybody can send `Settle` to the ledger. It takes the smaller of the bad debt and the surplus, and asks the engine for `CancelBadDebt`. Bad debt always goes first: no surplus auction can start while `bad_debt` is above zero.

## 2. Surplus auction

**Sells** stablecoin fees, **takes** protocol tokens and burns them.

- **Start**: by anybody, no signature. Needs `bad_debt` zero and a surplus of at least `surplus_threshold + surplus_lot`. The engine releases exactly one lot into the auction's holding.
- **Selling**: the RFP names RAI and GEB as the model, where bids for the lot go up. A rising auction needs a bid that waits, a refund to the one who is outbid, and a winner who comes back. On LEZ a refund to a private holding of an amount nobody can predict doesn't arrive by itself, and a private bidder needs several minutes for each bid. **Proposal: a price that falls**, as in the collateral auction: it starts well above the expected price and falls on a schedule until somebody buys, whole or in part. One bid, one transaction, no refund except change, and it works from a private account in the way that is already tested.
- **Starting price**: there may be no feed for the protocol token. The price starts at the last sale's average times a fixed factor, and at a price from the configuration for the first one. It falls by a fixed share each period, not in a straight line to a cap, so it always finds a buyer in the end. A floor from the configuration stops a sale for nothing when nobody is watching; at the floor the lot goes back to the surplus holding.
- **Burning**: the tokens go into the auction's own holding and are burned from there in the same transaction, as stablecoin bids are now.

This also repairs a known weakness (`programs/liquidation/DECISIONS.md`, section 8): fees taken out of circulation can leave too little stablecoin to end the collateral auctions. Released surplus is back in circulation.

## 3. Debt auction

**Sells** newly minted protocol tokens, **takes** stablecoin and burns it.

- **Start**: by anybody. Needs `bad_debt - on_auction` of at least `debt_lot`, after `Settle` has used up the surplus.
- **Selling**: the target is fixed (`debt_lot` stablecoins), and the number of protocol tokens offered for each stablecoin rises on a schedule until the target is raised. Partial bids work as they do now.
- **Minting**: tokens are minted to each bidder when their bid settles, never before. The mint authority of the token is a PDA of the house, so no key can mint.
- **Limits**: a cap on the tokens one auction can mint, from the configuration. At the cap it ends with debt left, and that goes back to `bad_debt`. Without a cap, one bad day without bidders could mint without bound.
- **Ending**: when the target is raised the ledger lowers `bad_debt` and `on_auction` by what was burned.

**Without a protocol token** (the RFP's first open question): `Settle` still cancels bad debt with fees. The rest stays written down and in circulation until fees cover it. The house takes "none" as a valid setting, and then refuses both auctions.

## 4. Configuration and what it breaks

The house gets six more settings: the protocol token, the surplus threshold, the two lot sizes, the two schedules (with floor and cap). It is still written once. The existing house can't be extended, so this is a new instance, with a new stablecoin to go with it.

**Checks before the settings are written**, in the script that does it now for the collateral auctions: the token's mint authority is the house's PDA, the token isn't the stablecoin or the collateral, and the lot sizes aren't zero.

## 5. Tests

Through the real guests, as for the collateral auction:

- After every random sequence of liquidations, bids, settlements and auctions: stablecoin in circulation = debt owed + debt in auctions + bad debt + surplus. That is the RFP's "maintain system balance".
- Surplus can't leave while there is bad debt, below the threshold, twice for one lot, or to any actor but the configured one.
- A shortfall is counted once: not by a second message, not by another program's auction.
- A debt auction never mints more than its cap, and nothing at all without a payment.
- A private bid in both, settled 0, 12 and 60 seconds after its proof.
- The compute use of every step, in the same table as the others.

Then a whole round on a local sequencer, and one on the testnet: a loan that goes under water, a shortfall, a debt auction, fees, a surplus auction.

## 6. The bot

A headless program over the core module, not another client of the chain. It needs a running `logoscore` with a wallet of its own, and only that wallet's money is at risk.

**What it does, in a loop:**

1. `sync` and `overview`. It does nothing while `coverage` isn't `complete`, unless told that a partial list is fine, and nothing while a transaction is unsettled.
2. Keeps the price going. The feed only averages well if somebody records often, and a loan can't be liquidated on a stale price. The bot sends `RecordTick` and publishes the price when the last one is older than a set part of its maximum age. The core module's `updatePrice` does both, at the oracle program that the house names.
3. For the riskiest loans first: `previewLiquidate`. It sends only if the reward, at the feed's price, is above the fee's maximum plus a margin. A liquidation that somebody else wins still costs its fee.
4. If bidding is switched on: bids on open auctions when the discount is above a set percentage, up to a set amount in total. Off by default: it's trading, not upkeep.
5. When the two auctions exist: `Settle`, and starting them when they are due. Not built: the bot has a marked place for them.
6. Later: `RefreshGlobals` at the stablecoin's engine, when nobody has used the stablecoin for some days. After seven its fees and its redemption price stand still. This needs another method in the core module.

**What keeps its money safe:** a limit for each transaction and for each day, in the fee token and in stablecoin; the same note about the last transaction as the command line tool, so a restart never sends twice; `agreed` values on every send; one instance to a wallet, by a lock; a dry-run mode that only writes what it would do. After several reverted transactions in a row it stops and says so.

**What it doesn't need:** any right that others don't have. Several bots can run at once and only cost each other fees.

**What it needs from the stablecoin program:** nothing. Positions, prices and the ratio are read as the module reads them today. One thing would help: the engine answers a liquidation of a loan that was just repaid with a revert, so the loser pays a fee. A message that succeeds and does nothing would be cheaper for bots, but would hide failures from people. I would leave it as it is.

**Tests:** the loop against the module's test double for every decision; then on a local sequencer: three loans of which one goes bad, a second bot at the same time, a stale feed, a stop in the middle of a send, and a day's limit that is reached.

## 7. Order and size

| Step | Depends on | Size |
| --- | --- | --- |
| 1. The bot for liquidations, with the price upkeep | a price method in the core module | medium |
| 2. `CancelBadDebt` and `ReleaseSurplus` in the stablecoin, as a pull request to Logos | | small to build, but Logos has to take it |
| 3. The ledger of bad debt and `Settle` | 2 | medium |
| 4. The debt auction | 3 | medium |
| 5. The surplus auction | 2, 3 | medium |
| 6. Core module, app and command line tool for both; the bot starts them | 4, 5 | medium |
| 7. New programs on the testnet, one whole round | 3 to 6 | small |

The bot comes first because it needs nothing from anybody else, and because without somebody who records prices the auctions of today already stop.

## Decisions to take first

1. A falling price for both auctions, instead of rising bids as in RAI and GEB. The reason is private bidders and refunds. The RFP says "as in RAI / GEB", so Logos should confirm it.
2. Whether an instance may run without a protocol token. This plan says yes.
3. Who owns the first supply of the protocol token. This program only needs the mint authority.
