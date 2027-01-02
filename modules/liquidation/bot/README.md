# The liquidator bot

`liquidation-bot` watches the loans of one stablecoin, opens the auction of those that can be liquidated, and earns the reward for it. It also keeps the price going, because on an old price no loan can be liquidated. It can bid in all three kinds of auction, and it can settle bad debt and start and close the auctions of debt and surplus. Both are off unless you switch them on.

**A first version: not audited, not for real funds.** It is reference software: run it as it is, or change it. It has no right that others don't have. Anybody can liquidate with the [command line tool](../cli/README.md), an app or a bot of their own, and nothing depends on this one.

It needs Python 3.9 or newer on Linux or macOS and nothing else. Everything goes through [`liquidation_module`](../README.md) in a headless `logoscore`: the bot is no client of the chain, and has no key.

## Start

Start `logoscore` with both modules and an open wallet, as the [command line tool](../cli/README.md#before-the-first-use) describes, and with the window of the price feed:

```sh
export LIQUIDATION_PRICE_WINDOW_MS=614400000        # of the testnet deployment
```

Give the bot a wallet of its own, with little in it: only that money is at risk. Copy [`example.json`](example.json), put your accounts and limits in it, and look at what it would do:

```sh
modules/liquidation/bot/liquidation-bot --config bot.json
```

That is a dry run. It sends nothing and writes no file, and it can run beside a bot that sends. When you agree with what it says:

```sh
modules/liquidation/bot/liquidation-bot --config bot.json --send
```

Ctrl-C or `SIGTERM` stops it after the step it is in. `--once` does one round and ends, for a timer. `--session`, `--state` and `--logosctl` are the command line tool's.

## What a round does

1. If the last transaction isn't settled, it asks what came of it, and does nothing else.
2. **The price.** When the price has used up half of the time it counts for, the bot records the live price, and publishes the average in a later round. This needs no list of loans, so nothing that holds up the list holds it up.
3. It reads new blocks for some seconds, and then the list of loans. A list that lacks some loans is good enough for the ones in it: each was read from the chain and is previewed again. Only the list of a node that fell behind isn't used.
4. **Liquidations**, the riskiest loan first. It sends only if the reward is worth more than the most the fee can be, and your margin.
5. **Bids** for collateral, if switched on: the best discount first, and only with a gain over the feed's price of that moment.
6. **Bids for debt and for surplus**, each if switched on: once the price is good enough by what you say a protocol token is worth.
7. **The ledger**, if switched on. It closes an auction of debt or surplus that nobody buys from, starts a debt auction when there is a lot of bad debt, settles bad debt with surplus, and starts a surplus auction when there is enough of it. It starts no debt auction that new fees could make too small before it is in.

It sends at most one transaction a round, and each only after a preview that ran the programs in the wallet.

## Settings

A JSON file. Accounts are in base58. Amounts are whole numbers in the token's smallest unit, best in quotes. A name that isn't in this table stops the bot, so that a limit with a typing error isn't one that is missing.

| Setting | Default | Meaning |
| --- | --- | --- |
| `payer` | required | The public account that pays every fee. |
| `fee_per_transaction`, `fee_per_day` | required | The most one fee can be, and all of them in any 24 hours. |
| `fee_token_value` | required | What one smallest unit of the fee's token is worth to you, in smallest units of the stablecoin, such as `"0.25"`. Nothing on the chain says it. `"0"` takes fees as free. |
| `margin` | required | How many stablecoins a liquidation or a bid must bring beyond the fee. |
| `liquidate` | `true` | |
| `reward_to` | required to liquidate | The public collateral account that gets the rewards. |
| `keep_price` | `true` | |
| `refresh_price_at_percent` | 50 | How much of its time the price may use up before the bot refreshes it, 1 to 90. |
| `record_every_seconds` | 0 | Record the live price this often too, for a better average. Each costs a fee. 0: only before a publication. |
| `price_fee_per_day` | half of `fee_per_day` | How much of `fee_per_day` the price may use, so that something is left for liquidations. |
| `maximum_source_age_seconds` | 86400 | Don't publish when the price's source hasn't moved for this long. 0: don't look. |
| `bid` | `false` | |
| `bidder`, `collateral_to`, `change_to` | the first two required to bid | The public stablecoin account that pays, the one for the collateral, and the one for the change: the bidder if left out. What is bought goes to another account than the other two, or the bot doesn't start. |
| `minimum_discount_percent` | required for every kind of bid | Such as `"5"`, by today's prices: what it pays is worth that much less than what it gets. |
| `pay_per_transaction`, `pay_per_day`, `pay_in_total` | required to bid with stablecoins | The most stablecoins in one bid, in any 24 hours, and ever, counted in the `--state` folder. Bids for collateral and for debt share them. |
| `bid_for_debt` | `false` | Pay stablecoins from `bidder` in debt auctions, and get new protocol tokens. |
| `bid_for_surplus` | `false` | Pay protocol tokens in surplus auctions, and get stablecoins in `bidder`. |
| `protocol_account` | required for both | The public account of protocol tokens that gets them, or pays them. |
| `protocol_token_value` | required for both | What one smallest unit of the protocol token is worth to you, in smallest units of the stablecoin. Nothing on the chain says it, and the bot can't tell when it is wrong. |
| `protocol_tokens_per_transaction`, `protocol_tokens_per_day`, `protocol_tokens_in_total` | required for `bid_for_surplus` | The same limits for protocol tokens. |
| `keep_ledger` | `false` | Settle, start and close. |
| `settle_at_least` | required for `keep_ledger` | Settle only this many stablecoins or more, or what ends the bad debt. Fees come in all the time, and each bit of them isn't worth a transaction. |
| `ledger_fee_per_day` | a quarter of `fee_per_day` | How much of `fee_per_day` settling, starting and closing may use. |
| `seconds_between_rounds` | 15 | |
| `reverts_before_stop` | 3 | How many reverts in a row that nothing explains stop the bot. |
| `patience_seconds`, `patience_blocks` | 900, 10 | How long a transaction without any trace is waited for: both. |

## What it costs and what you can lose

- **Fees**, of transactions that went through and of ones that didn't. A liquidation that somebody else wins first still costs its fee, and so does one whose borrower repays at the last moment. Choose a margin that pays for the races you lose: with one equal rival, that is about every second one. After a lost race the bot leaves that loan alone for a minute, then for two, four and so on, up to an hour. The price can be paid for twice too: two bots that record or publish at the same time both pay, for one result.
- **Keeping the price going earns nothing.** It is the price of being able to liquidate. Each refresh takes at least two transactions, and the margin of a liquidation doesn't count them.
- **Rewards are in collateral, and fees are in the network's own token.** The bot doesn't sell the one or buy the other, so the payer runs empty in time, also when the bot earns. It then says `fee_payer_short`. The bot takes the feed's price for the collateral, and an average is late when the price falls fast.
- **Keeping the ledger earns nothing either.** If nobody buys at any price, the bot closes the auction and starts the next, again and again, up to `ledger_fee_per_day`.
- **Bids for debt and surplus are as good as your `protocol_token_value`.** When the market changes, change the number: until then the bot goes on with the old one.
- **Bids for collateral turn stablecoins into it.** If the collateral falls afterwards, or the feed was wrong, you lose the difference, up to the limits for bids.

What it took on a local sequencer on 2027-01-01, in the smallest unit of the network's token, with two bots that went for the same loan: publishing the price 2,988,248 and 2,988,512, one each; the liquidation that won 4,486,896; the one that lost 635,824. The public network can charge other amounts.

The limits hold for the bot and its `--state` folder. They know nothing of what you send with other tools, and a new folder starts at zero. What is being sent counts at the most it can cost until its outcome is known, and stays there if that is never known. So the bot can stop early at a limit, not late. A bid that reverted stays in the sums too, and so does one that the node refused after it had it, because both are only the node's word. Raise `pay_in_total` when such bids have used it up.

`fee_per_transaction` holds on the chain as well: no transaction is signed for more. `fee_per_day` takes the node's word for what a fee was. A node that lies about it can make the bot pay more than that in a day.

## What it never does

- Send without `--send`.
- Send a second transaction while it doesn't know what came of the first. The note about it is on the disk before the transaction is handed over, so a crash or a power cut doesn't change that. It is the command line tool's note, and with the same `--state` each waits for the other. A transaction without any trace after `patience_seconds` and `patience_blocks` is dropped and counts as spent: the next one uses the same nonce, so the network can take only one of the two. A bid isn't dropped. There the bot waits until you have looked and called `liquidation status --forget`.
- Go on when `reverts_before_stop` transactions in a row reverted and nothing explains it. It ends with exit code 1, and starts again only with `--clear-reverts`. A race it lost doesn't count: after a revert it previews the same thing again, and if that is refused now, or would open another auction, somebody was quicker.
- Run twice with the same payer or bidder, or the same `--state`, on one computer and user. It can't see a bot on another computer: don't give two the same wallet.
- Pay from a private account.
- Refresh a price whose source stands still. The oracle dates an average by the moment it is published, not by how old the source is. Without this check a bot would keep a dead feed looking new, and loans would be liquidated on it. `maximum_source_age_seconds` is that check. A source that never moved since it was made counts as standing still. That of the testnet deployment never had on 2027-01-01, so there the bot doesn't keep the price going unless you set this to 0.
- Choose what to trust. It believes the module, the module believes the node, and the feed is the house's.

It doesn't claim collateral for anybody. It doesn't send the stablecoin's `RefreshGlobals` either. After seven days without any use of the stablecoin, its fees and its redemption price stand still until somebody does something with it. The module has no method for that yet. `DUTIES` in the program is the place for more.

## When it stops or does nothing

It says why, once for as long as it stays so.

| It says | What it means |
| --- | --- |
| `price_window_missing`, `price_window_differs` | `LIQUIDATION_PRICE_WINDOW_MS` wasn't set when `logoscore` started, or isn't the window of this feed. |
| The price still can't be published after 3 records | An average can be published only for four recording intervals after the last record, and the interval is the window divided by 2048. If the blocks are further apart than that, no bot can keep this feed going. |
| The list lacks something | The bot goes on with the loans it knows. The debt of private accounts is never in the list, so with one of those around it always says `debt_unlisted`. The [module's README](../README.md#how-it-finds-the-loans) explains each kind. |
| What was spent today isn't known | `bot-ledger.json` in the `--state` folder is damaged. Without it the limits would mean nothing. |

Exit codes: 0 told to stop, or `--once` is done; 1 it stopped itself, or the round of `--once` failed; 2 wrong settings, or another bot has this wallet.

## Test

```bash
python3 -m unittest discover modules/liquidation/bot/tests
LEZ_DIR=<LEZ checkout> e2e/run.sh liquidation-module-bot liquidation-module-bot-system
```

The first tests every decision against a stand-in for the module. The others run the bot against a local sequencer: with three loans, of which one goes bad, and with a shortfall that it has covered, settles, and follows with a surplus auction: [`e2e/README.md`](../../../e2e/README.md).
