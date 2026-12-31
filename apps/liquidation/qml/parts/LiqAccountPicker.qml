import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "LiqText.js" as T

// One of the wallet's token accounts, the largest first.
LogosFormField {
    id: root

    // { id, balance, hidden }: hidden for a private one.
    property var holdings: []
    property string fieldName: ""
    // How many of the wallet's accounts couldn't be read.
    property int unread: 0
    property string chosen: ""
    readonly property var rows: Array.from(holdings || [])
    // By id: rows that come from C++ are new objects each time they are read.
    readonly property int currentRow: {
        for (let row = 0; row < rows.length; ++row)
            if (rows[row].id === chosen) return row
        return rows.length > 0 ? 0 : -1
    }
    readonly property var current: currentRow >= 0 ? rows[currentRow] : null
    readonly property string accountId: current ? current.id : ""
    readonly property string balance: current ? T.clean(current.balance) : ""
    readonly property bool hidden: current !== null && current.hidden === true

    Layout.fillWidth: true
    function nameOf(row) { return (row.hidden === true ? qsTr("Private") + " " : "") + T.shortId(row.id) }
    function textOf(row) { return nameOf(row) + "  ·  " + T.amount(row.balance) }

    help: current ? T.breakable(qsTr("It holds %1.").arg(T.amount(balance))) : ""

    LogosComboBox {
        objectName: root.fieldName
        Layout.fillWidth: true
        model: root.rows.map(root.textOf)
        currentIndex: root.currentRow
        // A new model puts the box back to its first row by itself.
        onModelChanged: currentIndex = Qt.binding(function() { return root.currentRow })
        // The balance is under it, where a long one has room.
        displayText: root.current ? root.nameOf(root.current) : ""
        enabled: root.rows.length > 0
        placeholderText: qsTr("No account")
        Accessible.name: root.label
        onActivated: function(index) { root.chosen = root.rows[index].id }
    }
    LogosText {
        objectName: "liqIncomplete"
        Layout.fillWidth: true
        visible: root.unread > 0
        wrapMode: Text.WordWrap
        color: Theme.palette.textSecondary
        font.pixelSize: Theme.typography.secondaryText
        text: root.unread === 1 ? qsTr("One of your accounts couldn't be read and may be missing here.")
            : qsTr("%1 of your accounts couldn't be read and may be missing here.").arg(root.unread)
    }
}
