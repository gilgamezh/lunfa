# signaal: design spec

Version 0, 05/12/2026. Short on purpose. Background and evidence are in `research/`.

## Goal

A native Signal desktop client with Telegram Desktop's speed and feel.

- Runs as a **linked device**; the phone stays the primary.
- Linux, macOS and Windows.
- **Installs in seconds, with no compiling**: Flatpak first on Linux.
- Open source, **AGPL-3.0** (forced by libsignal, and fine by us).

## Not in v1

Calls (show "incoming call, answer on your phone" and the call log instead), stories,
payments, registering as a primary device, group admin, sticker creator.

## Principles

1. **QML draws, Rust thinks.** All UI lives in QML / Qt Quick; all logic lives in Rust.
   No Qt Widgets, and no Qt types in the core (Cristián Maureira-Fredes' advice).
2. **Local first.** Paint the chat list and the last open chat from the local database
   before the network connects. Signal servers keep no history, so the database is the
   source of truth.
3. **Never block, never hang.** Disk, crypto, image decoding and network run off the UI
   thread. Every wait has a timeout and a visible state.
4. **Keyboard first.** Everything reachable without the mouse.
5. **Secure by default.** Acknowledge a message to the server only after it is saved.
   Encrypted database. Never fall back to a plaintext key without asking.
6. **Keep up with Signal.** Signal's server changes break third-party clients several
   times a year. Pinned dependencies, a daily canary build, same-day fixes on every OS.

## Architecture

```
crates/signaal-core   Rust only, no Qt: Signal backend, app database, keyring, startup
crates/signaal-cli    headless client on the core: link, send, receive, --diagnose
crates/signaal-qt     the only crate that knows the Qt binding: a few facade objects and models
qml/                  the UI; talks only to the facades
```

- **Core API:** a `Command` enum goes in, an `Event` enum comes out, and read queries
  return plain structs. The core runs on its own tokio runtime.
- **Signal backend:** presage (built on libsignal-service-rs and libsignal), behind a
  `Backend` trait so it can be replaced.
- **One object per id.** The core keeps a single store keyed by id; the UI holds ids,
  never pointers. Changes are flags collected per object and flushed to the UI once per
  frame, where they become model role updates (Telegram Desktop's `Data::Changes` idea).
- **Facades in `signaal-qt`:** `App` (startup state, errors), `ChatList`, `Timeline`
  (one per open chat), `Composer`, `Media` (image provider) and `Settings`.
- **The message list** is a QML `ListView` over a sliding window of message ids around
  the visible message, loading more near either edge. Delegates are light and reused.
  Each message's height is cached per width.
- **Images:** blurhash placeholder, then cached thumbnail, then the full image. They are
  decrypted and decoded in memory by an async image provider and freed once off screen.

## Storage and secrets

- **Two encrypted SQLite databases (SQLCipher):**
  - presage's protocol store, used as presage ships it.
  - signaal's own app store: chats, messages with real columns, reactions, attachments,
    unread counters, and full-text search (FTS5) with no hit cap.
- **The key** is a random 256-bit value, kept in the OS keyring: Secret Service or the
  Secret portal on Linux, Keychain on macOS, Credential Manager on Windows.
- **No keyring?** Ask for a passphrase. Argon2id turns it into a key that wraps the
  database key, and the same passphrase doubles as Telegram-style app lock.
- **Attachments** are encrypted on disk and never written out as plaintext temp files.
- **Receiving:** save the decrypted message and the new encryption state in one
  transaction, then acknowledge the message to the server. Reactions, edits and deletes
  that arrive before their message wait until it shows up.

## Startup

A visible state machine:

```
keyring → open database → show UI from the database → connect → drain queue → ready
```

- Each step shows its elapsed time and offers Retry, Use passphrase and Show log.
- Keyring calls time out after 5 s (60 s when an unlock prompt is expected).
- **Linux pre-flight:** check whether anything provides `org.freedesktop.secrets`, and
  whether it exposes a default collection. KeePassXC with no exposed group is the case
  that made Flare hang; say so in plain words.
- Notifications wait until the queue is drained, because the phone may already have
  read those messages.
- `signaal-cli --diagnose` runs the same checks without a UI.

## The Telegram feel (must-haves)

- One shortcut registry with user overrides and a `?` cheat sheet.
- Ctrl+Tab recent-chat switcher, Alt+↑/↓ previous/next chat, type-to-search.
- ↑ in an empty field edits your last message; Ctrl+↑/↓ picks a message to reply to.
- Esc closes one layer at a time.
- Per chat, remember the scroll position and the draft (with cursor and reply).
- Optimistic send: the message appears at once.
- A calm UI:
  - "Connecting…" shows only after a delay.
  - The chat list doesn't reorder under the mouse.
  - Notifications are grouped per chat.
- Native tray icon with an unread count, native notifications with privacy levels, and
  Wayland first.

## Milestones

- **M0, spike.**
  - `signaal-cli` links by QR code, receives and sends text.
  - A hello-world QML app with the chosen binding builds in CI as a Flatpak, a macOS
    app and a Windows app.
- **M1, read.**
  - Chat list and timeline from the database.
  - Receive every message type, show attachments, send notifications.
- **M2, write.**
  - Send text and attachments, replies, reactions, edits and deletes.
  - Read receipts, typing indicators, disappearing messages and view-once.
- **M3, Telegram feel.**
  - The must-haves above, plus search with filters, local folders and app lock.
- **M4, ship.**
  - Flathub, a notarised macOS DMG, an MSIX in the Microsoft Store.
  - A relink flow, a build-expiry check, and the daily canary.
- **Later.**
  - History import when linking: no Rust stack can do this yet; contribute it to presage, issue #396.
  - Pins, archive and mute that reach the phone: needs writes to Signal's storage service.
  - Group admin, calls (RingRTC), multiple accounts, pop-out chat windows.

## Targets to measure

Set real numbers after M0, measured on the same machine against Signal Desktop and
Telegram Desktop:

- Time from a cold start to a usable chat list.
- Time to open a chat with 10k messages.
- Memory use with 500 chats.

The aim is to beat Signal Desktop on all three.

## Rules toward Signal

- Send our own user agent, `signaal/<version>`, and never pretend to be Signal Desktop.
- Declare only the capabilities we really implement.
- Pick a distinct public name before release: "signaal" is only a code name.
- No Signal logo, and a clear "unofficial, not affiliated with Signal" note.

## Open decisions

- **D1, Qt binding.**
  - **CXX-Qt:** recommended by the research. Mature, MIT/Apache, CI-tested on all
    three OSes, and has image providers, custom items and lazy loading.
  - **Qt Bridges:** nicer API and Cristián's project, but a 0.4 tech preview with
    "experimental" macOS support, built on Qt private headers, and no image providers
    yet. It plans to leave preview in Q1 2027.
  - Either way, only `signaal-qt` changes if we switch.
- **D2, backend layer.**
  - Use presage directly, or through Flare's new UI-independent `flare-backend`?
    flare-backend is cleaner, but has one maintainer.
  - Decide in M0.
- **D3, public name and app id.**
  - Flathub requires a reverse-DNS id for a domain we control. `gilgamezh.me` gives
    `me.gilgamezh.<App>`; `io.gilgamezh.<App>` needs gilgamezh.io; the fallback is
    `io.github.gilgamezh.<App>`.
