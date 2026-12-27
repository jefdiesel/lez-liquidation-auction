# Decisions: liquidation demo (RFP-014)

One collateral auction, from the liquidation to the owner's claim. Surplus and debt auctions, an app and a bot are not in the demo. "Tested" means through the real guests in dev mode, in `programs/integration_tests/tests/stablecoin_auction.rs` and `stablecoin_liquidation.rs`; anything else says so.

## 1. Trigger price

**Context.** The stablecoin judges a position by its redemption price and reads no market price. RFP-014 item 06 asks for time-weighted prices and a pause per collateral when a feed is stale.

**Options.** (a) The host's check alone. (b) A market price decides. (c) The host decides, and a fresh time-weighted price is a condition.

**Choice: (c).** The host applies its own rule, the one the owner borrowed under. The auction then reads a feed through RFP-019's `ReadPrice` and refuses one that is stale, zero, dated in the future or for another pair. Either order of the pair is accepted. The price sets where the auction starts.

The feed is read after the seizure, because the host's reply brings the time its age is measured against. A refused price reverts the seizure too (tested).

**Trade-off.**
- While the feed is down, unhealthy positions wait and may get worse.
- A market price that moves away from the redemption price triggers nothing, so a position can be healthy here and worth less than its debt on the market.
- The program checks that the feed answers the standard. Whether it is time-weighted depends on which feed is configured, and a feed's confidence interval is ignored.

## 2. Whole seizure

**Context.** The position's state would allow taking a part of it.

**Choice.** The whole position is seized and partial bids are allowed. The owner claims what the debt did not need.

**Trade-off.** An owner slightly under the ratio pays the reward and the discount on a larger sale than necessary. Partial seizure would need the debt floor and a target ratio checked on what is left.

The claim is a message the owner signs, naming a holding. Collateral sent to the position's vault would be stranded (docs 16, item 3), so the vault is refused as a destination.

## 3. Set-once configuration

**Context.** Whoever sets the liquidation actor decides who can take collateral. A changeable setter would let an admin take positions.

**Choice.** `ConfigureLiquidation` sets the actor and the liquidation ratio together, once. The ratio is above 1.0 and strictly below the borrowing ratio, and the borrowing ratio must stay above it on every later change. The house's terms are set once too.

**What it gives up.** Nothing can be repaired in place. If the liquidation program has a bug, or its feed stops for good, this stablecoin can never liquidate again. A production version needs a way out, for example a change that takes effect after a delay long enough for owners to leave.

**What the admin can still do.**
- Choose any program and ratio the first time, also when positions are already open. See the next paragraph.
- Raise the stability fee to the program's maximum, about 100 % a year, which pushes every position towards the ratio.
- Replace the stablecoin's own market oracle, which steers the redemption price by up to about 0.6 % in seven days, or +37 % / -27 % over a year.
- Move the borrowing ratio down to just above the liquidation ratio, which removes the margin for new loans. Raising it liquidates nobody (tested).
- Hand the role to another account.

The freeze authority can stop liquidations by freezing. Bids and claims go on, because they do not reach the stablecoin's engine (tested).

**Configure before the first loan.** The admin should configure liquidation before anybody opens a loan, and nobody should borrow before that. Until then a bad loan cannot be liquidated, and a borrower does not know which program and ratio will apply.

**Could the stablecoin enforce it? Yes, cheaply. It is not built.** `GenerateDebt` already loads the engine's state, and the configuration is at the start of it. One more check there could refuse new debt until it is set. It needs no new message, actor or stored field. I expect a negligible cost, but did not measure it.
- It would make a liquidation program a condition for lending. The existing stablecoin tests borrow without one and would need a configuration first.
- It fixes the order, not the choice: the admin can still configure a bad program, and borrowers still have to check it.
- The reverse rule, refusing the configuration once there is debt, is worse. One small loan could block liquidation for ever.

## 4. Burn path

**Context.** An account holds one token per token program. The auction's account holds the collateral, so it cannot hold stablecoin.

**Options.** (a) Burn from the bidder's holding under its signature. (b) A second PDA per auction. (c) One PDA for the whole house.

**Choice: (b).** The bidder pays into the auction's own proceeds holding, and the auction burns from it in the same transaction. The first version of the demo used (c).
- RFP-014 item 05 asks for isolated state in each auction. With (c) this holding was the only thing auctions shared. Now they share nothing (tested with two auctions at once).
- (a) would burn whatever token the bidder's holding has. The transfer into the proceeds holding is refused for any other token (tested).
- (a) would also hand the bidder's authority to the auction, and could not work for a private holding.

The address has its own domain and is derived from the auction's id, which is itself derived from the position and the nonce. A bidder's account can therefore find it from the auction it names.

**Measured cost.** The holding is created with the auction. A liquidation at a TWAP price went from 520,541 to 567,068 cycles, 46,527 more. A bid costs about 1,000 more. A liquidation declares one more actor. Private bids work as before.

**Trade-off.**
- Every auction leaves one more account behind.
- Stablecoin a stranger sends to a proceeds holding stays there, or can pay for a bid on that auction sent through a fake token program. It is burned against that auction's debt.
- `Initialize` no longer touches the stablecoin, so a wrong stablecoin id shows only at the first liquidation, which then fails.

## 5. Reward

**Choice.** A fixed share of the seized collateral, rounded down, paid to the liquidator's holding when the auction opens. After that the reward is a constant in the record, so `seized = reward + sold + claimed + remaining` has one moving part less.

**Trade-off.** The liquidator is paid in full even when the auction ends in a shortfall, which makes the shortfall larger by the reward. An owner can also liquidate their own position and keep the reward.

**For whoever picks the numbers.** At the redemption price, an auction covers the debt when `liquidation ratio × (1 − reward) × (1 − maximum discount) ≥ 1`. The program does not check it. The demo's 1.49, 5 % and 10 % give 1.27. A market price away from the redemption price changes the result, as the shortfall test shows.

## 6. Private bids

**Context.** A private transaction predicts every reply a public actor sends to a private one. A reply that depends on the clock differs at settlement, and LEZ refuses it (`CrossMessageMismatch`, `tests/private_borrow.rs`).

**Choice.** A bid starts at the bidder's own account, which pays and then tells the auction. Nothing answers it. Public and private bidders send the same message.

**Result.** Private bids proven once and settled 0, 12 and 60 seconds later all pass, each at the discount of the moment it settles, also under a blinded sender. The collateral goes to a private holding through the mailbox, which its owner then receives (tested).

With real proofs (`RISC0_DEV_MODE=0`, r0vm 3.1.0, Mac mini M4 with 16 GB, on a `V03State`):

| Test | Proofs | Time per proof |
|---|---|---|
| `a_private_bid_can_be_the_last_one` | 4, the bid last | 282, 230, 256 and 324 s |
| `a_private_account_triggers_a_liquidation` | 1 | 288 s |

Each proof peaked at about 9.4 GB of memory.

**Trade-off.**
- The bid's amount, its minimum, the collateral bought and both destination ids are public.
- The bidder does not know the exact fill in advance. The minimum protects them.
- A private bid takes over 5 minutes to prove on that machine. A public bid can land first and take the rest of the lot; the private one may then fail.
- Bid fees paid privately were not tested.

## 7. Loan accounts are public

**Context.** Nobody but the owner can bring a private account into a transaction, so a position on one cannot be liquidated (tested). RFP-013 asks for one public owner account per position on the private path.

**Choice.** The demo relies on public owner accounts. It does not enforce them: the engine sees only an account id and cannot tell that it is private.

**Trade-off.** Until the stablecoin moves positions to accounts it can always reach, for example a PDA derived from the owner, a private position can borrow and never be liquidated.

## 8. Bids: how they settle

- The payment is capped at the debt left. A bid for more collateral than is left pays only the cost of what is left. The bidder gets the change in both cases.
- The minimum collateral is for the whole offer. A bid that is cut short must give the same rate, because an absolute minimum would refuse almost every last bid.
- The payment that covers the last of the debt is accepted even if it buys nothing. Otherwise a debt worth less than one unit of collateral would lock the owner's collateral for ever.
- Every rounding goes against the bidder and the liquidator.
- There is no minimum bid. A bidder can leave a few units unsold, and the shortfall is recorded only when somebody buys them.
- The discount stops at its maximum and the auction does not restart. If the market falls further than that, it waits for a bidder.

## 9. On a local sequencer

`e2e/suites/liquidation.sh` and `liquidation-private.sh` run the programs through `spel` against a LEZ v0.4.1 sequencer.

| Suite | Mode | Result |
|---|---|---|
| `liquidation` | dev mode, and `RISC0_DEV_MODE=0` | 70 of 70 checks each |
| `liquidation-private` | dev mode only | 43 of 43 checks |

Fees the sequencer charged in the `RISC0_DEV_MODE=0` run, at 8 units per gas:

| Call | Execution gas | Storage gas | Fee |
|---|---|---|---|
| Liquidate | 541,852 | 1,293 | 4,345,160 |
| Bid | 167,780 | 1,269 | 1,352,392 |
| Last bid | 197,749 | 1,269 | 1,592,144 |
| Claim | 68,875 | 913 | 558,304 |
| Liquidate, reverted | 304,680 | 1,326 | 2,448,048 |

- `spel` refuses a healthy position in simulation, for free. A liquidation signed while the position is unhealthy and sent after the owner repaid reverts on chain: nothing moves, but the keeper pays the fee.
- The suites set the liquidation ratio just under the borrowing ratio and the highest stability fee, so a loan turns unhealthy in about three minutes. These are test values.
