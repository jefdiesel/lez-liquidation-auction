# Liquidations

A Basecamp app for the auctions of one stablecoin. Find loans that are below the liquidation line, liquidate one for a reward, bid for the collateral, and claim what an ended auction didn't need. Buy surplus with protocol tokens, or cover bad debt for new ones. A first version, not audited, not for real funds.

It uses [`liquidation_module`](../../modules/liquidation) for every read, amount and transaction, and the [shared wallet](../shared/wallet). It has no math of its own.

## Pages

| Page | What it does |
| --- | --- |
| Loans | The loans of public accounts, the closest to liquidation first, and how much of the debt isn't listed. |
| Liquidate | One loan, the reward, what goes to auction, and what a slow block could change. |
| Auctions | Open auctions, then those with collateral to claim, then finished ones. |
| Auction | What is left, and the discount and price the next block gives. A block prices bids at the time of the one before it, so these don't move between blocks. The app also estimates what comes after. Bid here, or claim if the loan was yours. |
| Surplus and debt | The ledger: the bad debt, the surplus, and a button that settles one with the other. Then the two auctions that come of them, with what is left and the price. |
| Surplus auction, debt auction | The one that is open: what is sold, what a bid pays, the price of the next block, when the next step comes and what it changes, and the limit. Bid here, and close it once its time is up. With none open, the page shows how the last one ended, and starts the next. |

Not in it: older surplus and debt auctions than the latest of each, a bot, and creating a public token account. What a bid or a claim gives needs an account that already holds that token; the Token app creates one.

## Surplus and debt

| | A surplus auction | A debt auction |
| --- | --- | --- |
| You pay | protocol tokens, which are burned: nobody gets them | stablecoins, which are burned against the bad debt |
| You get | stablecoins of the surplus | protocol tokens, newly minted for you |
| With time | the price falls, step by step, to a floor | it gives more for a stablecoin, step by step, up to a cap |

Both prices are shown as protocol tokens per stablecoin. A bid works as at an auction of collateral: with a least amount that waiting can't break, in parts, and from a private account too.

Settling, starting and closing are open to everyone, give nothing, and cost the network fee. The app tries each of them out before it can be sent, and says why one isn't possible: there is bad debt to pay first, there isn't enough surplus, or another auction is open. It sends a start or a close only for the auction that was on the screen.

A stablecoin that was set up before these auctions existed has none and can't get them. The page says so, and everything else works. One without a protocol token can only settle.

## Private accounts

A bid can be paid from a private account, and a claim can go to one. The card *Bid from a private account* on the auction's page creates the account, makes it able to hold the token, and moves tokens in and out.

- **Bid.** Everyone sees the auction, the amount and the public accounts that get the collateral and the change. The private account isn't named. Whoever runs the network's node can still tell which one it is, because the wallet asks the node about it.
- **Claim.** The owner still signs in public, and the private account that receives is named with the amount. Only what it does later is hidden.
- **Time.** The wallet makes a proof on this computer, which takes minutes and a lot of memory: three to four and a half minutes and up to 9.4 GB on a Mac with 16 GB. The page says so before the click, and *Nothing is sent yet* while it runs. If Basecamp is closed before the proof is done, nothing is sent. If only the app's tab is closed, the wallet goes on and sends it. Either way the app finds its note when it opens again, and sends nothing else until it knows, or until you stop waiting. Once fifteen minutes and ten blocks have gone by and none of the accounts sent anything, it says that the first one wasn't carried out.
- **Meanwhile the auction goes on.** The price only falls, so the bid buys at least what was agreed to. Somebody else can be first: then it buys what is left, or is refused because that is nothing or too little for its minimum, and only the fee is gone.
- **The fee** isn't capped after the proof has started: the wallet proves again with a higher one if the network's price rose. The page says so.

What is public for each step is in the [module's README](../../modules/liquidation/README.md#private-accounts).

## What it promises

- Nothing is sent twice. Before it sends, the app writes a note with the signers' nonces, and it sends nothing else until that transaction is settled, also after a restart. Waiting is not a failure, however long a block takes. You can stop waiting for one. If it goes through later, the app says so and sends nothing until you have confirmed that you saw it.
- A bid goes out with exactly the least amount that was on the screen. Every auction's price only moves the bidder's way, so a slow block can't break it. If someone bids first, the bid buys what is left at that rate or better, or does nothing and costs the network fee.
- The page shows the most the network fee can be, and the transaction is signed for no more than that. If the fee rose past it before the click, nothing is sent and the page shows the new one.
- A liquidation is checked again at the click, and by the module right before the wallet sends it. It is sent only if it still opens the same auction for at least the same reward, and is paid by the fee payer that was shown. After that the borrower can still repay or add collateral, or someone else can liquidate the loan first. The program then refuses it, and the network fee is lost. The page says so above the button.
- An answer that failed is never shown as an empty one: no "no loans", "no auctions" or "no account" without a read that worked.
- If the chosen fee payer's balance can't be read or is too small, nothing is sent. The app doesn't switch to another account, also not while a click is being checked: just before sending it compares the payer again.
- If some of the wallet's accounts can't be read, the others can be used, and the app says that the list may be incomplete. It then never says that an account is missing.
- After an action the app shows how the balances of its accounts changed since the button was pressed. Anything else that went in or out of them meanwhile is counted too, and the page says so.
- If the next blocks can't be read, the loans and auctions already found are still kept up to date, and the page says that new ones are missing. If the node is behind, newer numbers are not replaced by older ones as long as the app is open. After a restart it has only the older ones to show. It says so, and doesn't say that there are no loans or auctions.
- With very many loans or auctions the list is a part of them, and the page says how many are missing from it. The wallet's own are always there while the wallet is open and answers.
- While no blocks come, the chain's clock stands still. The app says when the last block is ten minutes old, and measures the age of the collateral's price and the hour a slow block may take by this device's clock.

## Settings

| Variable | Meaning |
| --- | --- |
| `LIQUIDATION_PROGRAM_ID` | The liquidation program. Needed. |
| `LIQUIDATION_START_BLOCK` | Where to start looking for loans and auctions: the block of the deployment. |
| `LIQUIDATION_SEQUENCER_RPC_URL` | The sequencer, if it isn't the wallet's. |
| `LIQUIDATION_PROGRAM_IMAGES` | The image IDs of the programs, for any other deployment than the one on the testnet. Without them the app refuses everything that is done from a private account there. How to make the list: [the module's README](../../modules/liquidation/README.md). |

## What it keeps on the device

In plain text, in the folder `Logos` of the user's configuration folder: the shared wallet's settings in `LiquidationUI`, and in `LiquidationUI.transactions` a note about the transaction that isn't settled yet and about those the user stopped waiting for. A note has the action, the accounts, the amounts, the transaction id, the signers' nonces and the time. It links these accounts to this device, private ones too; no key or password is in it. It is removed when the transaction is settled. A damaged file is kept under another name. If somebody deletes that file while a transaction is open, the app can't know of it: it shows the auction and the balances as the network has them, and would take a second bid without a word about the first.

The module keeps its own file, `liquidation-scan.json`, in the data folder that Basecamp gives it: how far it has read the chain, and the accounts it found there. That is public data, and the same for everybody who uses the same stablecoin. In `liquidation-private-nonces.json` it counts the states of the private accounts that were used, with their ids. Without it the module reads the chain from the start block again.

## What a release needs

**A `lez_core` that signs private transactions.** The published `lez_core` 0.8.1 (commit `55c5bda9`) doesn't: every private bid, claim and preparation fails before it is sent, with `Fee payer … does not sign this transaction` in the log. Commit `c4a403de`, which this repository pins, does. Both call themselves 0.8.1, so Basecamp can't tell them apart and the app can't ask for the right one. The published module has to be replaced first, or the app's page has to say that private bids need the newer build. `testnet-auction.mjs <app> private-look <loan>` shows which one is installed, without sending anything.

The node's limit on a reply needs nothing more. With 100 blocks in one request (`seq_block_poll_max_amount`) the public testnet answers `Response is too big` as soon as they are over 10 MB. The shared wallet and the module then read on 7 blocks at a time, which always fit, and a wallet made here asks for 7 from the start. An app with the older shared wallet still can't open such a wallet; 5 in the wallet's `wallet_config.json` helps there.

## Build and test

```sh
nix build .#liquidation-ui
scripts/test-apps.sh liquidation
```

The journeys go through the app in Basecamp itself and count every transaction on the chain: the whole path of an auction, someone else being first, outages, slow blocks, thousands of made-up accounts, a node that is behind, a restart, a short fee payer, a frozen stablecoin and an old price. They need a Basecamp with the QML inspector and what [e2e/README.md](../../e2e/README.md) lists.

```sh
LEZ_DIR=<logos-execution-zone> WORK_DIR=<empty folder> apps/liquidation/tests/local-chain.sh a b c
WORK_DIR=<that folder> node apps/liquidation/tests/journeys.mjs a:3921:390x844 b:3922:700x900 c:3923:1280x800 -- start path
WORK_DIR=<that folder> apps/liquidation/tests/local-chain-act.sh end
```

The first lines of [journeys.mjs](tests/journeys.mjs) say how to start each Basecamp. `outbid` ends the auction that `lot` opened, so it goes last. `flood` and `behind` need `FAR_PORT=<a free port>` for `local-chain.sh`: the app then reads the chain through [far-node.mjs](tests/far-node.mjs).
