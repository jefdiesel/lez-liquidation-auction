pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "../parts"
import "../parts/LiqText.js" as T

// Open auctions, then those with something to claim, then the finished ones.
ColumnLayout {
    id: root

    property string windowClass: "desktop"
    property var backend: null
    property var auctions: []
    property double now: 0

    signal selected(string auctionId)

    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool loaded: overview.block !== undefined
    readonly property string error: backend ? T.clean(backend.overviewError) : ""
    readonly property bool scanned: loaded && ["scanning", "node_behind", "accounts_unread", "accounts_unchecked"].indexOf(overview.coverage) < 0
        && Number(overview.doubtful || 0) === 0 && T.clean(backend.scan.scanError) === ""
        && T.clean(backend.behindId) === ""
    readonly property var own: backend ? Array.from(backend.ownAccounts) : []
    readonly property var rows: {
        const rank = ["open", "claimable", "finished"]
        return auctions.map(function(auction, index) { return { auction: auction, index: index } })
            .sort(function(a, b) { return rank.indexOf(a.auction.status) - rank.indexOf(b.auction.status) || a.index - b.index })
            .map(function(row) { return row.auction })
    }
    property int most: 30

    spacing: Theme.spacing.large

    LogosText {
        Layout.fillWidth: true
        visible: root.rows.length > 0
        text: qsTr("Auctions")
        font.pixelSize: Theme.typography.panelTitleText
        font.weight: Theme.typography.weightBold
    }

    LogosNotice {
        objectName: "liqAuctionsLeftOut"
        Layout.fillWidth: true
        shown: Number(root.overview.auctionsLeftOut || 0) > 0
        severity: LogosNotice.Info
        title: qsTr("%1 more auctions aren't listed").arg(T.group(root.overview.auctionsLeftOut))
        message: qsTr("The list has the newest ones and the ones with the most debt left.")
    }

    LogosCardGrid {
        Layout.fillWidth: true
        visible: root.rows.length > 0
        minimumCellWidth: 320
        maximumColumns: 3

        Repeater {
            model: root.rows.slice(0, root.most)
            LiqCard {
                id: card
                required property var modelData
                readonly property bool open: modelData.status === "open"
                readonly property bool mine: root.own.indexOf(modelData.positionId) >= 0
                readonly property bool toClaim: modelData.status === "claimable" && mine
                objectName: "liqAuctionRow"

                LogosBadge {
                    text: card.toClaim ? qsTr("Collateral to claim") : T.auctionStatus(card.modelData)
                    color: card.open ? Theme.palette.success : card.modelData.status === "claimable" ? Theme.palette.warning : Theme.palette.textSecondary
                }
                LiqBalanceBar {
                    Layout.fillWidth: true
                    label: qsTr("Collateral left")
                    remaining: T.clean(card.modelData.collateralLeft)
                    whole: T.clean(card.modelData.collateralSeized)
                }
                LiqBalanceBar {
                    Layout.fillWidth: true
                    visible: card.open
                    label: qsTr("Debt left")
                    remaining: T.clean(card.modelData.debtLeft)
                    whole: T.clean(card.modelData.debtToCover)
                }
                LiqValue {
                    visible: card.open
                    label: qsTr("Discount at the last block")
                    value: T.percent(card.modelData.discount)
                    strong: true
                }
                LiqValue {
                    visible: card.open
                    label: qsTr("Price, stablecoins per unit")
                    value: T.price(T.fraction(card.modelData.price))
                }
                LiqValue {
                    label: card.mine ? qsTr("Your account") : qsTr("From the loan of")
                    value: T.shortId(card.modelData.positionId)
                    full: T.clean(card.modelData.positionId)
                }
                LogosButton {
                    objectName: "liqAuctionOpen"
                    Layout.fillWidth: true
                    variant: card.open || card.toClaim ? LogosButton.Variant.Primary : LogosButton.Variant.Secondary
                    text: card.open ? qsTr("Bid") : card.toClaim ? T.breakable(qsTr("Claim %1 collateral").arg(T.amount(card.modelData.collateralLeft))) : qsTr("Look closer")
                    Accessible.name: qsTr("%1: auction %2").arg(text).arg(T.shortId(card.modelData.auctionId))
                    onClicked: root.selected(card.modelData.auctionId)
                }
            }
        }
    }
    LogosButton {
        objectName: "liqMoreAuctions"
        visible: root.rows.length > root.most
        text: qsTr("Show more (%1 left)").arg(T.group(root.rows.length - root.most))
        onClicked: root.most += 30
    }

    LogosStateView {
        iconSource: ""
        objectName: "liqNoAuctions"
        Layout.fillWidth: true
        Layout.preferredHeight: 240
        visible: root.rows.length === 0 && (root.loaded || root.error === "" || root.error === "sequencer_unknown" || root.error === "wallet_unavailable")
        kind: root.loaded && root.error !== "" ? LogosStateView.Error
            : root.scanned || !root.loaded && root.error !== "" ? LogosStateView.Empty : LogosStateView.Loading
        title: root.loaded && root.error !== "" ? qsTr("The app can't tell whether there are auctions")
            : root.scanned ? qsTr("No auctions yet")
            : !root.loaded && root.error !== "" ? qsTr("Connect a wallet to see the auctions")
            : root.loaded ? qsTr("No auctions found so far") : qsTr("Reading the network")
        message: root.loaded && root.error !== "" ? qsTr("The network doesn't answer.")
            : root.scanned ? qsTr("Every liquidation starts one.")
            : !root.loaded && root.error !== "" ? qsTr("The wallet knows which network to read. Use the wallet button at the top.")
            : root.loaded && root.overview.coverage === "node_behind" ? qsTr("The network's node is behind. The app goes on when it has caught up.")
            : root.loaded && root.overview.coverage !== "scanning" ? qsTr("The app is reading the network again.")
            : qsTr("The first time, the app reads every block to find them.")
    }
}
