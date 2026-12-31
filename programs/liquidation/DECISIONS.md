# Decisions: liquidation, first version (RFP-014)

One collateral auction, from the liquidation to the owner's claim. This is a first version. It is not audited and not for real funds. Surplus and debt auctions and a bot are not built ([plan](../../docs/liquidation/next-auctions-and-bot.md)). The [core module](../../modules/liquidation), its [command line tool](../../modules/liquidation/cli) and the [app](../../apps/liquidation) are. "Tested" means through the real guests in dev mode, in `programs/integration_tests/tests/stablecoin_auction.rs` and `stablecoin_liquidation.rs`; anything else says so. To run them all, with the checks of the compute limit:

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
- The minimum collateral is for the whole offer. A bid that is cut short must give the same rate, because an absolute minimum would refuse almost every last bid.
- The payment that covers the last of the debt is accepted even if it buys nothing. Otherwise a debt worth less than one unit of collateral would lock the owner's collateral for ever.
- Every rounding goes against the bidder and the liquidator.
- There is no minimum bid. A bidder can leave a few units unsold, and the shortfall is recorded only when somebody buys them.
- The discount stops at its maximum and the auction does not restart. If the market falls further than that, it waits for a bidder.
- The discount is taken from the price at the opening, never from the current market. If the collateral falls, nobody bids; if it then recovers, bidders buy at up to the maximum discount below the old opening price, whatever it is worth by then. That difference is the owner's loss.

**An auction can run out of stablecoin.** The debt includes stability fees, and the stablecoin minted for those fees goes to the protocol's surplus holding, which nobody can spend. With few other borrowers, all the stablecoin people hold can be less than the debt. Then the auction cannot end, and `Claim` stays blocked for the owner although collateral is left (tested with a single borrower).
- The way out: anybody, the owner included, opens or uses another position, borrows what is missing and bids it, or lends it to a bidder (tested). That needs collateral, room under the debt ceiling and a protocol that is not frozen, and at least the minimum debt has to be borrowed.
- A surplus auction, which RFP-014 asks for and this version leaves out, would put that stablecoin back in circulation.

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
