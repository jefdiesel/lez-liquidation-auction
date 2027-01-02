"""python3 -m unittest discover modules/liquidation/bot/tests"""

import importlib.machinery
import importlib.util
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, "..", "liquidation-bot")
CLI = os.path.join(HERE, "..", "..", "cli", "liquidation")
FAKE = os.path.join(HERE, "..", "..", "cli", "tests", "fake_logosctl.py")
DONE, FAILED, USAGE = 0, 1, 2
PAYER, CHEST, PURSE, OTHER = (
    "6YMEjhBqVTMaSRWcmVkLrnHZ22FWEDJEpTeonAg8GKSy", "6cGXszer5keoaWm8Co5G9f4KGBThuGz4NsKTqYij1emg",
    "6URwbPipuA4MJLG7LCRRZuWnms3JZ9cRG3z9indXWz8G", "6gBq2J7rg3x2ic1de6QBSXq5WLfuaLfswGz7tvmKkz6P")
SENDS = ("liquidate", "placeBid", "updatePrice", "claimCollateral", "moveTokens", "prepareHolding",
         "settle", "startAuction", "closeAuction")


def ok(**fields):
    return {"status": "ok", "error": "", **fields}


def error(code, **fields):
    return {"status": "error", "error": code, **fields}


def nonces(block=5, **values):
    return ok(nonces={PAYER: "1", **values}, block=block)


def refused(code):
    return ok(accepted=False, refusals=[{"code": code, "message": ""}])


ONE = 10**27
NOW = 1_000_000_000
SYNCED = ok(scanError="", behind=False, upToDate=True, unchecked=0, scannedTo=9, lastBlock=9)
FEE = {"expected": "10", "held": "40", "maximum": "50", "enforced": True}
# 1.25 collateral for a stablecoin, so a reward of 250 is worth 200.
LIQUIDATION = ok(accepted=True, refusals=[], collateralSeized="5000", reward="250", debtToCover="3800",
                 auctionId="lot", startingPrice=str(ONE * 5 // 4), fee=FEE)
BID = ok(accepted=True, refusals=[], paid="600", collateral="1000", change="0", suggestedMinimum="999", fee=FEE)
APPLIED = ok(transactionStatus="applied", feePaid="9")
REVERTED = ok(transactionStatus="reverted", feePaid="9")
PENDING = ok(transactionStatus="pending", feePaid=None)
SENT = ok(transactionId="aa")
SETTLING = ok(accepted=True, refusals=[], settled="300", badDebtAfter="100", fee=FEE)
STARTING = ok(accepted=True, refusals=[], laterRefusals=[], auctionId="next", fee=FEE)
CLOSING = ok(accepted=True, refusals=[], auctionId="old", fee=FEE)


def loan(name, liquidatable=True, reward="250"):
    return {"positionId": name, "liquidatable": liquidatable, "estimatedReward": reward}


def auction(name, percent, debt="600", status="open"):
    return {"auctionId": name, "status": status, "discount": str(percent * ONE // 100), "debtLeft": debt,
            "price": str(ONE * 4 // 5 * (100 - percent) // 100)}


def sale(name, price, rest="600", status="open", closable=False):
    """A debt or a surplus auction, at a price in hundredths of a protocol token for a stablecoin."""
    return {"auctionId": name, "status": status, "closable": closable, "price": str(price * ONE // 100),
            "costOfRest": {"pay": rest, "collateral": "1"}}


def books(debt=None, surplus=None, can=()):
    """The ledger. `can`: which of settle, startDebt and startSurplus nothing stands against."""
    refusals = {f"{step}Refusals": [] if step in can else [{"code": "auction_open", "message": ""}]
                for step in ("settle", "startDebt", "startSurplus")}
    return {"available": True, "debtAuction": debt, "surplusAuction": surplus, **refusals}


def overview(loans=(), auctions=(), age=0, coverage="complete", blockers=(), system=None):
    """Ages in parts of a hundred of the price's 1,000,000 ms."""
    return ok(coverage=coverage, unlistedDebt="0", loans=list(loans), auctions=list(auctions), system=system,
              chainTime=str(NOW), deployment={
                  "blockers": [{"code": code, "message": ""} for code in blockers],
                  "startingPrice": str(ONE * 5 // 4), "maximumPriceAgeMilliseconds": "1000000",
                  "price": {"timestamp": str(NOW - age * 10_000)}})


def price(age=60, recorded=None, moved=0, accepted=True, code="record_first"):
    """The preview of a publication. `recorded` and `moved`: that many ms ago."""
    return ok(accepted=accepted, refusals=[] if accepted else [{"code": code, "message": ""}],
              chainTime=str(NOW), publishedAt=str(NOW - age * 10_000), fee=FEE,
              recordedAt=None if recorded is None else str(NOW - recorded),
              sourceUpdatedAt=None if moved is None else str(NOW - moved))


class Bot(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name
        self.path = os.path.join(self.folder, "module.json")
        self.state = os.path.join(self.folder, "state")
        self.config = os.path.join(self.folder, "bot.json")
        self.environment = {**os.environ, "FAKE_LOGOSCTL": self.path, "HOME": self.folder}
        self.settings()

    def settings(self, **more):
        values = {"payer": PAYER, "reward_to": CHEST, "fee_per_transaction": "50", "fee_per_day": "1000",
                  "fee_token_value": "1", "margin": "10", "seconds_between_rounds": 1, **more}
        with open(self.config, "w", encoding="utf-8") as file:
            json.dump({name: value for name, value in values.items() if value is not None}, file)

    def bidding(self, **more):
        self.settings(bid=True, bidder=PURSE, collateral_to=CHEST, minimum_discount_percent="5",
                      pay_per_transaction="700", pay_per_day="1000", pay_in_total="1500", **more)

    def answers(self, view=None, **answers):
        view = view or overview()
        answers = {"sync": [SYNCED], "overview": [view], "deployment": [view], "accountNonces": [nonces()], **answers}
        answers = {method: given if isinstance(given, list) else [given] for method, given in answers.items()}
        with open(self.path, "w", encoding="utf-8") as file:
            json.dump({"answers": answers, "calls": []}, file)

    def calls(self, *methods):
        with open(self.path, encoding="utf-8") as file:
            return [call for call in json.load(file)["calls"] if not methods or call[0] in methods]

    def sends(self):
        return [call[0] for call in self.calls(*SENDS)]

    def command(self, *arguments):
        return [sys.executable, TOOL, "--logosctl", FAKE, "--state", self.state, "--config", self.config, *arguments]

    def run_tool(self, *arguments, code=DONE, once=True):
        run = subprocess.run(self.command(*(["--once"] if once else []), *arguments), capture_output=True,
                             text=True, check=False, env=self.environment, timeout=60)
        self.assertEqual(run.returncode, code, run.stdout + run.stderr)
        self.assertNotIn("Traceback", run.stderr)
        return run.stdout + run.stderr

    def send(self, **options):
        return self.run_tool("--send", **options)

    def file(self, name):
        try:
            with open(os.path.join(self.state, name), encoding="utf-8") as file:
                return json.load(file)
        except FileNotFoundError:
            return None

    def note(self):
        return self.file("last-transaction.json")

    def ledger(self, **values):
        os.makedirs(self.state, exist_ok=True)
        with open(os.path.join(self.state, "bot-ledger.json"), "w", encoding="utf-8") as file:
            json.dump({"entries": [], "paid": "0", "reverts": 0, **values}, file)

    def spent(self, fee="0", pay="0", ago=0, **more):
        return {"id": "x", "at": time.time() - ago, "kind": "bid", "fee": fee, "pay": pay, **more}

    # ── Dry runs ──

    def test_a_dry_run_says_what_it_would_do_and_sends_nothing(self):
        self.bidding()
        self.answers(overview([loan("debtor")], [auction("lot", 9)], age=60),
                     previewUpdatePrice=price(recorded=10), previewLiquidate=LIQUIDATION, previewBid=BID,
                     tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": "5000"}]))
        shown = self.run_tool()
        for text in ("Dry run: nothing is sent", "Would publish the price, for a fee of 10, 50 at most",
                     "Would liquidate debtor, debt 3800, for a reward of 250", "Would bid 600 in lot"):
            self.assertIn(text, shown)
        self.assertEqual(self.sends(), [])
        self.assertFalse(os.path.exists(self.state))
        # It leaves the note of a transaction alone, and may run beside a bot that sends.
        os.makedirs(self.state)
        with open(os.path.join(self.state, "last-transaction.json"), "w", encoding="utf-8") as file:
            json.dump({"id": "1", "kind": "bid", "nonces": {}}, file)
        self.assertIn("A dry run leaves it alone", self.run_tool())
        self.assertEqual(self.calls("transactionStatus"), [])
        self.assertIsNotNone(self.note())

    # ── Settings ──

    def test_settings_that_are_wrong_or_missing_stop_it_at_once(self):
        self.answers()
        for wrong, text in (({"fee_per_dya": "1"}, "no such setting: fee_per_dya"),
                            ({"fee_per_day": None}, "fee_per_day is missing"),
                            ({"margin": None}, "margin is missing"),
                            ({"fee_token_value": None}, "fee_token_value is missing"),
                            ({"reward_to": None}, "reward_to is missing"),
                            ({"payer": "51" * 32}, "payer must be an account id"),
                            ({"payer": PAYER[:-4]}, "payer must be an account id"),
                            ({"fee_per_day": "-1"}, "fee_per_day must be a whole number"),
                            ({"fee_per_day": 1.5}, "fee_per_day must be a whole number"),
                            ({"fee_per_day": True}, "fee_per_day must be a whole number"),
                            ({"fee_token_value": "nan"}, "fee_token_value must be a decimal number"),
                            ({"fee_token_value": 0.1}, "fee_token_value must be a decimal number"),
                            ({"bid": "no"}, "bid must be true or false"),
                            ({"reverts_before_stop": 0}, "reverts_before_stop must be"),
                            ({"refresh_price_at_percent": 100}, "refresh_price_at_percent must be"),
                            ({"bid_for_debt": True, "bidder": PURSE}, "bid_for_debt needs protocol_account, prot"),
                            ({"bid_for_surplus": True, "bidder": PURSE}, "bid_for_surplus needs protocol_account"),
                            ({"keep_ledger": True}, "keep_ledger needs settle_at_least"),
                            ({"protocol_token_value": "0"}, "protocol_token_value must be a decimal number above 0"),
                            ({"bid": True, "bidder": PURSE}, "bid needs collateral_to, minimum_discount")):
            self.settings(**wrong)
            self.assertIn(text, self.run_tool(code=USAGE))
        with open(self.config, "w", encoding="utf-8") as file:
            file.write("{")
        self.assertIn("is not JSON", self.run_tool(code=USAGE))
        self.assertEqual(self.calls(), [])

    def test_accounts_that_no_bid_can_have_stop_it_at_once(self):
        self.answers()
        limits = {name: "1" for name in ("pay_per_transaction", "pay_per_day", "pay_in_total",
                                         "protocol_tokens_per_transaction", "protocol_tokens_per_day",
                                         "protocol_tokens_in_total", "protocol_token_value")}
        common = {**limits, "minimum_discount_percent": "5", "bidder": PURSE}
        for wrong, text in (({"bid": True, "collateral_to": PURSE}, "another account in collateral_to than in bidder"),
                            ({"bid": True, "collateral_to": PAYER, "change_to": PAYER}, "in collateral_to than in change_to"),
                            ({"bid_for_debt": True, "protocol_account": PURSE}, "in protocol_account than in bidder"),
                            ({"bid_for_debt": True, "protocol_account": PAYER, "change_to": PAYER},
                             "in protocol_account than in change_to"),
                            ({"bid_for_surplus": True, "protocol_account": PURSE}, "in protocol_account than in bidder")):
            self.settings(**common, **wrong)
            self.assertIn(text, self.run_tool(code=USAGE))
        self.assertEqual(self.calls(), [])

    # ── When it does nothing ──

    def test_one_private_loan_or_a_flood_of_names_stops_nothing(self):
        # The debt of a private loan is never listed, and anybody can have one.
        for coverage in ("debt_unlisted", "several_blocks", "accounts_unread", "accounts_unchecked", "scanning"):
            view = overview([loan("debtor")], coverage=coverage)
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT, sync={**SYNCED, "upToDate": False})
            self.assertIn(f"The list lacks something: {coverage}", self.send())
            self.assertEqual(self.sends(), ["liquidate"])
            self.assertEqual(len(self.calls("sync")), 1)
            os.unlink(os.path.join(self.state, "last-transaction.json"))

    def test_the_price_is_kept_going_without_any_list(self):
        stale = overview(age=60, blockers=["price_stale"])
        for broken in ({"sync": error("sequencer_unreachable")}, {"overview": error("not_scanned_yet")},
                       {"overview": overview(coverage="node_behind")}):
            self.answers(stale, previewUpdatePrice=price(recorded=10), updatePrice=SENT, **broken)
            self.send()
            self.assertEqual(self.sends(), ["updatePrice"])
            os.unlink(os.path.join(self.state, "last-transaction.json"))

    def test_a_block_that_cannot_be_read_does_not_hold_up_what_is_known(self):
        self.answers(overview([loan("debtor")]), sync=error("block_unavailable"), previewLiquidate=LIQUIDATION,
                     liquidate=SENT)
        self.assertIn("block_unavailable", self.send())
        self.assertEqual(self.sends(), ["liquidate"])
        # It isn't tried again for each duty.
        self.assertEqual(len(self.calls("sync")), 1)

    def test_an_old_list_is_not_acted_on(self):
        self.answers(overview([loan("debtor")], coverage="node_behind"), previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("The node is behind", self.send())
        self.assertEqual(self.sends(), [])

    def test_a_network_that_does_not_answer_is_asked_again_and_not_sent_to(self):
        self.answers(sync="silence", overview="silence", deployment="silence", previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("no_answer", self.send(code=FAILED))
        self.assertEqual(self.sends(), [])

    # ── The price ──

    def test_the_price_is_left_alone_while_it_is_young(self):
        self.answers(overview(age=49))
        self.send()
        self.assertEqual(self.calls("previewUpdatePrice"), [])

    def test_an_old_price_is_recorded_and_then_published(self):
        view = overview(age=50)
        self.answers(view, previewUpdatePrice=[price(50, recorded=600_000), price()], updatePrice=SENT)
        self.assertIn("Sent: record the price", self.send())
        self.assertEqual(self.calls("updatePrice"), [["updatePrice", {
            "step": "record", "feePayerId": PAYER, "agreed": {"maximumFee": "50"}}]])
        # Settled first, and only then the next one.
        self.answers(view, transactionStatus=APPLIED)
        self.assertIn("Done: record the price (aa). Fee paid: 9.", self.send())
        self.assertEqual(self.sends(), [])
        self.answers(view, previewUpdatePrice=price(50, recorded=5_000), updatePrice=SENT)
        self.assertIn("Sent: publish the price", self.send())
        self.assertEqual(self.calls("updatePrice")[0][1]["step"], "publish")

    def test_a_record_that_is_too_old_to_publish_is_made_again(self):
        self.answers(overview(age=60), previewUpdatePrice=[
            price(recorded=90_000, accepted=False), price(recorded=90_000, accepted=False), price()], updatePrice=SENT)
        self.assertIn("Sent: record the price", self.send())

    def test_a_feed_left_alone_for_longer_than_its_window_takes_two_records(self):
        # The first record replaces the only one there was, so there is nothing to average yet.
        few = {"accepted": False, "code": "too_few_records"}
        view, sent = overview(age=99, blockers=["price_stale"]), []
        for state in ([price(99, recorded=990_000, **few), price()],
                      [price(99, recorded=32_000, **few), price(99, recorded=32_000, **few), price()],
                      [price(99, recorded=15_000)]):
            self.answers(view, previewUpdatePrice=state, updatePrice=SENT)
            self.send()
            sent += [call[1]["step"] for call in self.calls("updatePrice")]
            self.answers(view, transactionStatus=APPLIED)
            self.send()
        self.assertEqual(sent, ["record", "record", "publish"])

    def test_records_that_can_never_be_published_end(self):
        entry = {"published": NOW - 600_000, "fee": "9"}
        self.ledger(entries=[self.spent(**entry)] * 3)
        self.answers(overview([loan("debtor")], age=60), previewUpdatePrice=price(accepted=False, recorded=90_000),
                     updatePrice=SENT, previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("still can't be published after 3 records", self.send())
        # It doesn't hold up the liquidation.
        self.assertEqual(self.sends(), ["liquidate"])

    def test_only_records_that_were_sent_count_as_tries(self):
        view = overview(age=60)
        for _ in range(4):
            self.answers(view, previewUpdatePrice=price(recorded=600_001), updatePrice=error("wallet_submission_failed"))
            self.assertIn("Not sent: record the price", self.send())
            self.assertEqual(self.sends(), ["updatePrice"])
        self.assertEqual(self.file("bot-ledger.json")["entries"], [])
        self.assertIsNone(self.note())

    def test_a_dead_source_is_not_made_to_look_alive(self):
        for moved, text in ((None, "never moved"), (86_400_001, "hasn't moved for more than 86400 s")):
            self.answers(overview(age=99), previewUpdatePrice=price(99, recorded=10, moved=moved), updatePrice=SENT)
            self.assertIn(text, self.send())
            self.assertEqual(self.sends(), [])
        self.settings(maximum_source_age_seconds=0)
        self.answers(overview(age=99), previewUpdatePrice=price(99, recorded=10, moved=None), updatePrice=SENT)
        self.send()
        self.assertEqual(self.sends(), ["updatePrice"])

    def test_it_can_record_regularly_and_leave_the_price_to_others(self):
        self.settings(record_every_seconds=60)
        self.answers(overview(age=1), previewUpdatePrice=price(1, recorded=59_000), updatePrice=SENT)
        self.send()
        self.assertEqual(self.sends(), [])
        self.answers(overview(age=1), previewUpdatePrice=price(1, recorded=60_000), updatePrice=SENT)
        self.assertIn("Sent: record the price", self.send())
        self.settings(keep_price=False)
        self.answers(overview(age=99), transactionStatus=APPLIED)
        self.send()
        self.send()
        self.assertEqual(self.calls("previewUpdatePrice"), [])

    def test_a_module_without_the_window_says_so_and_still_liquidates(self):
        self.answers(overview([loan("debtor")], age=60), previewUpdatePrice=error("price_window_missing"),
                     previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("LIQUIDATION_PRICE_WINDOW_MS", self.send())
        self.assertEqual(self.sends(), ["liquidate"])

    # ── Liquidations ──

    def test_the_riskiest_loan_is_liquidated_with_what_the_preview_said(self):
        self.answers(overview([loan("first"), loan("second"), loan("safe", False)]),
                     previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("Sent: liquidate first", self.send())
        self.assertEqual(self.calls("liquidate"), [["liquidate", {
            "positionId": "first", "rewardToId": CHEST, "feePayerId": PAYER,
            "agreed": {"auctionId": "lot", "reward": "250", "maximumFee": "50"}}]])
        self.assertEqual(len(self.calls("previewLiquidate")), 1)
        self.assertEqual(self.file("bot-ledger.json")["entries"][0]["fee"], "50")
        # What it did cost takes the place of the most.
        self.answers(transactionStatus=APPLIED)
        self.send()
        self.assertEqual(self.file("bot-ledger.json")["entries"][0]["fee"], "9")
        self.assertIsNone(self.note())

    def test_a_loan_that_is_refused_does_not_hold_up_the_next(self):
        self.answers(overview([loan("first"), loan("second")]),
                     previewLiquidate=[refused("position_healthy"), LIQUIDATION], liquidate=SENT)
        shown = self.send()
        self.assertIn("Not now: liquidating first. position_healthy", shown)
        self.assertIn("Sent: liquidate second", shown)
        # Nor does one that the module refuses at the last moment.
        os.unlink(os.path.join(self.state, "last-transaction.json"))
        self.answers(overview([loan("first"), loan("second")]), previewLiquidate=LIQUIDATION,
                     liquidate=[error("preview_changed", refusals=[]), SENT])
        shown = self.send()
        self.assertIn("Not sent: liquidate first", shown)
        self.assertIn("Sent: liquidate second", shown)
        self.assertEqual([entry["fee"] for entry in self.file("bot-ledger.json")["entries"]], ["50", "50"])

    def test_a_reward_must_be_worth_the_fee_and_the_margin(self):
        # 200 stablecoins, for a fee of 50 at most.
        for value, margin, sent in (("1", "150", 1), ("1", "151", 0), ("3.8", "10", 1), ("3.81", "10", 0)):
            self.settings(fee_token_value=value, margin=margin)
            self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate=SENT)
            shown = self.send()
            self.assertEqual(len(self.sends()), sent, shown)
            if sent:
                os.unlink(os.path.join(self.state, "last-transaction.json"))
            else:
                self.assertIn("Not worth it", shown)

    def test_a_reward_is_priced_by_the_feed_and_the_fee_by_its_own_token(self):
        # The same 250 collateral and the same fee of 50 at most: only what the two tokens are worth differs.
        for starting, value, sent in ((5, "1", 1), (20, "1", 0), (20, "0.5", 1), (5, "4", 0), (1, "4", 1)):
            self.settings(fee_token_value=value)
            preview = {**LIQUIDATION, "startingPrice": str(ONE * starting // 4)}
            self.answers(overview([loan("debtor", reward="999999")]), previewLiquidate=preview, liquidate=SENT)
            shown = self.send()
            self.assertEqual(len(self.sends()), sent, shown)
            if sent:
                os.unlink(os.path.join(self.state, "last-transaction.json"))

    def test_hundreds_of_tiny_loans_cost_no_preview_each(self):
        dust = [loan(f"dust{number}", reward="10") for number in range(150)]
        self.answers(overview([*dust, loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("Sent: liquidate debtor", self.send())
        self.assertEqual(len(self.calls("previewLiquidate")), 1)

    def test_one_high_fee_is_forgotten_after_a_while(self):
        loader = importlib.machinery.SourceFileLoader("liquidation_bot", TOOL)
        tool = importlib.util.module_from_spec(importlib.util.spec_from_loader("liquidation_bot", loader))
        sys.dont_write_bytecode = True
        loader.exec_module(tool)
        bot = tool.Bot.__new__(tool.Bot)
        for ago, usual in ((0, 100), (599, 100), (601, 0)):
            bot.usual = {"liquidate": (100, time.time() - ago)}
            self.assertEqual(bot.usual_fee("liquidate"), usual)
        self.assertEqual(bot.usual_fee("bid"), 0)

    def test_a_loan_whose_price_came_too_late_to_be_read_waits_for_the_next_round(self):
        self.answers(overview([loan("first"), loan("second")]), liquidate=SENT,
                     previewLiquidate=[{**LIQUIDATION, "startingPrice": None}, LIQUIDATION])
        self.assertIn("Sent: liquidate second", self.send())

    def test_nothing_is_liquidated_while_the_chain_takes_none(self):
        self.answers(overview([loan("debtor")], blockers=["price_stale"]))
        self.assertIn("No loan can be liquidated now: price_stale", self.send())
        self.settings(liquidate=False, reward_to=None)
        self.answers(overview([loan("debtor")]))
        self.send()
        self.assertEqual(self.calls("previewLiquidate"), [])

    def test_a_private_payer_is_not_used(self):
        self.answers(overview([loan("debtor")]), liquidate=SENT,
                     previewLiquidate={**LIQUIDATION, "fee": {**FEE, "enforced": False}})
        self.assertIn("public accounts only", self.send())
        self.assertEqual(self.sends(), [])

    # ── Limits ──

    def test_no_fee_goes_over_a_limit(self):
        view = overview([loan("debtor")])
        for limits, spent, agreed in (({"fee_per_transaction": "39"}, "0", None),
                                      ({"fee_per_transaction": "45"}, "0", "45"),
                                      ({"fee_per_day": "100"}, "61", None),
                                      ({"fee_per_day": "100"}, "58", "42"),
                                      ({"fee_per_day": "100"}, "200", None)):
            self.settings(**limits)
            self.ledger(entries=[self.spent(spent)])
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
            shown = self.send()
            if agreed is None:
                self.assertIn("Over a limit", shown)
                self.assertEqual(self.sends(), [])
            else:
                self.assertEqual(self.calls("liquidate")[0][1]["agreed"]["maximumFee"], agreed)
                os.unlink(os.path.join(self.state, "last-transaction.json"))
        # Yesterday's are forgotten.
        self.ledger(entries=[self.spent("100", ago=86_401)])
        self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.send()
        self.assertEqual(self.sends(), ["liquidate"])

    def test_keeping_the_price_going_leaves_fees_for_liquidations(self):
        self.ledger(entries=[self.spent("470", kind="price")])
        self.answers(overview([loan("debtor")], age=60), previewUpdatePrice=price(recorded=10), updatePrice=SENT,
                     previewLiquidate=LIQUIDATION, liquidate=SENT)
        # 30 of its half of the 1000 are left.
        self.assertIn("Over a limit: publish the price", self.send())
        self.assertEqual(self.sends(), ["liquidate"])
        os.unlink(os.path.join(self.state, "last-transaction.json"))
        self.settings(price_fee_per_day="520")
        self.ledger(entries=[self.spent("470", kind="price")])
        self.answers(overview(age=60), previewUpdatePrice=price(recorded=10), updatePrice=SENT)
        self.send()
        self.assertEqual(self.sends(), ["updatePrice"])

    def test_it_does_not_run_without_knowing_what_was_spent(self):
        self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate=SENT)
        os.makedirs(self.state)
        for broken in ("{", "[]", '{"entries": []}', '{"entries": [{"fee": "-5"}], "paid": "0", "reverts": 0}'):
            with open(os.path.join(self.state, "bot-ledger.json"), "w", encoding="utf-8") as file:
                file.write(broken)
            self.assertIn("what was spent today isn't known", self.send(code=FAILED))
        self.assertEqual(self.calls(), [])

    # ── Bids ──

    def test_bids_are_off_until_they_are_switched_on(self):
        self.answers(overview(auctions=[auction("lot", 50)]))
        self.send()
        self.assertEqual(self.calls("previewBid", "tokenHoldings"), [])

    def test_a_bid_is_for_the_best_discount_within_every_limit(self):
        view = overview(auctions=[auction("small", 6), auction("best", 9), auction("under", 4),
                                  auction("over", 50, status="claimable")])
        for spent, total, balance, debt, pay in (("0", "0", "5000", "600", "600"),
                                                 ("0", "0", "5000", "9999", "700"),
                                                 ("900", "900", "5000", "9999", "100"),
                                                 ("0", "1300", "5000", "9999", "200"),
                                                 ("0", "0", "30", "9999", "30")):
            self.bidding()
            self.ledger(entries=[self.spent(pay=spent)], paid=total)
            view["auctions"][1]["debtLeft"] = debt
            self.answers(view, previewBid=BID, placeBid=SENT, accountNonces=nonces(**{PURSE: "2"}),
                         tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": balance}]))
            self.send()
            self.assertEqual(self.calls("placeBid"), [["placeBid", {
                "auctionId": "best", "bidderId": PURSE, "pay": pay, "collateralToId": CHEST, "feePayerId": PAYER,
                "minimumCollateral": "999", "agreed": {"maximumFee": "50"}}]])
            self.assertEqual(self.file("bot-ledger.json")["paid"], str(int(total) + int(pay)))
            os.unlink(os.path.join(self.state, "last-transaction.json"))

    def test_no_bid_without_money_a_limit_left_or_a_gain(self):
        self.bidding()
        view = overview(auctions=[auction("lot", 9)])
        rich = ok(stablecoins=[{"id": PURSE, "balance": "5000"}])
        for spent, total, holding in (("1000", "1000", rich), ("0", "1500", rich), ("0", "0", ok(stablecoins=[]))):
            self.ledger(entries=[self.spent(pay=spent)], paid=total)
            self.answers(view, previewBid=BID, placeBid=SENT, tokenHoldings=holding)
            self.assertIn("No bids", self.send())
            self.assertEqual(self.sends(), [])
        self.ledger()
        # 825 collateral is worth 660 by the feed: a gain of 60, the fee and the margin. One less isn't.
        for collateral, sent in (("825", 1), ("824", 0)):
            self.answers(view, previewBid={**BID, "collateral": collateral}, placeBid=SENT, tokenHoldings=rich)
            shown = self.send()
            self.assertEqual(len(self.sends()), sent, shown)
            if sent:
                os.unlink(os.path.join(self.state, "last-transaction.json"))

    def test_a_discount_on_a_price_from_before_a_crash_is_no_bargain(self):
        # 10 % under the opening price buys 1000 collateral for 720. It is worth 800 by that price, and
        # 560 after a fall of 30 %.
        self.bidding()
        rich = ok(stablecoins=[{"id": PURSE, "balance": "5000"}])
        bid = {**BID, "paid": "720"}
        for percent, sent in ((100, 1), (70, 0)):
            view = overview(auctions=[auction("lot", 10)])
            view["deployment"]["startingPrice"] = str(ONE * 5 // 4 * 100 // percent)
            self.answers(view, previewBid=bid, placeBid=SENT, tokenHoldings=rich)
            shown = self.send()
            self.assertEqual(len(self.sends()), sent, shown)
            if sent:
                os.unlink(os.path.join(self.state, "last-transaction.json"))
        self.assertIn("Not worth it: bid", shown)
        # And without a price that counts, no bid at all.
        self.answers(overview(auctions=[auction("lot", 10)], blockers=["price_stale"]), previewBid=bid,
                     placeBid=SENT, tokenHoldings=rich)
        self.send()
        self.assertEqual(self.sends(), [])

    def test_a_price_that_fell_since_the_opening_can_eat_the_discount(self):
        # 10 % under the opening price. The feed fell by 9 % since, which leaves about 1 %.
        self.bidding()
        rich = ok(stablecoins=[{"id": PURSE, "balance": "50000"}])
        for percent, sent in ((95, 1), (91, 0)):
            view = overview(auctions=[auction("lot", 10), auction("better", 5)])
            # It opened after the fall, at a lower price.
            view["auctions"][1]["price"] = str(ONE // 2)
            view["deployment"]["startingPrice"] = str(ONE * 5 // 4 * 100 // percent)
            good = {**BID, "paid": "600", "collateral": "1000"}
            self.answers(view, previewBid=[{**BID, "paid": "7200", "collateral": "10000"}, good], placeBid=SENT,
                         tokenHoldings=rich)
            shown = self.send()
            self.assertEqual(self.calls("placeBid")[0][1]["auctionId"], "lot" if sent else "better", shown)
            self.forget()
        self.assertIn("Not worth it: bidding in lot", shown)

    def test_bids_go_on_while_the_stablecoin_is_frozen(self):
        self.bidding()
        self.answers(overview([loan("debtor")], [auction("lot", 9)], blockers=["protocol_frozen"]), previewBid=BID,
                     placeBid=SENT, tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": "5000"}]))
        self.assertIn("No loan can be liquidated now: protocol_frozen", self.send())
        self.assertEqual(self.sends(), ["placeBid"])

    def test_hundreds_of_leftover_auctions_cost_no_preview_each(self):
        self.bidding()
        dust = [auction(f"dust{number}", 20, debt="1") for number in range(150)]
        self.answers(overview(auctions=[*dust, auction("lot", 15)]), placeBid=SENT,
                     previewBid=[{**BID, "paid": "1", "collateral": "2"}, BID],
                     tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": "5000"}]))
        self.assertIn("Sent: bid 600 in lot", self.send())
        self.assertEqual(len(self.calls("previewBid")), 2)

    def test_after_a_bid_the_node_had_no_other_goes_out_in_that_round(self):
        self.bidding()
        refused_late = error("refused", refusals=[{"code": "fee_payer_short", "message": ""}], handedOver=True)
        self.answers(overview(auctions=[auction("one", 9), auction("two", 9)]), previewBid=BID, placeBid=refused_late,
                     tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": "5000"}]))
        self.send()
        self.assertEqual(self.sends(), ["placeBid"])

    def test_the_word_of_the_node_gives_no_bid_back_to_the_limits(self):
        self.bidding()
        self.answers(overview(auctions=[auction("lot", 9)]), previewBid=BID, placeBid=SENT,
                     tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": "5000"}]))
        self.send()
        self.answers(transactionStatus=REVERTED)
        self.send()
        ledger = self.file("bot-ledger.json")
        self.assertEqual((ledger["paid"], ledger["entries"][0]["pay"], ledger["entries"][0]["fee"]), ("600", "600", "9"))
        # Nor does a refusal by the node, after it had the signed transaction. One before that does.
        for handed, paid in (({"handedOver": True}, "600"), ({}, "0")):
            self.ledger()
            self.answers(overview(auctions=[auction("lot", 9)]), previewBid=BID,
                         placeBid=error("refused", refusals=[{"code": "fee_payer_short", "message": ""}], **handed),
                         tokenHoldings=ok(stablecoins=[{"id": PURSE, "balance": "5000"}]))
            self.assertIn(f"Not {'taken' if handed else 'sent'}: bid 600", self.send())
            self.assertIsNone(self.note())
            self.assertEqual(self.file("bot-ledger.json")["paid"], paid)

    # ── The auctions of debt and surplus ──

    HELD = ok(stablecoins=[{"id": PURSE, "balance": "5000"}], protocolTokens=[{"id": CHEST, "balance": "5000"}])

    def in_system(self, **more):
        """A protocol token is worth half a stablecoin here."""
        self.settings(bidder=PURSE, protocol_account=CHEST, protocol_token_value="0.5", minimum_discount_percent="20",
                      pay_per_transaction="700", pay_per_day="1000", pay_in_total="1500",
                      protocol_tokens_per_transaction="800", protocol_tokens_per_day="900",
                      protocol_tokens_in_total="2000", settle_at_least="200", reward_to=OTHER, **more)

    def forget(self):
        os.unlink(os.path.join(self.state, "last-transaction.json"))

    def test_the_ledger_and_its_auctions_are_left_alone_until_switched_on(self):
        self.answers(overview(system=books(sale("d", 9_000), sale("s", 1, closable=True),
                                           can=("settle", "startDebt", "startSurplus"))))
        self.send()
        self.assertEqual(self.calls("previewBid", "tokenHoldings", "previewSettle", "previewStartAuction",
                                    "previewCloseAuction"), [])

    def test_a_deployment_without_a_ledger_has_none_of_it(self):
        self.in_system(bid_for_debt=True, bid_for_surplus=True, keep_ledger=True)
        for system in (None, {"available": False, "reason": "no_ledger"}):
            self.answers(overview([loan("debtor")], system=system), previewLiquidate=LIQUIDATION, liquidate=SENT)
            self.send()
            self.assertEqual(self.sends(), ["liquidate"])
            self.forget()
            self.answers(overview(system=system))
            self.assertIn("has no ledger", self.send())
            self.assertEqual(self.sends(), [])

    def test_bad_debt_is_covered_when_the_new_tokens_are_worth_enough_more(self):
        self.in_system(bid_for_debt=True)
        # 2.5 tokens are worth 1.25: what is paid is 20 % less. A stale feed has no part in it.
        for price, sent in ((249, []), (250, ["placeBid"])):
            self.answers(overview(system=books(debt=sale("d", price, rest="9999")), blockers=["price_stale"]),
                         previewBid={**BID, "paid": "700", "collateral": "1750"}, placeBid=SENT, tokenHoldings=self.HELD)
            shown = self.send()
            self.assertEqual(self.sends(), sent, shown)
        self.assertIn("Sent: bid 700 stablecoins in debt auction d for 1750 protocol tokens", shown)
        self.assertEqual(self.calls("placeBid"), [["placeBid", {
            "auctionId": "d", "bidderId": PURSE, "pay": "700", "collateralToId": CHEST, "feePayerId": PAYER,
            "minimumCollateral": "999", "agreed": {"maximumFee": "50"}}]])
        ledger = self.file("bot-ledger.json")
        self.assertEqual((ledger["paid"], ledger["paidTokens"]), ("700", "0"))

    def test_surplus_is_bought_with_protocol_tokens_and_their_own_limits(self):
        # 1.6 tokens cost 0.8 stablecoins. What was paid in stablecoins doesn't count here.
        for spent, total, rest, pay in (("0", "0", "600", "600"), ("0", "0", "9999", "800"),
                                        ("500", "500", "9999", "400"), ("0", "1900", "9999", "100")):
            self.in_system(bid_for_surplus=True)
            self.ledger(entries=[self.spent(pay="1000", tokens=spent)], paid="1500", paidTokens=total)
            self.answers(overview(system=books(surplus=sale("s", 160, rest=rest))), placeBid=SENT,
                         previewBid={**BID, "paid": "100", "collateral": "1000"}, tokenHoldings=self.HELD)
            shown = self.send()
            self.assertEqual(self.calls("placeBid"), [["placeBid", {
                "auctionId": "s", "bidderId": CHEST, "pay": pay, "collateralToId": PURSE, "feePayerId": PAYER,
                "minimumCollateral": "999", "agreed": {"maximumFee": "50"}}]], shown)
            ledger = self.file("bot-ledger.json")
            self.assertEqual((ledger["paid"], ledger["paidTokens"]), ("1500", str(int(total) + int(pay))))
            self.forget()
        self.answers(overview(system=books(surplus=sale("s", 161))), tokenHoldings=self.HELD)
        self.send()
        self.assertEqual(self.calls("previewBid"), [])

    def test_no_system_bid_without_a_gain_money_or_a_limit_left(self):
        self.in_system(bid_for_debt=True, bid_for_surplus=True)
        # A gain of 60 pays for the fee of 50 and the margin of 10.
        for kind, got, sent in (("debt", "1320", 1), ("debt", "1319", 0), ("surplus", "360", 1), ("surplus", "359", 0)):
            self.ledger()
            view = overview(system=books(**{kind: sale("x", 9_000 if kind == "debt" else 1)}))
            self.answers(view, previewBid={**BID, "paid": "600", "collateral": got}, placeBid=SENT,
                         tokenHoldings=self.HELD)
            shown = self.send()
            self.assertEqual(len(self.sends()), sent, shown)
            if sent:
                self.forget()
        both = overview(system=books(sale("d", 9_000), sale("s", 1)))
        for spent, holdings in ((self.spent(pay="1000", tokens="900"), self.HELD),
                                (self.spent(), ok(stablecoins=[], protocolTokens=[]))):
            self.ledger(entries=[spent])
            self.answers(both, previewBid=BID, placeBid=SENT, tokenHoldings=holdings)
            shown = self.send()
            self.assertIn("No bids for debt: the account has no stablecoins", shown)
            self.assertIn("No bids for surplus: the account has no protocol tokens", shown)
            self.assertEqual(self.sends(), [])

    def test_a_rest_that_buys_nothing_stops_neither_the_bot_nor_its_other_bids(self):
        self.in_system(bid_for_debt=True, bid_for_surplus=True)
        last_unit = {**sale("d", 9_000), "costOfRest": None}
        self.answers(overview(system=books(last_unit, sale("s", 1))), placeBid=SENT, tokenHoldings=self.HELD,
                     previewBid={**BID, "paid": "100", "collateral": "1000"})
        self.assertIn("What is left of debt auction d buys nothing", self.send())
        self.assertEqual(self.calls("placeBid")[0][1]["auctionId"], "s")

    def test_an_auction_that_is_over_gets_no_bid_and_is_not_closed(self):
        self.in_system(bid_for_debt=True, bid_for_surplus=True, keep_ledger=True)
        self.answers(overview(system=books(sale("d", 9_000, status="covered"), sale("s", 1, status="closed"))),
                     tokenHoldings=self.HELD)
        self.send()
        self.assertEqual(self.calls("previewBid", "previewCloseAuction"), [])

    def test_the_ledger_is_kept_in_order(self):
        self.in_system(keep_ledger=True)
        everything = ("settle", "startDebt", "startSurplus")
        for system, method, request, text in (
                (books(sale("old", 400, closable=True), can=everything), "closeAuction",
                 {"auctionId": "old", "agreed": {"auctionId": "old", "maximumFee": "50"}}, "close debt auction old"),
                (books(can=everything), "startAuction",
                 {"kind": "debt", "agreed": {"auctionId": "next", "maximumFee": "50"}}, "start a debt auction"),
                (books(can=("settle", "startSurplus")), "settle",
                 {"agreed": {"maximumFee": "50"}}, "settle bad debt with surplus: 300, which leaves 100"),
                (books(can=("startSurplus",)), "startAuction",
                 {"kind": "surplus", "agreed": {"auctionId": "next", "maximumFee": "50"}}, "start a surplus auction")):
            self.answers(overview(system=system), previewSettle=SETTLING, previewStartAuction=STARTING,
                         previewCloseAuction=CLOSING, settle=SENT, startAuction=SENT, closeAuction=SENT)
            self.assertIn(f"Sent: {text}", self.send())
            self.assertEqual(self.calls(*SENDS), [[method, {"feePayerId": PAYER, **request}]])
            self.forget()

    def test_a_dry_run_says_the_steps_of_the_ledger_and_sends_none(self):
        self.in_system(keep_ledger=True, bid_for_debt=True)
        self.answers(overview(system=books(sale("d", 400, closable=True), can=("settle",))), previewSettle=SETTLING,
                     previewCloseAuction=CLOSING, previewBid={**BID, "collateral": "2400"}, tokenHoldings=self.HELD)
        shown = self.run_tool()
        for text in ("Would bid 600 stablecoins in debt auction d", "Would close debt auction d",
                     "Would settle bad debt with surplus: 300"):
            self.assertIn(text, shown)
        self.assertEqual(self.sends(), [])
        self.assertFalse(os.path.exists(self.state))

    def test_crumbs_are_not_settled_unless_they_end_the_bad_debt(self):
        self.in_system(keep_ledger=True)
        for settled, after, sent in (("199", "1", 0), ("200", "1", 1), ("1", "0", 1)):
            self.answers(overview(system=books(can=("settle",))), settle=SENT,
                         previewSettle={**SETTLING, "settled": settled, "badDebtAfter": after})
            shown = self.send()
            self.assertEqual(len(self.sends()), sent, shown)
            if sent:
                self.forget()

    def test_an_auction_that_may_be_refused_soon_is_not_started(self):
        self.in_system(keep_ledger=True)
        late = {**STARTING, "laterRefusals": [{"code": "too_little_bad_debt", "message": ""}]}
        self.answers(overview(system=books(can=("startDebt", "settle"))), previewStartAuction=late, startAuction=SENT,
                     previewSettle=SETTLING, settle=SENT)
        self.assertIn("It could be refused by the time it is in", self.send())
        self.assertEqual(self.sends(), ["settle"])

    def test_the_ledger_has_its_own_share_of_the_fees(self):
        # A quarter of 1000. What the price took is not in it, and a liquidation still goes.
        self.in_system(keep_ledger=True)
        view = overview([loan("debtor")], system=books(can=("settle",)))
        for spent, liquidating, sent in (("200", False, ["settle"]), ("211", False, []), ("211", True, ["liquidate"])):
            self.ledger(entries=[self.spent(fee=spent, kind="start-auction"), self.spent(fee="400", kind="price")])
            self.answers(view, previewLiquidate=LIQUIDATION if liquidating else refused("position_healthy"),
                         previewSettle=SETTLING, settle=SENT, liquidate=SENT)
            shown = self.send()
            self.assertEqual(self.sends(), sent, shown)
            if sent:
                self.forget()
            else:
                self.assertIn("Over a limit: settle", shown)

    def test_a_race_for_a_step_is_lost_without_counting_as_a_revert(self):
        self.in_system(keep_ledger=True)
        view = overview(system=books(can=("startDebt",)))
        for now in (refused("auction_open"), {**STARTING, "auctionId": "after"}):
            self.ledger()
            self.answers(view, previewStartAuction=STARTING, startAuction=SENT)
            self.send()
            self.answers(view, transactionStatus=REVERTED, previewStartAuction=now)
            self.assertIn("somebody was quicker", self.send())
            self.assertEqual(self.file("bot-ledger.json")["reverts"], 0)
            self.answers(view, previewStartAuction=STARTING, startAuction=SENT)
            self.assertIn("leaves it alone for a while", self.send())
            self.assertEqual(self.sends(), [])

    def test_what_an_older_bot_wrote_down_still_counts(self):
        self.in_system(bid_for_surplus=True)
        self.ledger(entries=[self.spent(pay="5")], paid="5")
        self.answers(overview(system=books(surplus=sale("s", 1))), previewBid={**BID, "paid": "600"}, placeBid=SENT,
                     tokenHoldings=self.HELD)
        self.send()
        ledger = self.file("bot-ledger.json")
        self.assertEqual((ledger["paid"], ledger["paidTokens"], len(ledger["entries"])), ("5", "600", 2))

    # ── Never twice ──

    def test_nothing_else_is_sent_while_one_is_unsettled(self):
        view = overview([loan("debtor")])
        self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.send()
        for _ in range(3):
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT, transactionStatus=PENDING)
            self.assertIn("Waiting for liquidate debtor", self.send())
            self.assertEqual(self.sends(), [])

    def test_a_stop_in_the_middle_of_a_send_does_not_send_it_again(self):
        view = overview([loan("debtor")])
        self.answers(view, previewLiquidate=LIQUIDATION, liquidate="silence")
        self.assertIn("It isn't known whether this was sent", self.send())
        self.assertEqual(self.file("bot-ledger.json")["entries"][0]["fee"], "50")
        again = {"previewLiquidate": LIQUIDATION, "liquidate": SENT}
        self.answers(view, **again)
        self.send()
        self.assertEqual(self.sends(), [])
        # The payer was used after that: it is settled, one way or the other, and counts as spent.
        self.answers(view, **again, accountNonces=nonces(**{PAYER: "2"}))
        self.assertIn("Nobody can say what came of liquidate debtor", self.send())
        self.assertEqual(self.sends(), [])
        self.assertIsNone(self.note())
        self.assertEqual(self.file("bot-ledger.json")["entries"][0]["fee"], "50")
        self.answers(view, **again)
        self.send()
        self.assertEqual(self.sends(), ["liquidate"])

    def test_a_lost_one_is_given_up_after_time_and_blocks_but_a_bid_is_not(self):
        self.bidding(patience_seconds=1)
        rich = ok(stablecoins=[{"id": PURSE, "balance": "5000"}])
        self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate="silence")
        self.send()
        time.sleep(1.1)
        self.answers(accountNonces=nonces(14))
        self.assertIn("Waiting for", self.send())
        self.answers(accountNonces=nonces(15))
        self.assertIn("No trace of liquidate debtor", self.send())
        self.assertIsNone(self.note())
        self.answers(overview(auctions=[auction("lot", 9)]), previewBid=BID, placeBid="silence", tokenHoldings=rich)
        self.send()
        time.sleep(1.1)
        self.answers(accountNonces=nonces(99))
        self.assertIn("liquidation status --forget", self.send())
        self.assertIsNotNone(self.note())

    def test_one_that_went_in_while_the_bot_was_down_is_found_by_its_nonce(self):
        self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate="silence")
        self.send()
        # The first look afterwards: the nonce has moved already, by this one or by another app.
        self.answers(accountNonces=nonces(6, **{PAYER: "2"}))
        self.assertIn("Waiting for", self.send())
        # Without the 900 seconds that one without any trace takes.
        self.answers(accountNonces=nonces(15, **{PAYER: "2"}))
        self.assertIn("No trace of", self.send())
        self.assertIsNone(self.note())

    def test_a_note_of_the_command_line_tool_is_waited_for_and_left_alone(self):
        os.makedirs(self.state)
        path = os.path.join(self.state, "last-transaction.json")
        with open(path, "w", encoding="utf-8") as file:
            json.dump({"id": "1", "kind": "bid", "nonces": {PAYER: "1"}, "session": ""}, file)
        self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate=SENT,
                     transactionStatus=APPLIED)
        self.assertIn("the bot didn't send", self.send())
        self.assertEqual(self.sends(), [])
        self.assertIsNotNone(self.note())

    def test_the_command_line_tool_waits_for_the_bots(self):
        self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.send()
        self.answers(transactionStatus=PENDING)
        run = subprocess.run([sys.executable, CLI, "--logosctl", FAKE, "--state", self.state, "liquidate", "debtor",
                              "--reward-to", CHEST, "--payer", PAYER, "--yes"], capture_output=True, text=True,
                             check=False, env=self.environment, timeout=60)
        self.assertEqual(run.returncode, 3, run.stdout + run.stderr)
        self.assertEqual(self.sends(), [])

    def test_a_note_of_another_session_is_not_settled_here(self):
        self.answers(overview([loan("debtor")]), previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.send()
        self.answers(transactionStatus=APPLIED)
        self.assertIn("Start the bot with that", self.run_tool("--send", "--session", "/another"))
        self.assertIsNotNone(self.note())

    # ── Reverts ──

    def test_it_stops_after_reverts_in_a_row(self):
        view = overview([loan("debtor")])
        for count in (1, 2, 3):
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
            self.send()
            # It could still be done, so nobody was quicker.
            self.answers(view, transactionStatus=REVERTED, previewLiquidate=LIQUIDATION)
            self.assertIn(f"That makes {count} in a row", self.send())
        self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
        for once in (True, False):
            self.assertIn("The last 3 transactions reverted", self.send(once=once, code=FAILED))
        self.assertEqual(self.sends(), [])
        self.run_tool("--send", "--clear-reverts")
        self.assertEqual(self.sends(), ["liquidate"])
        # One that works starts the count again.
        self.ledger(reverts=2)
        self.answers(view, transactionStatus=APPLIED)
        self.send()
        self.assertEqual(self.file("bot-ledger.json")["reverts"], 0)

    def test_races_that_are_lost_do_not_stop_it(self):
        view = overview([loan("debtor")])
        quicker = (refused("position_healthy"), refused("position_not_found"), {**LIQUIDATION, "auctionId": "next"})
        for count in range(10):
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
            self.send()
            self.assertEqual(self.sends(), ["liquidate"])
            self.answers(view, transactionStatus=REVERTED, previewLiquidate=quicker[count % 3])
            self.assertIn("somebody was quicker", self.send())
            # It leaves that loan alone for a while, and then tries again.
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
            self.assertIn("leaves it alone for a while", self.send())
            self.assertEqual(self.sends(), [])
            ledger = self.file("bot-ledger.json")
            self.assertEqual(ledger["reverts"], 0)
            self.ledger(entries=[{**entry, "at": entry["at"] - 3600} for entry in ledger["entries"]])
        # The day's limit still counts every one of them.
        self.settings(fee_per_day="120")
        self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
        self.assertIn("Over a limit", self.send())

    def test_a_revert_the_programs_cannot_explain_counts(self):
        view = overview([loan("debtor")])
        for preview in (refused("refused_by_program"), refused("fee_payer_short"), error("sequencer_unreachable")):
            self.ledger()
            self.answers(view, previewLiquidate=LIQUIDATION, liquidate=SENT)
            self.send()
            self.answers(view, transactionStatus=REVERTED, previewLiquidate=preview)
            self.assertIn("Nothing explains it", self.send())
            self.assertEqual(self.file("bot-ledger.json")["reverts"], 1)

    # ── One at a time ──

    def start(self, *arguments):
        bot = subprocess.Popen(self.command("--send", *arguments), stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True, env=self.environment)
        self.addCleanup(bot.stdout.close)
        self.addCleanup(bot.wait)
        self.addCleanup(bot.kill)
        self.assertIn("Sending", bot.stdout.readline())
        return bot

    def test_one_bot_to_a_wallet_and_it_stops_when_told(self):
        self.answers()
        bot = self.start()
        self.assertIn("Another bot runs", self.send(code=USAGE))
        # With a folder of its own, the payer is still the same.
        first, self.state = self.state, os.path.join(self.folder, "elsewhere")
        self.assertIn("Another bot runs", self.send(code=USAGE))
        self.settings(payer=OTHER)
        self.answers()
        self.send()
        self.state = first
        bot.send_signal(signal.SIGTERM)
        self.assertEqual(bot.wait(30), DONE)
        self.assertIn("Stopped.", bot.stdout.read())
        self.settings()
        self.send()

    def test_it_goes_round_and_says_the_same_thing_once(self):
        self.answers(overview([loan("debtor")], coverage="debt_unlisted"))
        bot = self.start()
        for _ in range(200):
            time.sleep(0.1)
            if len(self.calls_or_none()) >= 3:
                break
        bot.send_signal(signal.SIGTERM)
        self.assertEqual(bot.wait(30), DONE)
        self.assertEqual(bot.stdout.read().count("The list lacks something"), 1)
        self.assertGreaterEqual(len(self.calls("overview")), 3)

    def calls_or_none(self):
        try:
            return self.calls("overview")
        except ValueError:
            # The fake is writing it.
            return []


if __name__ == "__main__":
    unittest.main()
