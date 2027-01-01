import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "LiqText.js" as T

// A bid at an auction of any kind: how much to pay, the least to get for it, and what it does if someone else is first.
LiqCard {
    id: root

    property var backend: null
    property var runtime: null
    property var auction: null

    signal started()
    signal explained(Item notice)

    readonly property var words: T.sale(auction ? auction.kind : "")
    readonly property string auctionId: auction ? T.clean(auction.auctionId) : ""
    readonly property string rest: auction && auction.costOfRest ? T.clean(auction.costOfRest.pay) : ""
    readonly property string block: backend ? T.clean(backend.overview.block) : ""
    readonly property string holdingsProblem: backend ? T.clean(backend.holdingsError) : ""
    // The least the user accepts. The module's suggestion fills it in once for each amount;
    // from then on it stays what the user saw, whatever the price does.
    property bool minimumIsMine: false
    readonly property string suggestion: previewer.preview ? T.clean(previewer.preview.suggestedMinimum) : ""

    readonly property string missing: !auction ? "" : !backend || !backend.isWalletOpen ? T.explain("wallet_unavailable")
        : holdingsProblem !== "" && (payFrom.accountId === "" || sendTo.accountId === "")
            ? qsTr("Your token accounts couldn't be read, so the app doesn't know what you can use. It keeps trying.")
        : backend.holdingsRead !== true ? qsTr("Reading your token accounts.")
        : backend.holdingsUnread > 0 && (payFrom.accountId === "" || sendTo.accountId === "") ? T.unreadHoldings(backend.holdingsUnread)
        : payFrom.accountId === "" ? words.noPayer
        : sendTo.accountId === "" ? words.noReceiver
        : payFrom.hidden && changeTo.accountId === "" ? words.noChange
        : ""

    objectName: "liqBidPanel"
    title: qsTr("Bid")

    onAuctionIdChanged: reset()
    function reset() {
        pay.clear()
        minimum.clear()
        rival.clear()
        minimumIsMine = false
    }

    LogosText {
        objectName: "liqBidIntro"
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        color: Theme.palette.textSecondary
        text: root.words.intro
    }
    LiqAmountField {
        id: pay
        visible: root.missing === ""
        fieldName: "liqPay"
        label: root.words.pay
        // More than the rest is taken back as change, so all of it stays enough if it lands late.
        maximum: root.rest === "" ? "" : T.smaller(root.rest, payFrom.balance)
        maximumText: T.isLarger(root.rest, payFrom.balance) ? qsTr("All you have") : qsTr("All of the rest")
        onAmountChanged: {
            root.minimumIsMine = false
            minimum.clear()
        }
    }
    LiqAccountPicker {
        id: payFrom
        visible: root.missing === ""
        fieldName: "liqPayFrom"
        label: qsTr("Pay from")
        holdings: root.backend ? T.withPrivate(T.holdings(root.backend, root.words.pays), root.backend.privateAccounts, root.words.pays) : []
        unread: root.backend ? root.backend.holdingsUnread : 0
    }
    LiqAccountPicker {
        id: sendTo
        visible: root.missing === ""
        fieldName: "liqSendTo"
        label: root.words.sendTo
        holdings: T.holdings(root.backend, root.words.gets)
    }
    LiqAccountPicker {
        id: changeTo
        visible: root.missing === "" && payFrom.hidden
        fieldName: "liqChangeTo"
        label: qsTr("Send the change to")
        holdings: T.holdings(root.backend, root.words.pays)
    }
    ColumnLayout {
        Layout.fillWidth: true
        visible: root.missing === "" && payFrom.hidden
        spacing: Theme.spacing.small

        LogosText {
            objectName: "liqPrivatePublic"
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: root.words.seen + " " + qsTr("Your private account isn't named. Whoever knows that one of those public accounts is yours knows that you bid. The network's node can also find out which private account it is, because the wallet asks it about that account.")
        }
        LogosText {
            objectName: "liqPrivateTime"
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            text: T.proofTime() + " " + root.words.meanwhile
        }
    }

    readonly property bool asks: visible && auctionId !== "" && missing === "" && pay.amount !== "" && !T.isZero(pay.amount)
    readonly property string key: asks ? [auctionId, payFrom.accountId, sendTo.accountId, payFrom.hidden ? changeTo.accountId : "", pay.amount].join("/") : ""

    // Without a minimum, for the suggestion.
    onKeyChanged: suggester.request = key === "" ? null : question("")
    function question(least) {
        const asked = { action: "bid", auctionId: root.auctionId, bidderId: payFrom.accountId,
                        collateralToId: sendTo.accountId, pay: pay.amount }
        if (payFrom.hidden) asked.changeToId = changeTo.accountId
        if (least !== "") asked.minimumCollateral = least
        return asked
    }
    LiqPreviewer {
        id: suggester
        backend: root.backend
        runtime: root.runtime
        testing: false
        revision: root.block
        onPreviewChanged: {
            const suggested = preview && preview.accepted === true ? T.clean(preview.suggestedMinimum) : ""
            if (!root.minimumIsMine && minimum.amount === "" && suggested !== "")
                minimum.set(suggested)
        }
    }
    // The bid itself, with the minimum it would be sent with.
    readonly property string bidKey: key !== "" && minimum.amount !== "" ? key + "/" + minimum.amount : ""
    onBidKeyChanged: previewer.request = bidKey === "" ? null : question(minimum.amount)
    LiqPreviewer {
        id: previewer
        backend: root.backend
        runtime: root.runtime
        revision: [root.block, root.backend ? root.backend.feePayerId : "", root.backend ? root.backend.flow.state : ""].join("/")
    }
    // The same bid after somebody else's.
    readonly property string rivalKey: bidKey !== "" && rival.amount !== "" && !T.isZero(rival.amount) ? bidKey + "/" + rival.amount : ""
    onRivalKeyChanged: afterRival.request = rivalKey === "" ? null
        : Object.assign(question(minimum.amount), { rivalPay: rival.amount })
    LiqPreviewer {
        id: afterRival
        backend: root.backend
        runtime: root.runtime
        testing: false
        revision: root.block
    }

    LogosSpinner {
        Layout.alignment: Qt.AlignHCenter
        visible: root.asks && previewer.preview === null && (suggester.loading || previewer.loading)
        running: visible
        Accessible.name: qsTr("Calculating")
    }

    ColumnLayout {
        Layout.fillWidth: true
        visible: previewer.preview !== null && previewer.preview.accepted === true
        spacing: Theme.spacing.medium

        LiqValue {
            objectName: "liqBidGets"
            label: qsTr("You get, in the next block")
            value: previewer.preview ? T.amount(previewer.preview.collateral) : ""
            full: previewer.preview ? T.clean(previewer.preview.collateral) : ""
            strong: true
        }
        LiqValue {
            objectName: "liqBidPays"
            label: qsTr("You pay")
            value: previewer.preview ? T.amount(previewer.preview.paid) : ""
            full: previewer.preview ? T.clean(previewer.preview.paid) : ""
        }
        LiqValue {
            visible: previewer.preview !== null && !T.isZero(previewer.preview.change)
            label: qsTr("Comes back")
            value: previewer.preview ? T.amount(previewer.preview.change) : ""
            full: previewer.preview ? T.clean(previewer.preview.change) : ""
        }
    }

    LiqAmountField {
        id: minimum
        visible: root.asks
        fieldName: "liqMinimum"
        label: root.words.minimum
        hint: qsTr("For the whole amount you pay. If the auction takes only a part of it, the same share of this counts. Below it the bid does nothing.")
            + (T.isZero(amount) && amount !== "" ? " " + qsTr("At 0 you accept any price.") : "")
        maximum: root.minimumIsMine && suggester.preview ? T.clean(suggester.preview.suggestedMinimum) : ""
        maximumText: qsTr("Suggest")
        // Only what the user typed; the suggestion is set by the panel.
        onAmountChanged: {
            const suggested = suggester.preview ? T.clean(suggester.preview.suggestedMinimum) : ""
            if (amount !== "" || editing)
                root.minimumIsMine = amount !== suggested
        }
    }

    ColumnLayout {
        Layout.fillWidth: true
        visible: root.asks && previewer.preview !== null && previewer.preview.accepted === true
        spacing: Theme.spacing.small

        LiqAmountField {
            id: rival
            fieldName: "liqRival"
            label: root.words.rival
            hint: qsTr("Optional. Try an amount to see what your bid would still do. It isn't sent.")
        }
        LogosText {
            objectName: "liqRivalResult"
            Layout.fillWidth: true
            visible: root.rivalKey !== "" && afterRival.preview !== null
            wrapMode: Text.WordWrap
            text: {
                const then = afterRival.preview ? afterRival.preview.afterRival : null
                if (!then)
                    return ""
                return T.breakable(then.accepted === true
                    ? root.words.then.arg(T.amount(then.collateral)).arg(T.amount(then.paid)).arg(T.amount(then.change))
                    : qsTr("Then your bid is refused: %1 You lose the network fee and nothing else.").arg(T.objection(then)))
            }
        }
        LogosText {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            color: Theme.palette.textSecondary
            font.pixelSize: Theme.typography.secondaryText
            text: qsTr("If someone is first, you get less and more comes back, at your price or better. If nothing is left, your bid does nothing and costs the network fee. A slow block never makes your price worse.")
        }
    }

    LiqSend {
        Layout.fillWidth: true
        name: "liqBid"
        backend: root.backend
        runtime: root.runtime
        // While there is no minimum to send it with, what the module says without one.
        previewer: previewer.request !== null ? previewer : suggester
        subjectId: root.auctionId
        missing: !root.visible ? "" : root.missing !== "" ? root.missing
            : root.minimumIsMine && minimum.amount === "" ? qsTr("Enter the least you accept, or press Suggest.") : ""
        follow: true
        text: payFrom.hidden ? qsTr("Make the proof and bid") : qsTr("Bid")
        onStarted: {
            root.reset()
            root.started()
        }
        onExplained: function(notice) { root.explained(notice) }
    }
}
