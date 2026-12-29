pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "../parts"
import "../parts/LiqText.js" as T

// Every loan of a public account, the ones closest to liquidation first.
ColumnLayout {
    id: root

    property string windowClass: "desktop"
    property var backend: null
    property var loans: []

    signal selected(string positionId)

    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool loaded: overview.block !== undefined
    readonly property string error: backend ? T.clean(backend.overviewError) : ""
    readonly property var own: backend ? Array.from(backend.ownAccounts) : []
    // A frozen protocol or an old price stops all of them.
    readonly property bool blocked: Array.from((overview.deployment || {}).blockers || []).length > 0
    readonly property string wanted: filter.text.trim()
    readonly property var rows: wanted === "" ? loans : loans.filter(function(loan) { return loan.positionId.indexOf(root.wanted) >= 0 })
    // Cards are heavy: more on request.
    property int most: 30
    onWantedChanged: most = 30

    spacing: Theme.spacing.large

    LiqCard {
        objectName: "liqTotals"
        visible: root.loaded
        title: qsTr("Loans")

        LiqValue {
            objectName: "liqCount"
            label: qsTr("Can be liquidated now")
            value: T.group(root.loans.filter(function(loan) { return loan.liquidatable === true && !root.blocked }).length)
            strong: true
        }
        LiqValue {
            label: root.backend && root.backend.scan.upToDate === true ? qsTr("Loans listed") : qsTr("Loans found so far")
            value: T.group(root.loans.length)
        }
        LiqValue {
            label: qsTr("All debt of this stablecoin")
            value: T.amount(root.overview.totalDebt)
            full: T.clean(root.overview.totalDebt)
        }
        LogosNotice {
            objectName: "liqUnlisted"
            Layout.fillWidth: true
            shown: root.overview.coverage === "debt_unlisted"
            severity: LogosNotice.Info
            title: T.breakable(qsTr("%1 of the debt is in loans this app can't list").arg(T.amount(root.overview.unlistedDebt)))
            message: qsTr("It lists the loans of public accounts that were used since the block it starts reading at. The rest is on other accounts.")
        }
        LogosNotice {
            objectName: "liqAllListed"
            Layout.fillWidth: true
            shown: root.overview.coverage === "complete" && root.loans.length > 0 && Number(root.overview.loansLeftOut || 0) === 0
            severity: LogosNotice.Success
            message: qsTr("The debt of the listed loans adds up to all the debt there is.")
        }
    }

    LogosNotice {
        objectName: "liqLoansLeftOut"
        Layout.fillWidth: true
        shown: Number(root.overview.loansLeftOut || 0) > 0
        severity: LogosNotice.Info
        title: qsTr("%1 more loans aren't listed").arg(T.group(root.overview.loansLeftOut))
        message: qsTr("The list has the ones closest to liquidation and the largest ones.")
    }

    LogosTextField {
        id: filter
        objectName: "liqFilter"
        Layout.fillWidth: true
        visible: root.loans.length > 1 || text !== ""
        placeholderText: qsTr("Find an account")
        Accessible.name: qsTr("Find a loan by its account")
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
                objectName: "liqLoanRow"

                LiqHealth {
                    Layout.fillWidth: true
                    loan: card.modelData
                }
                LiqValue {
                    label: qsTr("Debt")
                    value: T.amount(card.modelData.debt)
                    full: T.clean(card.modelData.debt)
                }
                LiqValue {
                    label: qsTr("Collateral")
                    value: T.amount(card.modelData.collateral)
                    full: T.clean(card.modelData.collateral)
                }
                LiqValue {
                    label: root.own.indexOf(card.modelData.positionId) >= 0 ? qsTr("Your account") : qsTr("Account")
                    value: T.shortId(card.modelData.positionId)
                    full: T.clean(card.modelData.positionId)
                }
                LogosButton {
                    objectName: "liqLoanOpen"
                    Layout.fillWidth: true
                    variant: card.modelData.liquidatable === true && !root.blocked ? LogosButton.Variant.Primary : LogosButton.Variant.Secondary
                    text: card.modelData.liquidatable === true && !root.blocked ? qsTr("Liquidate") : qsTr("Look closer")
                    Accessible.name: qsTr("%1: loan of %2").arg(text).arg(T.shortId(card.modelData.positionId))
                    onClicked: root.selected(card.modelData.positionId)
                }
            }
        }
    }
    LogosButton {
        objectName: "liqMoreLoans"
        visible: root.rows.length > root.most
        text: qsTr("Show more (%1 left)").arg(T.group(root.rows.length - root.most))
        onClicked: root.most += 30
    }

    LogosStateView {
        // The default icon is black and stays nearly invisible on the dark theme.
        iconSource: ""
        objectName: "liqNoLoans"
        Layout.fillWidth: true
        Layout.preferredHeight: 240
        visible: root.rows.length === 0 && (root.loaded || root.error === "" || root.error === "sequencer_unknown" || root.error === "wallet_unavailable")
        // Only a finished read of all blocks that worked says that there are none.
        readonly property bool proven: root.loaded && root.error === "" && root.overview.coverage === "complete" && Number(root.overview.doubtful || 0) === 0
        kind: root.loaded && root.loans.length > 0 || proven || !root.loaded && root.error !== "" ? LogosStateView.Empty
            : root.loaded && root.error !== "" ? LogosStateView.Error
            : root.loaded && root.overview.coverage === "debt_unlisted" ? LogosStateView.Empty : LogosStateView.Loading
        title: root.loaded && root.loans.length > 0 ? qsTr("No listed loan has that account")
            : proven ? qsTr("Nobody owes anything")
            : !root.loaded && root.error !== "" ? qsTr("Connect a wallet to see the loans")
            : root.loaded && root.error !== "" ? qsTr("The app can't tell whether there are loans")
            : root.loaded && root.overview.coverage === "debt_unlisted" ? qsTr("No loan this app can list")
            : root.loaded ? qsTr("No loans found so far") : qsTr("Reading the network")
        message: root.loaded && root.loans.length > 0 ? ""
            : proven ? qsTr("Loans appear here when somebody borrows.")
            : !root.loaded && root.error !== "" ? qsTr("The wallet knows which network to read. Use the wallet button at the top.")
            : root.loaded && root.error !== "" ? qsTr("The network doesn't answer.")
            : root.loaded && root.overview.coverage === "debt_unlisted" ? ""
            : root.loaded && root.overview.coverage === "accounts_unread" ? qsTr("The app keeps asking for the accounts it couldn't read.")
            : root.loaded && root.overview.coverage === "node_behind" ? qsTr("The network's node is behind. The app goes on when it has caught up.")
            : root.loaded && root.overview.coverage !== "scanning" ? qsTr("The app is still reading what the newest blocks name.")
            : qsTr("The first time, the app reads every block to find them.")
    }
}
