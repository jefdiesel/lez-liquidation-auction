import QtQuick
import QtQuick.Layouts

import Logos.Theme
import Logos.Controls

import "LiqText.js" as T

// A loan's ratio and its distance to the liquidation line. The bar is empty at the line and
// full at twice the line.
ColumnLayout {
    id: root

    property var loan: ({})
    property string line: ""

    readonly property string risk: T.risk(loan)
    readonly property color tone: risk === "below" ? Theme.palette.error
        : risk === "close" ? Theme.palette.warning : risk === "above" ? Theme.palette.success : Theme.palette.textSecondary

    spacing: Theme.spacing.small

    Flow {
        Layout.fillWidth: true
        spacing: Theme.spacing.medium

        LogosText {
            objectName: "liqRatio"
            text: T.percent(root.loan.collateralizationRatio)
            font.pixelSize: Theme.typography.panelTitleText
            font.weight: Theme.typography.weightBold
            color: root.tone
            Accessible.name: qsTr("Collateral ratio %1").arg(text)
        }
        LogosBadge {
            objectName: "liqStanding"
            text: T.standing(root.loan)
            color: root.tone
        }
    }
    Rectangle {
        Layout.fillWidth: true
        visible: root.risk !== ""
        implicitHeight: 8
        radius: height / 2
        color: Theme.palette.surface

        Rectangle {
            height: parent.height
            radius: parent.radius
            width: Math.max(parent.height, parent.width * Math.max(0, Math.min(1, T.distance(root.loan) || 0)))
            color: root.tone
        }
    }
    LogosText {
        Layout.fillWidth: true
        visible: root.line !== ""
        wrapMode: Text.WordWrap
        color: Theme.palette.textSecondary
        font.pixelSize: Theme.typography.secondaryText
        text: qsTr("It can be liquidated below %1.").arg(T.percent(root.line))
    }
}
