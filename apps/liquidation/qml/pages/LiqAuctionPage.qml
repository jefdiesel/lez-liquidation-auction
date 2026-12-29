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
    // The chain counts by the time of its last block. Between blocks the app counts on from
    // there with this device's clock.
    readonly property double passed: Math.max(0, now - Number(backend ? backend.readAt : 0))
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
        message: root.old ? qsTr("The network doesn't show it yet. The app keeps trying.") : ""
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
                label: qsTr("Discount, about")
                value: T.percentOf(root.discount)
                strong: true
            }
            LiqValue {
                objectName: "liqPrice"
                visible: root.open
                label: qsTr("Price now, about, in stablecoins per unit")
                value: root.open ? T.price(T.priceAt(root.auction, root.discount)) : ""
                strong: true
            }
            LogosText {
                Layout.fillWidth: true
                objectName: "liqEstimate"
                visible: root.open
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                font.pixelSize: Theme.typography.secondaryText
                text: root.open ? (root.untilMaximum > 0
                        ? qsTr("The discount grows to %1, in %2.").arg(T.percent(root.auction.maximumDiscount)).arg(T.duration(root.untilMaximum))
                        : qsTr("The discount is at its maximum."))
                    + " " + qsTr("At the last block it was %1. The numbers in between are an estimate, and the block your bid lands in decides. The price never goes up.").arg(T.percent(root.auction.discount)) : ""
            }
            LiqValue {
                visible: root.open && root.auction.costOfRest !== null && root.auction.costOfRest !== undefined
                label: qsTr("The rest costs, at the last block")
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
    }
}
