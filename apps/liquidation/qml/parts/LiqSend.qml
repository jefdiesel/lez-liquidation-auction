import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls

import "LiqText.js" as T

// The end of every panel that sends something: the fee, what stands in the way, and the button.
ColumnLayout {
    id: root

    property var backend: null
    property var runtime: null
    property var previewer: null
    // The loan or auction it is for.
    property string subjectId: ""
    property string text: ""
    // What is missing before there is anything to ask, or empty.
    property string missing: ""
    property string name: "liqSend"
    // Whether to bring a refusal into view that comes while the user fills something in. The
    // answer to a click always is.
    property bool follow: false

    signal started()
    // Whoever pressed the button, or changed an input, should see why nothing happens, also
    // where the message is outside of what the window shows.
    signal explained(Item notice)

    property bool starting: false
    property string startError: ""
    // For a private payer the wallet keeps to no maximum.
    readonly property bool enforced: !previewer || !previewer.fee || previewer.fee.enforced !== false
    readonly property bool busy: backend !== null && (backend.flow.state === "running" || backend.flow.state === "unknown")
    readonly property string objection: startError !== "" ? startError : missing !== "" ? missing
        : previewer && !busy ? previewer.objection : ""

    spacing: Theme.spacing.medium

    // The refusal of a click stands until the question changes.
    Connections {
        target: root.previewer
        function onRequestChanged() { root.startError = "" }
    }
    // What it asked for is there now.
    Connections {
        target: root.backend
        function onFeePayerIdChanged() { root.startError = "" }
    }
    // Something was different from what was shown when it was about to be sent. Ask for all of it.
    readonly property string flowState: backend ? T.clean(backend.flow.state) : ""
    onFlowStateChanged: if (flowState === "failed" && root.previewer && /^not_(sent|taken):/.test(T.clean(backend.flow.error))) root.previewer.retry(null)
    onObjectionChanged: if (objection !== "" && visible && follow && missing === "") explained(notice)
    onStartErrorChanged: if (startError !== "") explained(notice)

    function submit() {
        if (root.starting)
            return
        root.startError = ""
        root.starting = true
        root.runtime.watch(root.backend.startAction(root.previewer.agreed()), function(result) {
            root.starting = false
            if (result.status === "ok") {
                root.started()
                return
            }
            root.previewer.retry(result.preview || null)
            root.startError = T.refusal(result)
        }, function() {
            root.starting = false
            root.startError = T.explain("start_unknown")
        })
    }

    LiqValue {
        objectName: root.name + "Fee"
        visible: root.previewer !== null && root.previewer.fee !== null
        label: qsTr("Network fee, about")
        value: visible ? T.amount(root.previewer.fee.expected) : ""
        full: visible ? T.clean(root.previewer.fee.expected) : ""
    }
    LiqValue {
        objectName: root.name + "FeeMaximum"
        visible: root.previewer !== null && root.previewer.fee !== null
        label: root.enforced ? qsTr("Network fee, at most") : qsTr("Won't start if the fee is above")
        value: visible ? T.amount(root.previewer.fee.maximum) : ""
        full: visible ? T.clean(root.previewer.fee.maximum) : ""
    }
    LogosText {
        Layout.fillWidth: true
        visible: root.previewer !== null && root.previewer.fee !== null
        wrapMode: Text.WordWrap
        color: Theme.palette.textSecondary
        font.pixelSize: Theme.typography.secondaryText
        text: !visible ? "" : T.breakable((root.enforced
            ? qsTr("The network holds %1 while it runs and returns what it doesn't use.")
            : qsTr("The private account pays it. The wallet holds %1 of its money and gets back what the network doesn't use, with your next private transaction. If the network's price rises during the proof, the wallet holds more and proves again. The app can't stop it from that.")).arg(T.amount(root.previewer.fee.held)))
    }
    LogosText {
        Layout.fillWidth: true
        visible: root.previewer !== null && root.previewer.estimating && !root.previewer.tested
        color: Theme.palette.textSecondary
        font.pixelSize: Theme.typography.secondaryText
        wrapMode: Text.WordWrap
        text: qsTr("The wallet is trying it out, without sending it.")
    }
    LiqEarlier {
        Layout.fillWidth: true
        backend: root.backend
        ownerId: root.subjectId
    }
    LogosNotice {
        id: notice
        objectName: root.name + "Refusal"
        Layout.fillWidth: true
        shown: root.objection !== ""
        severity: root.startError !== "" ? LogosNotice.Error : LogosNotice.Warning
        message: root.objection
    }
    LogosButton {
        objectName: root.name + "Button"
        Layout.fillWidth: true
        variant: LogosButton.Variant.Primary
        text: root.starting ? qsTr("Checking once more…") : root.busy ? qsTr("Waiting for the last transaction") : root.text
        // Not before the wallet has tried it out.
        enabled: !root.busy && !root.starting && root.missing === "" && root.backend !== null
            && T.clean(root.backend.recordsError) === "" && root.previewer !== null && root.previewer.ready
        onClicked: root.submit()
    }
}
