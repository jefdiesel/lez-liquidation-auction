# Decisions: liquidation, first version (RFP-014)

One collateral auction, from the liquidation to the owner's claim. This is a first version. It is not audited and not for real funds. Sections 1 to 9 are about that auction, sections 10 to 15 about the surplus auction, the debt auction and the ledger ([plan](../../docs/liquidation/next-auctions-and-bot.md)). The [core module](../../modules/liquidation), its [command line tool](../../modules/liquidation/cli), the [bot](../../modules/liquidation/bot) and the [app](../../apps/liquidation) are built on it. "Tested" means through the real guests in dev mode, in `programs/integration_tests/tests/stablecoin_auction.rs` and `stablecoin_liquidation.rs`; anything else says so. To run them all, with the checks of the compute limit:

```sh
RISC0_DEV_MODE=1 cargo test -p integration_tests --test stablecoin_auction \
  --test stablecoin_liquidation --test private_borrow -- --include-ignored
```

Two tests are random, with a fixed seed that they print. `random_auctions_keep_their_books` runs six auctions through the guests. After every bid, the seized collateral is what was sold, rewarded, claimed and is still held, and the stablecoin burned is the debt cleared. A unit test in `liquidation_core` puts random bids on 2,000 lots and checks that none takes more than is left or beats the discounted price, and that none gets a whole unit less than it paid for.

## 1. Trigger price

**Context.** The stablecoin judges a position by its redemption price and reads no market price. RFP-014 item 06 asks for time-weighted prices and a pause per collateral when a feed is stale.

**Options.** (a) The host's check alone. (b) A market price decides. (c) The host decides, and a fresh time-weighted price is a condition.

**Choice: (c).** The host applies its own rule, the one the owner borrowed under. The auction then reads a feed through RFP-019's `ReadPrice` and refuses one that is stale, zero, dated in the future or for another pair. Either order of the pair is accepted. The price sets where the auction starts.

The feed is read after the seizure, because the host's reply brings the time its age is measured against. A refused price reverts the seizure too (tested).

**Trade-off.**
- While the feed is down, unhealthy positions wait and may get worse.
- A market price that moves away from the redemption price triggers nothing, so a position can be healthy here and worth less than its debt on the market.
- The program checks that the feed answers the standard. Whether it is time-weighted depends on which feed is configured, and a feed's confidence interval is ignored.
- Averaging helps only if somebody records often. `RecordTick` gives the live tick, at the moment of the call, the weight of all the time since the last record. An AMM pool updates the live tick with every swap, but it does not record. After a long gap, one swap and one `RecordTick` right after it can therefore decide most of the average. A record moves the tick by at most 9,116 ticks (about 2.5 times the price), and a publish needs a record from the last four sampling intervals (1/2048 of the window each), but whoever publishes can make that record too. With such a feed, a bot has to call `RecordTick` regularly; anybody may. Read in `twap_oracle/src/record_tick.rs`, not tested here.

**The two tokens' smallest units must not be too far apart.** The starting price is counted in smallest units: how many of the collateral one of the stablecoin is worth. It fits up to 3.4 × 10^11. Above that every liquidation is refused, just when the collateral has fallen. With 18 decimals in both tokens the price is near 1, and nothing realistic reaches that. With 18 decimals in the collateral and 6 in the stablecoin, it is reached when a whole collateral token is worth less than about 2.94 stablecoins. A token on LEZ doesn't say how many decimals it has, so the program can't check this. Whoever deploys does: a price 1,000 times worse than today's should still fit.

## 2. Whole seizure

**Context.** The position's state would allow taking a part of it.

**Choice.** The whole position is seized and partial bids are allowed. The owner claims what the debt did not need.

**Trade-off.** An owner slightly under the ratio pays the reward and the discount on a larger sale than necessary. Partial seizure would need the debt floor and a target ratio checked on what is left.

The claim is a message the owner signs, naming a holding. Collateral sent to the position's vault would be stranded (docs 16, item 3), so the vault is refused as a destination.

## 3. Set-once configuration

**Context.** Whoever sets the liquidation actor decides who can take collateral. A changeable setter would let an admin take positions.

**Choice.** `ConfigureLiquidation` sets the actor and the liquidation ratio together, once. The ratio is above 1.0 and strictly below the borrowing ratio, and the borrowing ratio must stay above it on every later change. The house's terms are set once too.

**Deploy both programs immutable, or this holds for nobody.** A LEZ program with a mutable header can be replaced by whoever has the header's key, at the same address (`UpdateHeader` in LEZ's program loader). The engine knows the liquidation program only by that address. With a mutable liquidation program, the key's holder can upload another one and take the collateral of every position under the ratio. With a mutable stablecoin, every rule here can go.
- `scripts/configure-liquidation.sh` reads both headers from the chain and sends `ConfigureLiquidation` only if both are immutable.
- Immutable is not the same as right. Given the two binaries, the script also checks that the deployed code is theirs (`spel program-info --verify`). Without them it checks only immutability, and says so.
- The script also refuses a liquidation program that is not initialized, or whose engine, stablecoin program, token program, collateral or stablecoin is not this engine's. Such a configuration would stop liquidations for good. It prints the feed, the discount and the reward for the admin to judge.
- The `liquidation` suite tests these refusals.
- The programs do not check any of it. An admin can send the message without the script, so borrowers should look at both headers themselves (`spel program-info <address>`).
- The token program holds all the collateral and the feed's program sets the price. The same goes for them; the script does not look at them.
- The network's clock is the one program this can't be asked of. It belongs to whoever runs the network, who can replace it: on the public testnet its header is mutable (read on 2027-01-01). Fees, the age of a price and the time of every auction come from it. Whoever uses these programs accepts the network's clock with them.

**What it gives up.** With both programs immutable, nothing can be repaired in place. If the liquidation program has a bug, or its feed stops for good, this stablecoin can never liquidate again. A production version needs a way out, for example a change that takes effect after a delay long enough for owners to leave.

**What the admin can still do.**
- Choose any program and ratio the first time, also when positions are already open. See the next paragraph.
- Raise the stability fee to the program's maximum, about 100 % a year, which pushes every position towards the ratio.
- Replace the stablecoin's own market oracle, which steers the redemption price by up to about 0.6 % in seven days, or +37 % / -27 % over a year.
- Move the borrowing ratio down to just above the liquidation ratio, which removes the margin for new loans. Raising it liquidates nobody (tested).
- Stop liquidations: name itself the freeze authority with `SetFreezeAuthority`, then `Freeze` (tested). Separate accounts for the two roles do not prevent it.
- Lower the debt ceiling or raise the minimum debt with `SetDebtLimits`. That stops new loans, and with them the way out when an auction runs out of stablecoin (section 8).
- Hand the role to another account.

It cannot switch them off by naming the liquidation program as the stablecoin's market oracle. The engine reads every message from that oracle as a price, so with the house as the oracle no `Liquidate` would ever arrive. An earlier version allowed it. Now the engine refuses the liquidation actor as the oracle, whichever of the two is set first (tested). The oracle still gives the admin influence: one that steers the redemption price down, within the bounds above, makes every debt count for less and so delays liquidations.

The freeze authority can stop liquidations by freezing. Bids and claims go on, because they do not reach the stablecoin's engine (tested).

**Configure before the first loan.** The admin should configure liquidation before anybody opens a loan, and nobody should borrow before that. Until then a bad loan cannot be liquidated, and a borrower does not know which program and ratio will apply.

**Could the stablecoin enforce it? Yes, cheaply. It is not built.** `GenerateDebt` already loads the engine's state, and the configuration is at the start of it. One more check there could refuse new debt until it is set. It needs no new message, actor or stored field. I expect a negligible cost, but did not measure it.
- It would make a liquidation program a condition for lending. The existing stablecoin tests borrow without one and would need a configuration first.
- It fixes the order, not the choice: the admin can still configure a bad program, and borrowers still have to check it.
- The reverse rule, refusing the configuration once there is debt, is worse. One small loan could block liquidation for ever.

## 4. Burn path

**Context.** An account holds one token per token program. The auction's account holds the collateral, so it cannot hold stablecoin.

**Options.** (a) Burn from the bidder's holding under its signature. (b) A second PDA per auction. (c) One PDA for the whole house.

**Choice: (b).** The bidder pays into the auction's own proceeds holding, and the auction burns from it in the same transaction. An earlier design used (c).
- RFP-014 item 05 asks for isolated state in each auction. With (c) this holding was the only thing auctions shared. Now they share nothing (tested with two auctions at once).
- (a) would burn whatever token the bidder's holding has. The transfer into the proceeds holding is refused for any other token (tested).
- (a) would also hand the bidder's authority to the auction, and could not work for a private holding.

The address has its own domain and is derived from the auction's id, which is itself derived from the position and the nonce. A bidder's account can therefore find it from the auction it names.

**Measured cost.** The holding is created with the auction. A liquidation at a TWAP price went from 520,541 to 567,068 cycles, 46,527 more. A bid costs about 1,000 more. A liquidation declares one more actor. Private bids work as before. With the checks added since, that liquidation takes 571,549 cycles, a bid 170,964 and the last bid 201,403. The dearest liquidation measured takes 655,929 of the 2,000,000 a transaction may use.

**Trade-off.**
- Every auction leaves one more account behind.
- Stablecoin a stranger sends to a proceeds holding stays there for good. It pays for no bid and is nobody's change (tested). In an earlier version, a bidder who named a fake token program could take it out as change. Now the auction refuses a bid paid through any token program but its own.
- `Initialize` does not touch the stablecoin, so a wrong token id shows only at the first liquidation. The engine's reply names its token program and both tokens, and the liquidation program refuses it if one differs from its own (tested for the stablecoin's id with a feed that quotes the same wrong token, which an earlier version accepted). By then it is too late to repair: the house and the engine's configuration are both set once, so that stablecoin can never liquidate. That is why the script of section 3 compares the ids before it configures.

## 5. Reward

**Choice.** A fixed share of the seized collateral, rounded down, paid to the liquidator's holding when the auction opens. After that the reward is a constant in the record, so `seized = reward + sold + claimed + remaining` has one moving part less.

**Trade-off.** The liquidator is paid in full even when the auction ends in a shortfall, which makes the shortfall larger by the reward. An owner can also liquidate their own position and keep the reward.

**For whoever picks the numbers.** At the redemption price, an auction covers the debt when `liquidation ratio × (1 − reward) × (1 − maximum discount) ≥ 1`. The program does not check it. The tests' 1.49, 5 % and 10 % give 1.27. A market price away from the redemption price changes the result, as the shortfall test shows.

## 6. Private bids

**Context.** A private transaction predicts every reply a public actor sends to a private one. A reply that depends on the clock differs at settlement, and LEZ refuses it (`CrossMessageMismatch`, `tests/private_borrow.rs`).

**Choice.** A bid starts at the bidder's own account, which pays and then tells the auction. Nothing answers it. Public and private bidders send the same message.

**Result.** Private bids proven once and settled 0, 12 and 60 seconds later all pass, each at the discount of the moment it settles, also under a blinded sender. The collateral goes to a private holding through the mailbox, which its owner then receives (tested).

With real proofs (`RISC0_DEV_MODE=0`, r0vm 3.1.0, Mac mini M4 with 16 GB):

| What | Program files | Result |
|---|---|---|
| A private bid that wins the last of an auction, on a local sequencer (`liquidation-private`, section 9) | the official build of `0d62d80` | passed; the bid's proof took 436 s |
| `a_private_account_triggers_a_liquidation`, on a `V03State` | a local build of `2682396` | passed; the whole test, with one proof, took 353 s |

- The two commits have the same program sources, but the files differ: the second result was not made with the official ones.
- `a_private_bid_can_be_the_last_one` last ran with real proofs before commit `09370f4`. The programs have changed since, so that run does not cover this version. The first row does cover the same case.
- Each of those earlier proofs peaked at about 9.4 GB of memory.

**Trade-off.**
- The bid's amount, its minimum, the collateral bought and both destination ids are public.
- The bidder does not know the exact fill in advance. The minimum protects them.
- A private bid takes 5 to 8 minutes to prove on that machine. A public bid can land first and take the rest of the lot; the private one may then fail.
- The private bidder of the sequencer suite pays its fee privately too. The tests on a `V03State` do not cover that.

**A payout that can never arrive.** An account holds one token. A public bid whose payout goes to an account of another token fails as a whole. A private one does not: the payout to a private account is a message its owner receives later, the payment is burned at once, and a message with the wrong token can never be received.
- The program refuses the two cases it can see: what is bought goes to the account that pays, or to the same account as the change. Before, a private bid of 40,000,000 to its own account was burned for nothing (tested).
- It cannot see what another private account holds. A bid to such an account with the wrong token is lost (tested). The same goes for the reward of `Liquidate` and for `Claim`, where nothing is paid but the payout is lost.
- The core module accepts only public accounts for a bid's payouts, and refuses one that holds another token. The command line tool, the app and the bot use the module. Somebody who sends the message another way has to check the account.
- The programs on the testnet (section 9) are older and do not refuse these two cases.

**The system auctions** take private bids in the same way. Public are the auction, the bid's amount and minimum, what was bought, and both destination ids. In a debt auction the destination holds protocol tokens, in a surplus auction stablecoin. `Settle`, both starts and `Close` name no bidder. The [module's README](../../modules/liquidation/README.md#private-accounts) says for each action what is public and what the sequencer learns.

**Which code a private transaction runs.** The wallet runs the programs on the user's device and proves that, so it needs their code. The core module reads it from the chain. Code that doesn't have the image ID of its program's header is refused, but the header comes from the same node, and a node that lies can make both fit. So the module also knows the images of the four programs of our testnet deployment, from the official build of section 9, and refuses any other (`modules/liquidation/ffi/src/pins.rs`, tested with a node that serves another program and its header). An operator names the images of another deployment in `LIQUIDATION_PROGRAM_IMAGES`.
- **Without a known image the module falls back to the header, and the network is the only check left:** it verifies a private transaction against the image it has itself, so a proof of other code is refused there. What the wallet showed before the proof could still be wrong, and time is lost.
- That is so for the network's clock. The one the public testnet runs (`f867a36a…`) is not the build in LEZ v0.4.1 (`64c58dde…`), nor the one in its `main` or `dev` branch, so there is nothing to check it against. The clock runs in public, where the network uses its own code, so other code here could only make a trial run wrong.
- A program that its administrator replaces is refused until the list has its new image. That is on purpose.

## 7. Loan accounts are public

**Context.** Nobody but the owner can bring a private account into a transaction, so a position on one cannot be liquidated (tested). RFP-013 asks for one public owner account per position on the private path.

**Choice.** This version relies on public owner accounts. It does not enforce them: the engine sees only an account id and cannot tell that it is private.

**Trade-off.** Until the stablecoin moves positions to accounts it can always reach, for example a PDA derived from the owner, a private position can borrow and never be liquidated.

## 8. Bids: how they settle

- The payment is capped at the debt left. A bid for more collateral than is left pays only the cost of what is left. The bidder gets the change in both cases.
- The minimum collateral is for the whole offer. A bid that is cut short must give the same rate, because an absolute minimum would refuse almost every last bid. The rate is compared exactly: `collateral × pay ≥ minimum × paid`.
  - An earlier version rounded the scaled minimum down, which gave away up to one unit. That is much if a unit is worth much. With 900,000 of debt left and a unit that costs 1,000,000, a bid of 1,000,000 for at least 1 unit paid 900,000 and got nothing. Now it is refused.
  - The price of that: a minimum close to the current rate can be refused for rounding when little is bought. With 0.1 % of room that happens only under about 1,000 units. A minimum of 0 is always accepted.
- The payment that covers the last of the debt is accepted even if it buys nothing. Otherwise a debt worth less than one unit of collateral would lock the owner's collateral for ever.
- Every rounding goes against the bidder and the liquidator.
- There is no minimum bid. A bidder can leave a few units unsold, and the shortfall is recorded only when somebody buys them (section 12).
- The discount stops at its maximum and the auction does not restart. If the market falls further than that, it waits for a bidder.
- The discount is taken from the price at the opening, never from the current market. If the collateral falls, nobody bids; if it then recovers, bidders buy at up to the maximum discount below the old opening price, whatever it is worth by then. That difference is the owner's loss.

**An auction can run out of stablecoin.** The debt includes stability fees, and the stablecoin minted for those fees goes to the protocol's surplus holding. With few other borrowers, all the stablecoin people hold can be less than the debt. Then the auction cannot end, and `Claim` stays blocked for the owner although collateral is left (tested with a single borrower).
- The way out: anybody, the owner included, opens or uses another position, borrows what is missing and bids it, or lends it to a bidder (tested). That needs collateral, room under the debt ceiling and a protocol that is not frozen, and at least the minimum debt has to be borrowed.
- A surplus auction puts that stablecoin back in circulation, but only what is above the threshold, in whole lots, and only while there is no bad debt (section 12).

**The debt ceiling does not count debt in auctions.** A seizure takes the debt off `total_normalized_debt` at once, while its stablecoin circulates until bids burn it. New loans can fill that room, so the stablecoin in circulation can exceed the ceiling by the debt of the open auctions, and by every shortfall for good.

## 9. On a local sequencer

`e2e/suites/liquidation.sh` and `liquidation-private.sh` run the programs through `spel` against a LEZ v0.4.1 sequencer.

| Suite | Program files | Mode | Result |
|---|---|---|---|
| `liquidation` | the official build of `0d62d80` | dev mode, and `RISC0_DEV_MODE=0` | 88 of 88 checks each |
| `liquidation-private` | the official build of `0d62d80` | `RISC0_DEV_MODE=0`, five real proofs on the Mac mini | 43 of 43 checks; the bid's proof took 436 s, the others 283 to 406 s |
| `liquidation-private` | a local build of `2682396`, with the same program sources | dev mode | 43 of 43 checks |

The official build is the reproducible one of `scripts/build-guests.sh`, in Docker. Its ImageIDs:

| Program | ImageID |
|---|---|
| token | `9949397c3574d6324573a325d88109d1381812af4d99a83fbb53bf69104ec3f5` |
| twap_oracle | `3b5f98c9d79d2e98bbc932a523860ed84b5957809759c7acd0f45d4fcc06fc6f` |
| stablecoin | `db21e00ff84a25854a5ae0827199c9d9b78e0e4e1835eeca858ece6babd526d6` |
| liquidation | `da09dbc93408bf54994ea2af9b6be47be3c96f8fd0682af6ff3ad74857973677` |

The same official files ran one public auction on the Logos testnet: see [TESTNET.md](TESTNET.md).

Public transactions carry no proof, so the `liquidation` suite makes none in either mode. The guest tests behind sections 1 to 8 ran in dev mode on local builds.

Fees the sequencer charged in the `RISC0_DEV_MODE=0` run of the official files, at 8 units per gas. They change a little from run to run, with the time that has passed:

| Call | Execution gas | Storage gas | Fee |
|---|---|---|---|
| Liquidate | 555,132 | 1,293 | 4,451,400 |
| Bid | 173,983 | 1,269 | 1,402,016 |
| Last bid | 204,704 | 1,269 | 1,647,784 |
| Claim | 70,192 | 913 | 568,840 |
| Liquidate, reverted | 310,720 | 1,326 | 2,496,368 |

- `spel` refuses a healthy position in simulation, for free. A liquidation signed while the position is unhealthy and sent after the owner repaid reverts on chain: nothing moves, but the keeper pays the fee.
- The suites set the liquidation ratio just under the borrowing ratio and the highest stability fee, so a loan turns unhealthy in about three minutes. These are test values.

## 10. System auctions: one price that moves, not rising bids

Sections 10 to 15 are about the surplus auction, the debt auction and the ledger. Section 14 says what is tested.

**Context.** RFP-014 items 03 and 04 ask for both auctions "as in RAI / GEB". There, bidders outbid each other: in the surplus auction they offer more and more protocol tokens for a fixed lot of stablecoin, and in the debt auction they accept fewer and fewer protocol tokens for a fixed amount of stablecoin. The highest bid waits a while, and the winner comes back to settle.

**Options.** (a) Rising bids, as in RAI and GEB. (b) One price that moves until somebody buys, as in the collateral auction here and in newer liquidation systems.

**Choice: (b).** In the surplus auction the protocol tokens asked for one stablecoin fall. In the debt auction the protocol tokens offered for one stablecoin rise. What is sold, what is paid and what is burned or minted are the same as in RAI and GEB; only the way the price is found differs.

- A bid from a private account takes minutes to prove (436 s in section 9). In (a) anybody with a public account can outbid it in that time. In (b) the price only gets better for the bidder while the proof is made.
- In (a) whoever is outbid gets a refund. A refund to a private account does not arrive by itself, so it needs a second proof. A refund pushed to an account that cannot take it would block every later bid.
- In (b) a bid is one transaction. No money waits, and nobody has to come back.
- Partial bids work as they already do in the collateral auction.

**Trade-off.**
- It differs from the letter of the RFP. A reviewer who wants rising bids has to say so before this is deployed.
- The first buyer who finds the price good gets it. With few bidders watching, the lot goes later and cheaper than competing bids might have made it.
- Rising bids stay possible later as another auction program: the ledger starts an auction and hears how it ended, and does not know how it sells.

**Where the price starts.** Every auction of a kind starts at the same configured price, far on the protocol's side, and moves by a fixed share each step. The plan started at the last sale's average. That lets one small purchase, or one sale nobody watched, move every auction after it. A start that is a thousand times off costs 142 steps at 5 % a step, and no money.

**Where it ends.** The surplus price stops at a floor and the debt price at a cap. Once it has been there for a whole step, anybody can close the auction: surplus that is left goes back to the surplus holding, and debt that is left is bad debt again. Until somebody closes it, it still takes bids at that price.

**Start and limit are set once, and both can be wrong later.** They are fixed at initialization, as RFP-014 item 04 asks, and the program knows no market price of the protocol token.
- **The token leaves the range on the side of the limit:** nobody buys. That is a token too cheap for the debt auction's cap, or too dear for the surplus auction's floor. Bad debt or surplus stays until there is a new deployment.
- **It leaves the range on the side of the start:** the first bidder buys far under the market, again in every auction. Two examples:
  - The surplus price starts at 8 tokens for a stablecoin, and the token has fallen to $0.01, so 100 would be right. A lot of 500,000 stablecoins then costs 4,000,000 tokens, worth $40,000. The protocol loses 92 % of every lot.
  - The debt price starts at 0.25 tokens for a stablecoin, and the token has risen to $40, so 0.025 would be right. A debt lot of 10,000,000 then mints 2,500,000 tokens, worth $100,000,000, for $10,000,000. The token's holders pay the difference.
- **So start very far away.** Only time is lost by it: at 5 % a step, a start that is a million times off costs about 280 steps. What the auctions can lose is then limited only by how far the token can move over the life of the deployment.

## 11. What limits minting

One stablecoin never buys more protocol tokens than the cap, whatever the size of the bid, and tokens are minted only for stablecoin that is burned in the same transaction. So an auction mints at most `debt_lot × cap`, and only if the whole lot was paid. There is no separate limit per auction that a tiny bid could use up.

One debt auction runs at a time and each starts from the beginning. So the cap is reached at most once per schedule, which is also the limit over time: at most `debt_lot × cap` in the time the price takes to rise there.

There is no minimum bid. A tiny bid gets a tiny amount, rounded down, and its sender pays the fee.

The program checks at initialization that the house is the mint authority of the protocol token. It never passes that on, so no key can mint.

## 12. Bad debt and surplus

- The ledger keeps bad debt and the debt on auction apart. `Settle` only touches the first, so it cannot take away what an open auction is raising.
- `Settle` and both starts first have the stablecoin mint the fees that have accrued, then ask the surplus holding for its balance.
- Starting a debt auction settles first, in the same transaction. Fees that accrue in between, or a unit a stranger sends to the surplus holding, cannot block it: they are burned against the debt. A stranger can push the debt below one lot only by paying for it.
- No surplus auction starts while there is bad debt, on auction or not, or while another surplus auction is open.
- **While the stablecoin is frozen**, no surplus is released and so no surplus auction starts. Bad debt can still be cancelled, debt auctions can start, and bids on open auctions go on: they only take stablecoin out of circulation.
- The stablecoin accepts both messages only from its configured liquidation actor, the house. The house passes them on only for its own ledger.
- While the ledger waits for an answer it takes no report and no other request.

**A shortfall can be hidden for a while.** A collateral auction reports it when the last unit is sold, and there is no minimum bid. In `a_few_unsold_units_hide_a_shortfall_until_somebody_buys_them`, one bid buys all the collateral but a few units. 23,561,840 of debt without collateral stays unknown to the ledger, and a surplus auction can start. The next bid buys the rest for 3 stablecoin units and the fee, and the ledger has the whole shortfall.
- **What can be lost:** the surplus above the threshold that is sold in that time, a lot at a time. It is sold for protocol tokens, which are burned, but it is missing when the debt is settled. A debt auction has to raise it, at the price the token has then.
- **What cannot:** the threshold itself is not sold, and no debt disappears.
- **Who ends it:** anybody, for the price of those units and the fee. No program of this repository does it by itself: the bot's owner has to let it bid.
- **A bound that does not help:** treating a rest worth less than one stablecoin unit as sold. The bidder then leaves a rest worth two. Any other size has the same gap, and a large one gives away collateral. Besides, surplus can be sold while a collateral auction that will fall short has no bid yet, and that needs no trick.
- **One that would:** every bid tells the ledger the least shortfall that is certain by then. That brings the ledger into every bid, and then the auctions share state, which section 4 avoids. Refused for this version.

**What the books say.** At every moment between transactions:

- supply ≤ debt owed + debt left in collateral auctions + bad debt + debt left in the open debt auction. "Debt owed" is at the rate of the last accrual, because later fees are not minted yet. Without anyone burning their own tokens the difference is rounding only: every rounding goes against the borrower, so it can only grow.
- supply = what people hold + the surplus holding + unsold stablecoin in the open surplus auction + whatever strangers sent to an auction's holding.

The plan had "circulation = debt owed + debt in auctions + bad debt + surplus". That counts the fees twice: they are already in the debt owed.

## 13. An outside review of the plan

| Finding | Decision |
|---|---|
| One unit could buy a debt auction's whole mint cap, again and again | Accepted. The cap is now on the price, and one auction runs at a time. No separate limit over time and no minimum bid (section 11). |
| `bad_debt` and the debt on auction overlapped, and `Settle` could break an open auction | Accepted: kept apart. |
| `CancelBadDebt` needs accrual, the balance and a reply | The need is accepted, the place is not: the ledger has the fees minted and reads the balance itself. The stablecoin's messages stay as small as they can be. |
| The stablecoin hears the house, not the ledger | Accepted: the ledger's requests go through the house. |
| Put the ledger into the house | Refused. Each liquidation would then decode it, and the house's layout would change for the app that reads it today. |
| `ReleaseSurplus` to the surplus holding itself | Accepted: refused. |
| `ReleaseSurplus` while frozen | Accepted: refused. |
| One unit of surplus blocks a debt auction | Accepted: the start settles first. |
| Starting price moved by past sales; cooldown, clamps and a minimum share sold | The problem is accepted, and solved by a fixed start. Nothing is left for the clamps to guard. |
| Several auctions of a kind at once | Accepted: one of each kind. |
| An optional feed for the protocol token | Refused for this version: one more thing to trust, and the auctions work without it. |
| No surplus auction while the collateral's feed is stale | Refused. The threshold is the cushion for losses nobody has recorded yet. A stale feed would otherwise also stop the sale of fees that bidders need (section 8). |
| A few unsold units hide a collateral auction's shortfall | Known since section 8, and it matters more now, because surplus can be sold meanwhile. Not changed: buying the last units costs their price and a fee, and anybody can do it. |
| A liquidation that leaves nothing to sell never reports its shortfall | Accepted: it reports too. |
| Check the settings in the program | Accepted, with the mint authority. |
| A surplus below threshold and lot can still leave too little in circulation | Accepted as a limit: keep threshold plus lot small against the supply. |
| The balance formula is wrong | Accepted (section 12). |

## 14. What is tested, and what a step costs

The ledger and the debt auction, through the guests in dev mode, in `programs/integration_tests/tests/system_auctions.rs`, and the surplus auction, in `surplus_auction.rs` beside it:

| RFP-014 | Test |
|---|---|
| 03: fees are sold for protocol tokens, and those are burned | `a_lot_of_fees_is_sold_and_the_payment_is_burned`, `surplus_is_sold_only_above_the_threshold_and_without_bad_debt`, `an_auction_nobody_wants_returns_its_lot_at_the_floor` |
| 03, 04: bad debt is paid by surplus first, then by newly minted protocol tokens | `a_shortfall_is_paid_by_the_surplus_and_then_by_a_debt_auction` |
| 04: what minting is limited to | `a_debt_auction_nobody_wants_ends_at_its_cap` |
| 04, 05: thresholds, lots and prices are set once, at initialization, and checked there | `the_house_must_be_the_mint_authority`, `without_a_protocol_token_fees_still_pay_bad_debt`, and the unit tests of `initialize.rs` |
| 07: bids from private accounts | `a_private_bid_for_debt_settles_whenever_it_lands`: 0, 12 and 60 seconds after the proof, and one that ends the auction. For surplus: `a_private_bid_settles_whenever_it_lands` |
| 10: the system stays in balance | `random_histories_keep_the_books`: after every transaction of a random history, refused ones included, both formulas of section 12 hold, with auctions of all three kinds in one history. The test of the same name in `surplus_auction.rs` also checks the price of every bid and the protocol tokens burned |

The other tests cover gifts from strangers, accrued fees, a freeze, forged messages, and who may touch the surplus.

Compute units, metered on the same guests (`every_step_fits_the_compute_limit` in both files). A transaction may use 2,000,000:

| Step | Cycles |
|---|---|
| Settle | 317,936 |
| StartDebtAuction, which settles first | 420,285 |
| Debt bid, partial | 198,481 |
| Debt bid, the last one, with change | 255,867 |
| Close a debt auction | 97,425 |
| Collateral bid, the last one, with a shortfall | 238,445 |
| StartSurplusAuction | 464,310 |
| Surplus bid, partial | 199,496 |
| Surplus bid, the last one, with change | 257,987 |
| Close a surplus auction | 134,458 |

The four rows of the surplus auction were measured before the checks of section 15. Those checks changed the other rows by 1,017 cycles at most.

On a local sequencer, `modules/liquidation/tests/e2e/liquidation-module-system.sh` runs one round with public accounts: a collateral auction that ends short, a debt auction that two bidders cover, settling, and a surplus auction that is closed before all of it is sold.

`liquidation-module-system-private.sh`, beside it, has a private account bid in both auctions on a local sequencer, with proofs in dev mode. `liquidation-module-bot-system.sh` has the bot do its part with public accounts.

Not tested: real proofs of either auction, and a protocol token whose supply is near the limit of its 128 bits. There, minting would fail, and the auction would end only at its cap.

## 15. An outside review of the code

| Finding | Decision |
|---|---|
| A private bid can send what it buys to an account that can never receive it | Accepted: the two cases the program can see are refused (section 6). |
| Start and limit of the prices are fixed while the token's price moves | Known. Section 10 now also has the losses on the side of the start. |
| A few unsold units hide a shortfall, and surplus is sold meanwhile | Known. Section 12 has the numbers, a test, and why there is no cheap bound. |
| If the protocol token does not answer at initialization, the ledger waits for ever and nobody has checked the mint authority | Cannot happen with this repository's token program, which answers or fails. Accepted for initialization all the same: the ledger's last step there fails if there was no answer. Refused for `Settle` and both starts: it would cost one more message each time, and a token program that stops answering breaks the stablecoin as well. |
| A report that arrives while the ledger waits for an answer could be overwritten | Cannot happen with this repository's stablecoin and token programs, which send nothing of the kind before they answer. Accepted all the same: reports are refused meanwhile. |
| The minimum of a bid that is cut short is rounded down | Accepted: compared exactly (section 8). |
| A price that hardly moves never reaches its limit, and its auction can never be closed | Accepted: both prices must reach their limit within a year, or initialization fails. A year is only a guard against mistakes; a useful schedule takes hours or days. |
| The surplus price is rounded down, which favours the bidder | Refused. Prices have 27 decimals, so a step loses less than one part in 10^25 at a price of 1. It matters only for a price of a few units of 10^-27, which sells for nothing anyway. |

It also listed where this differs from RFP-014:

| Point | Answer |
|---|---|
| A loan on a private account cannot be liquidated | So it is, and the engine cannot see it (section 7). |
| One moving price instead of rising bids | By choice (section 10). |
| One collateral for each deployment | By choice. The stablecoin has one collateral too. Another collateral gets its own deployment, so a feed that fails stops only its own (item 06). |
| The feed's confidence interval is ignored | Item 06 asks for time-weighted or confidence-adjusted prices. This is the first (section 1). |
| The program depends on `stablecoin_core` | True. A host has to use the messages of that crate, and its way to derive the surplus holding and a position's vault. Another host needs these, or a changed program. |
| No proof of the system auctions with `RISC0_DEV_MODE=0` | Still open (section 14). |
| The privacy text did not cover the system auctions | Added (section 6). |
