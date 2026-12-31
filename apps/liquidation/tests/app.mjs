// Drives liquidation_ui in one Basecamp through the QML inspector, and reads the chain over its own
// RPC. For journeys.mjs and testnet-auction.mjs.

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import net from "node:net";

export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
export const group = (value) => String(value).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
export function equal(actual, expected, what) {
  if (actual !== expected) throw new Error(`${what}: ${actual}, not ${expected}`);
}
export function ensure(right, what) {
  if (!right) throw new Error(what);
}

export function network(url, token) {
  async function rpc(method, ...params) {
    const answer = await fetch(url, {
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
    const state = ((await rpc("getAccount", id)).data.actor_states || {})[token];
    if (!state) return 0n;
    const bytes = Buffer.from(state);
    return (bytes.readBigUInt64LE(41) << 64n) | bytes.readBigUInt64LE(33);
  }
  async function nextBlock() {
    const now = await height();
    while ((await height()) === now) await sleep(200);
  }
  return { rpc, height, nonce, balance, nextBlock };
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
export const REVEAL = `(function () {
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

// `spec` is <name>:<inspector port>:<width>x<height>, `who` its accounts by name, `chain` what
// network() gives.
export class App {
  constructor(spec, { who, chain, shots, password }) {
    const [name, port, size] = spec.split(":");
    Object.assign(this, { name, port: Number(port), size, who, chain, shots, password, serial: 0, waiting: new Map(), text: "", notes: [] });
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
    writeFileSync(join(this.shots, `${name}-${this.width}.png`), Buffer.from(image, "base64"));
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
    await this.type("unlockWalletPasswordField", this.password);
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
    const { nonce, balance } = this.chain;
    const [sentSoFar, paid, first, second] = await Promise.all([nonce(pay), balance(purse), balance(own), balance(chest)]);
    return { sent: sentSoFar, stablecoins: paid, collateral: first + second };
  }
  async count(before, wanted) {
    const now = await this.holdings();
    equal(now.sent - before.sent, wanted, "transactions on the chain");
    return { stablecoins: now.stablecoins - before.stablecoins, collateral: now.collateral - before.collateral };
  }
}
