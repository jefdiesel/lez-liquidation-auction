import QtQuick

import Liquidation.Operation

import "LiqText.js" as T

// The progress of one action, in this app's words. The card itself is shared:
// apps/shared/operation/qml/OperationProgress.qml.
LiquidationProgress {
    id: root

    // The auction it was about, as the network has it now, and whether the loan still has debt.
    property var auction: null
    property bool loanGone: false
    // Whether both are from after the transaction.
    property bool current: true

    // A refused transaction gives no reason. What the network has now often does.
    function afterRevert() {
        if (!current)
            return qsTr("The app is reading the network again to see why.")
        if (flow.kind === "bid")
            return !auction ? qsTr("Most likely someone else bid first.")
                : auction.status === "closed" ? qsTr("Someone closed the auction first.")
                : auction.status !== "open" ? qsTr("Someone else bid first, and the auction is over.")
                : qsTr("Most likely someone else bid first, and what was left didn't meet your \"at least\". The auction is still open.")
        if (flow.kind === "settle")
            return qsTr("Most likely someone else settled it first.")
        if (flow.kind === "start")
            return qsTr("Most likely someone else started one first.")
        if (flow.kind === "close")
            return qsTr("Most likely someone took the rest or closed it first.")
        if (flow.kind === "liquidate")
            return loanGone ? qsTr("Someone else liquidated or repaid this loan first.")
                : qsTr("Most likely the owner added collateral or repaid, or the price feed went out of date.")
        if (flow.kind === "prepare" || flow.kind === "move")
            return qsTr("Most likely one of the accounts changed first.")
        return qsTr("Most likely it was claimed before.")
    }

    namePrefix: "liqFlow"
    workText: T.clean(flow.provingSeconds) !== "" ? T.proving(flow.provingSeconds, flow.kind)
        : steps.some((step) => step.status === "submitting") ? T.sending() : ""
    readonly property var steps: Array.from(flow.steps || [])
    readonly property string about: T.clean(flow.auctionKind)
    titleOf: function(kind) { return T.actionTitle(kind, about) }
    stepTitleOf: function(name) { return T.stepTitle(name, about) }
    explain: function(error, reason) {
        if (error === "restored" && flow.untouched === true)
            return T.explain("untouched")
        // The reading goes on, but this step has ended.
        const text = error === "account_read_failed" ? T.explain("check_unanswered", reason) : T.explain(error, reason, about)
        return error === "transaction_reverted" ? text + " " + afterRevert() : text
    }
    amountText: T.amount
    checkHint: qsTr("Compare your token balances and the auction.")
    unreadTitle: qsTr("%1: check your accounts")
    blockedHint: qsTr("While it waits, the network refuses another transaction from the same accounts.")
}
