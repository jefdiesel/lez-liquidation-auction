import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls

import "pages"
import "parts"
import "parts/LiqText.js" as T

Item {
    id: root

    objectName: "liquidationApp"

    readonly property var runtime: logos
    readonly property var replica: logos.module("liquidation_ui")
    readonly property var accountModel: logos.model("liquidation_ui", "accountModel")
    property bool ready: false
    readonly property var backend: ready ? replica : null

    // The loan or auction that is open, or empty for the list.
    property string positionId: ""
    property string auctionId: ""
    // Which of the ledger's auctions is open, "surplus" or "debt", or empty for the ledger.
    property string systemKind: ""
    property double now: Date.now()
    readonly property var overview: backend ? backend.overview : ({})
    readonly property var auctions: Array.from(overview.auctions || [])
    readonly property var loans: Array.from(overview.loans || [])
    // The ledger of bad debt with its two auctions; null until it was read.
    readonly property var system: overview.system || null
    readonly property var flow: backend ? backend.flow : ({})

    function auctionOf(id) {
        for (const auction of root.auctions)
            if (auction.auctionId === id) return auction
        for (const kind of ["surplus", "debt"]) {
            const auction = root.systemAuction(kind)
            if (auction !== null && auction.auctionId === id) return auction
        }
        return null
    }
    // The latest one of its kind, or null.
    function systemAuction(kind) {
        return root.system ? (kind === "debt" ? root.system.debtAuction : root.system.surplusAuction) || null : null
    }
    function loanOf(id) {
        for (const loan of root.loans)
            if (loan.positionId === id) return loan
        return null
    }
    // A finished action's result stays until the user moves on. A failed one stays until it
    // is dismissed.
    function leave() {
        if (root.flow.state === "done")
            root.runtime.watch(root.backend.dismissFlow(), function() {}, function() {})
        page.contentY = 0
    }
    function showLoan(id) {
        root.leave()
        root.positionId = id
        bar.currentIndex = 0
    }
    function showAuction(id) {
        root.leave()
        root.auctionId = id
        bar.currentIndex = 1
    }
    function showSystem(kind) {
        root.leave()
        root.systemKind = kind
        bar.currentIndex = 2
    }

    Timer {
        interval: 1000
        running: root.visible
        repeat: true
        onTriggered: root.now = Date.now()
    }

    Rectangle {
        anchors.fill: parent
        color: Theme.palette.background
    }

    Connections {
        target: logos
        function onViewModuleReadyChanged(moduleName, isReady) {
            if (moduleName === "liquidation_ui")
                root.ready = isReady && root.replica !== null
        }
    }
    Component.onCompleted: root.ready = root.replica !== null && logos.isViewModuleReady("liquidation_ui")

    property string flowState: T.clean(flow.state)
    onFlowStateChanged: {
        // What became of it is at the top of the page.
        if (flowState === "failed" || flowState === "unknown" || flowState === "done")
            page.contentY = 0
        // The loan has turned into an auction: go there, with the result still on the page.
        if (flowState === "done" && flow.kind === "liquidate" && bar.currentIndex === 0 && root.positionId === flow.ownerId) {
            root.auctionId = T.clean(flow.auctionId)
            root.positionId = ""
            bar.currentIndex = 1
        }
    }

    LiqBar {
        id: bar
        anchors { top: parent.top; left: parent.left; right: parent.right }
        backend: root.backend
        accountModel: root.accountModel
        runtime: root.runtime
        onCurrentIndexChanged: page.contentY = 0
    }

    LiqScroll {
        id: page
        objectName: "liqPage"
        anchors { top: bar.bottom; left: parent.left; right: parent.right; bottom: parent.bottom }

        LiqFlow {
            flow: root.flow
            auction: root.auctionOf(T.clean(root.flow.kind === "liquidate" ? root.flow.auctionId : root.flow.ownerId))
            loanGone: root.flow.kind === "liquidate" && root.loanOf(T.clean(root.flow.ownerId)) === null
            current: root.overview.block !== undefined && T.clean(root.backend.overviewError) === "" && T.clean(root.backend.behindId) === ""
            onDismissed: root.runtime.watch(root.backend.dismissFlow(), function() {}, function() {})
            onStopRequested: root.runtime.watch(root.backend.stopWaiting(), function() {}, function() {})
        }
        LiqOutcome {
            Layout.fillWidth: true
            backend: root.backend
        }
        LiqNotices {
            Layout.fillWidth: true
            backend: root.backend
            now: root.now
        }
        // Here as well as beside every button that sends: the first thing seen after a start.
        LiqEarlier {
            Layout.fillWidth: true
            shown: bar.currentIndex === 0 ? root.positionId === "" : bar.currentIndex === 1 ? root.auctionId === "" : root.systemKind === ""
            backend: root.backend
        }

        LiqLoansPage {
            Layout.fillWidth: true
            visible: bar.currentIndex === 0 && root.positionId === ""
            windowClass: page.windowClass
            backend: root.backend
            loans: root.loans
            onSelected: function(id) { root.showLoan(id) }
        }
        LiqLoanPage {
            Layout.fillWidth: true
            visible: bar.currentIndex === 0 && root.positionId !== ""
            windowClass: page.windowClass
            backend: root.backend
            runtime: root.runtime
            positionId: root.positionId
            loan: root.loanOf(root.positionId)
            auctions: root.auctions
            now: root.now
            onBack: root.showLoan("")
            onAuctionRequested: function(id) { root.showAuction(id) }
            onExplained: function(notice) { page.show(notice) }
            onStarted: page.contentY = 0
        }
        LiqAuctionsPage {
            Layout.fillWidth: true
            visible: bar.currentIndex === 1 && root.auctionId === ""
            windowClass: page.windowClass
            backend: root.backend
            auctions: root.auctions
            now: root.now
            onSelected: function(id) { root.showAuction(id) }
        }
        LiqAuctionPage {
            Layout.fillWidth: true
            visible: bar.currentIndex === 1 && root.auctionId !== ""
            windowClass: page.windowClass
            backend: root.backend
            runtime: root.runtime
            auctionId: root.auctionId
            auction: root.auctionOf(root.auctionId)
            now: root.now
            onBack: root.showAuction("")
            onExplained: function(notice) { page.show(notice) }
            onStarted: page.contentY = 0
        }
        LiqLedgerPage {
            Layout.fillWidth: true
            visible: bar.currentIndex === 2 && root.systemKind === ""
            windowClass: page.windowClass
            backend: root.backend
            runtime: root.runtime
            system: root.system
            now: root.now
            onSelected: function(kind) { root.showSystem(kind) }
            onExplained: function(notice) { page.show(notice) }
            onStarted: page.contentY = 0
        }
        LiqSystemPage {
            Layout.fillWidth: true
            visible: bar.currentIndex === 2 && root.systemKind !== ""
            windowClass: page.windowClass
            backend: root.backend
            runtime: root.runtime
            kind: root.systemKind
            system: root.system
            auction: root.systemAuction(root.systemKind)
            now: root.now
            onBack: root.showSystem("")
            onExplained: function(notice) { page.show(notice) }
            onStarted: page.contentY = 0
        }
        LogosText {
            Layout.fillWidth: true
            objectName: "liqFirstVersion"
            wrapMode: Text.WordWrap
            color: Theme.palette.textTertiary
            font.pixelSize: Theme.typography.secondaryText
            text: qsTr("A first version, not audited: not for real funds. Amounts are in whole units of each token. It lists the loans of public accounts only.")
        }
    }
}
