import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls

import "LiqText.js" as T

// How the accounts of the last settled action changed since, and whether the pages show it yet.
ColumnLayout {
    id: root

    property var backend: null
    readonly property var outcome: backend && backend.outcome ? backend.outcome : ({})
    readonly property bool shown: backend !== null && backend.flow.state === "done" && outcome.ownerId === backend.flow.ownerId
        && (paid !== undefined || got !== undefined)
    readonly property var words: T.sale(outcome.auctionKind)
    readonly property var paid: outcome[words.pays]
    readonly property var got: outcome[words.gets]
    readonly property bool behind: backend !== null && T.clean(backend.behindId) !== ""

    spacing: Theme.spacing.medium
    visible: shown || behind

    LogosNotice {
        objectName: "liqBehind"
        Layout.fillWidth: true
        shown: root.behind
        severity: LogosNotice.Warning
        title: qsTr("The numbers here are from before your last transaction")
        message: root.behind && root.backend.behindExpired === true
            ? qsTr("It is settled, but every read since then is from before it. The app keeps trying.")
            : qsTr("It is settled. The network is being read again.")
    }
    LiqCard {
        objectName: "liqOutcome"
        visible: root.shown
        title: qsTr("Your balances since you pressed the button")

        LiqValue {
            objectName: "liqOutcomePaid"
            visible: root.paid !== undefined
            label: root.words.pays === "stablecoins" ? qsTr("Stablecoins in the account you paid from") : qsTr("Protocol tokens in the account you paid from")
            value: T.signed(root.paid)
            full: T.clean(root.paid)
        }
        LiqValue {
            objectName: "liqOutcomeGot"
            visible: root.got !== undefined
            label: root.words.gets === "collateral" ? qsTr("Collateral in the account you chose")
                : root.words.gets === "stablecoins" ? qsTr("Stablecoins in the account you chose") : qsTr("Protocol tokens in the account you chose")
            value: T.signed(root.got)
            full: T.clean(root.got)
        }
        LogosText {
            Layout.fillWidth: true
            wrapMode: Text.WordWrap
            color: Theme.palette.textSecondary
            font.pixelSize: Theme.typography.secondaryText
            text: qsTr("Anything else that went in or out of these accounts since then is counted too.")
        }
    }
}
