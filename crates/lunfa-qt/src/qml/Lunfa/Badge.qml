// A small label in a coloured box: STAGING, DEMO.
import QtQuick

Rectangle {
    id: badge

    property alias text: label.text
    property color textColor: "white"

    radius: 4
    implicitWidth: label.implicitWidth + 12
    implicitHeight: label.implicitHeight + 4

    Text {
        id: label
        anchors.centerIn: parent
        color: badge.textColor
        font.pixelSize: 11
        font.weight: Font.Bold
        font.letterSpacing: 0.5
    }
}
