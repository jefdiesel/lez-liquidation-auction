# Liquidation core module

`liquidation_module` 0.1 gives Logos applications the auctions of one stablecoin deployment: of seized collateral, of surplus and of bad debt, through `lez_core` 0.8.1 at the revision `flake.nix` pins. It lists the loans by how close they are to liquidation, shows the auctions, previews a liquidation, a bid, a claim and the steps of the ledger, and sends them through the connected wallet.

**A first version: not audited, not for real funds.** A deployment from before the surplus and debt auctions stays readable, and has none of them: see [The ledger](#the-ledger-and-its-two-auctions). Bids can be paid from a private account and claims can go to one; see [Private accounts](#private-accounts). The [command line tool](cli/README.md) and the [liquidator bot](bot/README.md) use this module.

The C++ adapter holds the settings and talks to the wallet. Its Rust library, `liquidation_ffi`, reads the chain, computes every amount with `liquidation_core`, `stablecoin_core` and `twap_oracle_core`, and encodes the messages.

## Settings

Set these on the module host.

| Variable | Meaning |
| --- | --- |
| `LIQUIDATION_PROGRAM_ID` | Required. The address of the deployed liquidation program, in base58 or hex. The stablecoin, both tokens and the price feed come from its house, which never changes. |
| `LIQUIDATION_START_BLOCK` | The block to start reading at: the one the stablecoin was deployed in, or an earlier one. Default 1, which reads the whole chain. |
| `LIQUIDATION_SEQUENCER_RPC_URL` | The sequencer's endpoint. Default: the one the wallet is configured with. Required when the wallet runs its own sequencer. It must be the network the wallet is on. Basic Auth credentials go in the URL. The wallet's own are read only for receipts and nonces, and only when its configuration names the same URL. |
| `LIQUIDATION_WALLET_CONFIG` | The path of the wallet's configuration, when it is not in the wallet's usual place. |
| `LIQUIDATION_PROGRAM_IMAGES` | The image IDs of programs, `address=image` separated by commas, the image in lowercase hex. A private transaction runs the code of the programs on this device, and code with another image than the one listed is refused. The programs of the testnet deployment below are known without it. For any other deployment, list all of them: a private transaction runs only listed or known programs, and once its liquidation program is listed, a public one names only those too. The network's clock needs no entry. |
| `LIQUIDATION_PRICE_WINDOW_MS` | The window of the house's price feed, in milliseconds. Needed only to keep the price going: the house names the account of the price, and that doesn't tell its window. The module checks that the two belong together. |
| `LIQUIDATION_PRICE_SOURCE_PROGRAM_ID` | The program of the feed's source, if that is a program's account, such as a pool. Leave it out for a source that is a key. Needed only to keep the price going. |
| `LIQUIDATION_DEBUG` | Any value prints unexpected adapter errors. |

For the deployment on Logos's public testnet: program `6yBK3JRxATvSmQfEqoiniEa1zPvEeLfTGX4cYZ9rRN6s`, start block `33392`, price window `614400000`.

**A deployment of your own** needs one more step. The module knows only the programs of the testnet deployment above. Without the list, every private bid, claim and preparation at your own programs is refused as `program_not_known`, and nothing is sent. Public ones work, but the module can't check then whether the node names the right programs.

1. Keep the address that `spel deploy` prints for each of the four programs: token, twap_oracle, stablecoin and liquidation.
2. Print each image ID from the file you deployed, not from the network: `spel program-id target/guest/token.bin`, and so on. It is the line `ImageID (hex bytes)`.
3. Start the module's host, or Basecamp, with all four: `LIQUIDATION_PROGRAM_IMAGES=<token address>=<image>,<twap_oracle address>=<image>,<stablecoin address>=<image>,<liquidation address>=<image>`.

On a network with another clock than the public testnet or a local LEZ v0.4.1 chain, list that too, at `7timEoFDdtDAjQdKWNB5GFAHBAtZy6j1hfu6UKvjoki2`. Otherwise private transactions are refused as `clock_not_known`.

If you replace a program under its address, list the new image. Until then it is refused as `program_not_the_pinned_one`. `program_images` in `e2e/lib/common.sh` makes the list for the test suites.

## How it finds the loans

The endpoint can't list accounts, and it has no index by program. So the module reads the blocks.

A public account's state changes only in a transaction that declares the account and the program next to each other, private transactions included. `sync` reads every block from the start block on and keeps each account that a transaction declares with the stablecoin program or the liquidation program. It does not decode the transactions: it takes the 32 bytes before each occurrence of the program's id, which finds every declared account and some byte strings that are not accounts. Each of them is then read on its own and apart from the list. What looks empty is dropped ten blocks after the last one that named it, by a second read. `doubtful` counts the ones that wait for that, 10,000 of each kind at most; when a flood names more, the ones named first are dropped without it. The reason is that the number of the last block and the account can come from two nodes behind one endpoint, and the second can be behind the first. `overview` reads the rest again every time.

**The list checks itself.** The engine stores the sum of all debt, in the same units as each position. The module adds up the debt of the positions it found and compares:

| `coverage` | Meaning |
| --- | --- |
| `scanning` | Blocks are left to read. The list may be incomplete. |
| `accounts_unchecked` | Every block was read, but `unchecked` of the accounts they name were not looked at yet. |
| `several_blocks` | There were too many accounts to read between two blocks. The rows, and the prices and fees they are worked out with, can be a few blocks apart, and the sum can't be checked. Of the tries, the one that read the most is returned. |
| `node_behind` | The node's last block, or this read, is from before blocks already read. Newer loans and auctions can be missing. |
| `complete` | The debt of the positions found is all the debt there is. |
| `accounts_unread` | Every block since the start block was read, but `unread` of the accounts found couldn't be. Their loans or auctions are missing until they can. |
| `debt_unlisted` | Every block since the start block was read, and `unlistedDebt` of the debt is in positions that are not listed. |

What it can't see:

- **Positions of private accounts.** Their debt is in the engine's sum, so it shows as `unlistedDebt`. The module lists public accounts only.
- **Positions last touched before the start block**, if it is set too late. Their debt shows as `unlistedDebt` too. The two can't be told apart, except by reading from an earlier block.
- **Collateral without debt** that it did not find. It is not in the sum, and can't be liquidated.
- **Auctions that it did not find** are not in any sum. An auction is declared by the liquidation that opens it, so a start block at or before the liquidation program's own deployment finds all of them.

The endpoint is trusted: it could leave out blocks, accounts or the engine's state. The module checks that the blocks are numbered and linked to each other, not who signed them.

**What someone can do to the list.** A transaction can name thousands of accounts that don't exist next to the stablecoin program. The sequencer takes that: on a local chain one that named 5,000 cost 7.0 million in fees, about 520 more for each name, where one that named 10 cost 4.4 million. Each costs at least two reads, up to 400 at a time, and is then forgotten. Where a round has room, the ones that wait for their second read are read earlier too, so it can be more. A flood doesn't hold up the loans and auctions already found, but new ones may be listed later while many wait. With more than 10,000 waiting for their first read, `sync` reads no further blocks until they are looked at. A block has room for about 16,000 names, so somebody who fills block after block can hold back what is new for as long as they pay for it. `unchecked` and `scannedTo` show it. Real positions stay: someone who opens thousands of tiny loans, with collateral for each, makes every overview slower, until it is `several_blocks` or leaves some out for that time (`unread`). An overview lists at most 200 loans, the ones closest to liquidation and the largest, and 200 auctions that aren't finished; `loansLeftOut` and `auctionsLeftOut` count the others. The connected wallet's own loans, and the auctions of their collateral, are listed besides those, if the wallet answers when it is asked for its accounts. Of the finished auctions it keeps the newest 50. They never change, so they aren't read again, and neither are positions without debt until a transaction names them. A row that can't be worked out is counted in `unread` and doesn't take the others with it.

**When the node is behind or the chain changes.** The module keeps the hashes of some blocks it read: the newest 16, and older ones further and further apart. If the last block has a lower number than one already read, it waits and says `behind`. Only when a block has another hash than before does it go back, to the newest one that still matches.

**Cost.** The module reads everything on the chain, not only this stablecoin's transactions. On the public testnet in December 2026 that was about 150 MB and two to three minutes for each day of chain history, once. The position in the chain and the accounts found are saved in the module's data directory, in `liquidation-scan.json`, so a restart continues there. All of it is public data from the chain. A wallet that opens after a month away has gigabytes to read. A public indexer would replace this, and there is none today.

## Methods

Every reply has `status` and `error`: `ok` and an empty string, or `error` and a stable code. Token amounts, prices and times in milliseconds are decimal strings; blocks are numbers. Prices, ratios and discounts have 27 decimals. `startingPrice` is collateral per stablecoin; an auction's `price` and `openingPrice` are stablecoins per collateral, to read. Ids are base58, each with a hex companion such as `auctionIdHex`. Requests take either form.

| Method | Result |
| --- | --- |
| `programInfo()` | `programIdHex`: the configured liquidation program, without asking the network. |
| `deployment()` | `block`, `chainTime` and `deployment`: the addresses, the auction's settings, the liquidation and borrowing ratios, the feed's price with its `timestamp` and `expiresAt`, and `blockers`: why no position can be liquidated now. |
| `sync({seconds?})` | Reads blocks for about that long (default 8 s) and looks at the accounts they name. Returns `scannedTo`, `lastBlock`, `upToDate`, `behind`, `unchecked` and `scanError`. Call it until `upToDate` with nothing `unchecked`, then every so often. |
| `overview()` | `block`, `chainTime`, `coverage`, `totalDebt`, `unlistedDebt`, `unread`, `unchecked`, `doubtful`, `behind`, `loansLeftOut`, `auctionsLeftOut`, `deployment`, `system` (see [The ledger](#the-ledger-and-its-two-auctions)), `loans` and `auctions`, from one block unless `coverage` says otherwise. |
| `ownAuctions({positionIds})` | `block`, `chainTime`, `scannedTo`, `coverage`, `unread`, `doubtful` and `auctions`: every auction of up to 200 positions, finished ones too, the newest first, with the same fields as in `overview`. It works before the first `sync`. An auction's address comes from the position and a number the liquidator picks; this module takes the first free one, and those are tried. Somebody else can pick any number, so only the blocks show that there are no others: `coverage` is `complete` when every block was read and every auction in them could be. Before, it is `not_scanned`, `scanning`, `node_behind`, `accounts_unread`, or `accounts_left_out` when so many were named that some are forgotten. |
| `system()` | `block`, `chainTime` and `system`: the ledger and the latest surplus and debt auction, without reading any blocks. |
| `previewLiquidate({positionId, rewardToId, feePayerId?})` | `collateralSeized`, `reward`, `collateralForSale`, `debtToCover`, `startingPrice`, `nonce` and the `auctionId` it would open. For a block up to `laterMilliseconds` from now, by the chain's clock or this device's, whichever is ahead (this device's by a day at most): `debtToCoverAtMost`, and `laterRefusals`, what could refuse it by then although nothing does now. Both hold if a stability fee or redemption price that has stopped starts again meanwhile. |
| `previewBid({auctionId, bidderId, pay, collateralToId, minimumCollateral?, changeToId?, rivalPay?, feePayerId?})` | A bid at an auction of any kind; `kind` in the reply says which. `paid`, `collateral`, `change`, `minimumCollateral`, `suggestedMinimum`, `auction`, and `afterRival`: the same bid after someone else's of `rivalPay`. What is bought is called collateral in every kind, see [Bids](#bids). |
| `previewClaim({auctionId, toId, feePayerId?})` | `collateral` and the `ownerId` that signs. |
| `previewSettle({feePayerId?})` | `settled`, `badDebt`, `badDebtAfter`, `surplus` and `surplusAfter`. |
| `previewStartAuction({kind, feePayerId?})` | `kind` is `surplus` or `debt`. The `auctionId` and `number` it would get, its `lot`, `price` and `schedule`. For `debt` also what is settled first (`settled`, `badDebtAfter`), `protocolTokensAtMost`, and `laterRefusals`: fees can take the bad debt below a lot before it settles. For `surplus` also `surplus` and `surplusNeeded`. |
| `previewCloseAuction({auctionId, feePayerId?})` | `returned`: what goes back to the surplus or to the bad debt. |
| `previewUpdatePrice({step, feePayerId?})` | One step of keeping the price going: `step` is `record` or `publish`. See [The price](#the-price). `records`, `recordedAt`, `recordableFrom`, `publishableUntil`, `publishedAt`, `expiresAt`, `windowMilliseconds`, `intervalMilliseconds`, `maximumPriceAgeMilliseconds`, `priceSourceId`, and `sourceUpdatedAt`: when the source last moved, `null` if never since it was made. |
| `transactionStatus({transactionId})` | `transactionStatus`: `pending`, `applied` or `reverted`, and `feePaid`. Pending is also the answer for a transaction the sequencer does not know. |
| `accountNonces({accountIds, privateIds?})` | `nonces` by the ids they were asked for, the chain's `block`, and which of them are private (`privateIds`). Give those back when you ask later: with another wallet open it is then an error, and not a question to the network. A transaction is good for one nonce of each signer, so these tell when it can't be waiting any more. |
| `tokenHoldings({accountIds})` | `collateral`, `stablecoins` and `protocolTokens`: which of the accounts hold these tokens, with `id` and `balance`, the largest first. `protocolTokens` is `null` where the deployment has no such token. `unreadAccounts` names the accounts that couldn't be read; any other that is left out holds none. If none can be read, the call fails. |
| `privateHoldings()` | `accounts`: the wallet's private accounts, with `native`, `stablecoins`, `collateral` and `protocolTokens`. `null` means that the account can't hold that token. Syncs the wallet first. |
| `previewPrepareHolding({accountId, asset, feePayerId?})`, `prepareHolding` | An empty holding of `collateral`, `stablecoins` or `protocolTokens` on an account of the wallet, private ones included. An account holds one token only. |
| `previewMoveTokens({fromId, toId, asset, amount, feePayerId?})`, `moveTokens` | Moves `collateral`, `stablecoins`, `protocolTokens` or `native`, the network's own token, between accounts. |
| `proofStatus({proofId})` | What came of a transaction that this device proves: `state` is `proving`, `sent` with the `transactionId`, or `failed` with the error. `seconds` is how long it has taken. |
| `liquidate`, `placeBid`, `claimCollateral`, `settle`, `startAuction`, `closeAuction`, `updatePrice` | The same requests, with `feePayerId`, sent. The reply is the preview it was sent with, and `transactionId`. `placeBid` needs `minimumCollateral`. `agreed` is optional: what the user saw, see [Sending](#sending). |

A loan has `collateral`, `debt`, `collateralizationRatio`, `estimatedReward`, `liquidatable` and `health`: how far its ratio is above the line, where 1000000000 is exactly at the line and less can be liquidated. Loans are sorted by it, riskiest first. `health` is null when the engine takes no liquidations from this program. `liquidatable` is about the loan alone: check `blockers` as well, which stop every liquidation, for example a stale price or a frozen engine.

An auction has `status` (`open`, `claimable`, `finished`), `collateralLeft`, `debtLeft`, `discount`, `price`, `openingPrice`, `discountPerMillisecond`, `maximumDiscount`, `millisecondsToMaximumDiscount`, `costOfRest` and its totals. An app can move the discount between two reads with `discountPerMillisecond`. The chain uses the time of its last block, not the wall clock.

### The ledger and its two auctions

Debt that an auction of collateral couldn't cover is bad debt: stablecoins without anything behind them. The ledger keeps the sum. Fees that the stablecoin earns are its surplus. Three things can be done with the two, by anybody, and only the fee payer signs:

- **Settle** burns surplus against bad debt, as much as there is of both.
- **A debt auction** mints protocol tokens for stablecoins, and burns the stablecoins against a lot of bad debt. It starts with few tokens for a stablecoin and gives more at every step, up to a cap. Starting one settles first.
- **A surplus auction** sells a lot of surplus for protocol tokens, and burns those. It starts only without any bad debt, and when more surplus is there than the protocol keeps. It starts at a high price, which falls at every step to a floor.

One auction of each kind is open at a time. Once its price has been at the limit for a whole step, anybody can **close** it: what is left goes back to the surplus or to the bad debt. Until somebody does, it still takes bids.

`system` has `available`. It is `false`, with the `reason` `no_ledger`, in a deployment from before the ledger: such a one never gets it, and every call about it answers `no_system_auctions`. Everything else works there as before. Otherwise it has `badDebt`, `debtOnAuction`, `surplus` (with the fees that no transaction has minted yet; `surplusMinted` is without), `surplusOnAuction`, how many auctions of each kind there were (`surplusAuctions`, `debtAuctions`), and why each step would be refused now: `settleRefusals`, `startSurplusRefusals`, `startDebtRefusals`. A deployment may have no protocol token: then `auctionsAvailable` is `false`, the `reason` is `no_protocol_token`, and only settling works.

`surplusAuction` and `debtAuction` are the latest of each kind, `null` before the first. Each has `auctionId`, `number`, `status` (`open`, `sold` or `covered`, `closed`), `left`, `price`, `nextPrice` and `nextPriceAt` (`null` at the limit, where no other comes), `schedule`, `closableFrom`, `closable` and `costOfRest`. Both prices are protocol tokens per stablecoin. `left` is stablecoins: for sale in one, to raise in the other. A surplus auction also has `lot`, `sold`, `protocolTokensBurned` and `returned`, a debt auction `debtToCover`, `debtCovered`, `protocolTokensMinted` and `returned`. Older ones can be read only on the chain.

A bid that ends an auction of collateral short, and a liquidation with nothing to sell, report to the ledger. A transaction that doesn't name the ledger fails then. Who ends an auction is known only when it settles, so every bid and every liquidation names it where there is one.

### Previews and refusals

A preview has `accepted` and `refusals`, each a `code` and the program's own message. Without `feePayerId` it is the module's computation. With one, the wallet also runs the transaction on the deployed programs without sending it, and that result decides `accepted`. It adds `fee`: `expected`, `held` while the transaction runs, and the `maximum` it can cost. The module reads only prices stored by this repository's TWAP oracle program. With any other feed its own answer is `price_unavailable`, and only the wallet's run can tell. If the wallet can't run it, `feeError` is `dry_run_failed`, `feeErrorMessage` has the wallet's words, and the module's own answer stands.

| About | Codes |
| --- | --- |
| Any liquidation | `liquidation_not_configured`, `protocol_frozen`, `redemption_price_zero`, `tokens_differ`, `price_unavailable`, `price_stale`, `price_in_future`, `price_of_other_pair`, `price_out_of_range` |
| This position | `position_not_found`, `position_healthy`, `invalid_reward_holding` |
| A bid | `auction_over`, `nothing_offered`, `buys_nothing`, `below_minimum`, `minimum_zero` (the programs take a minimum of 0, and a bid could then pay and get nothing when somebody else's lands first), `insufficient_balance`, `invalid_bidder_holding`, `invalid_collateral_holding`, `invalid_change_holding` |
| A claim | `auction_running`, `nothing_to_claim`, `invalid_collateral_holding` |
| Settling | `no_bad_debt`, `no_surplus`, `liquidation_not_configured` |
| Starting an auction | `bad_debt_first`, `auction_open`, `surplus_too_small`, `bad_debt_too_small`, `liquidation_not_configured`, `protocol_frozen` (surplus only) |
| Closing one | `auction_over`, `auction_has_time` |
| The price's upkeep | `recorded_already`, `too_few_records`, `record_first` |
| The fee | `fee_payer_short`: the payer has less than what is held |
| Anything the module does not know | `refused_by_program`, with the program's message |

### Bids

A bid offers `pay` and names the least it accepts for all of it. The auction takes at most what is left, and the rest comes back as `change`. The minimum is a rate: when only part of `pay` is taken, the same part of the minimum applies. What is paid is burned. The names of the fields are those of the collateral auction, and the program has one message for all three:

| `kind` | `bidderId` pays, `changeToId` gets back | `collateralToId` gets `collateral` |
| --- | --- | --- |
| `collateral` | stablecoins | seized collateral |
| `surplus` | protocol tokens | stablecoins of the surplus |
| `debt` | stablecoins | newly minted protocol tokens |

If another bid lands first, there is less left. The bid then buys what is left at the same rate or better, with more change, or fails as a whole if the auction is over or the rate is under the minimum. You lose only the fee then. Every price only moves the bidder's way, so waiting never breaks a minimum. `suggestedMinimum` is 0.1 % under the current rate, for rounding. That is not always enough for a bid that somebody else's leaves less than 1,000 units to pay or to buy: it can be refused, and a new preview then has a minimum that fits.

What is bought can't go to `bidderId` or to `changeToId`: an account holds one token, and those two are for the token that is paid. Both are refused whatever the amounts are, and so is a `changeToId` that holds another token, also while no change is due: if another bid lands first, it is.

### The price

The TWAP oracle averages a price over a window. Somebody has to add the live price to its records, and somebody has to publish the average: nothing happens by itself. Anybody may do both, and only the fee payer signs. Each is a transaction of its own, because the oracle takes them only that way.

- A record is taken once an interval has passed since the last one: the window divided by 2048.
- The average can be published until four intervals after the last record, if there are two or more. So the usual way is to record, and then to publish in one of the next blocks. If the blocks are more than four intervals apart, that never works.
- The oracle accepts a record that comes too early and a publication with too few records, does nothing, and keeps the fee. The module refuses both (`recorded_already`, `too_few_records`). A late publication reverts (`record_first`).
- **The published price has the time of its publication, also when its source stopped moving long ago.** `sourceUpdatedAt` is the only sign of that. Look at it before you publish, or a dead feed looks alive.

Errors of their own: `price_window_missing` and `invalid_price_window` are about the setting, `price_window_differs` means that the house's feed has another window or source, and `invalid_price_data` that the oracle's accounts aren't in the layout this module knows.

### Sending

The wallet must hold the fee payer and whoever signs: the bidder's holding for a bid, the position's owner for a claim. A liquidation and the steps of the ledger need only the payer. The deployed programs run in the wallet first, and a refused transaction is not sent: the reply has `error: "refused"` and the reasons.

`agreed` can have `auctionId`, `reward`, `collateral` and `maximumFee`, as they were in the preview the user saw. They are compared with the last run, right before the wallet is asked to send. If it would open another auction or give less, the reply is `preview_changed`, with the new preview. If the network now holds a higher fee than `maximumFee`, it is `fee_rose`. Nothing is sent in either case. The transaction is signed for `maximumFee` at the most, or for the `maximum` of that last run when none was agreed to, and the network can't take more than what was signed.

`transactionId` means the wallet handed the transaction over, not that it is on the chain. `submission_unknown` means the transaction may or may not be on its way: no answer came from the wallet, or an error that can come after the sequencer took it. Ask `accountNonces` and `transactionStatus` before sending again. `wallet_submission_failed` means that it was not sent, and `reason` has the wallet's words. A payer that is short when it is submitted is `refused` with `fee_payer_short`, by the module or by the sequencer; the sequencer also says so when the fee price rose since the preview. A payer whose balance can't be read is `fee_payer_unread`, and nothing is sent.

Other errors: `config_missing`, `invalid_start_block`, `sequencer_unknown`, `sequencer_not_configured`, `invalid_sequencer_url`, `sequencer_unreachable`, `sequencer_bad_reply`, `response_too_big`, `block_unavailable`, `start_block_ahead_of_chain`, `chain_moved_while_reading` (try again), `not_scanned_yet`, `not_initialized`, `auction_not_found`, `no_system_auctions`, `no_protocol_token`, `collateral_auction_not_closable`, `nothing_to_claim_here`, `invalid_ledger_data`, `too_many_auctions`, `invalid_house_data`, `invalid_engine_data`, `invalid_clock`, `invalid_account_id`, `invalid_transaction_id`, `invalid_amount`, `bad_request`, `invalid_fee_payer`, `fee_payer_unread`, `minimum_missing`, `preview_changed`, `fee_rose`, `account_not_in_wallet`, `wallet_unavailable`, `dry_run_failed` and `backend_error`.

A failure with `handedOver`, also one of `proofStatus`, came from the sequencer, after it had the signed transaction. A node that lies can say so and include it all the same. Whoever counts what was spent counts that one too.

### Private accounts

| Action | From a private account | What it does instead, and what is public |
| --- | --- | --- |
| Bid | Yes, at every kind of auction. `bidderId` is a private holding of what the bid pays with, and it pays its own fee: `feePayerId` is the same account. | The auction, the amount, the minimum, what was bought, and the public accounts that get that and the change. The bidder isn't named. |
| Claim | The collateral can go to a private holding. The owner signs in public. | The loan and its owner are public from the start, so the owner stays named. So is the private account that receives, and the amount. What that account does later isn't public. Use a new one each time: two claims to the same account can be linked. |
| Liquidate | Not in this module. The program allows it. | The payer and the account for the reward are public. |

- **`changeToId` is required for a private bid**, and it, like `collateralToId`, must be a public account. How much each gets is worked out when the bid settles. A private account can only receive an amount that is known when the proof is made.
- **A private bid isn't anonymous against somebody who knows your public accounts.** Neither is one that bids exactly the amount a public account put in just before.
- **Time.** A private transaction is proven on this device by the wallet. That takes minutes. The call returns at once with a `proofId`, and `proofStatus` tells the rest. While it is `proving`, no transaction has been sent. The proof goes on when only the caller stops, and is sent when it is done. If the wallet stops too, nothing is sent, or it was sent in the last moment; `accountNonces` tells which. During a proof everything that needs the wallet is `wallet_busy`. `sync`, `overview`, `deployment` and the balances of public accounts go on.
- **The auction goes on meanwhile.** The price only falls, so the bid buys at least as much as its minimum. If somebody else bids first it buys what is left at no worse a rate, with change, or is refused as a whole: then the fee is gone and the stablecoins stay.
- **The fee.** The wallet doesn't keep to a maximum for a private payer (`fee.enforced` is `false`). If the network's price rises during the proof, it holds more and proves again. `agreed.maximumFee` is compared before the proof starts, and not after. The part of the fee that isn't used comes back to the private account with its next transaction.
- **Not twice.** A private account's transactions all spend its last state, so the network takes only one of two that are made from the same state. `accountNonces` counts the states this module has seen of a private account. The count is only good on this device. It is in `liquidation-private-nonces.json` in the module's data folder, with the ids of the private accounts it counted.
- **What the sequencer learns.** More than others do. This module never asks it about a private account. The wallet does: before each trial run and each proof it asks the sequencer for the place of the account's current state among all private states. The sequencer can match that with the transaction that made the state, which names the account if it was a deposit, and with the address of the device that asks. So whoever runs the node can tell which private account bids. Others can't see that. It is also asked for the programs' code at the first private transaction.
- **The code of the programs** is read from the chain, and is run only if it has the image ID in its program's header. The header comes from the same node, so the image must also be the known one: from `LIQUIDATION_PROGRAM_IMAGES`, or for the four programs of the testnet deployment from the official build (`ffi/src/pins.rs`). Any other program is refused as `program_not_known`, before its code is read. The network's clock has the same address everywhere and another build on each network. The module knows those of the public testnet and of a local LEZ v0.4.1 chain. With any other, private transactions are refused as `clock_not_known` before anything is sent, until `LIQUIDATION_PROGRAM_IMAGES` names it (`7timEoFDdtDAjQdKWNB5GFAHBAtZy6j1hfu6UKvjoki2=<image>`) or an update knows it. Public ones go on.

Before every private trial run and every private send, the module has the wallet read the newest blocks, so that neither uses a state that a transaction has changed meanwhile. The network refuses answers over 10 MiB, which the wallet's usual 100 blocks at once can be; after a refusal the module has it read 7 further at a time. If the wallet can't read them that way either, the answer is `private_sync_failed`, and nothing is run, proven or sent.

Errors of their own: `clock_not_known`, `wallet_busy`, `proof_not_found`, `holding_must_be_public`, `change_holding_missing`, `private_payer_missing`, `private_payer_not_possible`, `private_sync_failed`, `private_account_unread`, `private_state_not_saved`, `invalid_private_account`, `holding_exists`, `nothing_moved`, `recipient_not_ready`, `program_header_unavailable`, `program_binary_mismatch`, `program_not_the_pinned_one`, `program_not_known` and `invalid_program_images`.

## Where the arithmetic comes from

Fees, redemption price, collateral ratios, the discount, a bid's result and the opening price are the programs' own functions. Three things are private to the program binaries, so the module repeats them: the checks on the feed's price before it becomes an opening price, the order and conditions of the refusals, and the engine's last step that takes the collateral and clears the debt. `programs/integration_tests/tests/liquidation_ffi.rs` and `liquidation_ffi_system.rs` run the module's plans on the real guests. They compare the amounts with the state afterwards, and submit the refused transactions to see them refused. The guests give those tests an exit code and not the reason, so a wrong reason for a right refusal would not show there.

## Test

```bash
RISC0_SKIP_BUILD=1 cargo test -p liquidation_ffi
RISC0_DEV_MODE=1 cargo test -p integration_tests --test liquidation_ffi --test liquidation_ffi_system
nix build -L .#liquidation-module-tests
python3 -m unittest discover modules/liquidation/cli/tests
python3 -m unittest discover modules/liquidation/bot/tests
LEZ_DIR=<LEZ checkout> e2e/run.sh liquidation-module liquidation-module-system liquidation-module-bot liquidation-module-bot-system
```

The last one runs the module, and the bot, in a headless `logoscore` against a local sequencer: [`e2e/README.md`](../../e2e/README.md).
