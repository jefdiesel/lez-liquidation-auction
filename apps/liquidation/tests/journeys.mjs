// The app's journeys in Basecamp, on a chain of local-chain.sh, with every transaction counted
// on that chain and not in the app.
//
//   WORK_DIR=<the chain's> node journeys.mjs <app:port:WxH>... -- <journey>...
//
// for example `a:3921:390x844 b:3922:700x900 c:3923:1280x800 -- path outbid`. Every app is a
// Basecamp with the QML inspector on that port, started with basecamp.env and
// LEE_WALLET_HOME_DIR=$WORK_DIR/app-<app>. They go through each journey side by side, since an
// outage or the time between blocks is the same for all of them. All journeys: see `journeys`.
//
//   JOURNEY_SHOTS     where the screenshots go
//   JOURNEY_APP       a command: `<app> restart` ends that Basecamp and starts it again as it was
//
// It ends with 1 if any journey failed, and says which numbers the chain gave.

import { execFile } from "node:child_process";
import { cpus, loadavg } from "node:os";
import { mkdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { App, REVEAL, ensure, equal, group, network, sleep } from "./app.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const workDir = resolve(process.env.WORK_DIR);
const accounts = JSON.parse(readFileSync(join(workDir, "accounts.json"), "utf8"));
const variables = Object.fromEntries(["basecamp.env", "journeys.env"].flatMap((name) =>
  readFileSync(join(workDir, name), "utf8").trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)])));
const shots = resolve(process.env.JOURNEY_SHOTS || "shots");
mkdirSync(shots, { recursive: true });

function run(command, ...args) {
  return new Promise((done, fail) => execFile(command, args, { env: process.env, maxBuffer: 1 << 24 }, (error, out, err) =>
    error ? fail(new Error(`${args.join(" ")}: ${out.slice(-600)}${err.slice(-400)}`)) : done(out)));
}
const act = (...args) => run(join(here, "local-chain-act.sh"), ...args.map(String));
const chain = network(variables.LIQUIDATION_SEQUENCER_RPC_URL, variables.TOKEN_PROGRAM_ID);
const { nonce, nextBlock } = chain;

// ---- together ------------------------------------------------------------------------------

let taking = 0, arrived = [];
function release() {
  if (arrived.length < taking || arrived.length === 0) return;
  const all = arrived;
  arrived = [];
  const work = all[0].work;
  work().then((value) => all.forEach((one) => one.done(value)), (error) => all.forEach((one) => one.fail(error)));
}
// Waits for every app that is still in the journey, does the work once, and lets them go on.
const together = (work = async () => {}) => new Promise((done, fail) => {
  arrived.push({ work, done, fail });
  release();
});

// The time between blocks from here on. A chain that starts again reads all it has, which takes
// minutes, so every journey sets what it needs and leaves it.
async function blocks(app, seconds) {
  await together(async () => {
    const config = JSON.parse(readFileSync(join(workDir, "sequencer/sequencer_config.json"), "utf8"));
    if (config.block_create_timeout !== `${seconds}s`) await act("block-seconds", seconds);
  });
  await app.caughtUp();
}

// ---- the journeys --------------------------------------------------------------------------

const PART = 3000000000000000n;

const journeys = {
  // Before a wallet is open, and the first read.
  async start(app) {
    await app.open();
    await app.look("01-no-wallet");
    await app.unlock();
    await app.caughtUp();
    const { loans, coverage, doubtful } = await app.state("({ loans: root.loans.length, coverage: root.overview.coverage, doubtful: Number(root.overview.doubtful) })");
    app.say(`${loans} loans, coverage ${coverage}, ${doubtful} accounts to look at once more`);
    equal(coverage, "complete", "coverage");
    await app.look("02-loans");
    await app.click("liqAuctionsTab");
    await app.shown("liqNoAuctions");
    await app.look("03-no-auctions");
    await app.click("liqLoansTab");
  },

  // For the journeys after a new start without the screens of `start`.
  async ready(app) {
    await app.open();
    await app.unlock();
    await app.caughtUp();
  },

  // List, liquidate, a part, the rest, and the claim: four transactions.
  async path(app) {
    await blocks(app, 15);
    const own = app.who.own;
    await app.liquidatable(own);
    await app.type("liqFilter", own);
    await app.look("10-one-loan");
    await app.click("liqLoanOpen");
    await app.holds("liqLiquidateButton", "enabled", 120000);
    await app.holds("liqRewardTo", "displayText.length === 11");
    await app.look("11-liquidate");
    const reward = BigInt(await app.get("liqReward", "full"));
    let before = await app.holdings();
    await app.click("liqLiquidateButton");
    await app.sent();
    await app.onScreen("liqFlow");
    await app.shot("12-waiting");
    equal((await app.settled()).state, "done", "the liquidation");
    await app.shown("liqBidPanel", 60000);
    await app.holds("liqOutcomeGot", `full === "+${reward}"`, 60000);
    equal((await app.count(before, 1)).collateral, reward, "the reward on the chain");
    await app.look("13-liquidated");
    await app.dismiss();

    before = await app.holdings();
    let bid = await app.prepareBid(PART);
    await app.look("14-bid");
    await app.type("liqRival", group(PART));
    await app.shown("liqRivalResult");
    await app.look("15-if-someone-is-first");
    await app.click("liqBidButton");
    equal((await app.settled()).state, "done", "the first bid");
    let change = await app.count(before, 1);
    equal(change.stablecoins, -PART, "paid");
    ensure(change.collateral >= bid.least, `got ${change.collateral}, less than ${bid.least}`);
    await app.holds("liqOutcomeGot", `full === "+${change.collateral}"`, 60000);
    app.say(`a part: paid ${PART}, at least ${bid.least}, got ${change.collateral}`);
    await app.look("16-part-bought");
    await app.dismiss();

    before = await app.holdings();
    bid = await app.prepareBid("rest");
    await app.look("17-the-rest");
    await app.click("liqBidButton");
    equal((await app.settled()).state, "done", "the last bid");
    change = await app.count(before, 1);
    ensure(change.collateral >= bid.least, `got ${change.collateral}, less than ${bid.least}`);
    app.say(`the rest: paid ${-change.stablecoins}, at least ${bid.least}, got ${change.collateral}`);
    await app.shown("liqClaimPanel", 60000);
    await app.look("18-ended");
    await app.dismiss();

    before = await app.holdings();
    await app.holds("liqClaimButton", "enabled", 120000);
    const claim = BigInt(await app.get("liqClaimAmount", "full"));
    await app.look("19-claim");
    await app.click("liqClaimButton");
    equal((await app.settled()).state, "done", "the claim");
    equal((await app.count(before, 1)).collateral, claim, "claimed on the chain");
    await app.until("the finished auction", () => app.state(`root.auctions.some(function (one) { return one.positionId === "${own}" && one.status === "finished" })`), 60000);
    await app.look("20-claimed");
    app.say(`claimed ${claim}`);
    await app.dismiss();
    await app.click("liqAuctionBack");
    await app.look("21-auctions");
  },

  // Somebody liquidates the loan while the page is open: nothing is sent.
  async liquidatedFirst(app) {
    const { early } = app.who;
    await blocks(app, 15);
    await app.liquidatable(early);
    await app.loanPage(early);
    await app.holds("liqLiquidateButton", "enabled", 120000);
    const before = await app.holdings();
    await act("liquidate", `${app.name}-early`);
    if ((await app.find("liqLiquidateButton")) !== null && (await app.get("liqLiquidateButton", "enabled"))) {
      await app.click("liqLiquidateButton", 2000).catch(() => {});
      app.say("pressed on the old numbers");
    }
    await app.until("an answer", async () => (await app.find("liqLoanGone")) !== null || (await app.find("liqLiquidateRefusal")) !== null, 60000);
    await app.shot("30-already-liquidated");
    await app.shown("liqLoanGone", 60000);
    await app.look("31-loan-gone");
    equal((await app.flow()).state ?? "", "", "a flow");
    await app.count(before, 0);
  },

  // The loan changes in the block that takes the app's transaction: the program refuses it.
  async changedFirst(app) {
    const { late } = app.who;
    await app.liquidatable(late);
    await blocks(app, 60);
    await app.loanPage(late);
    await app.holds("liqLiquidateButton", "enabled", 120000);
    ensure(/repay/.test(await app.get("liqMayFail", "text")) && /fee is lost/.test(await app.get("liqMayFail", "text")), "the warning");
    const before = await app.holdings();
    await together(nextBlock);
    // At one width somebody liquidates it, at the others the owner repays a little.
    const other = app.name === "a" ? act("liquidate", `${app.name}-late`) : act("repay", `${app.name}-late`, PART);
    await sleep(9000);
    await app.click("liqLiquidateButton");
    await other;
    const flow = await app.settled(300000);
    equal(flow.error, "transaction_reverted", "why");
    await app.onScreen("liqFlowError");
    // Until the network is read again the app doesn't know why.
      await app.holds("liqFlowError", 'message.indexOf("reading the network again") < 0', 60000);
      app.say(await app.get("liqFlowError", "message"));
    await app.look("32-refused-by-the-program");
    const change = await app.count(before, 1);
    equal(change.collateral, 0n, "collateral");
    await app.dismiss();
  },

  // Somebody else's bid lands first, in the block that takes the app's: at one width it takes
  // everything, at the others a part. Needs `lot`, and ends it.
  async outbid(app) {
    const { big } = app.who;
    await app.auctionPage(big);
    await blocks(app, 60);
    const bid = await app.prepareBid("rest");
    const offered = BigInt(await app.get("liqPay", 'text.replace(/,/g, "")'));
    const before = await app.holdings();
    await together(nextBlock);
    const everything = app.name === "a";
    const other = act("bid", app.name, `${app.name}-big`, everything ? offered : PART);
    await sleep(9000);
    await app.click("liqBidButton");
    await other;
    const flow = await app.settled(300000);
    if (everything) {
      equal(flow.error, "transaction_reverted", "why");
      await app.onScreen("liqFlowError");
      // Until the network is read again the app doesn't know why.
      await app.holds("liqFlowError", 'message.indexOf("reading the network again") < 0', 60000);
      app.say(await app.get("liqFlowError", "message"));
      const nothing = await app.count(before, 1);
      ensure(nothing.stablecoins === 0n && nothing.collateral === 0n, "tokens moved");
      ensure(/the auction is over/.test(await app.get("liqFlowError", "message")), "the reason");
      await app.look("41-someone-took-all");
      return app.dismiss();
    }
    equal(flow.state, "done", "the bid");
    const change = await app.count(before, 1);
    app.say(`offered ${offered} for at least ${bid.least}; ${PART} went first; paid ${-change.stablecoins}, got ${change.collateral}`);
    ensure(-change.stablecoins < offered, "paid less than offered");
    ensure(change.collateral * offered >= bid.least * -change.stablecoins, "the rate is worse than the least");
    await app.until("the outcome", () => app.state(`backend.outcome.collateral === "+${change.collateral}" && backend.outcome.stablecoins === "${change.stablecoins}"`), 60000);
    await app.look("40-someone-was-first");
    await app.dismiss();
  },
};

const at = process.argv.indexOf("--");
const apps = process.argv.slice(2, at).map((spec) => new App(spec, { who: accounts[spec.split(":")[0]], chain, shots, password: "e2e" }));
const wanted = process.argv.slice(at + 1);
await import("./journeys-trouble.mjs").then((more) => Object.assign(journeys, more.default({ act, blocks, run, together, sleep, equal, ensure, nonce, nextBlock, group, PART, REVEAL })));
let failures = 0;
for (const name of wanted) {
  if (!journeys[name]) { console.log(`no journey ${name}: ${Object.keys(journeys).join(" ")}`); process.exit(2); }
  console.log(`== ${name}`);
  taking = apps.length;
  const start = Date.now();
  await Promise.all(apps.map(async (app) => {
    try {
      app.notes = [];
      await journeys[name](app);
      if (app.notes.length > 0) throw new Error(`it went through, but looks wrong: ${app.notes.join("\n     ")}`);
      console.log(`PASS ${name} ${app.width} (${Math.round((Date.now() - start) / 1000)} s)`);
    } catch (error) {
      ++failures;
      console.log(`FAIL ${name} ${app.width}: ${error.message} (load ${loadavg()[0].toFixed(1)} on ${cpus().length} cores)`);
      await app.shot(`FAIL-${name}`).catch(() => {});
      await app.flow().then((flow) => app.say(`flow ${JSON.stringify(flow)}`)).catch(() => {});
    }
    // The others don't wait for it any more.
    --taking;
    release();
  }));
  // A journey that failed half-way leaves nothing behind that stops the others.
  if (/^outage/.test(name)) await act("signal", "CONT");
  if (name === "frozen" && failures > 0) await act("unfreeze").catch(() => {});
}
for (const app of apps) app.socket?.destroy();
console.log(failures === 0 ? "ALL PASSED" : `${failures} FAILED`);
process.exitCode = failures === 0 ? 0 : 1;
