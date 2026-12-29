// The journeys of journeys.mjs where something goes wrong: outages, slow blocks, restarts, a
// short payer, a frozen protocol and an old price.

export default ({ act, run, together, sleep, equal, ensure, nonce, nextBlock, group, PART }) => {
  const signal = (what) => act("signal", what);
  const slower = (seconds) => together(() => act("block-seconds", seconds));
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
    // An auction of the `big` loan for the journeys below.
    async lot(app) {
      await app.liquidatable(app.who.big);
      await act("liquidate", `${app.name}-big`);
      await app.auctionPage(app.who.big);
      await app.shown("liqBidPanel", 60000);
      await app.look("50-auction");
    },

    // The chosen fee payer runs out while the bid is on the screen: nothing is sent, also not
    // from another account.
    async shortPayer(app) {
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
      equal(await app.get("liqBidButton", "enabled"), false, "the button");
      await app.shot("52-short-payer-named");
      await app.count(before, 0);
      equal(await nonce(app.who["pay-short"]), short, "transactions of the short account");
      await choosePayer(app, app.who.pay);
      await app.type("liqPay", "");
    },

    // The network goes away under a bid that is ready, and comes back under a press.
    async outage(app) {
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
      await app.click("liqAuctionBack");
      equal(await app.find("liqNoAuctions"), null, "no auctions");
      await app.shown("liqAuctionRow");
      await app.click("liqLoansTab");
      equal(await app.find("liqNoLoans"), null, "no loans");
      await app.shown("liqLoanRow");
      await app.look("62-outage-loans");
      ensure((await app.state("backend.stablecoinHoldings")).length > 0, "the holdings are gone");
      await app.auctionPage(app.who.big);
      if (refused) await app.type("liqPay", group(bid.pay));
      await together(() => signal("CONT"));
      // Right after it: whatever the app says, it never sends what it can't stand for.
      const button = await app.reveal("liqBidButton");
      const could = await app.evaluate(button, "enabled");
      if (could) await app.send("click", { objectId: button });
      await app.shot("63-pressed-after-it");
      app.say(`right after it: ${could ? "pressed" : "the button was off"}`);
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

    // The network goes away once the bid is sent.
    async outageAfterSending(app) {
      await slower(40);
      await app.caughtUp();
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
      await app.evaluate(await app.shown("liqPage"), "(function () { contentY = 0; return true; }).call(this)");
      await app.onScreen("liqFlowError");
      await app.look("64-sent-then-outage");
      // Nothing more can be sent meanwhile.
      equal(await app.get("liqBidButton", "enabled"), false, "the button");
      await together(() => signal("CONT"));
      equal((await app.settled(300000)).state, "done", "the bid");
      await landed(app, before, bid);
      await app.dismiss();
      await slower(15);
      await app.caughtUp();
    },

    // Basecamp ends while the bid waits for a block, and starts again.
    async restart(app) {
      await slower(150);
      await app.caughtUp();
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
      await slower(15);
      await app.caughtUp();
    },

    // A block that takes seven minutes, with somebody else's bid before it: still a wait, and
    // the least the user saw holds.
    async slowBlock(app) {
      await slower(420);
      await app.caughtUp();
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
      await slower(15);
      await app.caughtUp();
    },

    // A block after the fifteen minutes the app waits before it says that it doesn't know.
    async afterTheLimit(app) {
      await slower(1100);
      await app.caughtUp();
      const bid = await smallBid(app);
      const before = await app.holdings();
      await app.click("liqBidButton");
      await app.sent();
      const flow = await app.until("the limit", async () => {
        const now = await app.flow();
        return now.state !== "running" && now;
      }, 1000000, 2000);
      equal(flow.state, "unknown", "after the limit");
      await app.look("68-after-the-limit");
      equal((await app.settled(900000)).state, "done", "the bid");
      await landed(app, before, bid);
      await app.dismiss();
      await slower(15);
      await app.caughtUp();
    },

    // Stops waiting, is told about it before the next bid, and that one comes on top.
    async stopWaiting(app) {
      await slower(420);
      await app.caughtUp();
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
      await slower(15);
      await app.caughtUp();
    },

    // Nobody can liquidate while the stablecoin is frozen. Bids go on.
    async frozen(app) {
      const loan = app.who.spare;
      await app.loanPage(loan);
      await app.holds("liqLiquidateButton", "enabled", 120000);
      await together(() => act("freeze"));
      const before = await app.holdings();
      if ((await app.get("liqLiquidateButton", "enabled")) === true) {
        await app.click("liqLiquidateButton", 2000).catch(() => {});
        await app.shown("liqLiquidateRefusal", 60000);
        app.say(`pressed: ${await app.get("liqLiquidateRefusal", "message")}`);
      }
      await app.shown("liqBlocker", 60000);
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

    // Needs a chain with PRICE_AGE_MS: waits until the price is too old, and for a new one.
    async stalePrice(app) {
      const loan = app.who.spare;
      await app.shown("liqBlocker", 1500000);
      await app.loanPage(loan);
      await app.onScreen("liqBlocker");
      ensure(/too old/.test(await app.get("liqBlocker", "message")), await app.get("liqBlocker", "message"));
      await app.until("the preview", async () => (await app.get("liqLiquidateButton", "enabled")) === false, 60000);
      await app.look("72-stale-price");
      const before = await app.holdings();
      await app.count(before, 0);
      await together(() => act("price"));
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
