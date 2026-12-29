// The journeys of journeys.mjs where something goes wrong: outages, slow blocks, restarts, a
// short payer, a frozen protocol and an old price.

export default ({ act, blocks, run, together, sleep, equal, ensure, nonce, nextBlock, group, PART, REVEAL }) => {
  const signal = (what) => act("signal", what);
  // The auction that stays open for these, and a small bid into it.
  async function smallBid(app, pay = PART / 10n) {
    await app.auctionPage(app.who.big);
    await app.shown("liqBidPanel", 60000);
    return { ...(await app.prepareBid(pay)), pay };
  }
  async function landed(app, before, bid) {
    const change = await app.count(before, 1);
    equal(change.stablecoins, -bid.pay, "paid");
    ensure(change.collateral >= bid.least, `got ${change.collateral}, less than ${bid.least}`);
    return change;
  }
  // The wallet names its accounts in hex, the chain in base58.
  function hex(id) {
    let value = 0n;
    for (const letter of id) value = value * 58n + BigInt("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".indexOf(letter));
    return value.toString(16).padStart(64, "0");
  }
  async function choosePayer(app, id) {
    await app.evaluate(await app.shown("liquidationApp"), `(function () { runtime.watch(backend.setFeePayer("${hex(id)}"), function () {}, function () {}); return true; }).call(this)`);
    await app.until("the fee payer", async () => (await app.state("backend.feePayerId")).toLowerCase() === hex(id), 30000);
  }
  const refusalOf = async (app) => app.get("liqBidRefusal", "message");

  return {
    // Needs a chain with some thousand blocks to read, which can be somebody else's: it sends
    // nothing and opens no wallet. Ends Basecamp half-way and goes on from there.
    async firstScan(app) {
      await app.open();
      const scan = () => app.state("backend.scan");
      const half = await app.until("a part to be read", async () => {
        const now = await scan();
        return now.upToDate === false && Number(now.scannedTo) - Number(now.startBlock) > 500 && now;
      }, 120000, 100);
      await app.shown("liqScanNotice");
      await app.onScreen("liqScanNotice");
      if ((await app.find("liqNoLoans")) !== null) equal(await app.get("liqNoLoans", "proven"), false, "no loans at all");
      equal(await app.find("liqAllListed"), null, "all listed");
      await app.look("04-first-scan");
      app.socket?.destroy();
      await run(process.env.JOURNEY_APP, app.name, "restart");
      await app.open();
      const next = await app.until("the scan to go on", async () => {
        const now = await scan();
        return Number(now.scannedTo) > 0 && now;
      }, 120000, 50);
      app.say(`read to ${half.scannedTo} of ${half.lastBlock} from ${half.startBlock}, after the restart ${next.scannedTo}`);
      ensure(Number(next.scannedTo) >= Number(half.scannedTo), "it started over");
      await app.until("all of it", async () => (await scan()).upToDate === true, 1800000, 2000);
      await app.gone("liqScanNotice");
      await app.look("05-scanned");
      const { loans, auctions } = await app.state("({ loans: root.loans.length, auctions: root.auctions.length })");
      app.say(`${loans} loans, ${auctions} auctions`);
    },

    // An auction of the `big` loan for the journeys below.
    async lot(app) {
      await blocks(app, 15);
      await app.liquidatable(app.who.big);
      await act("liquidate", `${app.name}-big`);
      await app.auctionPage(app.who.big);
      await app.shown("liqBidPanel", 60000);
      await app.look("50-auction");
    },

    // The chosen fee payer runs out while the bid is on the screen: nothing is sent, also not
    // from another account.
    async shortPayer(app) {
      await blocks(app, 15);
      await choosePayer(app, app.who["pay-short"]);
      const bid = await smallBid(app);
      const before = await app.holdings();
      await act("drain", app.name);
      const short = await nonce(app.who["pay-short"]);
      if (await app.get("liqBidButton", "enabled")) await app.click("liqBidButton", 2000).catch(() => {});
      await app.until("the refusal", async () => (await app.find("liqFlowError")) !== null || (await app.find("liqBidRefusal")) !== null, 120000);
      const name = (await app.find("liqFlowError")) !== null ? "liqFlowError" : "liqBidRefusal";
      const says = await app.get(name, "message");
      app.say(says);
      ensure(/pays the network fee doesn't hold enough|Something changed/.test(says), says);
      await app.onScreen(name);
      await app.look("51-short-payer");
      await app.dismiss();
      await app.type("liqPay", group(bid.pay));
      await app.until("the reason", async () => /pays the network fee doesn't hold enough/.test(await refusalOf(app)), 120000);
      await app.holds("liqBidButton", "!enabled");
      await app.shot("52-short-payer-named");
      await app.count(before, 0);
      equal(await nonce(app.who["pay-short"]), short, "transactions of the short account");
      await choosePayer(app, app.who.pay);
      await app.type("liqPay", "");
    },

    // Somebody names thousands of accounts next to the stablecoin's program. The app reads through
    // a node as far away as a public one, so it can't read them all between two blocks. Needs
    // FAR_PORT for local-chain.sh, as `behind` does.
    async flood(app) {
      await blocks(app, 15);
      await app.caughtUp();
      const seen = () => app.state(`({ loans: root.loans.length, auctions: root.auctions.length, error: backend.overviewError,
        block: Number(root.overview.block), coverage: root.overview.coverage, unchecked: Number(root.overview.unchecked || 0), readAt: Number(backend.readAt) })`);
      const before = await seen();
      ensure(before.loans > 0, "no loans");
      await together(async () => {
        await act("far", "0", "400");
        await act("flood", process.env.FLOOD ?? "5000");
      });
      let most = 0;
      let oldest = 0;
      const started = Date.now();
      // Six blocks and more, and until all of them have been looked at.
      for (let last = before; Date.now() - started < 600000; last = await seen()) {
        equal(last.error, "", "an error");
        equal(last.loans, before.loans, "loans");
        equal(last.auctions, before.auctions, "auctions");
        oldest = Math.max(oldest, Date.now() - last.readAt);
        if (last.unchecked > most) {
          if (most === 0) {
            await app.shown("liqUnchecked");
            await app.look("90-flood");
          }
          most = last.unchecked;
        }
        if (last.block >= before.block + 6 && last.unchecked === 0 && last.coverage === "complete") break;
        await sleep(500);
      }
      const after = await seen();
      app.say(`${most} accounts waited at the most, the list was never older than ${Math.round(oldest / 1000)} s, after ${Math.round((Date.now() - started) / 1000)} s: ${JSON.stringify(after)}`);
      equal(after.coverage, "complete", "coverage");
      ensure(oldest < 60000, `the list was ${oldest} ms old`);
      ensure(most > 1000, "no flood");
      await app.look("91-after-the-flood");
      // Ten blocks later they have been read once more, and nothing is in doubt because of them.
      const left = () => app.state("Number(root.overview.doubtful)");
      const doubted = await left();
      let doubtful = doubted;
      for (const from = Date.now(); doubtful > 0 && Date.now() - from < 600000; doubtful = await left()) await sleep(1000);
      app.say(`${doubted} accounts in doubt after the flood, ${doubtful} after ${Math.round((Date.now() - started) / 1000)} s`);
      equal(doubtful, 0, "accounts in doubt");
      await together(() => act("far", "0", "0"));
    },

    // The node that answers falls 40 blocks behind and catches up again.
    async behind(app) {
      await blocks(app, 4);
      await app.caughtUp();
      await app.until("45 blocks", async () => Number(await app.state("root.overview.block")) > 45, 600000);
      await together(() => act("far", "0", "0"));
      const scan = () => app.state("backend.scan");
      const before = { block: Number(await app.state("root.overview.block")), loans: await app.state("root.loans.length") };
      await together(() => act("far", "40", "0"));
      await app.shown("liqNodeBehind", 60000);
      const during = await scan();
      ensure(Number(during.scannedTo) >= before.block, `it forgot what it read: ${during.scannedTo}, before ${before.block}`);
      ensure(Number(during.lastBlock) < Number(during.scannedTo), "the node isn't behind");
      ensure(Number(await app.state("root.overview.block")) >= before.block, "older numbers took the place of newer ones");
      equal(await app.state("root.loans.length"), before.loans, "loans");
      await app.look("92-node-behind");
      await app.until("the numbers to be called old", async () => (await app.state("backend.overviewError")) === "node_behind", 90000);
      await app.shown("liqReadError");
      await app.look("93-node-behind-for-long");
      await together(() => act("far", "0", "0"));
      await app.caughtUp();
      const after = await scan();
      app.say(`read to ${before.block}, while the node said ${during.lastBlock} still at ${during.scannedTo}, then on to ${after.scannedTo}`);
      equal(await app.state("root.loans.length"), before.loans, "loans");
      equal(await app.find("liqNodeBehind"), null, "still behind");
      await blocks(app, 15);
    },

    // The network goes away under a bid that is ready, and comes back under a press.
    async outage(app) {
      await blocks(app, 15);
      const bid = await smallBid(app);
      const before = await app.holdings();
      await together(() => signal("STOP"));
      // At once, before the app has noticed.
      await app.click("liqBidButton");
      await app.until("an answer to the press", async () => (await app.find("liqBidRefusal")) !== null || (await app.find("liqFlow")) !== null, 200000);
      const refused = (await app.find("liqBidRefusal")) !== null;
      if (refused) {
        ensure(/Nothing was sent/.test(await refusalOf(app)), await refusalOf(app));
        await app.onScreen("liqBidRefusal");
      }
      app.say(`pressed in the outage: ${refused ? await refusalOf(app) : JSON.stringify((await app.flow()).state)}`);
      await app.shot("60-pressed-in-an-outage");
      await app.shown("liqReadError", 200000);
      await app.look("61-outage");
      await app.auctionsList();
      await app.loansList();
      await app.look("62-outage-loans");
      ensure((await app.state("backend.stablecoinHoldings")).length > 0, "the holdings are gone");
      await app.auctionPage(app.who.big);
      if (refused) await app.type("liqPay", group(bid.pay));
      await together(() => signal("CONT"));
      // In the moment the button lets one press, before the rest has been read again.
      const button = await app.reveal("liqBidButton");
      await app.until("the button", () => app.evaluate(button, "enabled"), 180000, 30);
      // The numbers that came back made the page longer.
      await app.evaluate(button, REVEAL);
      await app.send("click", { objectId: button });
      await app.until("an answer to the press", async () => (await app.find("liqFlow")) !== null || (await app.find("liqBidRefusal")) !== null, 60000, 50);
      await app.shot("63-pressed-after-it");
      app.say(`right after it: ${(await app.find("liqFlow")) !== null ? "sent" : await refusalOf(app)}`);
      await app.caughtUp();
      const flow = await app.flow();
      if (flow.state) equal((await app.settled(300000)).state, "done", "the bid");
      await app.dismiss();
      const sent = (await app.holdings()).sent - before.sent;
      ensure(sent <= 1, `${sent} sent`);
      if (sent === 0) {
        const again = await smallBid(app);
        await app.click("liqBidButton");
        equal((await app.settled()).state, "done", "the bid");
        await landed(app, before, again);
      }
      app.say(`transactions: ${(await app.holdings()).sent - before.sent}`);
      await app.dismiss();
    },

    // Nobody listens at the network's address, unlike in `outage`, where no answer comes.
    async outageRefused(app) {
      const before = await app.holdings();
      const listed = await app.state("({ loans: root.loans.length, auctions: root.auctions.length })");
      const back = together(() => act("block-seconds", 15));
      await app.shown("liqReadError", 120000);
      await app.loansList();
      await app.auctionsList();
      equal(JSON.stringify(await app.state("({ loans: root.loans.length, auctions: root.auctions.length })")), JSON.stringify(listed), "the lists");
      ensure((await app.state("backend.stablecoinHoldings")).length > 0, "the holdings are gone");
      await app.look("59-connection-refused");
      await back;
      await app.caughtUp();
      await app.gone("liqReadError", 60000);
      await app.count(before, 0);
    },

    // The network goes away once the bid is sent.
    async outageAfterSending(app) {
      await blocks(app, 40);
      const bid = await smallBid(app);
      const before = await app.holdings();
      await together(nextBlock);
      await app.click("liqBidButton");
      await app.sent();
      await together(() => signal("STOP"));
      const flow = await app.until("the app to stop being sure", async () => {
        const now = await app.flow();
        return now.state === "unknown" && now;
      }, 420000, 1000);
      equal(flow.error, "inclusion_timeout", "why");
      await app.top();
      await app.onScreen("liqFlowError");
      await app.look("64-sent-then-outage");
      // Nothing more can be sent meanwhile.
      equal(await app.get("liqBidButton", "enabled"), false, "the button");
      await together(() => signal("CONT"));
      equal((await app.settled(300000)).state, "done", "the bid");
      await landed(app, before, bid);
      await app.dismiss();
    },

    // Basecamp ends while the bid waits for a block, and starts again.
    async restart(app) {
      await blocks(app, 150);
      const bid = await smallBid(app);
      const before = await app.holdings();
      await together(nextBlock);
      await app.click("liqBidButton");
      await app.sent();
      const { transactionId } = (await app.flow()).steps[0];
      app.socket?.destroy();
      await run(process.env.JOURNEY_APP, app.name, "restart");
      await app.open();
      await app.unlock();
      const flow = await app.until("the app to remember it", async () => {
        const now = await app.flow();
        return now.state && now;
      }, 120000);
      app.say(`after the restart: ${flow.state} ${flow.error || ""}`);
      equal(flow.steps[0].transactionId, transactionId, "the transaction");
      await app.onScreen("liqFlow");
      await app.look("65-after-a-restart");
      equal((await app.settled(400000)).state, "done", "the bid");
      await app.caughtUp();
      await landed(app, before, bid);
      await app.look("66-settled-after-a-restart");
      await app.dismiss();
    },

    // A block that takes seven minutes, with somebody else's bid before it: still a wait, and
    // the least the user saw holds.
    async slowBlock(app) {
      await blocks(app, 420);
      const bid = await smallBid(app);
      const before = await app.holdings();
      const other = act("bid", app.name, `${app.name}-big`, PART / 10n);
      await sleep(9000);
      await app.click("liqBidButton");
      await app.sent();
      await app.shown("liqFlowSlow", 300000);
      equal((await app.flow()).state, "running", "the bid");
      await app.look("67-slow-block");
      equal(await app.get("liqBidButton", "enabled"), false, "the button");
      equal((await app.settled(600000)).state, "done", "the bid");
      const change = await landed(app, before, bid);
      await other;
      app.say(`at least ${bid.least}, got ${change.collateral}`);
      await app.dismiss();
    },

    // A block after the fifteen minutes the app waits before it says that it doesn't know.
    async afterTheLimit(app) {
      await blocks(app, 1100);
      const bid = await smallBid(app);
      const before = await app.holdings();
      await app.click("liqBidButton");
      await app.sent();
      const flow = await app.until("the limit", async () => {
        const now = await app.flow();
        return now.state !== "running" && now;
      }, 1000000, 2000);
      equal(flow.state, "unknown", "after the limit");
      // The bid has waited longer than ten minutes, so the last block is older than that.
      ensure(/No new block for 1\d minutes/.test(await app.get("liqNoBlocks", "title")), await app.get("liqNoBlocks", "title"));
      await app.look("68-after-the-limit");
      equal((await app.settled(900000)).state, "done", "the bid");
      await landed(app, before, bid);
      await app.dismiss();
    },

    // Stops waiting, is told about it before the next bid, and that one comes on top.
    async stopWaiting(app) {
      await blocks(app, 420);
      const bid = await smallBid(app);
      const before = await app.holdings();
      await app.click("liqBidButton");
      await app.sent();
      await app.click("liqFlowStop", 300000);
      await app.gone("liqFlow");
      await app.shown("liqEarlierNotice");
      await app.look("69-stopped-waiting");
      await app.until("it to land", async () => (await app.holdings()).sent > before.sent, 600000, 3000);
      await app.gone("liqEarlierNotice", 120000);
      await landed(app, before, bid);
    },

    // Nobody can liquidate while the stablecoin is frozen. Bids go on.
    async frozen(app) {
      await blocks(app, 15);
      const loan = app.who.spare;
      await app.loanPage(loan);
      await app.holds("liqLiquidateButton", "enabled", 120000);
      await together(() => act("freeze"));
      const before = await app.holdings();
      if ((await app.get("liqLiquidateButton", "enabled")) === true) {
        await app.click("liqLiquidateButton", 2000).catch(() => {});
        await app.shown("liqLiquidateRefusal", 60000);
        await app.onScreen("liqLiquidateRefusal");
        await app.shot("70-pressed-while-frozen");
        app.say(`pressed: ${await app.get("liqLiquidateRefusal", "message")}`);
      }
      await app.shown("liqBlocker", 60000);
      await app.top();
      await app.onScreen("liqBlocker");
      await app.look("70-frozen");
      await app.until("the button to go off", async () => (await app.get("liqLiquidateButton", "enabled")) === false, 60000);
      await app.count(before, 0);
      await app.click("liqLoanBack");
      equal(await app.get("liqCount", "value"), "0", "can be liquidated now");
      await app.look("71-frozen-loans");
      const bid = await smallBid(app);
      await app.click("liqBidButton");
      equal((await app.settled()).state, "done", "a bid while it is frozen");
      await landed(app, before, bid);
      await app.dismiss();
      await together(() => act("unfreeze"));
      await app.gone("liqBlocker", 60000);
    },

    // The collateral's price gets too old while no block comes. The next block still goes by the
    // last one's time and takes a liquidation, as the app says; the one after it wouldn't.
    async pausedPrice(app) {
      const loan = app.who.late;
      await blocks(app, 15);
      await app.liquidatable(loan);
      await together(() => act("price"));
      const age = () => app.state("Number(root.overview.chainTime) - Number(root.overview.deployment.price.timestamp)");
      await app.until("a new price", async () => (await age()) < 120000, 60000);
      await app.until("the price to be eight minutes old", async () => (await age()) > 480000, 900000, 2000);
      await blocks(app, 1100);
      await app.loanPage(loan);
      await app.shown("liqPriceOver", 1200000);
      ensure(await app.find("liqBlocker") === null, "by the chain's clock it is still good");
      await app.top();
      await app.onScreen("liqPriceOver");
      await app.shown("liqNoBlocks");
      ensure(/Only the next block/.test(await app.get("liqLater", "message")), await app.get("liqLater", "message"));
      await app.look("74-price-over-and-no-block");
      const before = await app.holdings();
      await app.click("liqLiquidateButton");
      equal((await app.settled(1200000)).state, "done", "the liquidation");
      await app.count(before, 1);
      await app.dismiss();
      // The loan of stalePrice stays as it is: nobody can take it now.
      await app.shown("liqBlocker", 60000);
      ensure(await app.find("liqPriceOver") === null, "said twice");
    },

    // Needs a chain with PRICE_AGE_MS: waits until the price is too old, and for a new one.
    async stalePrice(app) {
      await blocks(app, 15);
      const loan = app.who.spare;
      const before = await app.holdings();
      await app.shown("liqBlocker", 1500000);
      await app.loanPage(loan);
      await app.top();
      await app.onScreen("liqBlocker");
      ensure(/too old/.test(await app.get("liqBlocker", "message")), await app.get("liqBlocker", "message"));
      await app.until("the preview", async () => (await app.get("liqLiquidateButton", "enabled")) === false, 60000);
      await app.look("72-stale-price");
      await app.count(before, 0);
      // A record is as old as the block before its own. After the long wait for that one the
      // oracle would call it stale.
      await together(async () => {
        await nextBlock();
        await act("price");
      });
      await app.gone("liqBlocker", 60000);
      await app.holds("liqLiquidateButton", "enabled", 120000);
      await app.click("liqLiquidateButton");
      equal((await app.settled()).state, "done", "the liquidation");
      await app.count(before, 1);
      await app.look("73-after-a-new-price");
      await app.dismiss();
    },
  };
};
