# Command line tool

`liquidation` lists loans and auctions, shows the ledger of bad debt and surplus, shows what an action would do, and sends it, through [`liquidation_module`](../README.md) in a headless `logoscore`. It needs Python 3.9 or newer and nothing else. A first version, not audited, not for real funds.

## Before the first use

`logosctl` starts the daemon, loads both modules and opens the wallet:

```sh
export LOGOSCORE_CONFIG_DIR=~/liquidation-session     # with lez_core and liquidation_module in modules/
export LIQUIDATION_PROGRAM_ID=6yBK3JRxATvSmQfEqoiniEa1zPvEeLfTGX4cYZ9rRN6s LIQUIDATION_START_BLOCK=33392
logosctl --config-dir "$LOGOSCORE_CONFIG_DIR" -D -d
logosctl --config-dir "$LOGOSCORE_CONFIG_DIR" module load lez_core
logosctl --config-dir "$LOGOSCORE_CONFIG_DIR" module load liquidation_module
logosctl --config-dir "$LOGOSCORE_CONFIG_DIR" call lez_core open <wallet_config.json> <storage.json> "$PASSWORD" true
```

The first `list` reads the blocks since the start block, which can take an hour or more on a slow connection. It continues where it was when it is stopped.

## Commands

```sh
liquidation list [--at-risk] [--json]
liquidation ledger [--json]
liquidation preview liquidate|bid|claim|price|settle|start-auction|close ... [--json]  # sends nothing
liquidation liquidate <loan> --reward-to <collateral account> --payer <account>
liquidation bid <auction> --pay <amount> --from <account that pays> --to <account that gets> --payer <account>
                          [--minimum <amount>] [--change-to <account>]
liquidation claim <auction> --to <collateral account> --payer <account>
liquidation settle --payer <account>
liquidation start-auction surplus|debt --payer <account>
liquidation close <auction> --payer <account>
liquidation price record|publish --payer <account>
liquidation status [<transaction>] [--wait <seconds>] [--forget]
```

Amounts are whole numbers in the token's smallest unit. Each action shows the numbers and asks before it sends. `--yes` skips the question, and a bid then needs `--minimum`. `--maximum-fee` refuses to start when the network holds more than that.

A bid from a private account pays its own fee and needs a public account for its change: `--from P --payer P --change-to C`. The tool waits for the proof, which takes minutes. What becomes public is in the [module's README](../README.md#private-accounts).

### Surplus and debt auctions

`ledger` shows the bad debt, the surplus, and the latest auction of each with its price now and when it moves next. It says so if the deployment has no such auctions: an old one never gets them, and one without a protocol token has only `settle`.

- `settle` burns surplus against bad debt. Anybody may, and gets nothing for it. The same goes for starting and closing.
- `start-auction surplus` sells a lot of the surplus for protocol tokens, and burns those. `start-auction debt` mints protocol tokens for stablecoins, and burns those against bad debt. There is one of each at a time.
- `bid` works at these too, and its preview says what is paid and bought. At a surplus auction `--pay` is protocol tokens, `--from` holds them, and `--to` holds stablecoins. At a debt auction `--pay` is stablecoins and `--to` holds protocol tokens. The price only moves the bidder's way, so waiting never breaks a `--minimum`. `--collateral-to` is another name for `--to`.
- `close` ends one that nobody buys from, once its price has stayed at the limit for a whole step. What is left goes back to the surplus or to the bad debt. Until then it still takes bids.

### The price

`price record` adds the live price to the oracle's records, and `price publish` publishes their average with the time of now. Anybody can do both. A price that is too old stops every liquidation, and the average needs a record of the last few minutes, so usually you record and then publish. Start `logosctl -D` with `LIQUIDATION_PRICE_WINDOW_MS` for these: `614400000` on the testnet deployment. The [bot](../bot/README.md) does it by itself. Look at how long ago the source last moved before you publish: the oracle dates the average by now, however old the source is.

## Nothing is sent twice

Before it sends, the tool writes a note, and it sends nothing else until the network has settled that transaction. A lost answer, Ctrl-C or a crash leaves the note behind: `status` finds out what came of it. `--forget` drops the note; do that only if you know that it can't go through any more. Running the same command again is safe: while a note is there, the tool shows what came of the last one and sends nothing in the same run. The note is in `~/.local/state/liquidation-cli` (`--state`), with the transaction id and the accounts that signed, a private one included. No key or password is in it. Use one folder for a wallet: two folders don't know of each other. A note is only settled with the `--session` it was sent with.

| Exit code | Meaning |
| --- | --- |
| 0 | It worked. |
| 1 | Refused, or failed, or reverted. After a revert only the fee is gone. |
| 2 | Wrong usage, or another run is sending. |
| 3 | Nobody knows for sure what came of it. `status` asks again. Look with `list` before you send it again. |
| 4 | This one was not sent: an earlier one was still noted, and its outcome is shown. Run it again if you still want it. |
