import QtQuick
import QtTest

import "../../qml" as App
import "../../qml/parts/LiqText.js" as T

// The whole view against a backend with fixed data, on each design system
// scripts/test-apps.sh runs: a property the oldest one lacks fails every page.
Item {
    id: root

    width: 1280
    height: 900

    QtObject {
        id: fake

        property bool isWalletOpen: true
        property bool walletExists: true
        property string walletHome: "/tmp/wallet"
        property string sequencerAddr: "http://127.0.0.1:3040"
        property bool sequencerReachable: true
        property string syncStatus: "synced"
        property string syncError: ""
        property bool initialSync: false
        property bool syncProgressKnown: false
        property string syncCurrentBlock: ""
        property string syncTargetBlock: ""
        property string syncRemainingBlocks: ""
        property string feePayerId: "payer"

        property var overview: ({})
        property string overviewError: ""
        property string readAt: String(Date.now())
        property var scan: ({})
        property var ownAccounts: []
        property var collateralHoldings: []
        property var stablecoinHoldings: []
        property bool holdingsRead: true
        property string holdingsError: ""
        property var privateAccounts: []
        property bool privateRead: true
        property string privateError: ""
        property int created: 0
        function createAccountPrivate() { ++created; return "hiddenAccount0002" }
        property int holdingsUnread: 0
        property string recordsError: ""
        property string recordsFile: "/config/LiquidationUI.transactions"
        property string asideError: ""
        property var earlierTransactions: []
        property string seen: ""
        function dismissEarlier(id) { seen = id; earlierTransactions = [] }
        property string behindId: ""
        property bool behindExpired: false
        property var flow: ({})
        property var outcome: ({})

        property var asked: []
        property var started: null
        property var refusal: null
        property var respond: null
        property int dismissed: 0

        function loan(id, health, liquidatable) {
            return { positionId: id, collateral: "3000000", debt: "1000000", health: health, liquidatable: liquidatable,
                collateralizationRatio: "1550000000000000000000000000", estimatedReward: "150000" }
        }
        function auction(id, status, owner) {
            return { auctionId: id, positionId: owner, status: status, openedAt: "1000", collateralSeized: "3000000", reward: "150000",
                collateralLeft: status === "finished" ? "0" : "2000000", debtToCover: "1000000", debtLeft: status === "open" ? "700000" : "0", shortfall: "0",
                collateralClaimed: "0", discount: "30000000000000000000000000", discountPerMillisecond: "50000000000000000000",
                maximumDiscount: "100000000000000000000000000", millisecondsToMaximumDiscount: "1400000",
                openingPrice: "800000000000000000000000000", price: "776000000000000000000000000",
                costOfRest: status === "open" ? { pay: "700000", collateral: "902061" } : null }
        }
        function view(block) {
            return { block: block, chainTime: String(Date.now()), coverage: "complete", totalDebt: "2000000", unlistedDebt: "0",
                loans: [loan("riskyOwnerAccount1", "990000000", true), loan("steadyOwnerAccount2", "1400000000", false)],
                auctions: [auction("doneLotAccount0001", "finished", "someoneElse000001"), auction("openLotAccount0001", "open", "someoneElse000002"),
                    auction("restLotAccount0001", "claimable", "mineOwner00000001")],
                deployment: { liquidationRatio: "1500000000000000000000000000", maximumPriceAgeMilliseconds: "21600000",
                    price: { timestamp: String(Date.now() - 60000) }, blockers: [] } }
        }

        function previewAction(request) {
            asked.push(request)
            const answer = respond ? respond(request) : {}
            const base = { status: "ok", error: "", accepted: true, refusals: [], auctionId: request.auctionId || "newLot", reward: "150000",
                collateralSeized: "3000000", collateralForSale: "2850000", debtToCover: "1000000", startingPrice: "1250000000000000000000000000",
                paid: request.pay, collateral: "128000", change: "0", suggestedMinimum: "127872",
                afterRival: request.rivalPay ? { accepted: true, refusals: [], paid: "60000", collateral: "77000", change: "40000" } : null }
            if (request.test) base.fee = { expected: "1400000", held: "2000000", maximum: "4000000" }
            return Object.assign(base, answer)
        }
        function startAction(request) { started = request; return refusal || { status: "ok", error: "" } }
        function dismissFlow() { ++dismissed; flow = {} }
        function stopWaiting() { flow = {} }
        function setRecordsAside() {}
        function refresh() {}
    }

    QtObject {
        id: logos
        property bool backendReady: true
        signal viewModuleReadyChanged(string moduleName, bool isReady)
        function module(name) { return backendReady ? fake : null }
        function model(name, model) { return null }
        function isViewModuleReady(name) { return backendReady }
        function watch(result, success, failure) { success(result) }
    }

    Component {
        id: appComponent
        App.LiquidationMain {}
    }

    TestCase {
        name: "LiquidationMain"
        when: windowShown

        property var app: null

        function init() {
            logos.backendReady = true
            fake.isWalletOpen = true
            fake.feePayerId = "payer"
            fake.overview = fake.view(100)
            fake.overviewError = ""
            fake.scan = { scannedTo: 100, lastBlock: 100, upToDate: true, scanError: "" }
            fake.ownAccounts = ["mineOwner00000001"]
            fake.collateralHoldings = [{ id: "chestAccount000001", balance: "50" }]
            fake.stablecoinHoldings = [{ id: "purseAccount000001", balance: "500000" }, { id: "purseAccount000002", balance: "10" }]
            fake.holdingsRead = true
            fake.holdingsError = ""
            fake.holdingsUnread = 0
            fake.privateAccounts = []
            fake.privateRead = true
            fake.privateError = ""
            fake.created = 0
            fake.recordsError = ""
            fake.earlierTransactions = []
            fake.behindId = ""
            fake.flow = {}
            fake.outcome = {}
            fake.asked = []
            fake.started = null
            fake.refusal = null
            fake.respond = null
        }

        function open(width, height) {
            app = createTemporaryObject(appComponent, root, { "width": width || 1280, "height": height || 900 })
            verify(app, "LiquidationMain.qml failed to load")
            tryCompare(app, "ready", logos.backendReady)
            wait(50)
        }
        function find(name, every) {
            const found = []
            const search = function(item) {
                if (!item.visible) return
                if (item.objectName === name) found.push(item)
                for (const child of item.children) search(child)
            }
            search(app)
            return every ? found : found[0] || null
        }
        function shown(name) { return find(name, false) }
        function press(name) {
            const item = shown(name)
            verify(item, name + " is not shown")
            verify(item.enabled, name + " is disabled")
            item.clicked()
            wait(30)
        }
        // Whether all of it is inside the page's window.
        function inView(item) {
            const page = shown("liqPage")
            const y = item.mapToItem(page, 0, 0).y
            return y >= -1 && y + item.height <= page.height + 1
        }
        function bidPage(width, height) {
            open(width, height)
            app.showAuction("openLotAccount0001")
            wait(30)
        }

        function widths() { return [{ tag: "phone", width: 390 }, { tag: "tablet", width: 700 }, { tag: "desktop", width: 1280 }] }
        function test_loads_before_the_backend_data() { return widths() }
        function test_loads_before_the_backend(data) {
            logos.backendReady = false
            open(data.width)
            compare(app.objectName, "liquidationApp")
            compare(shown("liqNoLoans").title, "Reading the network")
        }

        // Nothing is wider than the page, on any of them.
        function test_every_page_fits_data() { return widths() }
        function test_every_page_fits(data) {
            fake.stablecoinHoldings = [{ id: "purseAccount000001", balance: "340282366920938463463374607431768211455" }]
            const view = fake.view(100)
            for (const auction of view.auctions) {
                auction.collateralSeized = "123456789012345678901234"
                if (auction.collateralLeft !== "0") auction.collateralLeft = "123456789012345678901233"
            }
            for (const loan of view.loans) loan.collateral = "123456789012345678901234"
            // Every notice about time and accounts at once.
            view.unread = 12
            view.unchecked = 4600
            view.coverage = "several_blocks"
            view.loansLeftOut = view.auctionsLeftOut = 12345
            view.chainTime = String(Date.now() - 1200000)
            view.deployment.price = { timestamp: String(Date.now() - 22000000) }
            fake.holdingsUnread = 2
            fake.overview = view
            fake.scan = { scannedTo: 1234567, lastBlock: 1234500, upToDate: false, behind: true, scanError: "block_unavailable" }
            fake.earlierTransactions = [{ kind: "bid", ownerId: "openLotAccount0001", transactionId: "abc", recordId: "1", settled: "moved", followed: true, mayBeIncluded: false }]
            open(data.width)
            const visit = [function() {}, function() { app.showLoan("riskyOwnerAccount1") }, function() { app.showAuction("") },
                function() { app.showAuction("openLotAccount0001") }, function() { shown("liqPay").text = "123456789012345678901234"; wait(700) },
                function() { shown("liqPrivateOpen").clicked() },
                function() { fake.privateAccounts = [{ id: "hiddenAccount0001", native: "7", stablecoins: "123456789012345678901234", collateral: null }]; shown("liqPrivateAmount").text = "5" },
                function() { shown("liqPayFrom").activated(1) },
                function() { app.showAuction("restLotAccount0001") }, function() { fake.collateralHoldings = [] }]
            for (let i = 0; i < visit.length; ++i) {
                visit[i]()
                wait(60)
                const page = shown("liqPage")
                const check = function(item) {
                    if (!item.visible || item.width === 0) return
                    const x = item.mapToItem(page, 0, 0).x
                    verify(x >= -1 && x + item.width <= page.width + 1, "page " + i + ": " + item + " " + item.objectName + " " + x + "+" + item.width)
                    for (const child of item.children) check(child)
                }
                check(page.contentItem)
                verify(shown("liqPriceOver") && shown("liqAccountsUnread") && shown("liqNoBlocks"))
                verify(shown("liqScanError") && shown("liqNodeBehind") && shown("liqUnchecked") && shown("liqSeveralBlocks") && !shown("liqScanNotice"))
            }
        }

        function test_the_riskiest_loan_comes_first_and_the_filter_finds_one() {
            open()
            compare(find("liqLoanRow", true).length, 2)
            compare(shown("liqLoanRow").modelData.positionId, "riskyOwnerAccount1")
            compare(shown("liqLoanOpen").text, "Liquidate")
            shown("liqFilter").text = "steady"
            tryVerify(function() { return find("liqLoanRow", true).length === 1 })
            shown("liqFilter").text = "nobody"
            wait(20)
            compare(shown("liqNoLoans").title, "No listed loan has that account")
        }

        function test_none_is_said_only_with_proof_data() {
            return [
                { tag: "proven", coverage: "complete", error: "", loans: "Nobody owes anything", auctions: "No auctions yet" },
                { tag: "still reading", coverage: "scanning", error: "", loans: "No loans found so far", auctions: "No auctions found so far" },
                { tag: "looking at accounts", coverage: "accounts_unchecked", error: "", loans: "No loans found so far", auctions: "No auctions found so far" },
                { tag: "a node that is behind", coverage: "node_behind", error: "", loans: "No loans found so far", auctions: "No auctions found so far" },
                { tag: "accounts to look at again", coverage: "complete", doubtful: 3, error: "", loans: "No loans found so far", auctions: "No auctions found so far" },
                { tag: "an outage", coverage: "complete", error: "sequencer_unreachable", loans: "The app can't tell whether there are loans", auctions: "The app can't tell whether there are auctions" },
                { tag: "debt elsewhere", coverage: "debt_unlisted", error: "", loans: "No loan this app can list", auctions: "No auctions yet" },
            ]
        }
        function test_none_is_said_only_with_proof(data) {
            fake.overview = Object.assign(fake.view(100), { loans: [], auctions: [], coverage: data.coverage, doubtful: data.doubtful || 0 })
            fake.overviewError = data.error
            fake.scan = { scannedTo: 50, lastBlock: 100, upToDate: data.coverage !== "scanning" }
            open()
            compare(shown("liqNoLoans").title, data.loans)
            compare(shown("liqScanNotice") !== null, data.coverage === "scanning")
            app.showAuction("")
            compare(shown("liqNoAuctions").title, data.auctions)
        }

        function test_an_outage_keeps_the_numbers_and_says_how_old_they_are() {
            fake.readAt = String(Date.now() - 600000)
            fake.overviewError = "sequencer_unreachable"
            open()
            compare(find("liqLoanRow", true).length, 2)
            compare(shown("liqReadError").title, "These numbers are 10 minutes old")
        }

        function test_a_liquidation_is_tried_out_before_it_can_be_sent() {
            open()
            press("liqLoanOpen")
            tryVerify(function() { return shown("liqLiquidateButton").enabled })
            compare(fake.asked[0].test, false)
            compare(fake.asked[fake.asked.length - 1].test, true)
            press("liqLiquidateButton")
            compare(fake.started.positionId, "riskyOwnerAccount1")
            compare(fake.started.rewardToId, "chestAccount000001")
            compare(fake.started.shown.reward, "150000")
            // Done: on to the auction, with the result still on the page.
            fake.flow = { kind: "liquidate", ownerId: "riskyOwnerAccount1", auctionId: "openLotAccount0001", state: "done", steps: [{ name: "liquidate", status: "done" }] }
            fake.outcome = { ownerId: "riskyOwnerAccount1", collateral: "+150000" }
            wait(30)
            compare(app.auctionId, "openLotAccount0001")
            verify(shown("liqBidPanel"))
            verify(shown("liqFlow"))
            verify(shown("liqOutcomeGot"))
        }

        function test_that_the_fee_can_be_lost_is_said_above_the_button() {
            open(390, 700)
            press("liqLoanOpen")
            tryVerify(function() { return shown("liqLiquidateButton").enabled })
            const warning = shown("liqMayFail")
            verify(warning.text.indexOf("repay") > 0)
            verify(warning.text.indexOf("the network fee is lost") > 0)
            verify(warning.mapToItem(null, 0, warning.height).y <= shown("liqLiquidateButton").mapToItem(null, 0, 0).y)
        }

        function test_what_a_slow_block_could_change_is_said_before_sending() {
            fake.respond = function() { return { debtToCoverAtMost: "1000004", laterRefusals: [{ code: "position_healthy" }, { code: "price_stale" }] } }
            open()
            press("liqLoanOpen")
            tryVerify(function() { return shown("liqLiquidateButton").enabled })
            compare(shown("liqDebtAtMost").full, "1000004")
            verify(shown("liqLater").message.indexOf("safe again") > 0)
            verify(shown("liqLater").message.indexOf("too old") > 0)
        }

        function test_a_failed_check_before_sending_says_that_nothing_was_sent() {
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            fake.refusal = { status: "error", error: "backend_error" }
            press("liqBidButton")
            verify(shown("liqBidRefusal").message.indexOf("Nothing was sent.") === 0)
        }

        function test_a_loan_that_cannot_be_liquidated_says_why_at_the_top_data() { return widths() }
        function test_a_loan_that_cannot_be_liquidated_says_why_at_the_top(data) {
            fake.respond = function() { return { accepted: false, refusals: [{ code: "position_healthy", message: "" }] } }
            open(data.width, 700)
            app.showLoan("steadyOwnerAccount2")
            tryVerify(function() { return shown("liqLoanRefusal") !== null })
            verify(inView(shown("liqLoanRefusal")))
            verify(!shown("liqLiquidateButton").enabled)
        }

        function test_what_stops_all_liquidations_is_at_the_top_data() {
            return [{ tag: "stale", code: "price_stale" }, { tag: "frozen", code: "protocol_frozen" }]
        }
        function test_what_stops_all_liquidations_is_at_the_top(data) {
            const view = fake.view(100)
            view.deployment.blockers = [{ code: data.code, message: "" }]
            fake.overview = view
            open(390, 700)
            verify(inView(shown("liqBlocker")))
            compare(shown("liqCount").value, "0")
            compare(shown("liqLoanOpen").text, "Look closer")
            // Bids go on.
            app.showAuction("openLotAccount0001")
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
        }

        function test_a_loan_someone_else_liquidated_leads_to_its_auction() {
            open()
            press("liqLoanOpen")
            const view = fake.view(101)
            view.loans = [view.loans[1]]
            view.auctions.push(Object.assign(fake.auction("newLotAccount00001", "open", "riskyOwnerAccount1"), { openedAt: fake.overview.chainTime }))
            fake.overview = view
            wait(30)
            compare(shown("liqLoanGone").title, "This loan was liquidated")
            verify(!shown("liqLiquidateButton"))
            press("liqGoToAuction")
            compare(app.auctionId, "newLotAccount00001")
        }

        function test_a_bid_carries_the_minimum_that_was_shown() {
            bidPage()
            verify(!shown("liqBidButton").enabled)
            shown("liqPay").text = "100,000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            compare(shown("liqMinimum").text, "127,872")
            compare(shown("liqPayFrom").displayText.slice(0, 6), "purseA")
            // The price moves on, the minimum doesn't.
            fake.respond = function() { return { suggestedMinimum: "129000", collateral: "129200" } }
            fake.overview = fake.view(101)
            tryVerify(function() { return shown("liqBidGets").full === "129200" })
            compare(shown("liqMinimum").text, "127,872")
            verify(shown("liqBidButton").enabled)
            press("liqBidButton")
            compare(fake.started.pay, "100000")
            compare(fake.started.minimumCollateral, "127872")
            compare(fake.started.bidderId, "purseAccount000001")
            compare(shown("liqPay").text, "")
        }

        function test_a_private_bid_says_what_is_public_and_how_long_it_takes_first() {
            fake.privateAccounts = [{ id: "hiddenAccount0001", native: "5000000", stablecoins: "90000", collateral: null },
                { id: "hiddenAccount0002", native: "0", stablecoins: null, collateral: "4" }]
            fake.respond = function(request) {
                return request.test ? { fee: { expected: "900000", held: "1100000", maximum: "2200000", enforced: false } } : {} }
            bidPage()
            verify(!shown("liqPrivatePublic") && !shown("liqChangeTo"))
            // Only an account that holds stablecoins can pay.
            compare(shown("liqPayFrom").model.length, 3)
            verify(shown("liqPayFrom").model[2].indexOf("Private hidden") === 0)
            shown("liqPayFrom").activated(2)
            wait(20)
            verify(shown("liqPrivatePublic").text.indexOf("Your private account isn't named.") > 0)
            verify(shown("liqPrivateTime").text.indexOf("others can bid first") > 0)
            shown("liqPay").text = "80000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            compare(shown("liqBidButton").text, "Make the proof and bid")
            compare(shown("liqBidFeeMaximum").label, "Won't start if the fee is above")
            press("liqBidButton")
            compare(fake.started.bidderId, "hiddenAccount0001")
            compare(fake.started.changeToId, "purseAccount000001")
            // The other way round, no change account is sent.
            shown("liqPayFrom").activated(0)
            shown("liqPay").text = "80000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            press("liqBidButton")
            compare(fake.started.changeToId, undefined)
        }

        function test_a_private_bid_needs_a_public_account_for_its_change() {
            fake.stablecoinHoldings = []
            fake.privateAccounts = [{ id: "hiddenAccount0001", native: "5000000", stablecoins: "90000", collateral: null }]
            bidPage()
            verify(!shown("liqPay"))
            verify(!shown("liqBidButton") || !shown("liqBidButton").enabled)
        }

        function test_a_proof_says_that_nothing_is_sent_yet() {
            open()
            fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: "running", provingSeconds: "130", steps: [{ name: "bid", status: "pending" }] }
            wait(20)
            verify(shown("liqFlowWorking").text.indexOf("Nothing is sent yet.") > 0)
            verify(shown("liqFlowWorking").text.indexOf("2 minutes") > 0, shown("liqFlowWorking").text)
            fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: "running", provingSeconds: "", steps: [{ name: "bid", status: "pending" }] }
            wait(20)
            compare(shown("liqFlowWorking").text, "Waiting for the network to confirm it.")
        }

        function test_a_late_transaction_stays_on_screen_until_it_was_seen_data() {
            return [{ tag: "applied", settled: "applied", followed: false, title: "went through", says: "carried it out" },
                { tag: "reverted", settled: "reverted", followed: false, title: "was refused", says: "No tokens moved" },
                { tag: "moved", settled: "moved", followed: false, title: "probably went through", says: "no receipt" },
                { tag: "followed", settled: "moved", followed: true, title: "One of your transactions", says: "can't tell which" }]
        }
        function test_a_late_transaction_stays_on_screen_until_it_was_seen(data) {
            fake.earlierTransactions = [{ kind: "bid", ownerId: "openLotAccount0001", transactionId: "", recordId: "waits", settled: "", mayBeIncluded: false },
                { kind: "bid", ownerId: "openLotAccount0001", transactionId: "", recordId: "late", settled: data.settled, followed: data.followed, mayBeIncluded: false }]
            bidPage()
            verify(shown("liqEarlierNotice").title.indexOf(data.title) >= 0, shown("liqEarlierNotice").title)
            verify(shown("liqEarlierNotice").message.indexOf(data.says) >= 0, shown("liqEarlierNotice").message)
            press("liqEarlierSeen")
            compare(fake.seen, "late")
            verify(!shown("liqEarlierSeen"))
        }

        function test_until_the_wallet_answers_it_does_not_say_that_the_network_has_it() {
            open()
            fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: "running", steps: [{ name: "bid", status: "submitting" }] }
            wait(20)
            verify(shown("liqFlowWorking").text.indexOf("Your wallet tries it out first, then sends it.") === 0, shown("liqFlowWorking").text)
        }

        function test_a_step_that_ended_before_it_was_sent_keeps_trying_nothing() {
            open()
            fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: "failed", error: "account_read_failed", reason: "sequencer_unreachable",
                steps: [{ name: "bid", status: "failed", error: "account_read_failed", reason: "sequencer_unreachable" }] }
            wait(20)
            const said = shown("liqFlowError").message
            verify(said.indexOf("nothing was sent") > 0 && said.indexOf("sequencer_unreachable") > 0 && said.indexOf("keeps trying") < 0, said)
        }

        function test_a_private_account_is_set_up_in_two_steps_and_filled() {
            bidPage()
            press("liqPrivateOpen")
            press("liqPrivateCreate")
            compare(fake.created, 1)
            // One that holds the other token can't hold this one as well.
            fake.privateAccounts = [{ id: "hiddenAccount0002", native: "0", stablecoins: null, collateral: "4" }]
            wait(20)
            compare(shown("liqPrivateCreate").text, "Create a private account")
            // Nor can one with a token this app knows nothing about.
            fake.privateAccounts = fake.privateAccounts.concat([{ id: "hiddenAccount0003", native: "0", stablecoins: null, collateral: null, otherToken: true }])
            wait(20)
            compare(shown("liqPrivateCreate").text, "Create a private account")
            fake.privateAccounts = fake.privateAccounts.concat([{ id: "hiddenAccount0001", native: "0", stablecoins: null, collateral: null }])
            wait(20)
            verify(shown("liqPrivatePrepare") && !shown("liqPrivateAmount"))
            tryVerify(function() { return shown("liqPrivateSendButton") !== null && shown("liqPrivateSendButton").enabled })
            press("liqPrivateSendButton")
            compare(fake.started.action, "prepare")
            compare(fake.started.accountId, "hiddenAccount0001")
            compare(fake.started.asset, "stablecoins")
            fake.privateAccounts = [{ id: "hiddenAccount0001", native: "30", stablecoins: "0", collateral: null }]
            wait(20)
            verify(!shown("liqPrivateSendButton").enabled)
            const moves = [["stablecoins", "purseAccount000001", "hiddenAccount0001"], ["native", "payer", "hiddenAccount0001"],
                ["stablecoins", "hiddenAccount0001", "purseAccount000001"], ["native", "hiddenAccount0001", "payer"]]
            for (let i = 0; i < moves.length; ++i) {
                shown("liqPrivateMove").currentIndex = i
                shown("liqPrivateMove").activated(i)
                shown("liqPrivateAmount").text = "20"
                tryVerify(function() { return shown("liqPrivateSendButton").enabled })
                compare(shown("liqPrivateMovePublic").text.indexOf("Putting") === 0, i < 2)
                compare(shown("liqPrivateAmountMax") !== null, i % 2 === 0)
                press("liqPrivateSendButton")
                compare(fake.started.action, "move")
                compare([fake.started.asset, fake.started.fromId, fake.started.toId].join(), moves[i].join())
                compare(fake.started.amount, "20")
            }
        }

        function test_the_wallets_number_for_a_failed_private_run_is_put_in_words() {
            const said = T.explain("dry_run_failed", "send_generic_private_transaction_with_accounts: wallet FFI error 99")
            verify(said.indexOf("FFI") < 0 && said.indexOf("doesn't say why") > 0, said)
            verify(T.explain("dry_run_failed", "no route").indexOf("no route") > 0)
        }

        function test_any_of_several_private_accounts_can_be_chosen() {
            fake.privateAccounts = [{ id: "emptyAccount00001", native: "0", stablecoins: null, collateral: null },
                { id: "hiddenAccount0001", native: "30", stablecoins: "7", collateral: null }, { id: "hiddenAccount0002", native: "30", stablecoins: "9", collateral: null }]
            bidPage()
            press("liqPrivateOpen")
            compare(shown("liqPrivateCreate").text, "Create another one")
            compare(shown("liqPrivateAccount").full, "hiddenAccount0001")
            compare(shown("liqPrivateWhich").model.length, 3)
            shown("liqPrivateWhich").activated(1)
            compare(shown("liqPrivateAccount").full, "hiddenAccount0002")
            shown("liqPrivateWhich").activated(2)
            compare(shown("liqPrivateAccount").full, "emptyAccount00001")
            verify(shown("liqPrivatePrepare"))
        }

        function test_a_claim_to_a_private_account_says_that_the_owner_is_named() {
            fake.privateAccounts = [{ id: "hiddenAccount0002", native: "0", stablecoins: null, collateral: "4" }]
            open()
            app.showAuction("restLotAccount0001")
            tryVerify(function() { return shown("liqClaimButton") !== null && shown("liqClaimButton").enabled })
            verify(!shown("liqClaimPublic"))
            shown("liqClaimTo").activated(1)
            tryVerify(function() { return shown("liqClaimPublic") !== null })
            verify(shown("liqClaimPublic").text.indexOf("the owner of this loan claimed") > 0)
            tryVerify(function() { return shown("liqClaimButton").enabled })
            press("liqClaimButton")
            compare(fake.started.toId, "hiddenAccount0002")
        }

        function test_a_minimum_of_ones_own_stays() {
            bidPage()
            shown("liqPay").text = "100000"
            tryCompare(shown("liqMinimum"), "text", "127,872")
            shown("liqMinimum").text = "127000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            fake.overview = fake.view(101)
            wait(400)
            compare(shown("liqMinimum").text, "127000")
            press("liqBidButton")
            compare(fake.started.minimumCollateral, "127000")
        }

        function test_the_most_a_fee_can_be_is_shown_and_agreed_to() {
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            compare(shown("liqBidFeeMaximum").full, "4000000")
            // It goes up with the blocks, and the page follows without turning the button off.
            fake.respond = function(request) { return request.test ? { fee: { expected: "1500000", held: "2100000", maximum: "4200000" } } : {} }
            fake.overview = fake.view(101)
            tryVerify(function() {
                verify(shown("liqBidButton").enabled)
                return shown("liqBidFeeMaximum").full === "4200000"
            }, 12000)
            press("liqBidButton")
            compare(fake.started.shown.fee.maximum, "4200000")
        }

        function test_a_fee_that_rose_past_it_is_asked_for_again() {
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            fake.respond = function(request) { return request.test ? { fee: { expected: "1500000", held: "2100000", maximum: "4200000" } } : {} }
            fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: "running", steps: [] }
            wait(50)
            fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: "failed", error: "not_sent:fee_rose", reason: "", steps: [{ name: "bid", status: "failed" }] }
            tryVerify(function() { return shown("liqBidFeeMaximum") !== null && shown("liqBidFeeMaximum").full === "4200000" }, 2000)
        }

        function test_blocks_that_cannot_be_read_leave_the_list_as_it_is() {
            fake.scan = { scannedTo: 90, lastBlock: 90, upToDate: false, scanError: "block_unavailable" }
            open()
            verify(shown("liqScanError").message.indexOf("The blocks after 90, or the accounts they name,") === 0)
            verify(!shown("liqReadError") && !shown("liqScanNotice"))
            compare(find("liqLoanRow", true).length, 2)
            fake.overview = Object.assign(fake.view(101), { auctions: [] })
            app.showAuction("")
            wait(30)
            compare(shown("liqNoAuctions").title, "No auctions found so far")
        }

        function test_a_loan_that_is_left_out_is_not_called_repaid_data() {
            return [{ tag: "left out", left: { loansLeftOut: 3 } }, { tag: "unread", left: { unread: 1, coverage: "accounts_unread" } },
                { tag: "its auction left out", left: { auctionsLeftOut: 1 } }, { tag: "node behind", left: { behind: true, coverage: "node_behind" } }]
        }
        function test_a_loan_that_is_left_out_is_not_called_repaid(data) {
            open()
            verify(shown("liqAllListed"))
            press("liqLoanOpen")
            const view = fake.view(101)
            view.loans = [view.loans[1]]
            fake.overview = Object.assign(view, data.left)
            wait(30)
            compare(shown("liqLoanGone").title, "This loan isn't on the list now")
            app.showLoan("")
            wait(30)
            // The sum of the debt is about loans, not auctions.
            compare(shown("liqAllListed") !== null, data.tag === "its auction left out")
            compare(shown("liqLoansLeftOut") !== null, data.tag === "left out")
        }

        function test_a_loan_that_is_gone_was_repaid_only_when_nothing_is_left_to_look_at() {
            open()
            press("liqLoanOpen")
            const view = fake.view(101)
            view.loans = [view.loans[1]]
            fake.overview = Object.assign({}, view, { doubtful: 2 })
            wait(30)
            compare(shown("liqLoanGone").message.indexOf("It was repaid or liquidated."), 0)
            fake.overview = Object.assign({}, view, { doubtful: 0 })
            wait(30)
            compare(shown("liqLoanGone").message, "It was repaid.")
        }

        function test_an_auction_a_node_behind_has_not_seen_is_said_to_be_that() {
            open()
            app.showAuction("notHereAccount0001")
            fake.overview = Object.assign(fake.view(101), { coverage: "node_behind", behind: true })
            wait(30)
            verify(shown("liqAuctionMissing").message.indexOf("node is behind") > 0)
        }

        function test_what_happens_if_someone_bids_first() {
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqRival") !== null })
            shown("liqRival").text = "650000"
            tryVerify(function() { return shown("liqRivalResult") !== null })
            verify(shown("liqRivalResult").text.replace(/\u200b/g, "").indexOf("Then you get 77,000 collateral, pay 60,000 and 40,000 come back") === 0)
            fake.respond = function(request) { return request.rivalPay ? { afterRival: { accepted: false, refusals: [{ code: "auction_over" }] } } : {} }
            shown("liqRival").text = "700000"
            tryVerify(function() { return shown("liqRivalResult") !== null && shown("liqRivalResult").text.indexOf("Then your bid is refused") === 0 })
            // Only a question: the bid is still the same.
            verify(shown("liqBidButton").enabled)
            press("liqBidButton")
            compare(fake.started.rivalPay, undefined)
        }

        function test_a_refusal_comes_into_view_data() { return widths() }
        function test_a_refusal_comes_into_view(data) {
            fake.respond = function() { return { accepted: false, refusals: [{ code: "insufficient_balance", message: "" }] } }
            bidPage(data.width, 700)
            shown("liqPay").text = "600000"
            tryVerify(function() { return shown("liqBidRefusal") !== null })
            tryVerify(function() { return inView(shown("liqBidRefusal")) }, 3000)
            verify(!shown("liqBidButton").enabled)
        }

        function test_the_answer_to_a_click_that_sent_nothing_comes_into_view_data() { return widths() }
        function test_the_answer_to_a_click_that_sent_nothing_comes_into_view(data) {
            bidPage(data.width, 700)
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            fake.refusal = { status: "error", error: "preview_changed", preview: { accepted: false, refusals: [{ code: "auction_over" }] } }
            press("liqBidButton")
            tryVerify(function() { return shown("liqBidRefusal") !== null && inView(shown("liqBidRefusal")) }, 3000)
            verify(shown("liqBidRefusal").message.indexOf("Nothing was sent.") === 0)
        }

        function test_a_payer_that_ran_out_before_the_click_turns_the_button_off() {
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            fake.respond = function(request) { return request.test ? { feeError: "fee_payer_short" } : {} }
            fake.refusal = { status: "error", error: "fee_payer_short" }
            press("liqBidButton")
            tryVerify(function() { return shown("liqBidRefusal") !== null })
            tryVerify(function() { return !shown("liqBidButton").enabled })
            verify(shown("liqBidRefusal"))
        }

        function test_a_payer_only_the_wallet_finds_short_stays_refused() {
            fake.respond = function(request) { return request.test ? { accepted: false, refusals: [{ code: "fee_payer_short" }] } : {} }
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidRefusal") !== null })
            // A new block doesn't clear it by the module's own numbers.
            for (let block = 101; block < 104; ++block) {
                fake.overview = fake.view(block)
                wait(150)
                verify(!shown("liqBidButton").enabled)
                verify(shown("liqBidRefusal"))
            }
            fake.respond = null
            fake.overview = fake.view(110)
            tryVerify(function() { return shown("liqBidButton").enabled })
        }

        function test_accounts_that_were_not_read_are_not_missing() {
            fake.stablecoinHoldings = []
            fake.holdingsError = "account_read_failed"
            bidPage()
            verify(shown("liqBidRefusal").message.indexOf("couldn't be read") >= 0)
            fake.holdingsError = ""
            fake.holdingsRead = false
            wait(20)
            compare(shown("liqBidRefusal").message, "Reading your token accounts.")
            fake.holdingsRead = true
            wait(20)
            verify(shown("liqBidRefusal").message.indexOf("no account that holds this stablecoin") >= 0)
        }

        function test_nothing_new_is_sent_while_one_waits() {
            bidPage()
            shown("liqPay").text = "100000"
            tryVerify(function() { return shown("liqBidButton").enabled })
            for (const state of ["running", "unknown"]) {
                fake.flow = { kind: "bid", ownerId: "openLotAccount0001", state: state, steps: [{ name: "bid", status: "pending" }], error: state === "unknown" ? "restored" : "" }
                wait(20)
                verify(!shown("liqBidButton").enabled)
                verify(shown("liqFlow"))
            }
        }

        function test_after_a_restart_the_app_says_when_nothing_was_sent() {
            bidPage()
            const left = { kind: "bid", ownerId: "openLotAccount0001", state: "unknown", error: "restored", canStopWaiting: true, blocks: "9", untouched: false, steps: [{ name: "bid", status: "unknown" }] }
            fake.flow = left
            wait(20)
            verify(shown("liqFlowError").message.indexOf("It may have been sent.") > 0)
            fake.flow = Object.assign({}, left, { blocks: "10", untouched: true })
            wait(20)
            const said = shown("liqFlowError").message
            verify(said.indexOf("It wasn't carried out.") === 0 && said.indexOf("same accounts") > 0 && said.indexOf("only one of the two") > 0, said)
            press("liqFlowStop")
            tryVerify(function() { return !shown("liqFlow") })
        }

        function test_moving_network_tokens_says_when_the_payer_runs_short() {
            fake.privateAccounts = [{ id: "hiddenAccount0001", native: "30", stablecoins: "0", collateral: null }]
            fake.respond = function(request) { return Object.assign({ payerBalance: "40000000" }, request.test ? { fee: { expected: "1400000", held: "2000000", maximum: "4000000" } } : {}) }
            bidPage()
            press("liqPrivateOpen")
            shown("liqPrivateMove").currentIndex = 1
            shown("liqPrivateMove").activated(1)
            // 40,000,000 less 1,400,000 for the fee and the 16,000,008 that have to stay.
            for (const entry of [["22599992", false], ["22599993", true]]) {
                shown("liqPrivateAmount").text = entry[0]
                tryVerify(function() { return shown("liqPrivateSendButton").enabled })
                compare(shown("liqPrivateReserve") !== null, entry[1])
            }
            // It informs, and doesn't forbid. Stablecoins don't count.
            shown("liqPrivateMove").currentIndex = 0
            shown("liqPrivateMove").activated(0)
            shown("liqPrivateAmount").text = "20"
            tryVerify(function() { return shown("liqPrivateSendButton").enabled })
            verify(!shown("liqPrivateReserve"))
        }

        function test_a_reverted_bid_says_who_was_first() {
            open()
            fake.flow = { kind: "bid", ownerId: "doneLotAccount0001", state: "failed", error: "transaction_reverted", steps: [{ name: "bid", status: "failed" }] }
            wait(20)
            verify(shown("liqFlowError").message.indexOf("Someone else bid first, and the auction is over.") > 0)
            verify(shown("liqFlowError").message.indexOf("only the network fee is gone") > 0)
        }

        function test_only_the_owner_can_claim() {
            open()
            app.showAuction("")
            // Open ones first, then what can be claimed.
            compare(find("liqAuctionRow", true).map(function(row) { return row.modelData.status }).join(), "open,claimable,finished")
            app.showAuction("restLotAccount0001")
            tryVerify(function() { return shown("liqClaimButton") !== null && shown("liqClaimButton").enabled })
            press("liqClaimButton")
            compare(fake.started.action, "claim")
            compare(fake.started.toId, "chestAccount000001")
            fake.ownAccounts = []
            wait(20)
            verify(!shown("liqClaimButton"))
            verify(shown("liqClaimText").text.indexOf("mineOwner00000001") > 0)
        }

        // The next block prices a bid at the last block's time, however long it takes to come.
        function test_no_price_is_promised_that_the_next_block_does_not_give() {
            // The last block is ten minutes old, and the app has just asked for it.
            const view = fake.view(100)
            const asked = Date.now()
            view.chainTime = String(asked - 600000)
            fake.overview = view
            fake.readAt = String(asked)
            bidPage()
            // Looked at before the app's own clock can tick.
            app.now = asked
            compare(shown("liqDiscount").value, "3%")
            compare(shown("liqPrice").value, "0.776")
            // 3 % and ten minutes more; the maximum is 1,400 seconds after the last block.
            verify(shown("liqEstimate").text.indexOf("about 6%") > 0, shown("liqEstimate").text)
            verify(shown("liqEstimate").text.indexOf("in about 13 minutes") > 0, shown("liqEstimate").text)
            compare(shown("liqNoBlocks").title, "No new block for 10 minutes")
            app.now = asked + 9000000
            compare(shown("liqDiscount").value, "3%")
            verify(shown("liqEstimate").text.indexOf("about 10%") > 0, shown("liqEstimate").text)
        }
        function test_a_collateral_price_runs_out_while_no_block_comes() {
            const view = fake.view(100)
            view.chainTime = String(Date.now() - 1200000)
            // Ten minutes from its limit at the last block, ten minutes over it now.
            view.deployment.price = { timestamp: String(Date.now() - 21600000 - 600000) }
            fake.overview = view
            fake.respond = function() { return { laterRefusals: [{ code: "price_stale" }] } }
            open()
            verify(shown("liqPriceOver"))
            verify(shown("liqStatusLine").text.indexOf("collateral price 6 hours old, too old after 6 hours") > 0, shown("liqStatusLine").text)
            press("liqLoanOpen")
            tryVerify(function() { return shown("liqLater") !== null })
            verify(shown("liqLater").message.indexOf("Only the next block") >= 0, shown("liqLater").message)
        }

        // One account that can't be read says nothing about what the wallet holds.
        function test_an_account_that_cannot_be_read_is_not_a_missing_one_data() {
            return [{ tag: "bid", page: "openLotAccount0001", notice: "liqBidRefusal" }, { tag: "claim", page: "restLotAccount0001", notice: "liqClaimRefusal" },
                { tag: "liquidate", page: "", notice: "liqLiquidateRefusal" }]
        }
        function test_an_account_that_cannot_be_read_is_not_a_missing_one(data) {
            fake.collateralHoldings = []
            fake.holdingsUnread = 1
            open()
            if (data.page === "") app.showLoan("riskyOwnerAccount1")
            else app.showAuction(data.page)
            wait(30)
            const message = shown(data.notice).message
            verify(message.indexOf("no account") < 0 && message.indexOf("Create one") < 0, message)
            verify(message.indexOf("couldn't be read") > 0, message)
            // The ones that were read can be used, and the list says that it is short.
            fake.collateralHoldings = [{ id: "chestAccount000001", balance: "50" }]
            wait(30)
            verify(!shown(data.notice) || shown(data.notice).message.indexOf("read") < 0)
            verify(shown("liqIncomplete"))
        }

        // The loan's own state is newer than the list of auctions while blocks are left to read.
        function test_a_loan_that_is_gone_is_not_called_repaid_before_all_blocks_are_read() {
            open()
            press("liqLoanOpen")
            const view = fake.view(101)
            view.loans = [view.loans[1]]
            view.coverage = "scanning"
            fake.overview = view
            wait(30)
            verify(shown("liqLoanGone").message !== "It was repaid.")
            verify(shown("liqLoanGone").message.indexOf("still reading") > 0, shown("liqLoanGone").message)
            view.coverage = "complete"
            fake.overview = Object.assign({}, view)
            wait(30)
            compare(shown("liqLoanGone").message, "It was repaid.")
        }
        function test_an_old_auction_does_not_make_a_repaid_loan_liquidated() {
            const before = fake.view(100)
            before.chainTime = "5000"
            before.auctions.push(fake.auction("oldLotAccount00001", "finished", "riskyOwnerAccount1"))
            fake.overview = before
            open()
            press("liqLoanOpen")
            fake.overview = Object.assign({}, before, { block: 101, chainTime: "6000", loans: [before.loans[1]] })
            wait(30)
            compare(shown("liqLoanGone").message, "It was repaid.")
        }
        function test_a_settled_transaction_the_pages_do_not_show_yet_is_not_denied() {
            fake.overview = Object.assign(fake.view(100), { auctions: [] })
            fake.behindId = "riskyOwnerAccount1"
            open()
            app.showAuction("")
            verify(shown("liqNoAuctions").title !== "No auctions yet")
        }
        function test_why_a_transaction_was_refused_waits_for_newer_numbers_data() {
            return [{ tag: "a bid", kind: "bid", id: "openLotAccount0001", never: "still open" },
                { tag: "a liquidation", kind: "liquidate", id: "riskyOwnerAccount1", never: "added collateral" },
                { tag: "an auction that isn't shown", kind: "bid", id: "notHereAccount0001", never: "still open", current: true },
                { tag: "nothing read yet", kind: "liquidate", id: "riskyOwnerAccount1", never: "Someone else liquidated", unread: true }]
        }
        function test_why_a_transaction_was_refused_waits_for_newer_numbers(data) {
            if (data.unread) fake.overview = {}
            else if (!data.current) fake.behindId = data.id
            open()
            fake.flow = { kind: data.kind, ownerId: data.id, state: "failed", error: "transaction_reverted", steps: [{ name: data.kind, status: "failed" }] }
            wait(20)
            verify(shown("liqFlowError").message.indexOf(data.never) < 0, shown("liqFlowError").message)
            verify(shown("liqFlowError").message.indexOf("only the network fee is gone") > 0)
        }

        function test_text() {
            compare(T.percent("1234567890000000000000000000"), "123.46%")
            compare(T.price(0.776), "0.776")
            compare(T.price(1 / 1.25), "0.8")
            compare(T.price(1234567.8), "1,234,568")
            compare(T.price(NaN), "–")
            compare(T.duration(61000), "61 seconds")
            compare(T.duration(7200000), "2 hours")
            compare(T.signed("-1234"), "−1,234")
            verify(T.isLarger("10", "9") && !T.isLarger("9", "10") && !T.isLarger("0010", "10"))
            compare(T.standing({ health: "990000000" }), "1% below the line")
            compare(T.standing({ health: "999999000" }), "Just below the line")
            compare(T.standing({ health: "1000001000" }), "Just above the line")
            verify(T.explain("fee_payer_short").indexOf("doesn't hold enough") > 0 && T.explain("fee_payer_short").indexOf("went up") > 0)
            compare(T.standing({ health: null }), "No ratio to compare")
            // The wallet menu then names another account, which nobody chose.
            verify(T.explain("fee_payer_short").indexOf("already names it") > 0)
            verify(T.proofTime().indexOf("memory") > 0)
            verify(T.explain("not_sent:fee_payer_short").indexOf("Nothing was sent") === 0)
        }
    }
}
