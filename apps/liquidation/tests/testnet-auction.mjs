// One step of an auction through the running app, on a network that isn't ours to reset, where a
// block may take minutes:
//
//   testnet-auction.mjs <app> ready                     opens the wallet and waits until all is read
//   testnet-auction.mjs <app> liquidate <loan>          waits until the loan can be liquidated
//   testnet-auction.mjs <app> bid <loan> <amount|rest>
//   testnet-auction.mjs <app> claim <loan>
//   testnet-auction.mjs <app> private-account <loan>          creates one and makes it able to hold the token
//   testnet-auction.mjs <app> private-in|private-out <loan> <amount> [native]
//   testnet-auction.mjs <app> private-bid <loan> <amount>
//   testnet-auction.mjs <app> private-claim <loan>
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
import { App, ensure, equal, network, sleep } from "./app.mjs";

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
const shot = (name) => app.look(`${app.name}-${action}-${name}`);

// Everything private is proven on this machine first. `paid` is how many transactions the public fee
// payer sends: none for what a private account pays for itself.
const PROOF = 4 * 3600 * 1000;
const hidden = () => app.state("backend.privateAccounts");
async function send(button, { proof = false, paid = 1 } = {}) {
  const look = async () => ({ nonce: await patiently(() => chain.nonce(app.who.pay)), ...(await balances()),
    ...(proof ? { private: await hidden() } : {}) });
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
  writeFileSync(file, JSON.stringify(record, (_, value) => (typeof value === "bigint" ? String(value) : value), 1));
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
async function pickPrivate(name) {
  const index = await app.get(name, 'Array.from(model).findIndex(function (row) { return row.indexOf("Private") === 0 })');
  ensure(index >= 0, "no private account to choose");
  await pick(name, index);
  await app.holds(name, 'displayText.indexOf("Private") === 0');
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
    await app.holds("liqClaimButton", "enabled", 300000);
    const claim = BigInt(await app.get("liqClaimAmount", "full"));
    const { before, after } = await send("liqClaimButton");
    const to = app.who.own ? "own" : "chest";
    equal(after[to] - before[to], claim, "claimed on the network");
    await shot("3-done");
  },
  async "private-account"() {
    await openPrivate();
    if ((await app.find("liqPrivateAccount")) === null) {
      await app.click("liqPrivateCreate");
      await app.shown("liqPrivateAccount", 120000);
    }
    await app.holds("liqPrivateSendButton", "enabled", 700000);
    await send("liqPrivateSendButton", { proof: true });
    await shot("3-done");
  },
  async "private-in"() { await move(true); },
  async "private-out"() { await move(false); },
  async "private-bid"() {
    await openAuction();
    await pickPrivate("liqPayFrom");
    await app.type("liqPay", group(amount));
    await app.holds("liqBidButton", "enabled", 700000);
    const least = BigInt(await app.get("liqMinimum", 'text.replace(/,/g, "")'));
    const { before, after } = await send("liqBidButton", { proof: true, paid: 0 });
    const got = after.own - before.own;
    console.log(`offered ${amount}, at least ${least}, got ${got}, change ${after["own-stable"] - before["own-stable"]}`);
    ensure(got >= least, "got less than the least");
    await shot("3-done");
  },
  async "private-claim"() {
    await openAuction();
    await pickPrivate("liqClaimTo");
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
  await steps[action]();
  if (app.notes.length > 0) throw new Error(`it went through, but looks wrong: ${app.notes.join("; ")}`);
  console.log(`PASS ${app.name} ${action}`);
} catch (error) {
  console.log(`FAIL ${app.name} ${action}: ${error.message}`);
  await app.shot(`FAIL-${app.name}-${action}`).catch(() => {});
  process.exitCode = 1;
}
app.socket?.destroy();
