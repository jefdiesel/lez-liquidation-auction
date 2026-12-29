import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls

import "LiqText.js" as T

// How much of an auction's collateral or debt is left, with the numbers beside the bar.
ColumnLayout {
    id: root

    property string label: ""
    property string remaining: ""
    property string whole: ""

    spacing: Theme.spacing.tiny

    LiqValue {
        label: root.label
        value: qsTr("%1 of %2").arg(T.amount(root.remaining)).arg(T.amount(root.whole))
        full: root.remaining
        strong: true
    }
    Rectangle {
        Layout.fillWidth: true
        implicitHeight: 8
        radius: height / 2
        color: Theme.palette.surface

        Rectangle {
            height: parent.height
            radius: parent.radius
            visible: !T.isZero(root.remaining)
            width: Math.max(parent.height, parent.width * T.share(root.remaining, root.whole))
            color: Theme.palette.primary
        }
    }
}
