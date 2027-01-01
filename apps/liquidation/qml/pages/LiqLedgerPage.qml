pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "../parts"
import "../parts/LiqText.js" as T

// What the stablecoin has lost and earned, and what anyone may do about it.
ColumnLayout {
    id: root

    property string windowClass: "desktop"
    property var backend: null
    property var runtime: null
    // The overview's `system`; null until it was read.
    property var system: null
    property double now: 0

    signal selected(string kind)
    signal explained(Item notice)
    signal started()

    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool loaded: overview.block !== undefined
    readonly property string error: backend ? T.clean(backend.overviewError) : ""
    readonly property bool available: system !== null && system.available === true
    readonly property bool auctions: available && system.auctionsAvailable === true
    readonly property bool settles: available && !T.isZero(system.badDebt) && !T.isZero(system.surplus)

    spacing: Theme.spacing.large

    LogosText {
        Layout.fillWidth: true
        visible: root.available
        text: qsTr("Surplus and debt")
        font.pixelSize: Theme.typography.panelTitleText
        font.weight: Theme.typography.weightBold
    }

    LogosStateView {
        iconSource: ""
        objectName: "liqNoLedger"
        Layout.fillWidth: true
        Layout.preferredHeight: 240
        visible: !root.available
        // Said only by a read that worked.
        readonly property bool none: root.system !== null
        readonly property bool failed: !root.loaded && root.error !== ""
        kind: none || failed ? LogosStateView.Empty : LogosStateView.Loading
        title: none ? qsTr("This stablecoin has no surplus or debt auctions")
            : failed ? qsTr("Nothing could be read yet") : root.loaded ? qsTr("The liquidation module is too old for this page") : qsTr("Reading the network")
        message: none ? T.explain("no_system_auctions") + " " + qsTr("Loans and auctions of collateral work as before.")
            : failed ? T.explain(root.error) : root.loaded ? qsTr("Update the module, then open the app again.") : ""
    }

    GridLayout {
        Layout.fillWidth: true
        visible: root.available
        columns: root.windowClass === "desktop" ? 2 : 1
        columnSpacing: Theme.spacing.large
        rowSpacing: Theme.spacing.large

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 540
            objectName: "liqLedger"
            title: qsTr("The ledger")

            LiqValue {
                objectName: "liqBadDebt"
                label: qsTr("Bad debt")
                value: root.available ? T.amount(root.system.badDebt) : ""
                full: root.available ? T.clean(root.system.badDebt) : ""
                unit: qsTr("stablecoins")
                strong: true
            }
            LiqValue {
                objectName: "liqDebtOnAuction"
                visible: root.auctions && !T.isZero(root.system.debtOnAuction)
                label: qsTr("More of it in the debt auction")
                value: root.available ? T.amount(root.system.debtOnAuction) : ""
                full: root.available ? T.clean(root.system.debtOnAuction) : ""
            }
            LiqValue {
                objectName: "liqSurplus"
                label: qsTr("Surplus")
                value: root.available ? T.amount(root.system.surplus) : ""
                full: root.available ? T.clean(root.system.surplus) : ""
                unit: qsTr("stablecoins")
                strong: true
            }
            LiqValue {
                objectName: "liqSurplusOnAuction"
                visible: root.auctions && !T.isZero(root.system.surplusOnAuction)
                label: qsTr("More of it in the surplus auction")
                value: root.available ? T.amount(root.system.surplusOnAuction) : ""
                full: root.available ? T.clean(root.system.surplusOnAuction) : ""
            }
            LogosText {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                font.pixelSize: Theme.typography.secondaryText
                text: qsTr("Bad debt is what an auction of collateral couldn't cover: stablecoins with nothing behind them. Surplus is what the stablecoin has earned in fees, up to the last block.")
            }
        }

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 540
            objectName: "liqSettlePanel"
            title: qsTr("Settle bad debt")

            LogosText {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                text: qsTr("Anyone may do this. It burns surplus against the bad debt, as much as there is of both. You get nothing for it, and pay the network fee.")
            }
            LogosText {
                objectName: "liqNothingToSettle"
                Layout.fillWidth: true
                visible: root.available && !root.settles
                wrapMode: Text.WordWrap
                text: !root.available ? "" : T.isZero(root.system.badDebt) ? T.explain("no_bad_debt") : T.explain("no_surplus")
            }
            LiqPreviewer {
                id: previewer
                backend: root.backend
                runtime: root.runtime
                readonly property bool asks: root.visible && root.settles && root.backend.isWalletOpen
                onAsksChanged: request = asks ? { action: "settle" } : null
                revision: [root.overview.block, root.backend ? root.backend.feePayerId : "", root.backend ? root.backend.flow.state : ""].join("/")
            }
            LogosSpinner {
                Layout.alignment: Qt.AlignHCenter
                visible: previewer.loading
                running: visible
                Accessible.name: qsTr("Calculating")
            }
            LiqValue {
                objectName: "liqSettled"
                visible: previewer.preview !== null
                label: qsTr("Is burned on both sides")
                value: previewer.preview ? T.amount(previewer.preview.settled) : ""
                full: previewer.preview ? T.clean(previewer.preview.settled) : ""
                strong: true
            }
            LiqValue {
                visible: previewer.preview !== null
                label: qsTr("Bad debt after it")
                value: previewer.preview ? T.amount(previewer.preview.badDebtAfter) : ""
                full: previewer.preview ? T.clean(previewer.preview.badDebtAfter) : ""
            }
            LiqSend {
                Layout.fillWidth: true
                visible: root.settles
                name: "liqSettle"
                backend: root.backend
                runtime: root.runtime
                previewer: previewer
                subjectId: "ledger"
                missing: root.visible && root.settles && !root.backend.isWalletOpen ? T.explain("wallet_unavailable") : ""
                text: qsTr("Settle")
                onStarted: root.started()
                onExplained: function(notice) { root.explained(notice) }
            }
        }

        LogosNotice {
            objectName: "liqNoProtocolToken"
            Layout.fillWidth: true
            Layout.columnSpan: root.windowClass === "desktop" ? 2 : 1
            shown: root.available && !root.auctions
            severity: LogosNotice.Info
            title: qsTr("No surplus and no debt auctions here")
            message: T.explain("no_protocol_token") + " " + qsTr("Settling works.")
        }

        Repeater {
            model: root.auctions ? ["surplus", "debt"] : []
            LiqCard {
                id: card
                required property string modelData
                readonly property bool debt: modelData === "debt"
                readonly property var auction: !root.auctions ? null : (debt ? root.system.debtAuction : root.system.surplusAuction) || null
                readonly property bool open: auction !== null && auction.status === "open"
                // The next one could be started now.
                readonly property bool ready: root.auctions && !open
                    && Array.from((debt ? root.system.startDebtRefusals : root.system.startSurplusRefusals) || []).length === 0
                objectName: "liqSystemRow"
                Layout.alignment: Qt.AlignTop
                Layout.preferredWidth: 540
                title: T.systemTitle(modelData)

                LogosBadge {
                    objectName: "liqSystemStatus"
                    text: card.open ? T.auctionStatus(card.auction) : card.ready ? qsTr("Ready to start") : qsTr("None open")
                    color: card.open ? Theme.palette.success : card.ready ? Theme.palette.warning : Theme.palette.textSecondary
                }
                LogosText {
                    objectName: "liqSystemAbout"
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    color: Theme.palette.textSecondary
                    text: T.systemAbout(card.modelData)
                }
                LiqBalanceBar {
                    Layout.fillWidth: true
                    visible: card.open
                    label: card.debt ? qsTr("Debt left to cover") : qsTr("Stablecoins left")
                    remaining: card.open ? T.clean(card.auction.left) : ""
                    whole: card.open ? T.clean(card.debt ? card.auction.debtToCover : card.auction.lot) : ""
                }
                LiqValue {
                    visible: card.open
                    label: card.debt ? qsTr("You get, protocol tokens per stablecoin") : qsTr("You pay, protocol tokens per stablecoin")
                    value: card.open ? T.price(T.fraction(card.auction.price)) : ""
                    strong: true
                }
                LogosButton {
                    objectName: "liqSystemOpen"
                    Layout.fillWidth: true
                    variant: card.open || card.ready ? LogosButton.Variant.Primary : LogosButton.Variant.Secondary
                    text: card.open ? qsTr("Bid") : card.ready ? qsTr("Start one") : qsTr("Look closer")
                    Accessible.name: qsTr("%1: %2").arg(text).arg(T.systemTitle(card.modelData))
                    onClicked: root.selected(card.modelData)
                }
            }
        }
    }
}
