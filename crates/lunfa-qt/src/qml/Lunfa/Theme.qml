// Colours, sizes and type: every drawing decision the panes share lives here, so a
// second look (say an IRC-style message list) is new tokens plus its own delegate,
// not edits all over the panes.
pragma Singleton
import QtQuick

QtObject {
    id: theme

    // "light", "dark", or "" to follow the system (Main.qml sets it from
    // LUNFA_COLOR_SCHEME, for checking both looks without changing the desktop).
    property string colorScheme: ""
    readonly property bool dark: colorScheme === "dark"
        || (colorScheme !== "light" && Application.styleHints.colorScheme === Qt.ColorScheme.Dark)

    // Surfaces
    readonly property color sidebar: dark ? "#1b1e23" : "#ffffff"
    readonly property color backdrop: dark ? "#121418" : "#e9edf1"
    readonly property color header: dark ? "#1b1e23" : "#ffffff"
    readonly property color divider: dark ? "#2a2e35" : "#e1e5ea"
    readonly property color hover: dark ? "#252a31" : "#f1f3f5"
    readonly property color selected: dark ? "#2d5f91" : accent
    readonly property color field: dark ? "#23272e" : "#f1f3f5"

    // Text
    readonly property color text: dark ? "#e8eaed" : "#1b1f24"
    readonly property color secondary: dark ? "#8d96a0" : "#6b7581"
    readonly property color accentText: "#ffffff"

    // Accents and states
    readonly property color accent: dark ? "#4a9ae8" : "#2b7bd6"
    readonly property color danger: dark ? "#f2706a" : "#d23f37"
    // The error bar above the composer (ConversationPane.qml).
    readonly property color dangerSoft: dark ? "#3a2326" : "#fbe4e2"
    readonly property color badgeMuted: dark ? "#4a525c" : "#a6b0bb"
    readonly property color staging: "#d9730d"

    // Bubbles
    readonly property color bubbleTheirs: dark ? "#23272e" : "#ffffff"
    readonly property color bubbleMine: dark ? "#2a4f75" : "#d8e9fd"
    readonly property color dayPill: dark ? "#2a2e35cc" : "#c9d2dbcc"

    // Avatar colours; Rust picks an index (format.rs, TINT_COUNT = 8).
    readonly property var tints: dark
        ? ["#d26a5d", "#d39a4a", "#9b7fd6", "#4fa36b", "#4a9ae8", "#cc6b9b", "#3fa7a8", "#8a8f99"]
        : ["#e17055", "#e0a040", "#8e6fd8", "#3e9b5c", "#3d8be0", "#d35d97", "#2f9fa0", "#7c8591"]
    function tint(index) {
        return tints[Math.max(0, Math.min(tints.length - 1, index))]
    }

    // Sizes
    readonly property int listWidth: 280
    readonly property int rowHeight: 48
    readonly property int avatarSize: 32
    readonly property int headerHeight: 56
    readonly property int bubbleRadius: 8
    readonly property int bubblePadding: 7
    readonly property int bubbleMaxWidth: 560

    // Type
    readonly property int fontTitle: 14
    readonly property int fontBody: 13
    readonly property int fontSmall: 12
}
