# Liquidation app: screens

A plan for the first version of the app, on `modules/liquidation`. One stablecoin, one collateral. Not in it: debt and surplus auctions and a bot ([plan](next-auctions-and-bot.md)).

**Frame.** Two tabs, *Loans* and *Auctions*. The header has the wallet account that pays fees, the chain's block and time, and the feed's price with its age. Under it, one line for whatever limits the page: the scan's progress, a stale or missing price ("No loan can be liquidated until the feed is updated"), a frozen protocol, or an endpoint that doesn't answer. Data stays on screen with its age when a read fails.

**1. Loans** (`sync`, `overview`). A list, riskiest first: owner, debt, collateral, ratio, and a bar with the distance to the liquidation line. Loans that can be liquidated now are on top with a *Liquidate* button. Above the list: total debt, and how much of it is listed. If some is not, it says "X of debt belongs to positions this app can't list" with a short explanation. An account field filters the list. While the scan runs, the list fills in under "Reading blocks: 33,480 of 33,725", never as "no loans".

**2. Liquidate** (`previewLiquidate`, `liquidate`). A panel on the loan. What is seized; the reward and the collateral account it goes to, which the user picks; what goes to auction; the debt to cover; the opening price; the network fee, about how much and at most. The fee is asked for again as blocks come, and no more than the maximum shown is signed for. If it would be refused, the button is off and the reason is in its place, in words. It says that someone else may be first, and that only the fee is lost then. After it lands, it opens the new auction.

**3. Auctions** (`overview`). Open ones first: collateral left, debt left, discount now, price now. Then the ones with something to claim, then the finished ones.

**4. Auction**. Two bars, collateral left and debt left. The discount and the price the next block gives: a block prices bids at the time of the one before it, so they move only with blocks. Below them, about how much the discount would be in the block after that, and the time to the maximum, or "at the maximum". What the rest costs now. The history of the auction is not shown: the chain keeps totals, not bids.

**5. Bid** (`previewBid`, `placeBid`), on the auction's page. Stablecoins in, with *All of the rest*. Which account pays, which gets the collateral. Then: you pay, you get, change back, and the fee as above. *At least* is filled in with the module's suggestion and can be edited. One line, "If someone bids first", with an amount to try: the same bid with less collateral and more change, or refused. The preview follows each block.

**6. Claim** (`previewClaim`, `claimCollateral`). When the wallet holds the owner of an ended auction, its row and its page have *Claim X collateral*, with the account it goes to. For anyone else the page says who can claim it.

**7. Private account** (`privateHoldings`, `prepareHolding`, `moveTokens`), a card on the auction's page. Closed until it is asked for. Step 1 creates the account, step 2 makes it able to hold the token, then tokens and fee money go in or out. Each step says what is public. In the bid panel private accounts are at the end of *Pay from*; choosing one adds *Send the change to* and two paragraphs, what everyone can see and how long it takes. In the claim panel they are at the end of the list of accounts, and choosing one says that the owner and that account are named.

**Sending**, the same for all: confirm with the final numbers, then *waiting for a block*, then *done*, with how the balances changed since the click, or *refused, and why*, and *unknown* when no answer came. While the wallet proves, it says for how long so far, that nothing is sent yet and that the app has to stay open. An unknown one is looked up on the chain before the app offers to send it again. Slow blocks are normal and are shown as waiting, not as an error. This uses the stablecoin app's code for it.

**Sizes.** Usable at 390 px: lists become cards, panels take the whole width. The buttons are 44 px high, and no state is shown by colour alone.
