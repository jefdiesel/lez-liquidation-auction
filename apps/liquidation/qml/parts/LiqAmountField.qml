import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls
import Logos.Layouts

import "LiqText.js" as T

// A whole number of units. `amount` is digits only, or empty while it isn't a number.
LogosFormField {
    id: root

    property string fieldName: ""
    property string hint: ""
    property string maximum: ""
    property string maximumText: qsTr("Max")
    readonly property string amount: T.digitsOf(field.text)
    readonly property bool invalid: field.text.trim() !== "" && amount === ""

    // Whether the user is in it.
    readonly property bool editing: field.textInput.activeFocus

    function set(value) { field.text = T.group(value) }
    function clear() { field.text = "" }

    Layout.fillWidth: true
    help: invalid ? "" : T.breakable(hint)
    error: invalid ? qsTr("Enter a whole number, like 1234567 or 1,234,567. There are no fractions of a unit.") : ""

    GridLayout {
        // The button goes under the field where a long number would be cut beside it.
        columns: root.width < 320 ? 1 : 2
        columnSpacing: Theme.spacing.small
        rowSpacing: Theme.spacing.small

        LogosTextField {
            id: field
            objectName: root.fieldName
            Layout.fillWidth: true
            placeholderText: "0"
            Accessible.name: root.label
            // Separators are added when the field is left, never while typing in it.
            textInput.onActiveFocusChanged: if (!textInput.activeFocus && root.amount !== "") text = T.group(root.amount)
            textInput.inputMethodHints: Qt.ImhDigitsOnly
        }

        LogosButton {
            objectName: root.fieldName + "Max"
            visible: root.maximum !== ""
            enabled: !T.isZero(root.maximum)
            text: root.maximumText
            Accessible.name: qsTr("%1: use %2").arg(root.label).arg(T.group(root.maximum))
            onClicked: root.set(root.maximum)
        }
    }
}
