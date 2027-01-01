// One step of an auction through the running app, on a network that isn't ours to reset, where a
// block may take minutes:
//
//   testnet-auction.mjs <app> ready                     opens the wallet and waits until all is read
//   testnet-auction.mjs <app> liquidate <loan>          waits until the loan can be liquidated
//   testnet-auction.mjs <app> bid <loan> <amount|rest>
//   testnet-auction.mjs <app> claim <loan>
//   testnet-auction.mjs <app> private-account <loan>          creates one and makes it able to hold the token
//   testnet-auction.mjs <app> private-look <loan>             only what that step would cost; sends nothing
//   testnet-auction.mjs <app> private-in|private-out <loan> <amount> [native]
//   testnet-auction.mjs <app> private-bid <loan> <amount>
//   testnet-auction.mjs <app> private-claim <loan>
//   testnet-auction.mjs <app> private-bid-left <loan> <amount>    presses, and ends while it is proven
//   testnet-auction.mjs <app> private-bid-again <loan> <amount>   once the app was killed there and started again
//
// AUCTION_PAYER is the one of the accounts that pays the fee, `pay` if left out. AUCTION_EXPECT is
// what must be so before anything is pressed: {"nonces": {name: n}, "tokens": {name: n}, "native": {name: n},
// "nativeAtLeast": {name: n}, "mostFee": n, "covered": n}, the last one the debt the auction's bids
// have paid. Otherwise nothing is sent. What the fee payer has must be what the last step left it.
// The pictures don't name a private account.
//
// <app> is <name>:<inspector port>:<width>x<height> of a Basecamp with that wallet and the
// variables basecamp.env of local-chain.sh has. AUCTION_ACCOUNTS is a JSON file with the accounts
// of each name (pay, own, own-stable, chest; what it has of them), AUCTION_PASSWORD the wallet's
// password, AUCTION_OUTPUT where the pictures and auction.json go. It writes each transaction there
// with its block, its receipt and the balances before and after, read from the network and not
// from the app. A step that isn't settled after 45 minutes ends with an error: look at the network
// before trying it again.

import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { App, ensure, equal, group, network, sleep } from "./app.mjs";

const [spec, action, loan, amount] = process.argv.slice(2);
const output = resolve(process.env.AUCTION_OUTPUT);
mkdirSync(output, { recursive: true });
const chain = network(process.env.LIQUIDATION_SEQUENCER_RPC_URL, process.env.TOKEN_PROGRAM_ID);
const app = new App(spec, {
  who: JSON.parse(readFileSync(process.env.AUCTION_ACCOUNTS, "utf8"))[spec.split(":")[0]],
  chain, shots: output, password: process.env.AUCTION_PASSWORD,
});
const PATIENCE = 45 * 60 * 1000;
const file = join(output, "auction.json");
const record = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : [];

// The network answers now and then with an error or not at all.
async function patiently(call) {
  for (let attempt = 1; ; ++attempt) {
    try { return await call(); } catch (error) { if (attempt === 40) throw error; }
    await sleep(10000);
  }
}
const balances = async () => Object.fromEntries(await Promise.all(Object.entries(app.who).filter(([name]) => name !== "pay")
  .map(async ([name, id]) => [name, await patiently(() => chain.balance(id))])));
// A picture names no private account: what does is not painted meanwhile.
const picture = app.shot.bind(app);
const NAMED = (ids, opacity) => `(function () {
  var ids = ${JSON.stringify(ids)}, found = 0;
  function walk(it) {
    if (typeof it.text === "string" && ids.some(function (id) { return it.text.indexOf(id) >= 0 })) { it.opacity = ${opacity}; ++found; }
    for (var i = 0; i < it.children.length; i++) walk(it.children[i]);
  }
  walk(this);
  return found;
}).call(this)`;
app.shot = async (name) => {
  const ids = (await app.state("backend ? backend.privateAccounts : []").catch(() => null) ?? []).map((one) => one.id.slice(0, 6));
  if (ids.length === 0) return picture(name);
  const root = await app.shown("liquidationApp");
  await app.evaluate(root, NAMED(ids, 0));
  await sleep(150);
  try { await picture(name); } finally { await app.evaluate(root, NAMED(ids, 1)); }
};
const shot = (name) => app.look(`${app.name}-${action}-${name}`);

// Everything private is proven on this machine first. `paid` is how many transactions the public fee
// payer sends: none for what a private account pays for itself.
const PROOF = 4 * 3600 * 1000;
const hidden = () => app.state("backend.privateAccounts");
const payer = process.env.AUCTION_PAYER || "pay";
const native = async (id) => {
  const state = (await chain.rpc("getAccount", id)).data.actor_states?.["1".repeat(32)];
  return state ? Buffer.from(state).readBigUInt64LE(0) : 0n;
};
const expected = JSON.parse(process.env.AUCTION_EXPECT || "{}");
const lastFile = join(output, "last.json");
const last = existsSync(lastFile) ? JSON.parse(readFileSync(lastFile, "utf8")) : {};
// The auction as the network has it: borsh, as programs/liquidation/core has it.
async function auctionNow() {
  const id = (await app.state("root.auctions")).find((one) => one.positionId === loan).auctionId;
  const states = Object.values((await patiently(() => chain.rpc("getAccount", id))).data.actor_states ?? {}).map((one) => Buffer.from(one));
  const data = states.find((one) => one.length === 290);
  ensure(data, "the network has no auction there");
  const number = (at) => data.readBigUInt64LE(at) | (data.readBigUInt64LE(at + 8) << 64n);
  const [seized, , sold, claimed, debt, covered, shortfall] = [0, 1, 2, 3, 4, 5, 6].map((n) => String(number(177 + 16 * n)));
  return { seized, sold, claimed, debt, covered, shortfall };
}
async function asExpected(button) {
  if (expected.covered !== undefined) {
    const auction = await auctionNow();
    equal(auction.covered, String(expected.covered), "what the auction's bids have paid, on the network");
    ensure(BigInt(auction.sold) < BigInt(auction.seized), "the auction is over");
    if (action.startsWith("private-bid")) ensure(BigInt(auction.debt) - BigInt(auction.covered) >= BigInt(amount), "less is left than the bid");
  }
  if (last[app.name]?.[payer] !== undefined)
    equal(String(await patiently(() => native(app.who[payer]))), last[app.name][payer], `what ${payer} has for fees, against the last step`);
  for (const [what, read] of [["nonces", chain.nonce], ["tokens", chain.balance], ["native", native]])
    for (const [name, value] of Object.entries(expected[what] || {}))
      equal(String(await patiently(() => read(app.who[name]))), String(value), `${what} of ${name} before it`);
  for (const [name, value] of Object.entries(expected.nativeAtLeast || {})) {
    const has = await patiently(() => native(app.who[name]));
    ensure(has >= BigInt(value), `${name} has ${has} for the fees, and needs ${value}`);
  }
  const most = BigInt(await app.get(button.replace("Button", "FeeMaximum"), "full"));
  console.log(`${action}: the highest fee shown is ${most}`);
  if (expected.mostFee !== undefined) ensure(most <= BigInt(expected.mostFee), `the highest fee is ${most}`);
}
async function paidBy(name) {
  const id = app.who[name];
  const hex = (() => {
    let number = 0n;
    for (const letter of id) number = number * 58n + BigInt("123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".indexOf(letter));
    return number.toString(16).padStart(64, "0");
  })();
  const chosen = async () => (await app.state("backend.feePayerId")).toLowerCase() === hex;
  // Also when it pays already: the app may only show it because the chosen one has too little.
  await app.evaluate(await app.shown("liquidationApp"), `(function () { runtime.watch(backend.setFeePayer("${hex}"), function () {}, function () {}); return true; }).call(this)`);
  await app.until("the fee payer", chosen, 60000);
}
async function send(button, { proof = false, paid = 1 } = {}) {
  const look = async () => ({ nonce: await patiently(() => chain.nonce(app.who[payer])), ...(await balances()),
    ...(proof ? { private: await hidden() } : {}), fees: await patiently(() => native(app.who[payer])) });
  await asExpected(button);
  const before = await look();
  await shot("1-before");
  const began = Date.now();
  await app.click(button);
  if (proof) {
    await app.until("the proof to begin", async () => (await app.flow()).provingSeconds !== undefined, 400000, 300);
    await shot("2-proving");
  }
  await app.until("the transaction to be sent", async () => {
    const { state, steps } = await app.flow();
    return state === "failed" || state === "done" || (state === "running" && steps[0].status === "pending");
  }, proof ? PROOF : 400000, 300);
  const handedOver = Math.round((Date.now() - began) / 1000);
  await shot("2-waiting");
  const flow = await app.settled(PATIENCE);
  const [step] = flow.steps;
  const sent = step.transactionId ? {
    receipt: await patiently(() => chain.rpc("getTransactionReceipt", step.transactionId)),
    block: (await patiently(() => chain.rpc("getTransaction", step.transactionId)))?.[1],
  } : {};
  if (proof && flow.state === "done") await app.until("the private account's new state", async () => JSON.stringify(await hidden()) !== JSON.stringify(before.private), 300000, 2000);
  const after = await look();
  record.push({ action, app: app.name, loan, amount, state: flow.state, error: flow.error, seconds: Math.round((Date.now() - began) / 1000), handedOver,
    id: step.transactionId, ...sent, before, after, time: new Date().toISOString() });
  writeFileSync(file, plain(record));
  writeFileSync(lastFile, plain({ ...last, [app.name]: { ...last[app.name], [payer]: after.fees } }));
  console.log(`${action}: ${flow.state} ${flow.error} ${step.transactionId} block ${sent.block}`);
  equal(flow.state, "done", action);
  equal(sent.receipt?.success, true, "the network's receipt");
  equal(after.nonce - before.nonce, paid, "transactions of the public fee payer on the network");
  await app.caughtUp();
  return { before, after };
}
async function openAuction() {
  await app.auctionPage(loan);
}
async function openPrivate() {
  await openAuction();
  await app.until("the private accounts to be read", () => app.state("backend.privateRead === true"), 400000, 1000);
  if ((await app.find("liqPrivateOpen")) !== null) await app.click("liqPrivateOpen");
}
const pick = async (name, index) => app.evaluate(await app.reveal(name), `(function () { this.currentIndex = ${index}; this.activated(${index}); return true; }).call(this)`);
// The private account with the most of the token, or that can hold it at all.
async function pickPrivate(name, token) {
  const able = (await hidden()).filter((one) => (one[token] ?? "") !== "").sort((a, b) => (BigInt(b[token]) > BigInt(a[token]) ? 1 : -1));
  ensure(able.length > 0, "no private account to choose");
  const wanted = `Private ${able[0].id.slice(0, 6)}`;
  const index = await app.get(name, `Array.from(model).findIndex(function (row) { return row.indexOf("${wanted}") === 0 })`);
  ensure(index >= 0, "the private account isn't offered");
  await pick(name, index);
  await app.holds(name, `displayText.indexOf("${wanted}") === 0`);
}
// The last step may have left a private account in it.
async function pickPublic(name) {
  if ((await app.find(name)) === null) return;
  const index = await app.get(name, 'Array.from(model).findIndex(function (row) { return row.indexOf("Private") !== 0 })');
  ensure(index >= 0, "no public account to choose");
  await pick(name, index);
  await app.holds(name, 'displayText.indexOf("Private") !== 0');
}
async function move(into) {
  await openPrivate();
  const native = process.argv[6] === "native";
  await pick("liqPrivateMove", (into ? 0 : 2) + (native ? 1 : 0));
  await app.type("liqPrivateAmount", group(amount));
  await app.holds("liqPrivateSendButton", "enabled", 700000);
  await send("liqPrivateSendButton", { proof: true, paid: into ? 1 : 0 });
  await shot("3-done");
}

async function fillPrivateBid() {
  await openAuction();
  await app.until("the private accounts to be read", () => app.state("backend.privateRead === true"), 400000, 1000);
  await pickPrivate("liqPayFrom", "stablecoins");
  await app.type("liqPay", group(amount));
  await app.holds("liqBidButton", "enabled", 700000);
}
const plain = (value) => JSON.stringify(value, (_, one) => (typeof one === "bigint" ? String(one) : one), 1);

const steps = {
  async ready() {
    await shot("list");
  },
  async liquidate() {
    await app.liquidatable(loan);
    await app.loanPage(loan);
    await app.holds("liqLiquidateButton", "enabled", 300000);
    const reward = BigInt(await app.get("liqReward", "full"));
    const { before, after } = await send("liqLiquidateButton");
    const to = app.who.chest ? "chest" : "own";
    equal(after[to] - before[to], reward, "the reward on the network");
    await app.holds("liqOutcomeGot", `full === "+${reward}"`, 300000);
    await shot("3-done");
  },
  async bid() {
    await openAuction();
    await pickPublic("liqPayFrom");
    const offered = amount === "rest" ? amount : BigInt(amount);
    const { least } = await app.prepareBid(offered);
    const { before, after } = await send("liqBidButton");
    const [paid, got] = [before["own-stable"] - after["own-stable"], after.own - before.own];
    console.log(`paid ${paid}, at least ${least}, got ${got}`);
    if (amount !== "rest") equal(paid, offered, "paid");
    ensure(got >= least, "got less than the least");
    await app.holds("liqOutcomeGot", `full === "+${got}"`, 300000);
    await shot("3-done");
  },
  async claim() {
    await openAuction();
    await pickPublic("liqClaimTo");
    await app.holds("liqClaimButton", "enabled", 300000);
    const claim = BigInt(await app.get("liqClaimAmount", "full"));
    const { before, after } = await send("liqClaimButton");
    const to = app.who.own ? "own" : "chest";
    equal(after[to] - before[to], claim, "claimed on the network");
    await shot("3-done");
  },
  async "private-account"() {
    await openPrivate();
    // One that holds tokens already has nothing to prepare: another one then.
    if ((await app.find("liqPrivatePrepare")) === null) {
      const had = (await hidden()).map((one) => one.id);
      await app.click("liqPrivateCreate");
      const fresh = await app.until("the new account", async () => (await hidden()).find((one) => !had.includes(one.id)), 120000);
      await app.holds("liqPrivateAccount", `full === "${fresh.id}"`);
      await app.shown("liqPrivatePrepare", 60000);
    }
    await app.holds("liqPrivateSendButton", "enabled", 700000);
    await send("liqPrivateSendButton", { proof: true });
    await shot("3-done");
  },
  // Only the wallet's own run of it: what it would cost, or why it is refused. Nothing is pressed
  // that proves or sends.
  async "private-look"() {
    await openPrivate();
    await app.shown("liqPrivatePrepare", 60000);
    await app.holds("liqPrivateSendButton", "enabled", 300000);
    await asExpected("liqPrivateSendButton");
    await shot("private");
  },
  async "private-in"() { await move(true); },
  async "private-out"() { await move(false); },
  async "private-bid-left"() {
    await fillPrivateBid();
    await asExpected("liqBidButton");
    const left = { block: await patiently(chain.height), auction: await auctionNow(), nonce: await patiently(() => chain.nonce(app.who[payer])),
      ...(await balances()), private: await hidden() };
    await shot("1-before");
    await app.click("liqBidButton");
    await app.until("the proof to begin", async () => (await app.flow()).provingSeconds !== undefined, 400000, 100);
    // Either after a while, or when a file is there (a network that doesn't answer writes it).
    if (process.env.AUCTION_LEAVE_WHEN) await app.until("the moment to leave", () => existsSync(process.env.AUCTION_LEAVE_WHEN), 400000, 50);
    else await sleep(Number(process.env.AUCTION_LEAVE_AFTER_MS ?? 20000));
    const flow = await app.flow();
    ensure(flow.provingSeconds !== undefined, "the proof was done before the app could be left");
    writeFileSync(join(output, "left.json"), plain(left));
    console.log(`left while proving, after ${flow.provingSeconds} s, at block ${left.block}`);
  },
  async "private-bid-again"() {
    const left = JSON.parse(readFileSync(join(output, "left.json"), "utf8"));
    await app.until("three more blocks", async () => (await chain.height()) >= left.block + 3, PATIENCE, 5000);
    const now = async () => ({ block: left.block, auction: await auctionNow(), nonce: await patiently(() => chain.nonce(app.who[payer])), ...(await balances()), private: await hidden() });
    const same = async (when) => equal(plain(await now()), plain(left), `what the accounts and the auction have ${when}`);
    await openAuction();
    await app.until("the private accounts to be read", () => app.state("backend.privateRead === true"), 400000, 1000);
    const flow = await app.flow();
    equal(`${flow.state} ${flow.error}`, "unknown restored", "what the app says after the start");
    equal(await app.get("liqBidButton", "enabled"), false, "a second bid beside it can be pressed");
    await shot("1-found-again");
    const sent = (await auctionNow()).covered !== left.auction.covered;
    const held = (all) => all.private.reduce((sum, one) => sum + BigInt(one.stablecoins || 0), 0n);
    if (!sent) await same("after the start");
    else {
      // It went out before the app was ended. It must be this one and nobody else's, and then
      // there is no second.
      await app.until("the private account's new state", async () => held(await now()) !== held(left), 300000, 2000);
      const found = await now();
      equal(BigInt(found.auction.covered) - BigInt(left.auction.covered), BigInt(amount), "what was bid meanwhile");
      equal(held(left) - held(found), BigInt(amount), "what the private account paid meanwhile");
      equal(BigInt(found.own) - BigInt(left.own), BigInt(found.auction.sold) - BigInt(left.auction.sold), "collateral received for it");
      equal(found.nonce, left.nonce, "the public account's nonce");
    }
    await app.click("liqFlowStop", 600000);
    await app.gone("liqFlow");
    await app.shown("liqEarlierNotice");
    await shot("2-stopped-waiting");
    if (sent) {
      const says = await app.get("liqEarlierNotice", "message");
      ensure(/may have gone through already|was carried out/.test(says), says);
      console.log("TAKEN UP: it was sent before the app was ended. No second bid.");
      return;
    }
    await same("before the second try");
    await steps["private-bid"]();
    await app.until("the earlier one to be over", () => app.state('backend.earlierTransactions.length === 1 && backend.earlierTransactions[0].settled !== ""'), 300000, 2000);
    await app.click("liqEarlierSeen");
    await app.gone("liqEarlierNotice");
  },
  async "private-bid"() {
    await fillPrivateBid();
    const least = BigInt(await app.get("liqMinimum", 'text.replace(/,/g, "")'));
    const { before, after } = await send("liqBidButton", { proof: true, paid: 0 });
    const got = after.own - before.own;
    console.log(`offered ${amount}, at least ${least}, got ${got}, change ${after["own-stable"] - before["own-stable"]}`);
    ensure(got >= least, "got less than the least");
    await shot("3-done");
  },
  async "private-claim"() {
    await openAuction();
    await app.until("the private accounts to be read", () => app.state("backend.privateRead === true"), 400000, 1000);
    await pickPrivate("liqClaimTo", "collateral");
    await app.holds("liqClaimButton", "enabled", 700000);
    const claim = BigInt(await app.get("liqClaimAmount", "full"));
    const { before, after } = await send("liqClaimButton", { proof: true });
    const held = (all) => all.private.reduce((sum, one) => sum + BigInt(one.collateral || 0), 0n);
    equal(held(after) - held(before), claim, "claimed into the private account");
    await shot("3-done");
  },
};

try {
  await app.open();
  await app.unlock();
  await app.until("the app to have read everything", () => app.caughtUp().then(() => true), 3 * PATIENCE, 1000);
  if ((await app.find("liqFlowDismiss")) !== null) await app.dismiss();
  await paidBy(payer);
  await steps[action]();
  if (app.notes.length > 0) throw new Error(`it went through, but looks wrong: ${app.notes.join("; ")}`);
  console.log(`PASS ${app.name} ${action}`);
} catch (error) {
  console.log(`FAIL ${app.name} ${action}: ${error.message}`);
  await app.shot(`FAIL-${app.name}-${action}`).catch(() => {});
  process.exitCode = 1;
}
app.socket?.destroy();
