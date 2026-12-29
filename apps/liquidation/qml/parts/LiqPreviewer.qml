import QtQuick

import "LiqText.js" as T

// Asks the module what an action would do, shortly after the inputs stop changing, and then
// the wallet to try it out. When a block comes, `revision` changes and the numbers are read
// again in place. Answers to old questions are dropped.
QtObject {
    id: root

    property var backend: null
    property var runtime: null
    // The question, or null when there is nothing to ask yet.
    property var request: null
    property string revision: ""
    // Whether the wallet should try it out as well.
    property bool testing: true

    property var preview: null
    property string error: ""
    // The wallet's answer: { expected, held, maximum }, or why there is none.
    property var fee: null
    property string feeError: ""
    property string feeReason: ""
    property bool tested: false
    property bool refusedByTest: false
    property bool estimating: false
    // The request that `preview` answers. Only that one may be sent.
    property var answered: null
    readonly property bool ready: answered !== null && tested && feeError === "" && error === ""
        && preview !== null && preview.accepted === true
    readonly property bool loading: request !== null && answered === null && error === ""
    readonly property string objection: error !== "" ? T.explain(error)
        : T.objection(preview) !== "" ? T.objection(preview) : feeError !== "" ? T.explain(feeError, feeReason) : ""

    property int serial: 0

    onRequestChanged: {
        ++root.serial
        root.answered = null
        root.preview = null
        root.error = ""
        forgetTest()
        if (root.request)
            delay.restart()
        else
            delay.stop()
    }
    onRevisionChanged: if (root.request && !delay.running) again.restart()

    function forgetTest() {
        root.fee = null
        root.feeError = ""
        root.feeReason = ""
        root.tested = false
        root.refusedByTest = false
        root.estimating = false
    }

    property Timer delay: Timer {
        interval: 300
        onTriggered: root.ask(false)
    }
    // Several things can change with one block.
    property Timer again: Timer {
        interval: 100
        onTriggered: root.ask(false)
    }

    function ask(test) {
        const asked = root.request
        const serial = root.serial
        if (!asked || !root.backend || !root.runtime)
            return
        if (test)
            root.estimating = true
        root.runtime.watch(root.backend.previewAction(Object.assign({}, asked, { test: test })), function(result) {
            if (serial !== root.serial)
                return
            if (test)
                root.estimating = false
            if (result.status !== "ok") {
                root.error = result.error || "backend_error"
                return
            }
            // Only the wallet's run found the reason against it, so only another run clears it.
            if (!test && root.refusedByTest && result.accepted === true) {
                if (!root.estimating)
                    root.ask(true)
                return
            }
            root.error = ""
            root.answered = asked
            root.preview = result
            if (test) {
                root.tested = true
                root.refusedByTest = result.accepted !== true
                root.fee = result.fee || null
                root.feeError = T.clean(result.feeError)
                root.feeReason = T.clean(result.feeErrorMessage)
            } else if (root.testing && !root.estimating && result.accepted === true && (!root.tested || root.feeError !== "")) {
                root.ask(true)
            }
        }, function() {
            if (serial !== root.serial)
                return
            if (test)
                root.estimating = false
            root.error = "backend_error"
        })
    }

    // What startAction takes: the request, and what the user saw when they agreed.
    function agreed() {
        return Object.assign({}, root.answered, { shown: root.preview, earlier: Array.from(root.backend.earlierTransactions).length })
    }

    // After startAction sent nothing: its own answer, if it gave one, in place of the one shown.
    // What the wallet found before that doesn't count any more either way.
    function retry(preview) {
        if (preview)
            root.preview = preview
        forgetTest()
        if (root.preview && root.preview.accepted === true)
            root.ask(true)
    }
}
