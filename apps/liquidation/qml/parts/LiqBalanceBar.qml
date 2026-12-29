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
        value: T.amount(root.remaining)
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
    LogosText {
        Layout.fillWidth: true
        wrapMode: Text.WordWrap
        color: Theme.palette.textSecondary
        font.pixelSize: Theme.typography.secondaryText
        text: qsTr("of %1").arg(T.breakable(T.amount(root.whole)))
    }
}
