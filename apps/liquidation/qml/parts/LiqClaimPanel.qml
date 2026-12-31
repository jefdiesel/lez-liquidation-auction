import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "LiqText.js" as T

// The collateral an ended auction didn't need: only the owner of the loan can take it.
LiqCard {
    id: root

    property var backend: null
    property var runtime: null
    property var auction: null
    // Whether the open wallet holds the loan's account.
    property bool mine: false

    signal started()
    signal explained(Item notice)

    readonly property bool something: auction !== null && auction.status === "claimable"
    readonly property string missing: !something || !mine ? ""
        : T.clean(backend.holdingsError) !== "" && sendTo.accountId === ""
            ? qsTr("Your token accounts couldn't be read, so the app doesn't know where to send it. It keeps trying.")
        : backend.holdingsRead !== true ? qsTr("Reading your token accounts.")
        : sendTo.accountId === "" && backend.holdingsUnread > 0 ? T.unreadHoldings(backend.holdingsUnread)
        : sendTo.accountId === "" ? qsTr("This wallet has no account that holds the collateral token, so there is nowhere to send it. Create one with the Token app, then come back.")
        : ""

    objectName: "liqClaimPanel"
    title: something ? qsTr("Collateral left to claim") : qsTr("This auction is finished")

    LogosText {
        objectName: "liqClaimText"
        Layout.fillWidth: true
        wrapMode: Text.WrapAtWordBoundaryOrAnywhere
        color: Theme.palette.textSecondary
        text: !root.auction ? ""
            : !root.something ? (T.isZero(root.auction.shortfall) ? qsTr("The debt is covered, and nothing is left to claim.")
                : qsTr("All of the collateral was sold, and it didn't cover the whole debt."))
            : root.mine ? qsTr("The debt is covered. What the auction didn't need is yours. There is no deadline.")
            : root.backend && root.backend.isWalletOpen && Array.from(root.backend.ownAccounts).length === 0
                ? qsTr("The debt is covered. Only the owner of the loan can claim the rest: %1. The app doesn't have the accounts of this wallet yet.").arg(root.auction.positionId)
            : root.backend && root.backend.isWalletOpen
                ? qsTr("The debt is covered. Only the owner of the loan can claim the rest: %1. That account isn't in this wallet.").arg(root.auction.positionId)
                : qsTr("The debt is covered. Only the owner of the loan can claim the rest: %1. If that is you, connect your wallet.").arg(root.auction.positionId)
    }
    LiqValue {
        objectName: "liqClaimAmount"
        visible: root.something
        label: qsTr("Collateral")
        value: root.auction ? T.amount(root.auction.collateralLeft) : ""
        full: root.auction ? T.clean(root.auction.collateralLeft) : ""
        strong: true
    }
    LiqAccountPicker {
        id: sendTo
        visible: root.something && root.mine && root.missing === ""
        fieldName: "liqClaimTo"
        label: qsTr("Send it to")
        holdings: root.backend ? T.withPrivate(root.backend.collateralHoldings, root.backend.privateAccounts, "collateral") : []
        unread: root.backend ? root.backend.holdingsUnread : 0
    }
    LogosText {
        objectName: "liqClaimPublic"
        Layout.fillWidth: true
        visible: sendTo.visible && sendTo.hidden
        wrapMode: Text.WordWrap
        text: qsTr("The claim itself is public: everyone can see that the owner of this loan claimed, how much, and which private account got it. What that account does afterwards isn't public. If you use the same private account twice, everyone can see that too.") + " " + T.proofTime()
    }
    LiqPreviewer {
        id: previewer
        backend: root.backend
        runtime: root.runtime
        readonly property string key: root.visible && root.something && root.mine && root.missing === "" ? [root.auction.auctionId, sendTo.accountId].join("/") : ""
        onKeyChanged: request = key === "" ? null : { action: "claim", auctionId: root.auction.auctionId, toId: sendTo.accountId }
        revision: [root.backend ? root.backend.overview.block : "", root.backend ? root.backend.feePayerId : "", root.backend ? root.backend.flow.state : ""].join("/")
    }
    LiqSend {
        Layout.fillWidth: true
        visible: root.something && root.mine
        name: "liqClaim"
        backend: root.backend
        runtime: root.runtime
        previewer: previewer
        subjectId: root.auction ? T.clean(root.auction.auctionId) : ""
        missing: root.missing
        text: sendTo.hidden ? qsTr("Make the proof and claim") : qsTr("Claim")
        onStarted: root.started()
        onExplained: function(notice) { root.explained(notice) }
    }
}
