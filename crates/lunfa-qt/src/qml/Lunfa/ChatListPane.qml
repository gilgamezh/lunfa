// The left pane: app header and the chat list.
//
// Delegates read only their model roles and this pane's properties, never `hub`: the
// pane reports clicks with `chatActivated` and Main.qml calls the hub.
import QtQuick
import QtQuick.Controls.Fusion

Rectangle {
    id: pane

    required property var model
    property string currentChatId: ""
    property string server: ""
    property bool demo: false
    property string emptyText: ""

    signal chatActivated(string chatId)

    color: Theme.sidebar

    Item {
        id: header
        anchors { left: parent.left; right: parent.right; top: parent.top }
        height: Theme.headerHeight

        Row {
            anchors { left: parent.left; leftMargin: 16; verticalCenter: parent.verticalCenter }
            spacing: 8

            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: "Lunfa"
                color: Theme.text
                font.pixelSize: 18
                font.weight: Font.DemiBold
            }

            // Staging is Signal's test environment: say so loudly, so a test account is
            // never mistaken for a real one.
            Badge {
                anchors.verticalCenter: parent.verticalCenter
                visible: pane.server === "staging"
                color: Theme.staging
                text: qsTr("STAGING")
            }

            // Demo data is fake: never let it pass for a real account.
            Badge {
                anchors.verticalCenter: parent.verticalCenter
                visible: pane.demo
                color: Theme.badgeMuted
                text: qsTr("DEMO")
            }
        }
    }

    ListView {
        id: list
        anchors { left: parent.left; right: parent.right; top: header.bottom; bottom: parent.bottom }
        clip: true
        model: pane.model
        reuseItems: true
        boundsBehavior: Flickable.StopAtBounds
        ScrollBar.vertical: ScrollBar { policy: ScrollBar.AsNeeded }

        delegate: ChatDelegate {
            width: ListView.view.width
            selected: key === pane.currentChatId
            onActivated: pane.chatActivated(key)
        }
    }

    Text {
        anchors.centerIn: list
        width: list.width - 48
        visible: list.count === 0 && pane.emptyText.length > 0
        text: pane.emptyText
        color: Theme.secondary
        horizontalAlignment: Text.AlignHCenter
        wrapMode: Text.Wrap
        font.pixelSize: Theme.fontBody
    }

    Rectangle {
        anchors { right: parent.right; top: parent.top; bottom: parent.bottom }
        width: 1
        color: Theme.divider
    }
}
