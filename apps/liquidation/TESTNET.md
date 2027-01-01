# Two auctions through the app, on the public testnet

The first was bid on in public. The second was [bought partly from a private account](#a-bid-from-a-private-account).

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

## A bid from a private account

On 1 January 2027 the auction of a second loan was bought partly from a private account, also through the app. The real proofs were made on a Mac with 16 GB of memory. All of this ran with commit `0ad0a89` of this repository and `c4a403de` of `lez_core`.

| Who and what | Block | Fee | Until it was sent | Transaction |
|---|---|---|---|---|
| The bidder makes a private account able to hold the stablecoin | 37840 | 5,293,456 | 233 s | `57758d9625238c9dde7f8df83c6dcb5ff573699bcbbd21ed647502bd8d2b5f5c` |
| 40,000,000 stablecoins into it | 37844 | 5,955,111 | 200 s | `6371589b2d5b868c73b538c4d6b6ac99c6056d1009b92c3806d282295b768f99` |
| 26,000,000 network tokens into it, for its fee | 37848 | 5,808,825 | 170 s | `4adeb1c0f233d8194e2244fb3419e547041333083f40e3557ea092c9f05e6913` |
| **The private account bids 40,000,000** | 37872 | 6,277,008 | 259 s | `d47f9086f8bfae1040a2d53cb63012245c353b6b431e9edf903db2e6ce6ebb25` |
| A public account buys the rest for 160,001,583 | 37874 | 1,402,152 | 12 s | `4595df8ee96c0c7c95eb6e29c1f572e71f98e3d9bec4818fab97eb8d35836c22` |
| The owner makes a private account able to hold the collateral | 37882 | 5,287,232 | 232 s | `59892b5a40e2ff7d79309613e91eb71c1c5b06e298be0e9d71664efb3bedb416` |
| **The owner claims what was left, to that private account** | 37901 | 5,617,272 | 203 s | `a74e9a5b8a8c89ee893346950a76ab8e142bfaf94ce2ab482f3d9a01d0e42e18` |

The times are from the press of the button until the transaction was sent, nearly all of it for the proof. The most memory Basecamp's wallet module used was 9.4 GB.

| | By the rules | On the chain |
|---|---|---|
| Private bid | 0.800044 less 10 %, the most there is | 55,552,516 for 40,000,000 |
| Public bid | the same price | 222,212,264 for 160,001,583 |
| Owner | what is left: 285,000,019 - 55,552,516 - 222,212,264 | 7,235,239 |
| Debt | 200,001,583 | 40,000,000 + 160,001,583 |

The private account's money for fees fell by 10,200,138, more than the fee of 6,277,008. The network sets the larger amount aside. The wallet gets the other 3,923,130 back with the account's next private transaction, which this run didn't make. The app says so before the button is pressed.

What others can see: the auction, the amount of the bid and the public accounts that got the collateral and would have got change. The private account that bid isn't named. The transfers into it are public, and so is the public account they came from, the same day and the same 40,000,000. So in this run it is easy to guess who bid. The claim names the owner, the amount and the private account that received it. Only what that account does later is hidden.

**Basecamp ended in the middle of the proof.** The first try of the private bid was cut off on purpose: all of Basecamp was killed 19 seconds into the proof. It was blocked by the app, checked by the script, then bid again. One bid went out.

What a person sees and presses there:

1. After the restart the page says *Bid: not confirmed*. The app was closed before it had a result, the bid may have been sent, and nothing else is sent until the app knows. The *Bid* button is off.
2. From three minutes after the first press there is a button *Stop waiting*. Pressing it closes that card.
3. Now the bid form says *An earlier transaction here can still go through*. The amount is entered again, and *Make the proof and bid* works.

In this run the app didn't say by itself that the first bid never left, so before step 2 a person had to compare the auction and their balances. The script did that on the chain: both were unchanged after three more blocks. Since then the card itself says *It wasn't carried out* once fifteen minutes and ten blocks have gone by and none of the bid's accounts has sent anything. The app's own tests cover that. It hasn't been run on the testnet.

**The run was done in three parts**, because the script stopped twice. Nothing was sent twice, and no transaction reverted.

- After the third step the bidder's public account had 13,231,512 network tokens left. The app takes a fee payer only from 16,000,008 on, and the script waited for one in vain. The borrower's test account then sent 7,000,000 to the bidder and 13,000,000 to the owner (the two transactions below). The script's list of finished steps was corrected by hand, after the third step had been checked on the chain.
- Before the claim, the account chosen to pay had too little left after the step before. The app said so and kept the button off. The script had not chosen the other account. That was corrected in the script, and the claim started again.

The public server stood still twice meanwhile: it showed block 37846 for about five minutes, and 37871 for about seven. The bid was sent at the start of the second pause. The app kept waiting and sent nothing again.

| Network tokens between our own test accounts | Block | Transaction |
|---|---|---|
| 7,000,000 to the bidder | 37861 | `8650d7561b76ef6d249236b92c55e2999b2dbacc44d80a8ba5d5e073e704a748` |
| 13,000,000 to the owner | 37862 | `f7c445aa938aff903b76b6d8ac4d47b5830f8f1b64fc166efc285484bf8bf054` |

The loan was liquidated through the app before that, in block 37307: `cafd0e50d16b052ca11ead0bd3b991999d7150819d10d480589faa53f043ac71`.

## What went wrong on the way, in the first auction

- Two bids and two claims ended before anything was sent, with "The network didn't answer". Name lookups got lost on the test machine, and the app waited only five seconds for a read. It now asks up to six times. The nonces on the chain show that nothing had gone out.
- While the claim waited, the testnet made no block for about six minutes. The app said so, kept waiting and didn't send it again.
- The wallet's trial run first ended after 20 seconds, and the testnet needs longer. It now has two minutes.

## What this does not show

- All accounts were ours in both auctions: the borrowers, the liquidators and the bidders. We set the price ourselves, on our own test deployment.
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

[`docs/testnet-auction.json`](docs/testnet-auction.json) has the balances read from the chain before and after each press, the failed ones included. [`docs/testnet-private-bid.json`](docs/testnet-private-bid.json) has the same for the private bid and the private claim, without the private accounts' names.

## Check a transaction

```sh
curl -s https://testnet.lez.logos.co -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getTransactionReceipt","params":["0418f9afab37da5d7cae140f2ba815b836a269def097e7832d3fced915a0a907"]}'
```
