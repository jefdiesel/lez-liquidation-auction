pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls

import "LiqText.js" as T

// What limits every page: old numbers, blocks still to read, and what stops liquidations.
ColumnLayout {
    id: root

    property var backend: null
    // This device's clock, and it moves.
    property double now: 0

    readonly property var overview: backend ? backend.overview : ({})
    readonly property bool loaded: overview.block !== undefined
    readonly property var deployment: overview.deployment || ({})
    readonly property string error: backend ? T.clean(backend.overviewError) : ""
    readonly property var scan: backend ? backend.scan : ({})
    readonly property string scanError: T.clean(scan.scanError)
    // The node that answers now has not seen all that was read before.
    readonly property bool behind: scan.behind === true
    readonly property bool scanning: scan.lastBlock !== undefined && scan.upToDate !== true && scanError === "" && !behind
    readonly property var blockers: deployment.blockers || []
    readonly property var price: deployment.price || null
    // Blocks can take ten minutes and more.
    readonly property double sinceBlock: loaded ? now - Number(overview.chainTime) : 0

    spacing: Theme.spacing.medium

    LogosText {
        objectName: "liqStatusLine"
        Layout.fillWidth: true
        visible: root.loaded
        wrapMode: Text.WordWrap
        color: Theme.palette.textTertiary
        font.pixelSize: Theme.typography.secondaryText
        text: qsTr("Block %1, %2 ago").arg(T.group(root.overview.block)).arg(T.duration(root.now - Number(root.overview.chainTime)))
            + (root.price ? " · " + qsTr("collateral price %1 old, too old after %2").arg(T.duration(T.priceAge(root.overview, root.now)))
                .arg(T.duration(root.deployment.maximumPriceAgeMilliseconds)) : "")
    }
    LogosNotice {
        objectName: "liqReadError"
        Layout.fillWidth: true
        shown: root.error !== "" && (root.loaded || root.error !== "sequencer_unknown" && root.error !== "wallet_unavailable")
        severity: root.loaded ? LogosNotice.Warning : LogosNotice.Error
        title: root.loaded ? qsTr("These numbers are %1 old").arg(T.duration(root.now - Number(root.backend ? root.backend.readAt : 0)))
            : qsTr("The loans and auctions can't be read")
        message: T.explain(root.error)
    }
    LogosNotice {
        objectName: "liqNoBlocks"
        Layout.fillWidth: true
        shown: root.sinceBlock >= 600000 && root.error === ""
        severity: LogosNotice.Info
        title: qsTr("No new block for %1").arg(T.duration(root.sinceBlock))
        message: qsTr("That is by this device's clock. Everything here is as of the last block. What you send waits for the next one, however long that takes, and is sent only once.")
    }
    LogosNotice {
        objectName: "liqPriceOver"
        Layout.fillWidth: true
        // By the chain's clock it is one of the blockers.
        shown: root.price !== null && root.blockers.length === 0 && T.priceIsOver(root.overview, root.now)
        severity: LogosNotice.Warning
        title: qsTr("The collateral's price has run out since the last block")
        message: qsTr("By this device's clock, only the next block can still take a liquidation. After it, no loan can be liquidated until the price feed is updated. Open auctions go on without it.")
    }
    LogosNotice {
        objectName: "liqAccountsUnread"
        Layout.fillWidth: true
        shown: root.loaded && Number(root.overview.unread || 0) > 0
        severity: LogosNotice.Warning
        title: qsTr("%1 of the listed accounts couldn't be read").arg(T.group(root.overview.unread))
        message: qsTr("Their loans or auctions are missing here. The app keeps trying.")
    }
    LogosNotice {
        objectName: "liqScanError"
        Layout.fillWidth: true
        shown: root.loaded && root.error === "" && root.scanError !== ""
        severity: LogosNotice.Warning
        title: qsTr("The app can't look for new loans and auctions")
        message: qsTr("The blocks after %1, or the accounts they name, can't be read. What is listed here is up to date. New loans and auctions are missing until then.").arg(T.group(root.scan.scannedTo)) + " " + T.explain(root.scanError)
    }
    LogosNotice {
        objectName: "liqNodeBehind"
        Layout.fillWidth: true
        shown: root.behind && root.loaded && root.error === ""
        severity: LogosNotice.Warning
        title: qsTr("The network's node is behind: it is at block %1").arg(T.group(root.scan.lastBlock))
        message: qsTr("This app has already read up to block %1. It keeps what it found and goes on when the node has caught up.").arg(T.group(root.scan.scannedTo))
    }
    LogosNotice {
        objectName: "liqUnchecked"
        Layout.fillWidth: true
        shown: root.loaded && !root.scanning && Number(root.overview.unchecked || 0) > 0
        severity: LogosNotice.Info
        title: qsTr("Looking at %1 more accounts").arg(T.group(root.overview.unchecked))
        message: qsTr("The newest blocks name them. Loans and auctions opened just now may be missing until the app has read them all.")
    }
    LogosNotice {
        objectName: "liqSeveralBlocks"
        Layout.fillWidth: true
        shown: root.loaded && root.overview.coverage === "several_blocks"
        severity: LogosNotice.Info
        title: qsTr("These numbers are from more than one block")
        message: qsTr("There are too many loans and auctions to read them all between two blocks. They can be a few blocks apart, and the app can't check that they add up to all the debt. Before anything is sent, the app reads its numbers again from one block.")
    }
    LogosNotice {
        objectName: "liqScanNotice"
        Layout.fillWidth: true
        shown: root.scanning && root.loaded
        severity: LogosNotice.Info
        title: qsTr("Reading blocks: %1 of %2").arg(T.group(root.scan.scannedTo)).arg(T.group(root.scan.lastBlock))
        message: qsTr("Loans and auctions appear here as they are found. Until all blocks are read, some may be missing. This happens once: next time the app goes on from where it stopped.")
    }
    Repeater {
        model: root.blockers
        LogosNotice {
            required property var modelData
            objectName: "liqBlocker"
            Layout.fillWidth: true
            severity: LogosNotice.Warning
            title: qsTr("No loan can be liquidated now")
            message: T.explain(modelData.code, modelData.message)
        }
    }
}
