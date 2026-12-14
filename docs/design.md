# Lunfa design

How Lunfa looks and behaves, and the rules later screens follow. Agreed with Nico on
06/12/2026. Change this file when a design decision changes.

| Light | Dark |
|---|---|
| ![Lunfa in light mode](design/demo-light.png) | ![Lunfa in dark mode](design/demo-dark.png) |

Demo data (`cargo lunfa-demo`), compact look.

## Principles

Taken from Ghostty's "fast, feature-rich, native" (ghostty.org/docs/about):

1. **Native first.** Where the OS has a convention, follow it: keyboard shortcuts,
   menus, notifications, light and dark following the system, font rendering.
2. **Platform-native controls.** Standard controls (text fields, buttons, menus, scroll
   bars, spinners, dialogs) use the platform's own Qt Quick Controls style. **Any
   non-native control needs an explicit decision**, recorded in the table at the end.
3. **Custom drawing only for the chat surfaces:** the chat list, the message bubbles,
   avatars and badges. No OS has a native version of these.
4. **Great with zero settings.** It must look right on the first start on Linux,
   macOS and Windows, in light and dark, with no configuration.
5. **Fast is visible.** No spinners where a cached answer exists, no layout jumps (an
   older page loads above without moving what you read), no animation that delays
   input.
6. **Honest UI.** Never show something that isn't true: a tick means the server said
   so, STAGING and DEMO badges always show, an error says what failed.

## One look, room for more

There is one look today: compact. Every drawing value lives in `Theme.qml`, and the
panes read only from it. Another look later (for example an IRC-style flat list) is a
second set of values plus its own message delegate, not edits across the panes.

## Tokens (`crates/lunfa-qt/src/qml/Lunfa/Theme.qml`)

### Sizes

| Token | Value | Used for |
|---|---|---|
| `listWidth` | 280 | Chat list pane |
| `rowHeight` | 48 | One chat-list row |
| `avatarSize` | 32 | Avatars in the list and header |
| `headerHeight` | 56 | Pane headers |
| `bubbleRadius` | 8 | Message bubbles |
| `bubblePadding` | 7 | Inside a bubble |
| `bubbleMaxWidth` | 560 | Widest bubble (also at most 72% of the view) |

Messages from the same sender within 5 minutes are grouped: 2 px apart instead of 6,
and the sender name shows only on the first.

### Type

| Token | Size | Used for |
|---|---|---|
| `fontTitle` | 14 | Chat names, header title |
| `fontBody` | 13 | Message text, previews |
| `fontSmall` | 12 | Times, badges, day labels, sender names (+1) |

The font family is the system's. Message text is always plain text.

### Colours

| Token | Light | Dark |
|---|---|---|
| `sidebar`, `header` | `#ffffff` | `#1b1e23` |
| `backdrop` | `#e9edf1` | `#121418` |
| `divider` | `#e1e5ea` | `#2a2e35` |
| `hover` | `#f1f3f5` | `#252a31` |
| `selected` | `accent` | `#2d5f91` |
| `text` | `#1b1f24` | `#e8eaed` |
| `secondary` | `#6b7581` | `#8d96a0` |
| `accent` | `#2b7bd6` | `#4a9ae8` |
| `danger` | `#d23f37` | `#f2706a` |
| `dangerSoft` | `#fbe4e2` | `#3a2326` |
| `bubbleTheirs` | `#ffffff` | `#23272e` |
| `bubbleMine` | `#d8e9fd` | `#2a4f75` |
| `staging` | `#d9730d` | `#d9730d` |

Avatars and sender names use one of 8 tints, picked in Rust from the chat id or the sender's name
(`format.rs`, `tint`), so a person keeps their colour everywhere.

## Components

| Component | File | Notes |
|---|---|---|
| Chat-list row | `ChatDelegate.qml` | Avatar, name, time, one-line preview, unread badge |
| Message bubble | `MessageDelegate.qml` | Day label, sender name in groups, text, time, ticks (◷ ✓ ✓✓, accent when read) |
| Composer | `Composer.qml` | Native text field; Enter sends, Shift+Enter adds a line |
| Error bar | `ConversationPane.qml` | A strip above the composer for 5 s (a click closes it). It takes layout space, so it never covers a message (#60) |
| Badges | `Badge.qml` | STAGING (orange) and DEMO (grey) always visible in the list header |
| Avatar | `Avatar.qml` | Initials on the tint; Note to Self gets a bookmark |

## Checking a change

- `LUNFA_COLOR_SCHEME=dark cargo lunfa-demo` (or `light`) forces a scheme; empty follows
  the system.
- `QT_QUICK_CONTROLS_STYLE=FluentWinUI3` (or `Material`, `Basic`) previews another
  platform's controls on Linux. The real macOS and Windows styles run in CI, which
  fails on any QML warning.
- `cargo smoke` saves screenshots in `target/screenshots/`. The demo run also sends a
  message that fails (`--demo-fail-sends`) and fails if the error covers a message.

## Non-native decisions

| Date | What | Why |
|---|---|---|
| 06/12/2026 | The chat list, bubbles, avatars and badges are drawn by Lunfa | No platform has native versions (principle 3) |
| 06/12/2026 | The palette sets the native controls' colours from `Theme.qml` | So the text field and scroll bars match the chat surfaces in light and dark. Text colours are set per colour group (10/12/2026), so disabled controls stay grey |
| 08/12/2026 | The tray icon and its unread badge are Lunfa's own SVGs (`qml/Lunfa/icons/`, drawn by `tray.rs`), with a placeholder mark | A tray icon is always the app's own; the badge counts 1 to 9, then "9+", as Signal Desktop's does |
