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
    property bool notificationsEnabled: true
    // What notifications say: "name_and_message", "name_only" or "nothing".
    property string notificationPrivacy: "name_and_message"
    property bool drawAttention: false
    property bool notificationSound: false
    // The desktop's notifications can play a sound Lunfa asks for: only then is the
    // switch offered.
    property bool soundAvailable: false
    // What the tray badge counts: "messages" or "chats".
    property string badgeCount: "messages"
    // The history import banner (HistoryBanner.qml).
    property string historyKind: ""
    property string historyText: ""
    property real historyProgress: -1
    signal historyDismissed()

    // "", "offline", "connecting" or "catching_up" (hub.rs, connection).
    property string connection: ""
    // Shown only once it has lasted a moment, so a quick connect stays calm (SPEC.md,
    // The Telegram feel).
    property string shownConnection: ""
    onConnectionChanged: {
        if (pane.connection.length === 0) {
            connectionDelay.stop()
            pane.shownConnection = ""
        } else if (pane.shownConnection.length > 0) {
            pane.shownConnection = pane.connection
        } else {
            connectionDelay.restart()
        }
    }
    Timer {
        id: connectionDelay
        interval: 1000
        onTriggered: pane.shownConnection = pane.connection
    }

    // The search text, from the hub (type-to-search, #41).
    property string filterText: ""
    signal filterEdited(string text)
    // Enter in the search field: open the first match.
    signal filterAccepted()

    // Type-to-search: focus the field and put the first key typed in it.
    function startSearch(text) {
        search.forceActiveFocus()
        if (text.length > 0) {
            search.insert(search.cursorPosition, text)
            pane.filterEdited(search.text)
        }
    }
    // Esc: clears the search if there is one. Returns whether it did.
    function clearSearch() {
        if (search.text.length === 0 && !search.activeFocus)
            return false
        search.clear()
        search.focus = false
        pane.filterEdited("")
        return true
    }

    signal chatActivated(string chatId)
    signal notificationsEnabledPicked(bool enabled)
    signal notificationPrivacyPicked(string level)
    signal drawAttentionPicked(bool enabled)
    signal notificationSoundPicked(bool enabled)
    signal badgeCountPicked(string count)

    color: Theme.sidebar

    Item {
        id: header
        anchors { left: parent.left; right: parent.right; top: parent.top }
        height: Theme.headerHeight

        Row {
            anchors { left: parent.left; leftMargin: 16; verticalCenter: parent.verticalCenter }
            spacing: 8

            BusyIndicator {
                anchors.verticalCenter: parent.verticalCenter
                visible: pane.shownConnection.length > 0
                running: visible
                width: 18; height: 18
            }

            // While connecting, the header says so instead of the app's name, as
            // Telegram Desktop does.
            Text {
                anchors.verticalCenter: parent.verticalCenter
                text: pane.shownConnection === "connecting" ? qsTr("Connecting…")
                    : pane.shownConnection === "catching_up" ? qsTr("Updating…")
                    : pane.shownConnection === "offline" ? qsTr("Waiting for network…")
                    : "Lunfa"
                color: pane.shownConnection.length > 0 ? Theme.secondary : Theme.text
                font.pixelSize: pane.shownConnection.length > 0 ? 15 : 18
                font.weight: Font.DemiBold
                Accessible.role: Accessible.StaticText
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

        // The app menu: a stock button and menu, in the platform's style (docs/design.md).
        ToolButton {
            id: menuButton
            anchors { right: parent.right; rightMargin: 8; verticalCenter: parent.verticalCenter }
            text: "⋮"
            font.pixelSize: 18
            Accessible.name: qsTr("Menu")
            ToolTip.visible: hovered
            ToolTip.delay: 600
            ToolTip.text: qsTr("Menu")
            onClicked: appMenu.open()

            Menu {
                id: appMenu
                x: menuButton.width - width
                y: menuButton.height

                // Signal Desktop's notification settings, in Telegram Desktop's words.
                // Each item shows the hub's value: a click asks the hub, which owns it.
                Menu {
                    title: qsTr("Notifications")
                    // As wide as the widest item: the style's fixed width cuts labels
                    // off with wider fonts ("Draw attention to the wind…").
                    width: {
                        let widest = 0
                        for (let i = 0; i < count; ++i) {
                            const item = itemAt(i)
                            if (item)
                                widest = Math.max(widest, item.implicitWidth)
                        }
                        return Math.max(implicitWidth, widest + leftPadding + rightPadding)
                    }

                    MenuItem {
                        text: qsTr("Desktop notifications")
                        checkable: true
                        checked: pane.notificationsEnabled
                        onTriggered: {
                            pane.notificationsEnabledPicked(checked)
                            checked = Qt.binding(() => pane.notificationsEnabled)
                        }
                    }

                    MenuSeparator {}

                    // One of three, like radio buttons. A click on the checked one would
                    // uncheck it, so every click puts the binding back: the hub's level
                    // stays checked, whatever was clicked.
                    Repeater {
                        model: [
                            { level: "name_and_message", label: qsTr("Name and message") },
                            { level: "name_only", label: qsTr("Name only") },
                            { level: "nothing", label: qsTr("No name or message") }
                        ]
                        delegate: MenuItem {
                            required property var modelData
                            text: modelData.label
                            enabled: pane.notificationsEnabled
                            checkable: true
                            checked: pane.notificationPrivacy === modelData.level
                            onTriggered: {
                                pane.notificationPrivacyPicked(modelData.level)
                                checked = Qt.binding(() => pane.notificationPrivacy === modelData.level)
                            }
                        }
                    }

                    MenuSeparator {}

                    MenuItem {
                        // Signal Desktop's "Play notification sounds": the desktop's
                        // own message sound.
                        text: qsTr("Play a sound")
                        enabled: pane.notificationsEnabled
                        visible: pane.soundAvailable
                        height: visible ? implicitHeight : 0
                        checkable: true
                        checked: pane.notificationSound
                        onTriggered: {
                            pane.notificationSoundPicked(checked)
                            checked = Qt.binding(() => pane.notificationSound)
                        }
                    }

                    MenuItem {
                        text: qsTr("Draw attention to the window")
                        // Independent of notifications: with them off, the taskbar
                        // still flashes for a new message.
                        checkable: true
                        checked: pane.drawAttention
                        onTriggered: {
                            pane.drawAttentionPicked(checked)
                            checked = Qt.binding(() => pane.drawAttention)
                        }
                    }

                    MenuSeparator {}

                    // What the tray badge counts (Signal Desktop's "Badge count").
                    MenuItem {
                        text: qsTr("Badge counts")
                        enabled: false
                    }

                    Repeater {
                        model: [
                            { count: "messages", label: qsTr("Unread messages") },
                            { count: "chats", label: qsTr("Unread chats") }
                        ]
                        delegate: MenuItem {
                            required property var modelData
                            text: modelData.label
                            checkable: true
                            checked: pane.badgeCount === modelData.count
                            onTriggered: {
                                pane.badgeCountPicked(modelData.count)
                                checked = Qt.binding(() => pane.badgeCount === modelData.count)
                            }
                        }
                    }
                }
            }
        }
    }

    // A shown chat other than `chatId`, or "" (screenshot runs use it to switch chats).
    function otherChatId(chatId) {
        for (let i = 0; i < list.count; ++i) {
            const item = list.itemAtIndex(i)
            if (item !== null && item.key !== chatId)
                return item.key
        }
        return ""
    }

    TextField {
        id: search
        anchors { left: parent.left; right: parent.right; top: header.bottom; leftMargin: 10; rightMargin: 10 }
        placeholderText: qsTr("Search")
        selectByMouse: true
        height: 32
        leftPadding: 12
        rightPadding: 12
        color: Theme.text
        font.pixelSize: Theme.fontBody
        background: Rectangle {
            radius: 16
            color: Theme.field
            border.color: search.activeFocus ? Theme.accent : "transparent"
        }
        text: pane.filterText
        onTextEdited: pane.filterEdited(text)
        onAccepted: pane.filterAccepted()
        Keys.onEscapePressed: (event) => {
            pane.clearSearch()
            event.accepted = true
        }
        Accessible.name: qsTr("Search chats")
    }

    HistoryBanner {
        id: historyBanner
        anchors { left: parent.left; right: parent.right; top: search.bottom; topMargin: historyBanner.shown ? 6 : 0; rightMargin: 1 }
        kind: pane.historyKind
        text: pane.historyText
        progress: pane.historyProgress
        onDismissed: pane.historyDismissed()
    }

    ListView {
        id: list
        anchors { left: parent.left; right: parent.right; top: historyBanner.bottom; topMargin: 6; bottom: parent.bottom }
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
        visible: list.count === 0 && (pane.emptyText.length > 0 || pane.filterText.length > 0)
        text: pane.filterText.length > 0 ? qsTr("No chat called “%1”").arg(pane.filterText) : pane.emptyText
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
