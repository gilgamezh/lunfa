// QML draws, Rust thinks: everything shown here comes from `hub` (crates/lunfa-qt/src/hub.rs),
// and every button calls a hub slot that sends a core Command.
import QtQuick
import QtQuick.Controls.Fusion
import QtQuick.Layouts

ApplicationWindow {
    id: window

    required property var hub
    // Set by `lunfa --screenshot <path>`: save one frame there and quit.
    required property string screenshotPath

    width: 520
    height: 380
    visible: true
    title: "Lunfa"

    Component.onCompleted: window.hub.refresh()

    Pane {
        id: page
        anchors.fill: parent
        padding: 24

        ColumnLayout {
            anchors.fill: parent
            spacing: 12

            RowLayout {
                spacing: 12

                Label {
                    text: "Lunfa"
                    font.pixelSize: 28
                    font.bold: true
                }

                // Staging is Signal's test environment: say so loudly, so a test
                // account is never mistaken for a real one.
                Rectangle {
                    visible: window.hub.server === "staging"
                    color: "darkorange"
                    radius: 4
                    implicitWidth: stagingLabel.implicitWidth + 16
                    implicitHeight: stagingLabel.implicitHeight + 6

                    Label {
                        id: stagingLabel
                        anchors.centerIn: parent
                        text: qsTr("STAGING")
                        color: "white"
                        font.bold: true
                    }
                }
            }

            Label {
                Layout.fillWidth: true
                text: qsTr("Unofficial Signal client. Not affiliated with Signal Messenger LLC.")
                wrapMode: Text.Wrap
                opacity: 0.7
            }

            GridLayout {
                columns: 2
                columnSpacing: 16
                rowSpacing: 6

                Label { text: qsTr("Version"); opacity: 0.7 }
                Label { text: window.hub.version }

                Label { text: qsTr("Backend"); opacity: 0.7 }
                Label { text: window.hub.backend }

                Label { text: qsTr("Servers"); opacity: 0.7 }
                Label { text: window.hub.server.length > 0 ? window.hub.server : qsTr("none") }

                Label { text: qsTr("Startup"); opacity: 0.7 }
                Label { text: window.hub.startupState }

                Label { text: qsTr("Accounts"); opacity: 0.7 }
                Label { text: window.hub.accounts }

                Label { text: qsTr("Last ping"); opacity: 0.7 }
                Label { text: window.hub.lastPing }
            }

            Button {
                text: qsTr("Ping the core")
                onClicked: window.hub.ping()
            }

            Label {
                Layout.fillWidth: true
                visible: window.hub.lastError.length > 0
                text: window.hub.lastError
                color: "firebrick"
                wrapMode: Text.Wrap
            }

            Item { Layout.fillHeight: true }
        }
    }

    Timer {
        interval: 500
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
