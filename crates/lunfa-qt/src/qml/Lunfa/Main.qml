// QML draws, Rust thinks: everything shown here comes from `hub`, `chats` and `messages`
// (crates/lunfa-qt/src/hub.rs, models.rs), and every action calls a hub slot that sends a
// core Command. Only this file talks to the hub; the panes get plain properties.
import QtQuick
import QtQuick.Controls

ApplicationWindow {
    id: window

    required property var hub
    required property var chats
    required property var messages
    // Set by `lunfa --screenshot <path>`: save one frame there and quit.
    required property string screenshotPath
    required property int screenshotDelay
    // LUNFA_COLOR_SCHEME: "light", "dark", or "" to follow the system.
    required property string colorScheme

    width: 1040
    height: 700
    minimumWidth: 640
    minimumHeight: 420
    visible: true
    title: window.hub.server === "staging" ? "Lunfa (STAGING)" : "Lunfa"
    color: Theme.backdrop

    Binding { target: Theme; property: "colorScheme"; value: window.colorScheme }

    // The few stock controls (text field, scroll bars, spinner) take their colours from
    // the theme too, so they match in light and dark.
    palette.window: Theme.backdrop
    palette.windowText: Theme.text
    palette.base: Theme.field
    palette.text: Theme.text
    palette.button: Theme.header
    palette.buttonText: Theme.text
    palette.highlight: Theme.accent
    palette.highlightedText: Theme.accentText
    palette.placeholderText: Theme.secondary
    palette.mid: Theme.divider
    palette.dark: Theme.secondary

    // The open chat's newest messages are on screen in the active window. The hub
    // decides what to mark read from this (hub.rs, setViewing).
    readonly property bool viewingChat: window.active && conversation.atBottom
    onViewingChatChanged: window.hub.setViewing(window.viewingChat)

    Component.onCompleted: {
        window.hub.refresh()
        window.hub.setViewing(window.viewingChat)
    }

    Item {
        id: page
        anchors.fill: parent

        ChatListPane {
            id: chatList
            anchors { left: parent.left; top: parent.top; bottom: parent.bottom }
            width: Theme.listWidth
            model: window.chats
            currentChatId: window.hub.currentChatId
            server: window.hub.server
            demo: window.hub.backend.startsWith("demo")
            emptyText: window.hub.accounts === "none linked"
                ? qsTr("No Signal account is linked yet. Link one with:\nlunfa-cli link")
                : (window.hub.chatCount === 0 && window.hub.accounts !== "…" ? qsTr("No chats yet") : "")
            onChatActivated: (chatId) => window.hub.openChat(chatId)
        }

        ConversationPane {
            id: conversation
            anchors { left: chatList.right; right: parent.right; top: parent.top; bottom: parent.bottom }
            model: window.messages
            chatId: window.hub.currentChatId
            title: window.hub.currentChatTitle
            kind: window.hub.currentChatKind
            initials: window.hub.currentChatInitials
            tint: window.hub.currentChatTint
            hasOlder: window.hub.hasOlder
            loadingOlder: window.hub.loadingOlder
            atLatest: window.hub.atLatest
            haveChats: window.hub.chatCount > 0
            send: function (text) { return window.hub.sendText(text) }
            onLoadOlderRequested: window.hub.loadOlder()
            onLoadLatestRequested: window.hub.loadLatest()
        }

        // Errors show for a few seconds at the bottom, then go.
        Rectangle {
            id: toast
            property string message: ""
            anchors { horizontalCenter: conversation.horizontalCenter; bottom: parent.bottom; bottomMargin: 80 }
            width: Math.min(toastText.implicitWidth + 32, conversation.width - 48)
            height: toastText.implicitHeight + 16
            radius: 8
            color: Theme.danger
            opacity: message.length > 0 ? 0.95 : 0
            visible: opacity > 0
            Behavior on opacity { NumberAnimation { duration: 150 } }

            Text {
                id: toastText
                anchors.centerIn: parent
                width: parent.width - 32
                text: toast.message
                color: "white"
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                textFormat: Text.PlainText
                font.pixelSize: Theme.fontBody
            }

            Timer {
                id: toastTimer
                interval: 5000
                onTriggered: toast.message = ""
            }
        }
    }

    Connections {
        target: window.hub
        function onErrorOccurred(requestId, message) {
            toast.message = message
            toastTimer.restart()
        }
    }

    // "14:05" turns into "Yesterday" at midnight.
    Timer {
        interval: 60000
        repeat: true
        running: true
        onTriggered: window.hub.refreshTimes()
    }

    Timer {
        interval: window.screenshotDelay
        running: window.screenshotPath.length > 0
        onTriggered: {
            const started = page.grabToImage(function (result) {
                const saved = result.saveToFile(window.screenshotPath)
                if (!saved)
                    console.error("could not save the screenshot to " + window.screenshotPath)
                Qt.exit(saved ? 0 : 1)
            })
            if (!started) {
                console.error("could not start the screenshot")
                Qt.exit(1)
            }
        }
    }
}
