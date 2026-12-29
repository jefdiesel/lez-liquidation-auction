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
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import net from "node:net";

const here = dirname(fileURLToPath(import.meta.url));
const workDir = resolve(process.env.WORK_DIR);
const accounts = JSON.parse(readFileSync(join(workDir, "accounts.json"), "utf8"));
const variables = Object.fromEntries(["basecamp.env", "journeys.env"].flatMap((name) =>
  readFileSync(join(workDir, name), "utf8").trim().split("\n").map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)])));
const shots = resolve(process.env.JOURNEY_SHOTS || "shots");
mkdirSync(shots, { recursive: true });
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const group = (value) => String(value).replace(/\B(?=(\d{3})+(?!\d))/g, ",");

function run(command, ...args) {
  return new Promise((done, fail) => execFile(command, args, { env: process.env, maxBuffer: 1 << 24 }, (error, out, err) =>
    error ? fail(new Error(`${args.join(" ")}: ${out.slice(-600)}${err.slice(-400)}`)) : done(out)));
}
const act = (...args) => run(join(here, "local-chain-act.sh"), ...args.map(String));

// ---- the chain -----------------------------------------------------------------------------

async function rpc(method, ...params) {
  const answer = await fetch(variables.LIQUIDATION_SEQUENCER_RPC_URL, {
    method: "POST", headers: { "content-type": "application/json" }, signal: AbortSignal.timeout(20000),
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const { result, error } = await answer.json();
  if (error) throw new Error(JSON.stringify(error));
  return result;
}
const height = () => rpc("getLastBlockId");
const nonce = async (id) => Number((await rpc("getAccount", id)).nonce);
async function balance(id) {
  const state = ((await rpc("getAccount", id)).data.actor_states || {})[variables.TOKEN_PROGRAM_ID];
  if (!state) return 0n;
  const bytes = Buffer.from(state);
  return (bytes.readBigUInt64LE(41) << 64n) | bytes.readBigUInt64LE(33);
}
async function nextBlock() {
  const now = await height();
  while ((await height()) === now) await sleep(200);
}

// ---- one Basecamp --------------------------------------------------------------------------

// An item that is really there: a page Basecamp isn't showing keeps `visible`; its window doesn't.
const SHOWN = `(function () {
  for (var p = this; p; p = p.parent) if (p.visible !== true || p.opacity === 0) return false;
  var w = this.Window ? this.Window.window : null;
  return !(w && w.visibility === 0);
}).call(this)`;
// All of it inside the window and whatever scrolls it.
const WHOLE = `(function () {
  var p = this.mapToItem(null, 0, 0);
  if (this.height <= 0 || p.y < 0 || p.y + this.height > this.Window.height) return false;
  for (var a = this.parent; a; a = a.parent)
    if (a.clip) { var q = this.mapToItem(a, 0, 0); if (q.y < -1 || q.y + this.height > a.height + 1) return false; }
  return true;
}).call(this)`;
const REVEAL = `(function () {
  var flick = this.parent;
  while (flick && (flick.contentY === undefined || flick.contentItem === undefined)) flick = flick.parent;
  if (!flick) return false;
  var y = this.mapToItem(flick.contentItem, 0, 0).y;
  if (y < flick.contentY || y + this.height > flick.contentY + flick.height)
    flick.contentY = Math.max(0, Math.min(y - flick.height / 3, flick.contentHeight - flick.height));
  return true;
}).call(this)`;
// Whatever runs past the window or its card, is cut off, or is too small to touch.
const FLAWS = `(function () {
  var bad = [], width = this.Window.width, least = width < 600 ? 43.5 : 39.5; // a finger or a mouse
  function walk(it, edge) {
    if (!it.visible || it.opacity === 0) return;
    var x = it.mapToItem(null, 0, 0).x;
    if (it.title !== undefined && it.radius !== undefined && it.content !== undefined) edge = Math.min(edge, x + it.width);
    if (it.width > 0 && it.height > 0 && x + it.width > width + 0.5 && String(it).indexOf("QQuickItem(") !== 0) bad.push("past the window: " + (it.objectName || String(it).split("(")[0] + " in " + String(it.parent).split("(")[0]) + " " + Math.round(x) + "+" + Math.round(it.width) + ">" + Math.round(width));
    if (it.contentWidth !== undefined && it.truncated !== undefined && typeof it.text === "string" && it.text !== "") {
      if (it.contentWidth > it.width + 1) bad.push("wider than its place: " + it.text.slice(-60));
      else if (x + it.contentWidth > edge - 8) bad.push("past its card: " + it.text.slice(0, 60));
      if (it.truncated) bad.push("cut off: " + it.text.slice(0, 60));
    }
    if (typeof it.clicked === "function" && it.enabled && (it.objectName || "").indexOf("liq") === 0 && (it.width < least || it.height < least))
      bad.push("small to touch: " + it.objectName + " " + Math.round(it.width) + "x" + Math.round(it.height));
    for (var i = 0; i < it.children.length; i++) walk(it.children[i], edge);
  }
  walk(this, 1e9);
  return JSON.stringify(bad);
}).call(this)`;

class App {
  constructor(spec) {
    const [name, port, size] = spec.split(":");
    Object.assign(this, { name, port: Number(port), size, who: accounts[name], serial: 0, waiting: new Map(), text: "", notes: [] });
    this.width = Number(size.split("x")[0]);
  }
  say(what) { console.log(`   ${this.width}: ${what}`); }

  connect() {
    if (this.socket) return this.connected;
    this.connected = new Promise((done, fail) => {
      const socket = net.createConnection({ host: "127.0.0.1", port: this.port });
      this.socket = socket;
      socket.once("connect", done);
      socket.once("error", fail);
      socket.on("data", (chunk) => {
        this.text += chunk;
        for (let end; (end = this.text.indexOf("\n")) >= 0;) {
          const line = this.text.slice(0, end).trim();
          this.text = this.text.slice(end + 1);
          if (line === "") continue;
          const answer = JSON.parse(line);
          this.waiting.get(String(answer.id))?.(answer);
          this.waiting.delete(String(answer.id));
        }
      });
      socket.on("close", () => {
        this.socket = null;
        for (const answer of this.waiting.values()) answer({ error: "connection closed" });
        this.waiting.clear();
      });
    });
    return this.connected;
  }
  async send(command, params = {}) {
    await this.connect();
    const id = String(++this.serial);
    const answer = await new Promise((done) => {
      this.waiting.set(id, done);
      this.socket.write(`${JSON.stringify({ id: Number(id), command, params })}\n`);
      setTimeout(() => done({ error: `${command}: no answer` }), 20000).unref();
    });
    if (answer.error) throw new Error(answer.error);
    return answer;
  }
  async evaluate(objectId, expression) {
    return (await this.send("evaluate", objectId ? { objectId, expression } : { expression })).result;
  }

  async until(what, check, timeout = 60000, interval = 250) {
    const start = Date.now();
    for (let last = "";;) {
      try {
        const found = await check();
        if (found) return found;
      } catch (error) { last = ` (${error.message.slice(0, 200)})`; }
      if (Date.now() - start > timeout) throw new Error(`waited ${Math.round(timeout / 1000)} s for ${what}${last}`);
      await sleep(interval);
    }
  }
  async find(name) {
    for (const match of (await this.send("findByProperty", { property: "objectName", value: name })).matches || []) {
      try { if ((await this.evaluate(match.id, SHOWN)) === true) return match.id; } catch { /* not an item */ }
    }
    return null;
  }
  shown(name, timeout) { return this.until(`${name} to show`, () => this.find(name), timeout); }
  gone(name, timeout) { return this.until(`${name} to go`, async () => (await this.find(name)) === null, timeout); }
  async get(name, js) { return this.evaluate(await this.shown(name), `(function () { return (${js}); }).call(this)`); }
  async holds(name, js, timeout) {
    return this.until(`${name}: ${js}`, async () => {
      const id = await this.find(name);
      return id !== null && (await this.evaluate(id, `(function () { return (${js}); }).call(this)`)) === true;
    }, timeout);
  }
  async reveal(name) {
    const id = await this.shown(name);
    await this.evaluate(id, REVEAL);
    await sleep(250);
    return id;
  }
  // On the screen as it is, without anybody scrolling.
  async onScreen(name, timeout = 3000) {
    await this.until(`all of ${name} on the screen`, async () => {
      const id = await this.find(name);
      return id !== null && (await this.evaluate(id, WHOLE)) === true;
    }, timeout);
  }
  async top() {
    // For a second the page follows a refusal it just showed.
    await sleep(1200);
    await this.evaluate(await this.shown("liqPage"), "(function () { contentY = 0; return true; }).call(this)");
  }
  async click(name, timeout) {
    await this.holds(name, "enabled", timeout);
    const id = await this.reveal(name);
    await this.send("click", { objectId: id });
  }
  async type(name, value) {
    const id = await this.reveal(name);
    await this.evaluate(id, `(function () { this.text = ${JSON.stringify(String(value))}; return true; }).call(this)`);
  }
  async state(js) {
    const root = await this.shown("liquidationApp");
    return JSON.parse(await this.evaluate(root, `JSON.stringify(${js})`) ?? "null");
  }
  async shot(name) {
    const { image } = await this.send("screenshot");
    writeFileSync(join(shots, `${name}-${this.width}.png`), Buffer.from(image, "base64"));
  }
  // One state of the page in as many screens as it takes, and what is wrong with how it looks.
  async look(name) {
    const page = await this.shown("liqPage");
    const scroll = (js) => this.evaluate(page, `(function () { return (${js}); }).call(this)`);
    const [most, step, before] = [await scroll("Math.max(0, Math.ceil(contentHeight - height))"), await scroll("Math.floor(height - 60)"), await scroll("contentY")];
    for (let at = 0, part = 1; ; at = Math.min(at + step, most), ++part) {
      await scroll(`contentY = ${at}`);
      await sleep(350);
      await this.shot(part === 1 ? name : `${name}-part${part}`);
      if (at >= most) break;
    }
    await scroll(`contentY = ${before}`);
    const flaws = JSON.parse(await this.evaluate(await this.shown("liquidationApp"), FLAWS));
    if (flaws.length > 0) this.notes.push(`${name}: ${[...new Set(flaws)].join("; ")}`);
  }

  // ---- what every journey does

  async open() {
    await this.until("Basecamp", async () => (await this.evaluate(null, "backend !== null")) === true, 120000);
    if ((await this.find("liquidationApp")) === null)
      await this.evaluate(null, "backend.loadUiModule('liquidation_ui')");
    await this.shown("liquidationApp", 90000);
  }
  async unlock() {
    await this.until("the app's own part", () => this.state("backend !== null"), 90000);
    if (await this.state("backend.isWalletOpen")) return;
    await this.click("walletConnectButton", 60000);
    await this.type("unlockWalletPasswordField", "e2e");
    await this.click("unlockWalletButton");
    await this.until("the wallet", () => this.state("backend.isWalletOpen"), 120000);
  }
  async caughtUp() {
    await this.until("the app to have read everything", () => this.state(
      'backend.overviewError === "" && backend.holdingsError === "" && backend.holdingsRead && backend.behindId === "" && backend.recordsError === "" && backend.scan.upToDate === true && backend.feePayerId !== ""'), 420000);
  }
  async loanPage(id) {
    const root = await this.shown("liquidationApp");
    await this.evaluate(root, `(function () { showLoan(${JSON.stringify(id)}); return true; }).call(this)`);
  }
  // The whole list, whatever the journey before left open: the tab goes back to its last page, and
  // the list keeps its filter.
  async loansList() {
    await this.click("liqLoansTab");
    if ((await this.find("liqLoanBack")) !== null) await this.click("liqLoanBack");
    await this.type("liqFilter", "");
    await this.neverNone("liqLoanRow", "liqNoLoans");
  }
  async auctionsList() {
    await this.click("liqAuctionsTab");
    if ((await this.find("liqAuctionBack")) !== null) await this.click("liqAuctionBack");
    await this.neverNone("liqAuctionRow", "liqNoAuctions");
  }
  // Waits for a list's rows, and fails if it says anything in their place meanwhile.
  async neverNone(row, none) {
    // Not `until`, which tries again after an error.
    for (const start = Date.now(); Date.now() - start < 60000; await sleep(30)) {
      equal(await this.find(none), null, none);
      if ((await this.find(row)) !== null) return;
    }
    throw new Error(`waited 60 s for ${row} to show`);
  }
  async auctionPage(loan) {
    const auction = await this.until("the auction to be listed", async () =>
      (await this.state("root.auctions")).find((one) => one.positionId === loan), 120000);
    const root = await this.shown("liquidationApp");
    await this.evaluate(root, `(function () { showAuction(${JSON.stringify(auction.auctionId)}); return true; }).call(this)`);
    return auction;
  }
  async liquidatable(id) {
    await this.until("the loan to fall below the line", () => this.state(
      `root.loans.some(function (loan) { return loan.positionId === "${id}" && loan.liquidatable === true })`), 900000, 2000);
  }
  // The bid filled in, tried out by the wallet and ready to press.
  async prepareBid(pay) {
    if (pay === "rest") await this.click("liqPayMax");
    else await this.type("liqPay", group(pay));
    await this.holds("liqBidButton", "enabled", 120000);
    await this.holds("liqPayFrom", `displayText.indexOf("${this.who["own-stable"].slice(0, 6)}") === 0`);
    return { least: BigInt(await this.get("liqMinimum", 'text.replace(/,/g, "")')), gets: BigInt(await this.get("liqBidGets", "full")) };
  }
  async flow() { return this.state("backend.flow"); }
  async settled(timeout = 180000) {
    return this.until("the transaction to settle", async () => {
      const flow = await this.flow();
      return (flow.state === "done" || flow.state === "failed") && flow;
    }, timeout, 400);
  }
  async sent() {
    await this.until("the transaction to be sent", async () => {
      const flow = await this.flow();
      return flow.state === "running" && flow.steps[0].status === "pending";
    }, 120000, 150);
  }
  async dismiss() {
    if ((await this.find("liqFlowDismiss")) !== null) {
      await this.click("liqFlowDismiss");
      await this.gone("liqFlow");
    }
  }
  // What the chain has of the app's accounts.
  async holdings() {
    const { pay, own, chest } = this.who;
    const purse = this.who["own-stable"];
    const [sentSoFar, paid, first, second] = await Promise.all([nonce(pay), balance(purse), balance(own), balance(chest)]);
    return { sent: sentSoFar, stablecoins: paid, collateral: first + second };
  }
  async count(before, wanted) {
    const now = await this.holdings();
    equal(now.sent - before.sent, wanted, "transactions on the chain");
    return { stablecoins: now.stablecoins - before.stablecoins, collateral: now.collateral - before.collateral };
  }
}

function equal(actual, expected, what) {
  if (actual !== expected) throw new Error(`${what}: ${actual}, not ${expected}`);
}
function ensure(right, what) {
  if (!right) throw new Error(what);
}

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
const apps = process.argv.slice(2, at).map((spec) => new App(spec));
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
