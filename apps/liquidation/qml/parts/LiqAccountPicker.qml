import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "LiqText.js" as T

// One of the wallet's token accounts, the largest first.
LogosFormField {
    id: root

    // { id, balance }
    property var holdings: []
    property string fieldName: ""
    property string chosen: ""
    readonly property var rows: Array.from(holdings || [])
    readonly property var current: {
        for (const row of rows)
            if (row.id === chosen) return row
        return rows.length > 0 ? rows[0] : null
    }
    readonly property string accountId: current ? current.id : ""
    readonly property string balance: current ? T.clean(current.balance) : ""

    Layout.fillWidth: true
    help: current ? T.breakable(qsTr("It holds %1.").arg(T.amount(balance))) : ""

    LogosComboBox {
        objectName: root.fieldName
        Layout.fillWidth: true
        model: root.rows.map(function(row) { return T.shortId(row.id) + "  ·  " + T.amount(row.balance) })
        currentIndex: root.current ? root.rows.indexOf(root.current) : -1
        enabled: root.rows.length > 0
        placeholderText: qsTr("No account")
        Accessible.name: root.label
        onActivated: function(index) { root.chosen = root.rows[index].id }
    }
}
