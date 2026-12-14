// The message field. Enter sends, Shift+Enter starts a new line.
//
// `send(text)` returns whether the hub took the text; only then does the field clear.
import QtQuick
import QtQuick.Controls.Fusion

Rectangle {
    id: composer

    // function(text) -> bool, set by the parent (it calls the hub).
    property var send: function (text) { return false }

    // The text or cursor changed: the hub keeps it as the chat's draft (#41).
    signal draftEdited(string text, int cursor)

    function clear() { field.clear() }
    // Shows a chat's saved draft.
    function restore(text, cursor) {
        field.text = text
        field.cursorPosition = Math.max(0, Math.min(cursor, field.length))
    }
    function focusField() { field.forceActiveFocus() }

    function submit() {
        if (field.text.trim().length === 0)
            return
        if (composer.send(field.text))
            field.clear()
    }

    implicitHeight: Math.min(scroll.contentHeight, 140) + 20
    color: Theme.header

    Rectangle {
        anchors { left: parent.left; right: parent.right; top: parent.top }
        height: 1
        color: Theme.divider
    }

    ScrollView {
        id: scroll
        anchors {
            left: parent.left; leftMargin: 12
            right: sendButton.left; rightMargin: 8
            top: parent.top; topMargin: 10
            bottom: parent.bottom; bottomMargin: 10
        }

        TextArea {
            id: field
            placeholderText: qsTr("Message")
            placeholderTextColor: Theme.secondary
            color: Theme.text
            wrapMode: TextArea.Wrap
            textFormat: TextArea.PlainText
            font.pixelSize: Theme.fontBody + 1
            selectByMouse: true
            onTextChanged: composer.draftEdited(text, cursorPosition)
            onCursorPositionChanged: composer.draftEdited(text, cursorPosition)

            Keys.onReturnPressed: (event) => {
                if (event.modifiers & Qt.ShiftModifier) {
                    event.accepted = false
                } else {
                    composer.submit()
                    event.accepted = true
                }
            }
            Keys.onEnterPressed: (event) => {
                if (event.modifiers & Qt.ShiftModifier) {
                    event.accepted = false
                } else {
                    composer.submit()
                    event.accepted = true
                }
            }
        }
    }

    // Round send button; shows only when there is something to send.
    Rectangle {
        id: sendButton
        anchors { right: parent.right; rightMargin: 12; bottom: parent.bottom; bottomMargin: 12 }
        width: 36
        height: 36
        radius: 18
        color: Theme.accent
        opacity: field.text.trim().length > 0 ? 1 : 0
        visible: opacity > 0
        Behavior on opacity { NumberAnimation { duration: 120 } }

        // An arrow, drawn so it needs no icon font.
        Text {
            anchors.centerIn: parent
            anchors.horizontalCenterOffset: 1
            text: "➤"
            color: Theme.accentText
            font.pixelSize: 16
        }

        MouseArea {
            anchors.fill: parent
            cursorShape: Qt.PointingHandCursor
            onClicked: composer.submit()
        }
    }
}
