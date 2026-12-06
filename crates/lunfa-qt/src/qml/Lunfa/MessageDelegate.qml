// One message: an optional day header, then the bubble (or, in the flat design, a line).
// Reads only its roles (timeline.rs, MessageRow).
import QtQuick

Item {
    id: message

    required property string key
    required property bool mine
    required property string sender
    required property string text
    required property string time
    required property string status
    required property bool show_sender
    required property string day
    required property bool grouped
    required property int tint

    // Space left and right of the messages (ListView sets the delegate's x itself).
    property real sideMargin: 16
    readonly property real viewWidth: width - 2 * sideMargin

    readonly property real topGap: grouped ? 2 : (Theme.compact ? 6 : 8)
    readonly property real maxBubble: Math.min(Theme.bubbleMaxWidth, viewWidth * (Theme.flat ? 0.9 : 0.72))

    implicitHeight: column.implicitHeight + topGap

    Column {
        id: column
        x: message.sideMargin
        y: message.topGap
        width: message.viewWidth
        spacing: 0

        // Day header
        Item {
            width: parent.width
            height: message.day.length > 0 ? dayLabel.height + 16 : 0
            visible: message.day.length > 0

            Rectangle {
                anchors.centerIn: parent
                width: dayLabel.implicitWidth + 20
                height: dayLabel.implicitHeight + 6
                radius: height / 2
                color: Theme.dayPill

                Text {
                    id: dayLabel
                    anchors.centerIn: parent
                    text: message.day
                    color: Theme.dark ? Theme.text : "#3d4650"
                    font.pixelSize: Theme.fontSmall
                    font.weight: Font.DemiBold
                }
            }
        }

        // Bubble
        Item {
            width: parent.width
            height: bubble.height

            Rectangle {
                id: bubble

                x: Theme.flat ? 0 : (message.mine ? parent.width - width : 0)
                width: Theme.flat
                    ? parent.width
                    : Math.min(message.maxBubble, Math.max(body.implicitWidth, nameText.visible ? nameText.implicitWidth : 0, meta.implicitWidth) + 2 * Theme.bubblePadding)
                height: content.implicitHeight + 2 * (Theme.flat ? 2 : Theme.bubblePadding)
                radius: Theme.flat ? 0 : Theme.bubbleRadius
                color: Theme.flat ? "transparent" : (message.mine ? Theme.bubbleMine : Theme.bubbleTheirs)

                // Flat design: a thin bar marks our own lines.
                Rectangle {
                    visible: Theme.flat && message.mine
                    anchors { left: parent.left; top: parent.top; bottom: parent.bottom }
                    width: 3
                    radius: 1
                    color: Theme.accent
                }

                Column {
                    id: content
                    x: Theme.flat ? 12 : Theme.bubblePadding
                    y: Theme.flat ? 2 : Theme.bubblePadding
                    width: bubble.width - x - (Theme.flat ? 0 : Theme.bubblePadding)
                    spacing: 2

                    Text {
                        id: nameText
                        visible: message.show_sender || (Theme.flat && !message.grouped)
                        text: message.mine ? qsTr("You") : message.sender
                        color: message.mine ? Theme.accent : Theme.tint(message.tint)
                        font.pixelSize: Theme.fontSmall + 1
                        font.weight: Font.DemiBold
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        width: Math.min(implicitWidth, content.width)
                    }

                    // Message text is always plain text: never rich text from strangers.
                    Text {
                        id: body
                        width: content.width
                        text: message.text
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        color: Theme.text
                        font.pixelSize: Theme.fontBody
                        lineHeight: 1.1
                    }

                    // Time and ticks
                    Row {
                        id: meta
                        anchors.right: Theme.flat ? undefined : parent.right
                        spacing: 4

                        Text {
                            text: message.time
                            color: Theme.secondary
                            font.pixelSize: Theme.fontSmall - 1
                        }

                        Text {
                            visible: message.mine && message.status.length > 0
                            text: {
                                switch (message.status) {
                                case "sending": return "◷"
                                case "sent": return "✓"
                                case "delivered":
                                case "read": return "✓✓"
                                case "failed": return qsTr("! Not sent")
                                default: return ""
                                }
                            }
                            color: message.status === "read" ? Theme.accent
                                 : message.status === "failed" ? Theme.danger
                                 : Theme.secondary
                            font.pixelSize: Theme.fontSmall - 1
                            font.weight: Font.DemiBold
                        }
                    }
                }
            }
        }
    }
}
