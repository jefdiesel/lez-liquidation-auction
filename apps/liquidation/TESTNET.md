# One auction through the app, on the public testnet

On 1 January 2027 (UTC) this app took one auction from a risky loan to the owner's claim on the public Logos testnet (`https://testnet.lez.logos.co`). Three test wallets did it in three headless Basecamps 0.4.2. Every transaction in the first table was sent by pressing the button in the app, driven by [`tests/testnet-auction.mjs`](tests/testnet-auction.mjs). None reverted and none was sent twice.

| Who and what | After it | Block | Fee | Transaction |
|---|---|---|---|---|
| The keeper liquidates the loan | 570,000,038 collateral up for auction | 37274 | 4,536,216 | `02d4bfd4796b90119c3da43557f623472f2d9c53d9b80fc351d2ea9b6e319fe8` |
| The bidder pays 150,000,000 | 193,687,791 collateral (at least 191,711,610 was agreed to) | 37278 | 1,402,600 | `e3a7655d32c5e89500f78c05296442b0de81a93d3db965908a0c4147b559b874` |
| The bidder pays the rest, 250,023,197 | 330,002,162 collateral | 37285 | 1,402,768 | `6f661cac6ff29bc113adc7c57a41568719e20585799a93141b9bba9ad93d609e` |
| The owner claims what was not sold | 46,310,085 collateral | 37298 | 545,288 | `0418f9afab37da5d7cae140f2ba815b836a269def097e7832d3fced915a0a907` |

![Just before the liquidation](docs/testnet-liquidate.png)

![After the second bid](docs/testnet-bid.png)

![After the claim](docs/testnet-claim.png)

## What everyone should get, and got

Read from the chain, and worked out from the program's settings apart from the app.

| | By the rules | On the chain |
|---|---|---|
| Keeper's reward | 5 % of 600,000,040 | 30,000,002 |
| First bid | market price 0.800044 less 3.20 % (2 % at the start, 0.3 % more each minute) | 193,687,791 for 150,000,000 |
| Second bid | the same price less 5.30 % | 330,002,162 for 250,023,197 |
| Owner | what is left: 570,000,038 - 193,687,791 - 330,002,162 | 46,310,085 |
| Left in the auction | 0 | 0 |
| Collateral in all | 600,000,040 | 30,000,002 + 523,689,953 + 46,310,085 = 600,000,040 |
| Stablecoins burned | the debt with its fee, 400,023,197 | 400,023,197 |

The burn shows in the supply. It was 1,200,012,649 after [the auction of 28 December](../../programs/liquidation/TESTNET.md). This loan added 400,000,000, the bids burned 400,023,197, and the fees of all loans added 7,693,941 to the surplus account. That makes 1,207,683,393, which is the supply on the chain.

## What went wrong on the way

- Two bids and two claims ended before anything was sent, with "The network didn't answer". Name lookups got lost on the test machine, and the app waited only five seconds for a read. It now asks up to six times. The nonces on the chain show that nothing had gone out.
- While the claim waited, the testnet made no block for about six minutes. The app said so, kept waiting and didn't send it again.
- The wallet's trial run first ended after 20 seconds, and the testnet needs longer. It now has two minutes.

## What this does not show

- All accounts were ours: the borrower, the keeper and the bidder. We set the price ourselves, on our own test deployment.
- The loan, the tokens and the price were prepared from the command line, in the transactions below.
- Finding the loans the first time meant reading the chain from block 33392. That took over an hour for the first wallet. The other two started from a copy of its result.
- The tokens have no value. A reset of the testnet would remove all of this.

## Preparation, from the command line

| What | Block | Transaction |
|---|---|---|
| Collateral to the owner | 37182 | `325184e4b24367c878d260f28b685be29f7f69c69aa0372dbec0a2ff871f20b2` |
| Stablecoins to the bidder | 37184 | `354285cc5fa66f879a83e30d49f129012af4c5108146e8505d4ce5773a0ba80c` |
| The owner opens a position | 37239 | `b61033e69d568d1cd82e59760eed2e8040b6304e8f64f1b30ef79b2349e71fd8` |
| The owner borrows 400,000,000, just at the line | 37242 | `8f3e1997828a2237253a357a9ceeda74f282b99466f8a275a16185e41787a28a` |
| The same price with a new time: recorded | 37251 | `776e6276136103cfad1dca25d8d6afb83a332c5f6ed846301caf0c8ca9513a2c` |
| The same price with a new time: published | 37253 | `af041d7b5622745c99ed23c6f1d67fe38813663af36eecccbe4c00f13636380f` |

## Accounts

| | Address |
|---|---|
| The loan | `HLE55QATQusYsnQydMfTTVJZuzMTgyuiawpCUsdYo4J2` |
| Keeper, account for the reward | `Eu65HeYtotgxRXjB58NViSQPmGufxFncyeRo9EQLh5th` |
| Bidder, collateral | `7sdTLqQkVh2Nw1ZCFFYL2UcC1XqQkWzeMoHBea6N3qCv` |
| Bidder, stablecoins | `8zyYstu7bdpc63iz8Cd1X9RbdGNeGyQ8ytfSfcr5Zcuu` |
| Liquidation program | `6yBK3JRxATvSmQfEqoiniEa1zPvEeLfTGX4cYZ9rRN6s` |

[`docs/testnet-auction.json`](docs/testnet-auction.json) has the balances read from the chain before and after each press, the failed ones included.

## Check a transaction

```sh
curl -s https://testnet.lez.logos.co -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getTransactionReceipt","params":["0418f9afab37da5d7cae140f2ba815b836a269def097e7832d3fced915a0a907"]}'
```
