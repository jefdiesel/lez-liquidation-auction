"""python3 -m unittest discover modules/liquidation/cli/tests"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOOL = os.path.join(HERE, "..", "liquidation")
DONE, FAILED, USAGE, UNKNOWN, NOT_THIS_ONE = 0, 1, 2, 3, 4


def ok(**fields):
    return {"status": "ok", "error": "", **fields}


def error(code, **fields):
    return {"status": "error", "error": code, **fields}


FEE = {"expected": "10", "held": "40", "maximum": "50", "enforced": True}
BID = ok(kind="collateral", accepted=True, refusals=[], paid="60", collateral="66", change="0",
         suggestedMinimum="65", fee=FEE)
CLAIM = ok(accepted=True, refusals=[], collateral="7", ownerId="owner", auctionId="lot", fee=FEE)
LIQUIDATION = ok(accepted=True, refusals=[], collateralSeized="100", reward="4", debtToCover="50",
                 auctionId="lot", fee=FEE)
PRICE = ok(accepted=True, refusals=[], step="publish", chainTime="900000", publishedAt="300000",
           maximumPriceAgeMilliseconds="1200000", records="7", sourceUpdatedAt=None, fee=FEE)
SETTLE = ok(accepted=True, refusals=[], settled="30", badDebtAfter="70", surplusAfter="0", fee=FEE)
START = ok(accepted=True, refusals=[], kind="debt", lot="50", price=str(10**27 // 4), settled="30",
           protocolTokensAtMost="200", auctionId="two", fee=FEE,
           laterRefusals=[{"code": "bad_debt_too_small", "message": ""}])
CLOSE = ok(accepted=True, refusals=[], kind="debt", returned="9", auctionId="two", fee=FEE)
LEDGER = {"available": True, "auctionsAvailable": True, "badDebt": "100", "debtOnAuction": "50",
          "surplus": "30", "surplusOnAuction": "0", "surplusAuction": None,
          "debtAuction": {"number": "2", "auctionId": "two", "status": "open", "left": "40",
                          "price": str(10**27 // 4), "nextPrice": str(3 * 10**26),
                          "nextPriceAt": "907000", "closable": False},
          "settleRefusals": [], "startSurplusRefusals": [{"code": "bad_debt_first"}],
          "startDebtRefusals": [{"code": "auction_open"}]}
APPLIED = ok(transactionStatus="applied", feePaid="9")
PENDING = ok(transactionStatus="pending", feePaid=None)


def nonces(block=5, **values):
    return ok(nonces=values, block=block)


class Cli(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.path = os.path.join(self.folder.name, "module.json")
        self.state = os.path.join(self.folder.name, "state")
        self.answers({})

    def answers(self, answers):
        with open(self.path, "w", encoding="utf-8") as file:
            json.dump({"answers": answers, "calls": []}, file)

    def calls(self, *methods):
        with open(self.path, encoding="utf-8") as file:
            return [call for call in json.load(file)["calls"] if not methods or call[0] in methods]

    def run_tool(self, *arguments, answer="", code=DONE):
        fake = os.path.join(HERE, "fake_logosctl.py")
        run = subprocess.run([sys.executable, TOOL, "--logosctl", fake, "--state", self.state,
                              *arguments], input=answer, capture_output=True, text=True, check=False,
                             env={**os.environ, "FAKE_LOGOSCTL": self.path}, timeout=60)
        self.assertEqual(run.returncode, code, run.stdout + run.stderr)
        self.assertNotIn("Traceback", run.stderr)
        return run.stdout + run.stderr

    def bid(self, *more, code=DONE, answer="", wait="0"):
        return self.run_tool("bid", "lot", "--pay", "60", "--from", "purse", "--collateral-to",
                             "chest", "--payer", "payer", "--poll", "0.01", "--wait", wait, *more,
                             code=code, answer=answer)

    def note(self):
        try:
            with open(os.path.join(self.state, "last-transaction.json"), encoding="utf-8") as file:
                return json.load(file)
        except FileNotFoundError:
            return None

    def test_the_list_is_read_up_to_the_last_block(self):
        scan = {"scanError": "", "behind": False, "scannedTo": 5, "lastBlock": 9, "unchecked": 0}
        loan = {"positionId": "debtor", "debt": "50", "collateral": "100", "health": 990000000,
                "liquidatable": True}
        safe = {**loan, "positionId": "calm", "health": None, "liquidatable": False}
        auction = {"auctionId": "lot", "status": "open", "collateralLeft": "9", "debtLeft": "8",
                   "discount": str(25 * 10**24)}
        self.answers({"sync": [ok(upToDate=False, **scan), ok(upToDate=True, **scan)],
                      "overview": [ok(coverage="debt_unlisted", unlistedDebt="3", loans=[loan, safe],
                                      auctions=[auction], deployment={"blockers": []}, chainTime="1",
                                      system={"available": False})]})
        shown = self.run_tool("list")
        self.assertIn("reading block 5 of 9", shown)
        for text in ("debtor", "calm", "99.00 %", "CAN BE LIQUIDATED", "2.50 %", "debt_unlisted",
                     "from before them, and has none"):
            self.assertIn(text, shown)
        self.assertNotIn("calm", self.run_tool("list", "--at-risk"))
        self.assertEqual(len(self.calls("sync")), 3)

    def test_a_preview_sends_nothing(self):
        self.answers({"previewClaim": [CLAIM]})
        shown = self.run_tool("preview", "claim", "lot", "--to", "chest")
        self.assertIn("owner owner signs, and everyone can see that", shown)
        self.answers({"previewClaim": [ok(accepted=False, refusals=[
            {"code": "auction_running", "message": "this auction is still running"}])]})
        shown = self.run_tool("preview", "claim", "lot", "--to", "chest", code=FAILED)
        self.assertIn("still running", shown)
        self.assertEqual([call[0] for call in self.calls()], ["previewClaim"])

    def test_each_is_sent_once_with_what_was_shown(self):
        self.answers({"previewBid": [BID], "accountNonces": [nonces(payer="1", purse="2")],
                      "placeBid": [ok(transactionId="aa")], "transactionStatus": [PENDING, APPLIED]})
        shown = self.bid(answer="y\n", wait="20")
        self.assertIn("Done: aa. Fee paid: 9.", shown)
        self.assertEqual(self.calls("placeBid"), [["placeBid", {
            "auctionId": "lot", "bidderId": "purse", "pay": "60", "collateralToId": "chest",
            "minimumCollateral": "65", "feePayerId": "payer", "agreed": {"maximumFee": "50"}}]])
        self.assertIsNone(self.note())

        self.answers({"previewClaim": [CLAIM], "accountNonces": [nonces(payer="1", owner="2")],
                      "claimCollateral": [ok(transactionId="bb")], "transactionStatus": [APPLIED]})
        self.run_tool("claim", "lot", "--to", "chest", "--payer", "payer", "--yes")
        self.assertEqual(self.calls("accountNonces")[0][1], {"accountIds": ["owner", "payer"]})
        self.assertEqual(self.calls("claimCollateral")[0][1]["agreed"],
                         {"auctionId": "lot", "collateral": "7", "maximumFee": "50"})

        self.answers({"previewLiquidate": [LIQUIDATION], "accountNonces": [nonces(payer="1")],
                      "liquidate": [ok(transactionId="cc")], "transactionStatus": [APPLIED]})
        self.run_tool("liquidate", "debtor", "--reward-to", "chest", "--payer", "payer", "--yes",
                      "--maximum-fee", "45")
        self.assertEqual(self.calls("liquidate")[0][1]["agreed"],
                         {"auctionId": "lot", "reward": "4", "maximumFee": "45"})

    def test_the_price_is_recorded_and_published(self):
        self.answers({"previewUpdatePrice": [PRICE], "accountNonces": [nonces(payer="1")],
                      "updatePrice": [ok(transactionId="aa")], "transactionStatus": [APPLIED]})
        shown = self.run_tool("price", "publish", "--payer", "payer", "--yes")
        for text in ("published 600 s ago", "counts for 1200 s", "average of 7 records", "never moved",
                     "Done: aa"):
            self.assertIn(text, shown)
        self.assertEqual(self.calls("updatePrice"), [["updatePrice", {
            "step": "publish", "feePayerId": "payer", "agreed": {"maximumFee": "50"}}]])
        self.assertEqual(self.calls("accountNonces")[0][1], {"accountIds": ["payer"]})
        self.answers({"previewUpdatePrice": [{**PRICE, "sourceUpdatedAt": "850000"}]})
        shown = self.run_tool("preview", "price", "record")
        self.assertIn("Adds the live price", shown)
        self.assertIn("last moved 50 s ago", shown)
        # One that would only cost its fee is not sent.
        self.answers({"previewUpdatePrice": [{**PRICE, "accepted": False, "refusals": [
            {"code": "recorded_already", "message": ""}]}]})
        shown = self.run_tool("price", "record", "--payer", "payer", "--yes", code=FAILED)
        self.assertIn("would change nothing", shown)
        self.answers({"previewUpdatePrice": [error("price_window_missing")]})
        shown = self.run_tool("preview", "price", "record", code=FAILED)
        self.assertIn("LIQUIDATION_PRICE_WINDOW_MS", shown)
        self.assertEqual(self.calls("updatePrice"), [])
        self.run_tool("price", "forget", "--payer", "payer", code=USAGE)

    def test_the_ledger_and_its_auctions_are_shown(self):
        self.answers({"system": [ok(system=LEDGER, chainTime="900000")]})
        shown = self.run_tool("ledger")
        for text in ("Bad debt: 100, and 50 on auction", "Surplus auction: none yet",
                     "Debt auction 2: two  open  40 stablecoins to raise",
                     "0.25 protocol tokens for a stablecoin, then 0.3 in 7 s",
                     "Anybody can now: settle."):
            self.assertIn(text, shown)
        at_limit = {**LEDGER["debtAuction"], "nextPrice": None, "nextPriceAt": None, "closable": True}
        self.answers({"system": [ok(system={**LEDGER, "debtAuction": at_limit}, chainTime="900000")]})
        shown = self.run_tool("ledger")
        self.assertIn("for a stablecoin, and it stays there", shown)
        self.assertIn("anybody can `close` it", shown)
        for system, text in (({"available": False}, "from before them"),
                             ({**LEDGER, "auctionsAvailable": False}, "no protocol token")):
            self.answers({"system": [ok(system=system, chainTime="900000")]})
            shown = self.run_tool("ledger")
            self.assertIn(text, shown)
            self.assertNotIn("Debt auction", shown)
        self.assertEqual(json.loads(self.run_tool("ledger", "--json"))["chainTime"], "900000")

    def test_bad_debt_is_settled_and_auctions_start_and_close(self):
        two = {"auctionId": "two"}
        surplus = {**START, "kind": "surplus", "price": str(8 * 10**27), "laterRefusals": []}
        for preview, method, answer, command, request, agreed, texts in (
                ("previewSettle", "settle", SETTLE, ["settle"], {}, {},
                 ("Burns 30 of the surplus", "Left: 70 bad debt, 0 surplus")),
                ("previewStartAuction", "startAuction", START, ["start-auction", "debt"],
                 {"kind": "debt"}, two,
                 ("First burns 30", "for 50 stablecoins", "200 at most", "Starts at 0.25",
                  "It may be too late soon")),
                ("previewStartAuction", "startAuction", surplus, ["start-auction", "surplus"],
                 {"kind": "surplus"}, two,
                 ("Puts 50 stablecoins of the surplus up for sale", "are burned", "Starts at 8 ")),
                ("previewCloseAuction", "closeAuction", CLOSE, ["close", "two"], two, two,
                 ("9 of debt becomes bad debt again",)),
                ("previewCloseAuction", "closeAuction", {**CLOSE, "kind": "surplus"}, ["close", "two"],
                 two, two, ("9 stablecoins go back to the surplus",))):
            self.answers({preview: [answer], "accountNonces": [nonces(payer="1")],
                          method: [ok(transactionId="aa")], "transactionStatus": [APPLIED]})
            shown = self.run_tool(*command, "--payer", "payer", "--yes")
            for text in (*texts, "You get nothing for it", "Done: aa"):
                self.assertIn(text, shown)
            self.assertEqual(self.calls(method), [[method, {
                **request, "feePayerId": "payer", "agreed": {**agreed, "maximumFee": "50"}}]])
            # Nobody signs but the payer.
            self.assertEqual(self.calls("accountNonces")[0][1], {"accountIds": ["payer"]})
            self.answers({preview: [answer]})
            self.run_tool("preview", *command)
            self.assertEqual(self.calls(), [[preview, request]])
        self.run_tool("start-auction", "collateral", "--payer", "payer", code=USAGE)

    def test_why_there_is_no_such_auction(self):
        for code, text in (("no_system_auctions", "from before the surplus and debt auctions"),
                           ("no_protocol_token", "has no protocol token")):
            self.answers({"previewStartAuction": [error(code)]})
            shown = self.run_tool("start-auction", "debt", "--payer", "payer", "--yes", code=FAILED)
            self.assertIn(text, shown)
            self.assertEqual(self.calls("startAuction"), [])

    def test_a_bid_says_what_is_paid_and_bought(self):
        for kind, texts in (("surplus", ("Pays 60 protocol tokens and buys 66 stablecoins",
                                         "What you pay is burned.")),
                            ("debt", ("Pays 60 stablecoins and buys 66 new protocol tokens",
                                      "minted", "only gets more of them"))):
            self.answers({"previewBid": [{**BID, "kind": kind}]})
            shown = self.run_tool("preview", "bid", "lot", "--pay", "60", "--from", "purse", "--to",
                                  "chest")
            for text in texts:
                self.assertIn(text, shown)
            self.assertEqual(self.calls()[0][1]["collateralToId"], "chest")

    def test_nothing_is_sent_without_a_yes(self):
        for answer in ("", "n\n", "\n"):
            self.answers({"previewBid": [BID]})
            self.assertIn("Nothing was sent.", self.bid(answer=answer, code=FAILED))
            self.assertEqual(len(self.calls()), 1)
        self.bid("--yes", code=USAGE)
        self.assertEqual(self.calls("placeBid"), [])

    def test_a_refusal_or_a_high_fee_sends_nothing(self):
        self.answers({"previewBid": [ok(accepted=False, refusals=[
            {"code": "auction_over", "message": "this auction is over"}])]})
        self.assertIn("The auction is over.", self.bid(code=FAILED))
        self.answers({"previewBid": [BID]})
        self.assertIn("fee_rose", self.bid("--maximum-fee", "39", code=FAILED))
        self.answers({"previewBid": [ok(kind="collateral", accepted=True, refusals=[], feeError="dry_run_failed",
                                        paid="1", collateral="1", change="0", suggestedMinimum="1")]})
        self.assertIn("dry_run_failed", self.bid(code=FAILED))
        self.assertEqual(self.calls("placeBid"), [])

    def test_a_refused_send_leaves_no_note(self):
        self.answers({"previewBid": [BID], "accountNonces": [nonces(payer="1", purse="2")],
                      "placeBid": [error("refused", handedOver=True, refusals=[
                          {"code": "fee_payer_short", "message": ""}])]})
        shown = self.bid(answer="y\n", code=FAILED)
        self.assertIn("The node had the signed transaction", shown)
        self.answers({"previewBid": [BID], "accountNonces": [nonces(payer="1", purse="2")],
                      "placeBid": [error("preview_changed", refusals=[])]})
        self.assertIn("preview_changed", self.bid(answer="y\n", code=FAILED))
        self.assertIsNone(self.note())

    def test_a_lost_answer_is_not_sent_again(self):
        self.answers({"previewBid": [BID], "accountNonces": [nonces(payer="1", purse="2")],
                      "placeBid": ["silence"]})
        self.assertIn("Nobody knows yet", self.bid(answer="y\n", code=UNKNOWN))
        self.assertIsNotNone(self.note())
        self.bid(answer="y\n", code=UNKNOWN)
        self.run_tool("status", code=UNKNOWN)
        self.assertEqual(len(self.calls("placeBid")), 1)
        # An account it needed was used since: it can't be on its way any more.
        self.answers({"accountNonces": [nonces(payer="2", purse="2")]})
        self.assertIn("can't go through any more, or it did", self.run_tool("status", code=UNKNOWN))
        self.assertIsNone(self.note())

    def test_the_same_command_again_does_not_send_a_second_one(self):
        sent = {"previewBid": [BID], "placeBid": [ok(transactionId="aa")]}
        late = {"accountNonces": [nonces(payer="1", purse="2")], "transactionStatus": [PENDING]}
        again = ("--yes", "--minimum", "1")
        self.answers({**sent, **late})
        self.bid(*again, code=UNKNOWN)
        # It was included meanwhile. Whoever waited for it runs the same command.
        self.answers({**sent, "transactionStatus": [APPLIED]})
        shown = self.bid(*again, code=NOT_THIS_ONE)
        self.assertIn("Done: aa", shown)
        self.assertIn("This one was not sent", shown)
        self.assertEqual(self.calls("placeBid", "previewBid"), [])
        # The same when its answer was lost.
        self.answers({**sent, **late, "placeBid": ["silence"]})
        self.bid(*again, code=UNKNOWN)
        self.answers({**sent, "accountNonces": [nonces(payer="2", purse="3")]})
        self.bid(*again, code=NOT_THIS_ONE)
        self.assertEqual(self.calls("placeBid"), [])
        self.assertIsNone(self.note())

    def test_a_note_belongs_to_its_session_and_names_its_private_accounts(self):
        self.answers({"previewBid": [BID], "placeBid": ["silence"],
                      "accountNonces": [ok(nonces={"payer": "1", "purse": "2"}, block=5,
                                           privateIds=["purse"])]})
        self.bid("--change-to", "purse", "--yes", "--minimum", "1", code=UNKNOWN)
        self.assertEqual(self.calls("accountNonces")[-1][1],
                         {"accountIds": ["payer", "purse"], "privateIds": ["purse"]})
        self.answers({"accountNonces": [nonces(payer="2", purse="2")]})
        self.assertIn("Ask there", self.run_tool("--session", "/another", "status", code=UNKNOWN))
        self.assertEqual(self.calls(), [])
        self.answers({"accountNonces": [nonces(payer="0", purse="2")]})
        self.assertIn("another network", self.run_tool("status", code=UNKNOWN))
        self.assertIsNotNone(self.note())

    def test_a_note_that_cannot_be_read_stops_the_next_one(self):
        os.makedirs(self.state)
        with open(os.path.join(self.state, "last-transaction.json"), "w", encoding="utf-8") as file:
            file.write("{")
        self.answers({"previewBid": [BID]})
        self.bid(answer="y\n", code=UNKNOWN)
        self.assertEqual(self.calls("placeBid"), [])
        self.run_tool("status", "--forget")
        self.assertIsNone(self.note())

    def test_reverted_and_overtaken_are_told_apart(self):
        sent = {"previewBid": [BID], "accountNonces": [nonces(payer="1", purse="2")],
                "placeBid": [ok(transactionId="aa")]}
        self.answers({**sent, "transactionStatus": [ok(transactionStatus="reverted", feePaid="9")]})
        self.assertIn("Reverted: aa. Only the fee is gone: 9.", self.bid(answer="y\n", code=FAILED))
        # Before it was signed, after it, and then one that took its place.
        before, later = nonces(payer="1", purse="2"), {"payer": "2", "purse": "2"}
        self.answers({**sent, "transactionStatus": [PENDING],
                      "accountNonces": [before, before, *[nonces(block, **later) for block in range(6, 10)]]})
        self.assertIn("Most likely it didn't go through", self.bid(answer="y\n", wait="20", code=UNKNOWN))
        self.assertEqual(len(self.calls("accountNonces")), 6)
        self.assertIsNone(self.note())

    def test_another_app_that_sends_first_does_not_make_it_a_dead_one(self):
        # The payer's nonce moves between the note and the wallet's signature: ours has the next.
        self.answers({"previewBid": [BID], "placeBid": [ok(transactionId="aa")],
                      "transactionStatus": [PENDING],
                      "accountNonces": [nonces(payer="1", purse="2"), nonces(9, payer="2", purse="2")]})
        self.bid(answer="y\n", wait="0.3", code=UNKNOWN)
        self.assertEqual(self.note()["nonces"]["payer"], "2")
        self.bid(answer="y\n", code=UNKNOWN)
        self.assertEqual(len(self.calls("placeBid")), 1)
        self.answers({"transactionStatus": [APPLIED]})
        self.assertIn("Done: aa", self.run_tool("status"))
        # Without an id nobody can tell whose it was, and only the user drops the note.
        self.answers({"previewBid": [BID], "placeBid": ["silence"],
                      "accountNonces": [nonces(payer="1", purse="2"), nonces(9, payer="2", purse="2")]})
        self.assertIn("may have gone through already", self.bid(answer="y\n", code=UNKNOWN))
        self.assertIn("status --forget", self.run_tool("status", code=UNKNOWN))
        self.assertIsNotNone(self.note())

    def test_the_most_that_is_shown_is_the_most_that_is_signed(self):
        self.answers({"previewBid": [BID], "accountNonces": [nonces(payer="1", purse="2")],
                      "placeBid": [ok(transactionId="aa")], "transactionStatus": [APPLIED]})
        self.assertIn("Never more than 5000.", self.bid("--maximum-fee", "5000", answer="y\n"))
        self.assertEqual(self.calls("placeBid")[0][1]["agreed"], {"maximumFee": "5000"})

    def test_a_proof_is_waited_for(self):
        fee = {**FEE, "enforced": False}
        start = {"previewBid": [{**BID, "fee": fee}], "accountNonces": [nonces(secret="1")],
                 "placeBid": [ok(proofId="p1")]}
        proving = ok(state="proving", seconds=3)
        self.answers({**start, "proofStatus": [proving, "silence", proving,
                                               ok(state="sent", transactionId="aa")],
                      "transactionStatus": [APPLIED]})
        shown = self.bid("--change-to", "purse", answer="y\n")
        self.assertIn("can't cap it", shown)
        self.assertIn("Nothing is sent before it is done", shown)
        self.assertEqual(len(self.calls("placeBid")), 1)

        self.answers({**start, "proofStatus": [proving, error("would_revert", state="failed")]})
        self.assertIn("would_revert", self.bid("--change-to", "purse", answer="y\n", code=FAILED))
        self.assertIsNone(self.note())

        # The module started again, and doesn't know the proof: it may have been sent.
        self.answers({**start, "proofStatus": [error("proof_not_found")]})
        self.bid("--change-to", "purse", answer="y\n", code=UNKNOWN)
        self.assertIsNotNone(self.note())

    def test_a_proof_goes_on_when_the_tool_is_stopped(self):
        os.makedirs(self.state)
        note = {"kind": "bid", "nonces": {"secret": "1"}, "proofId": "p1", "poll": 0.01}

        def left():
            with open(os.path.join(self.state, "last-transaction.json"), "w", encoding="utf-8") as file:
                json.dump(note, file)

        left()
        self.answers({"proofStatus": [ok(state="proving", seconds=3)], "previewBid": [BID],
                      "accountNonces": [nonces(secret="1")]})
        self.bid(answer="y\n", code=UNKNOWN)
        self.assertEqual(self.calls("placeBid"), [])
        self.answers({"proofStatus": [ok(state="sent", transactionId="aa")],
                      "transactionStatus": [APPLIED]})
        self.assertIn("Done: aa", self.run_tool("status"))
        left()
        self.answers({"proofStatus": [error("would_revert", state="failed")]})
        self.assertIn("nothing was sent: would_revert", self.run_tool("status", code=FAILED))
        self.assertIsNone(self.note())

    def test_amounts_are_whole_numbers(self):
        for wrong in ("-1", "1.5", "1e3", "", "٣", str(2**128)):
            self.bid("--minimum", wrong, code=USAGE)
        self.assertEqual(self.calls(), [])

    def test_a_missing_logosctl_is_said(self):
        run = subprocess.run([sys.executable, TOOL, "--logosctl", "/nowhere/logosctl", "list"],
                             capture_output=True, text=True, check=False)
        self.assertEqual(run.returncode, USAGE)
        self.assertIn("not found", run.stderr)


if __name__ == "__main__":
    unittest.main()
