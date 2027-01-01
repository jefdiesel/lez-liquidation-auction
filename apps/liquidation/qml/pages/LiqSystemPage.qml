pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "../parts"
import "../parts/LiqText.js" as T

// The surplus or the debt auction: the one that is open and the way to bid, or the last one and
// the way to start the next.
ColumnLayout {
    id: root

    property string windowClass: "desktop"
    property var backend: null
    property var runtime: null
    // "surplus" or "debt", or empty while the page isn't open.
    property string kind: ""
    property var system: null
    // The latest of its kind, or null before the first.
    property var auction: null
    property double now: 0

    signal back()
    signal explained(Item notice)
    signal started()

    readonly property bool debt: kind === "debt"
    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool usable: system !== null && system.auctionsAvailable === true
    readonly property bool open: auction !== null && auction.status === "open"
    readonly property bool closable: open && auction.closable === true
    readonly property bool connected: backend !== null && backend.isWalletOpen
    readonly property string revision: [overview.block, backend ? backend.feePayerId : "", backend ? backend.flow.state : ""].join("/")

    spacing: Theme.spacing.large

    LogosButton {
        objectName: "liqSystemBack"
        text: qsTr("Surplus and debt")
        onClicked: root.back()
    }

    LogosStateView {
        iconSource: ""
        objectName: "liqSystemMissing"
        Layout.fillWidth: true
        Layout.preferredHeight: 240
        visible: !root.usable
        kind: root.system === null ? LogosStateView.Loading : LogosStateView.Empty
        title: root.system === null ? qsTr("Reading this auction") : qsTr("No surplus and no debt auctions here")
        message: root.system === null ? "" : T.explain(root.system.available === true ? "no_protocol_token" : "no_system_auctions")
    }

    GridLayout {
        Layout.fillWidth: true
        visible: root.usable
        columns: root.windowClass === "desktop" ? 2 : 1
        columnSpacing: Theme.spacing.large
        rowSpacing: Theme.spacing.large

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 480
            objectName: "liqSystemCard"
            title: T.systemTitle(root.kind) + (root.auction ? ": " + T.auctionStatus(root.auction) : "")

            LogosText {
                objectName: "liqSystemAbout"
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                text: T.systemAbout(root.kind)
            }
            LogosText {
                objectName: "liqNoneYet"
                Layout.fillWidth: true
                visible: root.auction === null
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                text: qsTr("There hasn't been one yet.")
            }
            LiqBalanceBar {
                objectName: "liqSystemLeft"
                Layout.fillWidth: true
                visible: root.auction !== null
                label: root.debt ? qsTr("Debt left to cover") : qsTr("Stablecoins left")
                remaining: root.auction ? T.clean(root.auction.left) : ""
                whole: root.auction ? T.clean(root.debt ? root.auction.debtToCover : root.auction.lot) : ""
            }
            LiqValue {
                objectName: "liqSystemPrice"
                visible: root.open
                label: root.debt ? qsTr("You get in the next block, protocol tokens per stablecoin") : qsTr("You pay in the next block, protocol tokens per stablecoin")
                value: root.open ? T.price(T.fraction(root.auction.price)) : ""
                strong: true
            }
            LogosText {
                objectName: "liqNextPrice"
                Layout.fillWidth: true
                visible: root.open
                wrapMode: Text.WordWrap
                text: root.open ? T.nextStep(root.auction, root.now) : ""
            }
            LiqValue {
                objectName: "liqPriceLimit"
                visible: root.open && T.clean(root.auction.nextPrice) !== ""
                label: root.debt ? qsTr("The most it will give") : qsTr("The lowest price it will reach")
                value: visible ? T.price(T.fraction(root.auction.schedule.limit)) : ""
            }
            LogosText {
                objectName: "liqSystemEnd"
                Layout.fillWidth: true
                visible: root.open
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                font.pixelSize: Theme.typography.secondaryText
                text: {
                    if (!root.open)
                        return ""
                    const moves = root.debt ? qsTr("It never gives less than before, and only blocks count the time.")
                        : qsTr("The price never goes up, and only blocks count the time.")
                    const from = T.clean(root.auction.closableFrom)
                    return moves + " " + (root.closable ? qsTr("Its last price has stood long enough: anyone may close it now. Until someone does, it takes bids.")
                        : from === "" ? "" : Number(from) > root.now ? qsTr("If nobody takes the rest, anyone can close it in about %1.").arg(T.duration(Number(from) - root.now))
                        : qsTr("If nobody takes the rest, anyone can close it in one of the next blocks."))
                }
            }
            LiqValue {
                objectName: "liqSystemRest"
                visible: root.open && root.auction.costOfRest !== null && root.auction.costOfRest !== undefined
                label: qsTr("The rest costs, in the next block")
                value: visible ? T.amount(root.auction.costOfRest.pay) : ""
                full: visible ? T.clean(root.auction.costOfRest.pay) : ""
                unit: root.debt ? qsTr("stablecoins") : qsTr("protocol tokens")
            }
            LiqValue {
                objectName: "liqTokensMoved"
                visible: root.auction !== null
                label: root.debt ? qsTr("Protocol tokens minted so far") : qsTr("Protocol tokens burned so far")
                value: root.auction ? T.amount(root.debt ? root.auction.protocolTokensMinted : root.auction.protocolTokensBurned) : ""
                full: root.auction ? T.clean(root.debt ? root.auction.protocolTokensMinted : root.auction.protocolTokensBurned) : ""
            }
            LiqValue {
                objectName: "liqReturned"
                visible: root.auction !== null && !T.isZero(root.auction.returned)
                label: root.debt ? qsTr("Went back to the bad debt") : qsTr("Went back to the surplus")
                value: root.auction ? T.amount(root.auction.returned) : ""
                full: root.auction ? T.clean(root.auction.returned) : ""
            }
            LiqValue {
                visible: root.auction !== null
                label: qsTr("Auction")
                value: root.auction ? T.shortId(root.auction.auctionId) : ""
                full: root.auction ? T.clean(root.auction.auctionId) : ""
            }
        }

        LiqBidPanel {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 600
            visible: root.open
            backend: root.backend
            runtime: root.runtime
            auction: root.open ? root.auction : null
            onStarted: root.started()
            onExplained: function(notice) { root.explained(notice) }
        }

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 600
            objectName: "liqStartPanel"
            visible: !root.open
            title: T.actionTitle("start", root.kind)

            LogosText {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                text: root.debt
                    ? qsTr("Anyone may do this when there is enough bad debt. Surplus pays what it can first. You get nothing for starting it, and pay the network fee.")
                    : qsTr("Anyone may do this when there is no bad debt and enough surplus. You get nothing for starting it, and pay the network fee.")
            }
            LiqPreviewer {
                id: starter
                backend: root.backend
                runtime: root.runtime
                readonly property string key: root.visible && root.usable && !root.open && root.connected ? root.kind : ""
                onKeyChanged: request = key === "" ? null : { action: "start", kind: key }
                revision: root.revision
            }
            LogosSpinner {
                Layout.alignment: Qt.AlignHCenter
                visible: starter.loading
                running: visible
                Accessible.name: qsTr("Calculating")
            }
            LiqValue {
                objectName: "liqStartLot"
                visible: starter.preview !== null
                label: root.debt ? qsTr("Debt to cover") : qsTr("Stablecoins for sale")
                value: starter.preview ? T.amount(starter.preview.lot) : ""
                full: starter.preview ? T.clean(starter.preview.lot) : ""
                strong: true
            }
            LiqValue {
                visible: starter.preview !== null
                label: qsTr("Starts at, protocol tokens per stablecoin")
                value: starter.preview ? T.price(T.fraction(starter.preview.price)) : ""
            }
            LiqValue {
                visible: starter.preview !== null && starter.preview.schedule !== undefined
                label: root.debt ? qsTr("Rises at most to") : qsTr("Falls at most to")
                value: visible ? T.price(T.fraction(starter.preview.schedule.limit)) : ""
            }
            LiqValue {
                visible: starter.preview !== null && starter.preview.schedule !== undefined
                label: qsTr("The price moves every")
                value: visible ? T.duration(starter.preview.schedule.stepMilliseconds) : ""
            }
            LiqValue {
                objectName: "liqMintsAtMost"
                visible: root.debt && starter.preview !== null
                label: qsTr("Protocol tokens minted, at most")
                value: visible ? T.amount(starter.preview.protocolTokensAtMost) : ""
                full: visible ? T.clean(starter.preview.protocolTokensAtMost) : ""
            }
            LogosNotice {
                objectName: "liqStartLater"
                Layout.fillWidth: true
                shown: starter.preview !== null && starter.preview.accepted === true && Array.from(starter.preview.laterRefusals || []).length > 0
                severity: LogosNotice.Info
                title: qsTr("A slow block could refuse this")
                message: qsTr("The surplus grows with every block and pays off bad debt first, so there may be too little left for an auction by then. Then nothing happens, and the network fee is lost.")
            }
            LogosText {
                Layout.fillWidth: true
                visible: starter.preview !== null && starter.preview.accepted === true
                wrapMode: Text.WordWrap
                text: qsTr("Someone else may start it first. Then yours does nothing, and the network fee is lost.")
            }
            LiqSend {
                Layout.fillWidth: true
                name: "liqStart"
                backend: root.backend
                runtime: root.runtime
                previewer: starter
                subjectId: root.kind
                missing: root.visible && !root.open && !root.connected ? T.explain("wallet_unavailable") : ""
                text: qsTr("Start the auction")
                onStarted: root.started()
                onExplained: function(notice) { root.explained(notice) }
            }
        }

        LiqPrivate {
            Layout.alignment: Qt.AlignTop
            Layout.columnSpan: root.windowClass === "desktop" ? 2 : 1
            visible: root.connected && root.open
            backend: root.backend
            runtime: root.runtime
            token: T.sale(root.kind).pays
            onStarted: root.started()
            onExplained: function(notice) { root.explained(notice) }
        }

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.columnSpan: root.windowClass === "desktop" ? 2 : 1
            objectName: "liqClosePanel"
            visible: root.closable
            title: T.actionTitle("close", root.kind)

            LogosText {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                text: root.debt
                    ? qsTr("Anyone may do this now. What nobody covered goes back to the bad debt, and a new auction can start. You get nothing for it, and pay the network fee.")
                    : qsTr("Anyone may do this now. What nobody bought goes back to the surplus, and a new auction can start. You get nothing for it, and pay the network fee.")
            }
            LiqPreviewer {
                id: closer
                backend: root.backend
                runtime: root.runtime
                readonly property string key: root.visible && root.closable && root.connected ? T.clean(root.auction.auctionId) : ""
                onKeyChanged: request = key === "" ? null : { action: "close", auctionId: key }
                revision: root.revision
            }
            LiqValue {
                objectName: "liqGoesBack"
                visible: closer.preview !== null
                label: qsTr("Goes back")
                value: closer.preview ? T.amount(closer.preview.returned) : ""
                full: closer.preview ? T.clean(closer.preview.returned) : ""
                unit: qsTr("stablecoins")
                strong: true
            }
            LiqSend {
                Layout.fillWidth: true
                name: "liqClose"
                backend: root.backend
                runtime: root.runtime
                previewer: closer
                subjectId: root.auction ? T.clean(root.auction.auctionId) : ""
                missing: root.visible && root.closable && !root.connected ? T.explain("wallet_unavailable") : ""
                text: qsTr("Close the auction")
                onStarted: root.started()
                onExplained: function(notice) { root.explained(notice) }
            }
        }
    }
}
