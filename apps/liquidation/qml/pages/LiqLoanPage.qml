pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "../parts"
import "../parts/LiqText.js" as T

// One loan, and what liquidating it would do.
ColumnLayout {
    id: root

    property string windowClass: "desktop"
    property var backend: null
    property var runtime: null
    property string positionId: ""
    // Null when the network doesn't list it, or not any more.
    property var loan: null
    property var auctions: []
    property double now: 0

    signal back()
    signal auctionRequested(string auctionId)
    signal explained(Item notice)
    signal started()

    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool old: backend !== null && (T.clean(backend.overviewError) !== "" || T.clean(backend.behindId) !== "")
    readonly property string account: rewardTo.accountId
    // The chain's time when the network last listed the loan. An auction from before that is of
    // an earlier liquidation, and says nothing about where the loan went.
    property string seenAt: ""
    onLoanChanged: if (loan !== null) seenAt = T.clean(overview.chainTime)
    // The newest auction of this account.
    readonly property var auction: {
        let found = null
        for (const one of auctions)
            if (one.positionId === positionId && !T.isLarger(seenAt, one.openedAt) && (found === null || T.isLarger(one.openedAt, found.openedAt)))
                found = one
        return found
    }

    spacing: Theme.spacing.large

    LogosButton {
        objectName: "liqLoanBack"
        text: qsTr("All loans")
        onClicked: root.back()
    }

    LogosStateView {
        iconSource: ""
        objectName: "liqLoanGone"
        Layout.fillWidth: true
        Layout.preferredHeight: 240
        visible: root.loan === null
        // Not on the list, but maybe only because the list isn't all of them.
        readonly property bool leftOut: !root.old && root.auction === null
            && (Number(root.overview.loansLeftOut || 0) > 0 || Number(root.overview.auctionsLeftOut || 0) > 0
                || Number(root.overview.unread || 0) > 0 || root.overview.coverage === "node_behind")
        readonly property bool unsure: root.auction === null && (root.overview.coverage !== "complete" || Number(root.overview.doubtful || 0) > 0)
        kind: root.old ? LogosStateView.Error : LogosStateView.Empty
        title: root.old ? qsTr("This loan couldn't be read") : leftOut ? qsTr("This loan isn't on the list now") : root.auction !== null ? qsTr("This loan was liquidated") : qsTr("There is no debt on this account any more")
        message: root.old ? qsTr("The app keeps trying.")
            : leftOut ? qsTr("It may be repaid, liquidated, or among what isn't listed. The app keeps reading.")
            : root.auction !== null ? qsTr("Its collateral went to auction. Only one liquidation of a loan can go through.")
            : !unsure ? qsTr("It was repaid.")
            : root.overview.coverage === "scanning" || root.overview.coverage === "accounts_unchecked" ? qsTr("It was repaid or liquidated. The app is still reading blocks, and shows the auction here if there is one.")
            : Number(root.overview.doubtful || 0) > 0 ? qsTr("It was repaid or liquidated. The app looks at the newest accounts once more, and shows the auction here if there is one.")
            : qsTr("It was repaid, or liquidated in an auction this app can't show.")
        rightActions: [
            LogosButton {
                objectName: "liqGoToAuction"
                visible: root.auction !== null && !root.old
                variant: LogosButton.Variant.Primary
                text: qsTr("See the auction")
                onClicked: root.auctionRequested(root.auction.auctionId)
            }
        ]
    }

    // Beside the button it can be below what a small window shows.
    LogosNotice {
        objectName: "liqLoanRefusal"
        Layout.fillWidth: true
        shown: root.loan !== null && previewer.objection !== "" && Array.from((root.overview.deployment || {}).blockers || []).length === 0
        severity: LogosNotice.Info
        message: previewer.objection
    }

    GridLayout {
        Layout.fillWidth: true
        visible: root.loan !== null
        columns: root.windowClass === "desktop" ? 2 : 1
        columnSpacing: Theme.spacing.large
        rowSpacing: Theme.spacing.large

        LiqCard {
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 480
            title: qsTr("The loan")

            LiqHealth {
                Layout.fillWidth: true
                loan: root.loan || ({})
                line: root.overview.deployment ? T.clean(root.overview.deployment.liquidationRatio) : ""
            }
            LiqValue {
                label: qsTr("Debt, fee included")
                value: root.loan ? T.amount(root.loan.debt) : ""
                full: root.loan ? T.clean(root.loan.debt) : ""
            }
            LiqValue {
                label: qsTr("Collateral")
                value: root.loan ? T.amount(root.loan.collateral) : ""
                full: root.loan ? T.clean(root.loan.collateral) : ""
            }
            LiqValue {
                label: qsTr("Account")
                value: T.shortId(root.positionId)
                full: root.positionId
            }
        }

        LiqCard {
            id: panel
            Layout.alignment: Qt.AlignTop
            Layout.preferredWidth: 600
            objectName: "liqLiquidatePanel"
            title: qsTr("Liquidate it")

            readonly property string missing: !root.backend || !root.backend.isWalletOpen ? T.explain("wallet_unavailable")
                : T.clean(root.backend.holdingsError) !== "" && rewardTo.accountId === ""
                    ? qsTr("Your token accounts couldn't be read, so the app doesn't know where the reward can go. It keeps trying.")
                : root.backend.holdingsRead !== true ? qsTr("Reading your token accounts.")
                : rewardTo.accountId === "" && root.backend.holdingsUnread > 0 ? T.unreadHoldings(root.backend.holdingsUnread)
                : rewardTo.accountId === "" ? qsTr("This wallet has no account that holds the collateral token, so there is nowhere to send the reward. Create one with the Token app, then come back.")
                : ""

            LogosText {
                Layout.fillWidth: true
                wrapMode: Text.WordWrap
                color: Theme.palette.textSecondary
                text: qsTr("Anyone may do this. All of the collateral is taken, you get a part of it as a reward, and the rest is auctioned to pay the debt. You pay the network fee only.")
            }
            LiqAccountPicker {
                id: rewardTo
                visible: panel.missing === ""
                fieldName: "liqRewardTo"
                label: qsTr("Send the reward to")
                holdings: root.backend ? root.backend.collateralHoldings : []
                unread: root.backend ? root.backend.holdingsUnread : 0
            }
            LiqPreviewer {
                id: previewer
                backend: root.backend
                runtime: root.runtime
                readonly property string key: root.visible && root.loan !== null && panel.missing === ""
                    ? [root.positionId, rewardTo.accountId].join("/") : ""
                onKeyChanged: request = key === "" ? null
                    : { action: "liquidate", positionId: root.positionId, rewardToId: rewardTo.accountId }
                revision: [root.overview.block, root.backend ? root.backend.feePayerId : "", root.backend ? root.backend.flow.state : ""].join("/")
            }
            LogosSpinner {
                Layout.alignment: Qt.AlignHCenter
                visible: previewer.loading
                running: visible
                Accessible.name: qsTr("Calculating")
            }
            ColumnLayout {
                Layout.fillWidth: true
                visible: previewer.preview !== null && !T.isZero(previewer.preview.collateralSeized)
                spacing: Theme.spacing.medium

                LiqValue {
                    objectName: "liqReward"
                    label: qsTr("Your reward, in collateral")
                    value: previewer.preview ? T.amount(previewer.preview.reward) : ""
                    full: previewer.preview ? T.clean(previewer.preview.reward) : ""
                    strong: true
                }
                LiqValue {
                    label: qsTr("Collateral taken")
                    value: previewer.preview ? T.amount(previewer.preview.collateralSeized) : ""
                    full: previewer.preview ? T.clean(previewer.preview.collateralSeized) : ""
                }
                LiqValue {
                    label: qsTr("Goes to auction")
                    value: previewer.preview ? T.amount(previewer.preview.collateralForSale) : ""
                    full: previewer.preview ? T.clean(previewer.preview.collateralForSale) : ""
                }
                LiqValue {
                    label: qsTr("Debt the auction has to cover")
                    value: previewer.preview ? T.amount(previewer.preview.debtToCover) : ""
                    full: previewer.preview ? T.clean(previewer.preview.debtToCover) : ""
                }
                LiqValue {
                    objectName: "liqDebtAtMost"
                    visible: previewer.preview !== null && T.isLarger(previewer.preview.debtToCoverAtMost, previewer.preview.debtToCover)
                    label: qsTr("The same if it takes an hour from now, at most")
                    value: previewer.preview ? T.amount(previewer.preview.debtToCoverAtMost) : ""
                    full: previewer.preview ? T.clean(previewer.preview.debtToCoverAtMost) : ""
                }
                LiqValue {
                    visible: previewer.preview !== null && T.clean(previewer.preview.startingPrice) !== ""
                    label: qsTr("Market price, stablecoins per unit")
                    value: visible ? T.price(1 / T.fraction(previewer.preview.startingPrice)) : ""
                }
            }
            LogosNotice {
                objectName: "liqLater"
                Layout.fillWidth: true
                readonly property var codes: previewer.preview && previewer.preview.accepted === true
                    ? Array.from(previewer.preview.laterRefusals || []).map(function(refusal) { return refusal.code }) : []
                shown: codes.length > 0
                severity: LogosNotice.Info
                title: qsTr("A slow block could refuse this")
                message: [codes.indexOf("position_healthy") >= 0 ? qsTr("The loan is so close to the line that it could be safe again by then.") : "",
                    codes.indexOf("price_stale") >= 0 && T.priceIsOver(root.overview, root.now) ? qsTr("Only the next block can still take it: after that the collateral's price is too old, if the feed isn't updated.")
                    : codes.indexOf("price_stale") >= 0 ? qsTr("The collateral's price may be too old by then, if the feed isn't updated.") : "",
                    qsTr("Then the program refuses it: no tokens move, and the network fee is lost.")].filter(function(part) { return part !== "" }).join(" ")
            }
            LogosText {
                objectName: "liqMayFail"
                Layout.fillWidth: true
                visible: previewer.preview !== null && previewer.preview.accepted === true
                wrapMode: Text.WordWrap
                color: Theme.palette.text
                text: qsTr("Before your transaction is in a block, the borrower may repay or add collateral, or someone else may liquidate the loan first. Then the program refuses yours: no tokens move, and the network fee is lost.")
            }
            LiqSend {
                Layout.fillWidth: true
                name: "liqLiquidate"
                backend: root.backend
                runtime: root.runtime
                previewer: previewer
                subjectId: root.positionId
                missing: root.visible ? panel.missing : ""
                text: qsTr("Liquidate")
                onStarted: root.started()
                onExplained: function(notice) { root.explained(notice) }
            }
        }
    }
}
