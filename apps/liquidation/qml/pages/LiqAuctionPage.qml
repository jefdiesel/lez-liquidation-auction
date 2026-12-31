pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "../parts"
import "../parts/LiqText.js" as T

// One auction: what is left, what it costs now, and the way to bid or to claim.
ColumnLayout {
    id: root

    property string windowClass: "desktop"
    property var backend: null
    property var runtime: null
    property string auctionId: ""
    property var auction: null
    property double now: 0

    signal back()
    signal explained(Item notice)
    signal started()

    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool old: backend !== null && (T.clean(backend.overviewError) !== "" || T.clean(backend.behindId) !== "")
    readonly property bool open: auction !== null && auction.status === "open"
    readonly property bool mine: auction !== null && backend !== null && Array.from(backend.ownAccounts).indexOf(auction.positionId) >= 0
    // A block prices bids at the time of the one before it. So the next one gives exactly the
    // last block's price, and only the one after it counts the time that passes until then.
    readonly property double passed: Math.max(0, now - Number(overview.chainTime))
    readonly property double discount: open ? T.discountAfter(auction, passed) : 0
    readonly property double untilMaximum: open ? Math.max(0, Number(auction.millisecondsToMaximumDiscount) - passed) : 0

    spacing: Theme.spacing.large

    LogosButton {
        objectName: "liqAuctionBack"
        text: qsTr("All auctions")
        onClicked: root.back()
    }

    LogosStateView {
        iconSource: ""
        objectName: "liqAuctionMissing"
        Layout.fillWidth: true
        Layout.preferredHeight: 240
        visible: root.auction === null
        kind: LogosStateView.Loading
        title: qsTr("Reading this auction")
        message: root.old || root.overview.coverage === "scanning" ? qsTr("The network doesn't show it yet. The app keeps trying.")
            : root.overview.coverage === "node_behind" ? qsTr("The network's node is behind and may not have it yet. The app keeps trying.")
            : Number(root.overview.auctionsLeftOut || 0) > 0 ? qsTr("It may be among the auctions that aren't listed.") : ""
    }

    GridLayout {
        Layout.fillWidth: true
        visible: root.auction !== null
        columns: root.windowClass === "desktop" ? 2 : 1
        columnSpacing: Theme.spacing.large
        rowSpacing: Theme.spacing.large

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 480
            objectName: "liqAuctionCard"
            title: root.auction ? T.auctionStatus(root.auction) : ""

            LiqBalanceBar {
                objectName: "liqCollateralLeft"
                Layout.fillWidth: true
                label: qsTr("Collateral left")
                remaining: root.auction ? T.clean(root.auction.collateralLeft) : ""
                whole: root.auction ? T.clean(root.auction.collateralSeized) : ""
            }
            LiqBalanceBar {
                objectName: "liqDebtLeft"
                Layout.fillWidth: true
                label: qsTr("Debt left")
                remaining: root.auction ? T.clean(root.auction.debtLeft) : ""
                whole: root.auction ? T.clean(root.auction.debtToCover) : ""
            }
            LiqValue {
                objectName: "liqDiscount"
                visible: root.open
                label: qsTr("Discount in the next block")
                value: root.open ? T.percent(root.auction.discount) : ""
                strong: true
            }
            LiqValue {
                objectName: "liqPrice"
                visible: root.open
                label: qsTr("Price in the next block, stablecoins per unit")
                value: root.open ? T.price(T.fraction(root.auction.price)) : ""
                strong: true
            }
            LogosText {
                Layout.fillWidth: true
                objectName: "liqEstimate"
                visible: root.open
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                font.pixelSize: Theme.typography.secondaryText
                text: !root.open ? ""
                    : T.isZero(root.auction.millisecondsToMaximumDiscount) ? qsTr("The discount is at its maximum. The price never goes up.")
                    : qsTr("The discount grows with time, but only blocks count it. If the next one came now, the one after it would give about %1.").arg(T.percentOf(root.discount))
                        + " " + (root.untilMaximum > 0
                            ? qsTr("The most is %1, in about %2.").arg(T.percent(root.auction.maximumDiscount)).arg(T.duration(root.untilMaximum))
                            : qsTr("That is the most."))
                        + " " + qsTr("The price never goes up.")
            }
            LiqValue {
                visible: root.open && root.auction.costOfRest !== null && root.auction.costOfRest !== undefined
                label: qsTr("The rest costs, in the next block")
                value: visible ? T.amount(root.auction.costOfRest.pay) : ""
                full: visible ? T.clean(root.auction.costOfRest.pay) : ""
                unit: qsTr("stablecoins")
            }
            LiqValue {
                visible: root.auction !== null && !T.isZero(root.auction.shortfall)
                label: qsTr("Debt it could not cover")
                value: root.auction ? T.amount(root.auction.shortfall) : ""
                full: root.auction ? T.clean(root.auction.shortfall) : ""
            }
            LiqValue {
                visible: root.auction !== null && !T.isZero(root.auction.collateralClaimed)
                label: qsTr("Collateral claimed by the owner")
                value: root.auction ? T.amount(root.auction.collateralClaimed) : ""
                full: root.auction ? T.clean(root.auction.collateralClaimed) : ""
            }
            LiqValue {
                label: qsTr("Reward the liquidator got")
                value: root.auction ? T.amount(root.auction.reward) : ""
                full: root.auction ? T.clean(root.auction.reward) : ""
            }
            LiqValue {
                label: root.mine ? qsTr("Your account") : qsTr("From the loan of")
                value: root.auction ? T.shortId(root.auction.positionId) : ""
                full: root.auction ? T.clean(root.auction.positionId) : ""
            }
            LiqValue {
                label: qsTr("Auction")
                value: T.shortId(root.auctionId)
                full: root.auctionId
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
        LiqClaimPanel {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 600
            visible: root.auction !== null && !root.open
            backend: root.backend
            runtime: root.runtime
            auction: root.auction !== null && !root.open ? root.auction : null
            mine: root.mine
            onStarted: root.started()
            onExplained: function(notice) { root.explained(notice) }
        }
        LiqPrivate {
            Layout.alignment: Qt.AlignTop
            Layout.columnSpan: root.windowClass === "desktop" ? 2 : 1
            visible: root.backend !== null && root.backend.isWalletOpen && (root.open || root.mine && root.auction.status === "claimable")
            backend: root.backend
            runtime: root.runtime
            token: root.open ? "stablecoins" : "collateral"
            onStarted: root.started()
            onExplained: function(notice) { root.explained(notice) }
        }
    }
}
