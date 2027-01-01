import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts
import Logos.Wallet

import "LiqText.js" as T

// A private account of the wallet's, made ready for a private bid or claim, and the way to put
// tokens in and to take them out.
LiqCard {
    id: root

    property var backend: null
    property var runtime: null
    // What it is to hold: "stablecoins" or "protocolTokens" to bid with, or "collateral" to claim to.
    property string token: "stablecoins"

    signal started()
    signal explained(Item notice)

    property bool open: false
    property bool creating: false
    readonly property var accounts: backend ? Array.from(backend.privateAccounts || []) : []
    // Those that hold the token already, then those that hold none: an account holds only one kind.
    readonly property var usable: accounts.filter(function(entry) { return T.clean(entry[token]) !== "" })
        .concat(accounts.filter(function(entry) {
            return T.clean(entry.stablecoins) === "" && T.clean(entry.collateral) === "" && T.clean(entry.protocolTokens) === "" && entry.otherToken !== true
        }))
    property string chosen: ""
    readonly property var account: usable.filter(function(entry) { return entry.id === chosen })[0] || usable[0] || null
    readonly property string accountId: account ? account.id : ""
    readonly property bool prepared: account !== null && T.clean(account[token]) !== ""
    readonly property bool bidding: token !== "collateral"
    readonly property bool protocol: token === "protocolTokens"
    readonly property var publicTokens: T.holdings(backend, token)
    readonly property string payer: backend ? T.clean(backend.feePayerId) : ""
    readonly property var moves: [
        { text: protocol ? qsTr("Put protocol tokens in") : bidding ? qsTr("Put stablecoins in") : qsTr("Put collateral in"), asset: token, into: true },
        { text: qsTr("Put network tokens in, for the fee"), asset: "native", into: true },
        { text: protocol ? qsTr("Take protocol tokens out") : bidding ? qsTr("Take stablecoins out") : qsTr("Take collateral out"), asset: token, into: false },
        { text: qsTr("Take network tokens out"), asset: "native", into: false }
    ]
    readonly property var move: moves[Math.max(0, moveBox.currentIndex)]
    readonly property string outside: move.asset === "native" ? payer : openAccount.accountId
    // Not for network tokens: the fee has to come out of them too.
    readonly property string available: move.asset === "native" ? "" : move.into ? openAccount.balance
        : account ? T.clean(account[move.asset]) : ""
    readonly property string held: previewer.fee ? T.clean(previewer.fee.held) : ""

    objectName: "liqPrivate"
    title: bidding ? qsTr("Bid from a private account") : qsTr("Claim to a private account")

    onAccountIdChanged: amount.clear()

    LogosText {
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        color: Theme.palette.textSecondary
        text: root.protocol
            ? qsTr("A bid from a private account doesn't name it. The account needs protocol tokens to bid with and network tokens for its own fee.")
            : root.bidding
            ? qsTr("A bid from a private account doesn't name it. The account needs stablecoins to bid with and network tokens for its own fee.")
            : qsTr("You can send the collateral to a private account. The claim names you and that account. What the account does later isn't public.")
    }
    LogosButton {
        objectName: "liqPrivateOpen"
        visible: !root.open
        text: root.prepared ? qsTr("Show the private account") : qsTr("Set one up")
        onClicked: root.open = true
    }

    ColumnLayout {
        Layout.fillWidth: true
        visible: root.open
        spacing: Theme.spacing.medium

        LogosText {
            objectName: "liqPrivateProblem"
            Layout.fillWidth: true
            visible: text !== ""
            wrapMode: Text.WordWrap
            text: !root.backend ? "" : T.clean(root.backend.privateError) !== "" ? T.explain(root.backend.privateError)
                : root.backend.privateRead !== true ? qsTr("Reading your private accounts.") : ""
        }
        LogosText {
            Layout.fillWidth: true
            visible: root.backend !== null && root.backend.privateRead === true && root.account === null
            wrapMode: Text.WordWrap
            text: qsTr("Step 1: create a private account in this wallet. It costs nothing. An account holds only one kind of token, so it has to be a new one.")
        }
        LogosButton {
            objectName: "liqPrivateCreate"
            visible: root.backend !== null && root.backend.privateRead === true
            enabled: !root.creating
            text: root.creating ? qsTr("Creating…") : root.account === null ? qsTr("Create a private account") : qsTr("Create another one")
            variant: root.account === null ? LogosButton.Variant.Primary : LogosButton.Variant.Secondary
            onClicked: {
                root.creating = true
                root.runtime.watch(root.backend.createAccountPrivate(), function(id) {
                    root.creating = false
                    root.chosen = T.clean(id)
                    root.backend.refresh()
                }, function() { root.creating = false })
            }
        }
        LogosFormField {
            Layout.fillWidth: true
            visible: root.usable.length > 1
            label: qsTr("Which one")
            LogosComboBox {
                objectName: "liqPrivateWhich"
                Layout.fillWidth: true
                model: root.usable.map(function(entry) {
                    return T.shortId(entry.id) + " · " + (T.clean(entry[root.token]) === "" ? qsTr("empty") : T.amount(entry[root.token]))
                })
                currentIndex: root.usable.indexOf(root.account)
                Accessible.name: qsTr("Which private account")
                onActivated: function(index) { root.chosen = root.usable[index].id }
            }
        }
        LiqValue {
            objectName: "liqPrivateAccount"
            visible: root.account !== null
            label: qsTr("Private account")
            value: T.shortId(root.accountId)
            full: root.accountId
        }
        LiqValue {
            objectName: "liqPrivateTokens"
            visible: root.prepared
            label: root.protocol ? qsTr("Protocol tokens in it") : root.bidding ? qsTr("Stablecoins in it") : qsTr("Collateral in it")
            value: root.prepared ? T.amount(root.account[root.token]) : ""
            full: root.prepared ? T.clean(root.account[root.token]) : ""
        }
        LiqValue {
            objectName: "liqPrivateNative"
            visible: root.prepared
            label: qsTr("Network tokens in it")
            value: root.prepared ? T.amount(root.account.native) : ""
            full: root.prepared ? T.clean(root.account.native) : ""
        }
        LogosText {
            objectName: "liqPrivatePrepare"
            Layout.fillWidth: true
            visible: root.account !== null && !root.prepared
            wrapMode: Text.WordWrap
            text: (root.protocol ? qsTr("Step 2: make it able to hold the protocol token.") : root.bidding ? qsTr("Step 2: make it able to hold this stablecoin.") : qsTr("Step 2: make it able to hold the collateral token."))
                + " " + qsTr("Everyone can see which public account paid the fee and which token it is about, but not your private account.") + " " + T.proofTime()
        }

        LogosFormField {
            Layout.fillWidth: true
            visible: root.prepared
            label: qsTr("Move tokens")
            LogosComboBox {
                id: moveBox
                objectName: "liqPrivateMove"
                Layout.fillWidth: true
                model: root.moves.map(function(entry) { return entry.text })
                Accessible.name: qsTr("Move tokens")
                onActivated: amount.clear()
            }
        }
        LiqAccountPicker {
            id: openAccount
            visible: root.prepared && root.move.asset !== "native"
            fieldName: "liqPrivateOther"
            label: root.move.into ? qsTr("From your public account") : qsTr("To your public account")
            holdings: root.publicTokens
        }
        LiqAmountField {
            id: amount
            visible: root.prepared
            fieldName: "liqPrivateAmount"
            label: qsTr("How much")
            maximum: root.available
            maximumText: qsTr("All of it")
            hint: root.move.asset === "native" && root.move.into && root.held !== ""
                ? T.breakable(qsTr("A transaction like this holds %1 for the fee. A private bid needs about as much. Put in a few times that.").arg(T.amount(root.held)))
                : root.move.asset === "native" && !root.move.into
                ? qsTr("The private account pays the fee for this itself, so a part has to stay in it.") + (root.held === "" ? ""
                    : " " + T.breakable(qsTr("The network holds %1 for it.").arg(T.amount(root.held)))) : ""
        }
        LogosText {
            objectName: "liqPrivateMovePublic"
            Layout.fillWidth: true
            visible: root.prepared
            wrapMode: Text.WordWrap
            text: (root.move.into
                ? qsTr("Putting tokens in is public: everyone can see which public account sent how much, and to which private account. What the private account does with them isn't. Bidding the same amount right after makes it easy to guess, so do this early.")
                : qsTr("Taking tokens out doesn't name the private account. Everyone can see how much arrived, and where."))
                + " " + T.proofTime()
        }

        FeeReserveNotice {
            objectName: "liqPrivateReserve"
            Layout.fillWidth: true
            visible: root.prepared && root.move.asset === "native" && root.move.into && shown
            held: previewer.preview ? T.clean(previewer.preview.payerBalance) : ""
            moves: amount.amount
            fee: previewer.fee ? T.clean(previewer.fee.expected) : ""
        }

        readonly property string key: !root.visible || !root.open || root.account === null ? ""
            : !root.prepared ? "prepare/" + root.accountId + "/" + root.token
            : amount.amount !== "" && !T.isZero(amount.amount) && root.outside !== ""
                ? ["move", root.move.into, root.move.asset, root.accountId, root.outside, amount.amount].join("/") : ""
        onKeyChanged: previewer.request = key === "" ? null
            : !root.prepared ? { action: "prepare", accountId: root.accountId, asset: root.token }
            : { action: "move", asset: root.move.asset, amount: amount.amount,
                fromId: root.move.into ? root.outside : root.accountId, toId: root.move.into ? root.accountId : root.outside }
        LiqPreviewer {
            id: previewer
            backend: root.backend
            runtime: root.runtime
            revision: [root.backend ? root.backend.feePayerId : "", root.backend ? root.backend.flow.state : ""].join("/")
        }
        LiqSend {
            Layout.fillWidth: true
            visible: root.account !== null
            name: "liqPrivateSend"
            backend: root.backend
            runtime: root.runtime
            previewer: previewer
            subjectId: root.accountId
            missing: !root.visible || !root.open || root.account === null || !root.prepared ? ""
                : root.outside === "" ? (root.move.asset === "native" ? T.explain("fee_payer_required") : qsTr("This wallet has no public account that holds this token.")) : ""
            text: root.prepared ? qsTr("Make the proof and move them") : qsTr("Make the proof and prepare it")
            onStarted: {
                amount.clear()
                root.started()
            }
            onExplained: function(notice) { root.explained(notice) }
        }
    }
}
