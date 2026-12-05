# Telegram Desktop: why it is fast, what to copy

Research for signaal (Rust core + Qt 6/QML UI). Source: `telegramdesktop/tdesktop` at `df09f1467e99` (v7.5.1, 04.12.2026), clone in `~/code/tdesktop`.
Paths are relative to `Telegram/SourceFiles/`. `lib_*`, `Resources/`, `build/`, `cmake/` sit under `Telegram/`. `snap/`, `lib/xdg/`, `README.md`, `AGENTS.md`, `REVIEW.md` sit at the repo root.
The repo maps itself: `AGENTS.md`, `REVIEW.md` and the source atlas `Telegram/SourceFiles/AGENTS.md` (every directory, one job each). Start there to find a path.

## 0. Shape
- C++20 and Qt 6 Widgets, not QML. Its own UI kit, `lib_ui`, paints everything with QPainter on the CPU. GPU (OpenGL/RHI/Metal) only in the media viewer, picture-in-picture and calls (`media/view/`, `calls/`).
- Layers, bottom up: `lib_crl` (threads) → `lib_rpl` (reactive streams) → `lib_base` → `lib_storage` (encrypted cache) → `core/` → `main/` (`Domain` → `Account` → `Session`) → `data/` (model) → `api/` + `mtproto/` → UI kit → features.
- A message is not a widget. `HistoryItem` (model, `history/history_item.h`) gets one light `HistoryView::Element` (view) per list. One list widget paints all visible elements.
- Big files: `history/history_widget.cpp` 12k lines; `history/view/history_view_list_widget.cpp` and `history/history_inner_widget.cpp` about 7.5k each.
- License: GPLv3 + OpenSSL exception. Ideas are free; copied code brings the license with it.

## 1. Why it feels fast

### 1.1 Startup: window first, network second
- Path: `main.cpp` → `Core::Launcher` (`core/launcher.cpp`: args, data dir) → `Core::Sandbox` (`core/sandbox.cpp`: QApplication, single instance over `QLocalServer`, crash reports) → `Core::Application::run()` (`core/application.cpp`).
- `run()` in order: read app settings (`Local::start()`), fonts, scale, styles, emoji, shortcuts. Create the window controller. `startDomain()` decrypts tdata and starts every account. `startTray()`. `firstShow()` with saved geometry (`window/main_window.cpp`). Pre-create the media viewer. Offer to restore saved windows.
- Shown before any server reply: window, theme, self user (`lskSelfSerialized`), drafts with cursors, sticker sets, saved GIFs, recent hashtags, top peers, and every cached avatar and thumbnail.
- Not on disk: chats and messages. `storage/storage_account.cpp` has no key for them. The chat list fills from `messages.getDialogs`: first page 20 chats (`kDialogsFirstLoad`, `apiwrap.cpp`), then pages of 500. Opening a chat fetches 30 messages, then 50 per page (`history/history_widget.cpp`).
- The first request leaves at once. Auth keys and DC config are stored (`Storage::Account::writeMtpData`, `writeMtpConfig`), so there is no key exchange. Catch-up uses `updates.getState`/`getDifference` (`api/api_updates.cpp`).
- Signal difference: Signal servers keep no history, so signaal needs a local DB anyway. That lets it beat tdesktop: paint the chat list and the last open chat from the DB before the socket connects.

### 1.2 Local storage (tdata)
- Data dir `~/.local/share/TelegramDesktop/tdata`, or next to the binary in portable mode (`psAppDataPath`, `platform/linux/specific_linux.cpp`). A `key_*` file holds the local key; a passcode wraps it (`storage/storage_domain.cpp`). One folder per account.
- Small records: encrypted files keyed by `lsk*` ids (`storage/storage_account.cpp`): settings, drafts, stickers, self, MTProto keys. Simple flags use a generic KV (`writePref`/`readPref`).
- Media: `Storage::Cache::Database` (`lib_storage/storage/cache/`). Encrypted key-value binlog with compactor and cleaner. Defaults: 1 GB, 31 days (`storage_cache_types.h`). Each value has a tag (image, sticker, voice, round video, animation; `data/data_types.h`), so the user can clear by type. A second DB holds big files and streamed video parts.
- The DB is a `crl::object_on_queue`: every call is async on its own serial queue. The UI thread never waits on disk.

### 1.3 Message list virtualisation
- `HistoryView::ListWidget` (`history/view/history_view_list_widget.cpp`) is a viewer of an id window. It asks its delegate for `listSource(aroundPosition, before, after)` and gets a `Data::MessagesSlice` (`data/data_messages.h`: ids, nearestToAround, skippedBefore/After, fullCount).
- The window holds about 9 screens of ids (4 above, 4 below). Within 2 screens of an edge it re-centres around the visible message (`checkMoveToOtherViewer`, `kPreloadedScreensCount`, `kPreloadIfLessThanScreens`). The data layer loads the gap.
- Paint: binary search on y for the first and last visible element; only those paint (`ListWidget::paintEvent`).
- Elements are cheap. `Element` (`history/view/history_view_element.h`) is not a QWidget. Optional parts are runtime components (`RuntimeComposer`; 50 kinds on `HistoryItem`). `REVIEW.md` asks for bitfields in per-message classes: "every wasted byte is multiplied thousands of times".
- Heavy parts (decoded images, Lottie, video frames) are dropped more than 2 screens from view (`Data::Session::unloadHeavyViewParts`, `kUnloadHeavyPartsPages`). Leaving a chat unloads its views (`History::clear(ClearType::Unload)`).
- `ListWidget` has an `_inverted` mode: the same idea as QML `ListView.BottomToTop`.
- Caveat: the main chat still uses an older twin, `HistoryInner` over `History` blocks of 50 messages. The atlas says the two lists "mirror each other".

### 1.4 Text layout caching
- `Ui::Text::String` (`lib_ui/ui/text/text.h`) parses text and entities once into blocks and pre-measured words (`text_word.h`: position, width, bearing). Shaping happens once, through Pango or Qt (`text_shaper_pango.cpp`, `text_shaper_qt.cpp`).
- Line breaking at a width is a cheap greedy pass over word widths (`enumerateLines`). Natural `maxWidth()`/`minHeight()` are stored.
- Two-phase layout on every view object (`history/view/history_view_object.h`): `initDimensions()` computes the natural size once; `resizeGetHeight(width)` gives the height for a width. `Element` caches text width and height (`_textWidth`, `_textHeight`). A window resize only re-runs the cheap pass.
- Paint caches: corners, bubble patterns, quote decorations (`QuotePaintCache`), spoiler masks, and the chat background per size, rebuilt in `crl::async` once a resize settles (`ui/chat/chat_theme.cpp`).

### 1.5 Image and thumbnail pipeline
- Ladder per photo: inline → small → thumbnail → large (`data/data_photo_media.h`). The inline one is a tiny "stripped" JPEG inside the message; it is expanded and blurred locally (`Images::FromInlineBytes`, `lib_ui/ui/image/image_prepare.cpp`). A placeholder shows with zero I/O. Signal's attachment `blurHash` can play this role.
- Load order: memory → encrypted disk cache (async) → network. Decoding runs in `crl::async` (`FileLoader::decodeImageAndFinish`, `storage/file_download.cpp`); the result is posted back to the UI thread.
- Downloads run in parallel parts over up to 8 sessions per DC, re-prioritised as you scroll (`storage/download_manager_mtproto.cpp`). Video plays while it downloads (`media/streaming/`).
- Lifetime: `PhotoData` keeps a `weak_ptr<PhotoMedia>`. On-screen views hold the `shared_ptr` plus `_imageCache`, already scaled and rounded for the bubble (`history/view/media/history_view_photo.cpp`). Off screen, `unloadHeavyPart()` drops both. Bytes stay in the disk cache.
- The chat list loads avatars 3 screens ahead (`PreloadHeightsCount` in `config.h`, `Dialogs::InnerWidget::preloadRowsData`).

### 1.6 Threading (crl)
- `crl::async(fn)`: thread pool. WinAPI pool on Windows; libdispatch on macOS and on Linux when present; else TooManyCooks or Qt (`lib_crl/CMakeLists.txt`).
- `crl::on_main(guard, fn)`: run on the UI thread; skipped if `guard` (QObject or weak pointer) is dead. Every background result returns this way.
- `crl::queue` and `crl::object_on_queue<T>`: an object living on its own serial queue (the cache DB).
- MTProto runs on its own `QThread`s: main session, other sessions, a pool for file transfers (`mtproto/mtp_instance.cpp`). Only parsed results reach the UI thread.
- `REVIEW.md`: lambdas are glue; heavy work goes into named functions called inside `crl::async`.

### 1.7 How changes reach the UI (rpl + Data::Changes)
- `rpl` (`lib_rpl/rpl/`): `producer`, `event_stream`, `variable` (current value + changes), `lifetime` (owns subscriptions). Every widget is an `RpWidget` with a `lifetime()`; its subscriptions die with it.
- `Data::Session` (`data/data_session.h`) is an identity map: one `PeerData`, `History`, `HistoryItem`, `PhotoData` per id. `api/` turns server answers into model updates; widgets never parse server data.
- `Data::Changes` (`data/data_changes.h`) is a typed change bus. Each entity kind has a bit-flag enum: `PeerUpdate::Flag::Name | Photo | OnlineStatus …`, plus `HistoryUpdate`, `MessageUpdate`, `EntryUpdate`, `TopicUpdate`.
- Batching: `updated(object, flags)` ORs flags into a map. One `crl::on_main` flush per event-loop turn sends one update per object (`Changes::scheduleNotifications`). A few "realtime" flags fire at once.
- Subscribers filter by object and flag: `peerUpdates(peer, Flag::Name)`; `peerFlagsValue(...)` gives current state, then changes.
- Settings work the same: `Core::Settings` exposes `xxxValue()` producers, so every toggle applies live (`core/core_settings.h`).

### 1.8 Small tricks, big effect
- Server results wait while a UI animation runs. Every `Ui::Animations::Simple` counts as "short" (`lib_ui/ui/effects/animations.h`). While one runs, `MTP::details::pause()` holds received messages (`core/application.cpp`, `Session::tryToReceive` in `mtproto/session.cpp`). Transitions do not stutter.
- Section switches animate pixmap snapshots, not live widgets (`Ui::GrabWidget`, `window/window_slide_animation.cpp`).
- Optimistic send: a local message with a random id shows at once, then maps to the server id (`api/api_sending.cpp`, `registerMessageRandomId`).
- "Connecting…" stays hidden for 3 s after launch and 1 s after a drop; once shown it stays at least 4 s (`window/window_connecting_widget.cpp`). No flicker.
- The chat list freezes its order for 2 s while the mouse moves over it, so rows do not jump under the cursor (`kFreezeTimeout`, `dialogs/dialogs_inner_widget.cpp`).
- Read receipts: at most one request per chat every 3 s (`data/data_histories.cpp`). Drafts: saved locally 1 s after typing stops (at most 5 s), to the cloud after 14 s idle (`history/view/controls/history_view_compose_controls.cpp`).
- Battery saver turns animations off (`PowerSaving::SetForceAll` in `Application::run`). The MIME database is warmed at startup so it never stalls later.

## 2. UX worth copying (behaviour, then where)

Keyboard
- One command registry: names, default keys, user overrides in `tdata/shortcuts-custom.json` (`core/shortcuts.cpp`, `settings/sections/settings_shortcuts.cpp`). `?` outside a text field opens a shortcut cheat sheet (`boxes/keys_legend.cpp`).
- Defaults: Ctrl+F search. Alt+↑/↓ and Ctrl+PgUp/PgDn previous/next chat. Ctrl+Alt+Home/End first/last chat. Ctrl+1…8 pinned chats or folders. Ctrl+Shift+↑/↓ previous/next folder. Ctrl+0 Saved Messages. Ctrl+9 archive. Ctrl+J contacts. Ctrl+R mark read. Ctrl+\ chat menu. Ctrl+] chat preview. Ctrl+S stash draft. Ctrl+L lock. Ctrl+Shift+T reopen closed window.
- Ctrl+Tab: a most-recent-chats switcher, like Alt+Tab; release Ctrl to open (`window/window_chat_switch_process.cpp`).
- In a chat (`HistoryWidget::keyPressEvent`): ↑ in an empty field edits your last message. Ctrl+↑/↓ moves the reply target. Ctrl+O attaches. Enter or Ctrl+Enter sends (setting `sendSubmitWay`).
- Esc peels one layer at a time: search → selection → edit (asks if changed) → forward → autocomplete → reply → voice draft → close chat (`HistoryWidget::escape`).
- Typing in the chat list goes straight into search; arrows move, Enter opens (`Dialogs::Widget::keyPressEvent`).
- Field formatting (`lib_ui/ui/widgets/fields/input_field.h`): Ctrl+B/I/U, Ctrl+Shift+X strike, Ctrl+Shift+M mono, Ctrl+Shift+P spoiler, Ctrl+Shift+. quote, Ctrl+K link, Ctrl+Shift+N clear.
- Media viewer: ←/→, Esc, Space/K play, J/L seek, `,`/`.` frame step, 0–9 jump, +/−/Ctrl+0 zoom, Ctrl+C copy, Ctrl+F fullscreen (`media/view/media_view_overlay_widget.cpp`).

Navigation and layout
- One, two or three columns (chats / chat / info) by window width (`window/window_adaptive.h`). Draggable splitter; the chat list shrinks to an avatar-only strip (`dialogs/dialogs_widget.cpp`). Optional "wide" chat layout (`adaptiveForWide`).
- Back stack of section mementos: plain state objects, not live widgets (`window/section_memento.h`, `_stack` in `mainwidget.cpp`). Plus a chat visit history for mouse back/forward (`_chatEntryHistory`).
- Scroll memory per chat: anchor message + pixel offset (`History::scrollTopItem`/`scrollTopOffset`, `ListMemento::ScrollTopState`).
- Jumping to a quoted message pushes a "reply return"; the ↓ corner button walks back. Corner buttons also jump to the next mention, reaction or poll vote (`history/view/history_view_corner_buttons.cpp`).
- Chat preview: peek at a chat without marking it read (Alt+click or Ctrl+], `window/window_chat_preview.cpp`).
- Dialogs and toasts are layers inside the window, not OS dialogs (`lib_ui/ui/layers/`, `lib_ui/ui/toast/`). Fast and themed.

Chats list, folders, search, drafts
- Folders as top tabs or a vertical sidebar with unread badges (`ui/widgets/chat_filters_tabs_strip.cpp`, `window/window_filters_menu.cpp`). Editor with included/excluded chats and type rules (`boxes/filters/edit_filter_box.cpp`). Drag a chat onto a folder. Drag pinned chats to reorder.
- Archive is a collapsible row. Swipe actions on touchpads (`dialogs/dialogs_quick_action.cpp`).
- Search: local results are instant via a first-letter index of chat names (`dialogs/dialogs_indexed_list.h`); server results follow after 900 ms (`kSearchRequestDelay`). In-chat search with a "from" filter and a calendar jump (`history/view/controls/history_view_compose_search.cpp`, `data/data_search_calendar.cpp`). Settings are searchable too (`settings/`).
- Drafts per chat with cursor and reply state, shown as "Draft:" in the list, cloud-synced (`data/data_drafts.h`). Stash parks the draft and its files for later (`data/data_compose_stash.h`).
- Copy puts plain text, HTML and a private tags MIME on the clipboard, so paste keeps formatting (`MimeDataFromText`, `lib_ui/ui/text/text_entity.cpp`).

Windows, accounts, tray, notifications
- Any chat, archive or shared-media view opens in its own window (`window/window_separate_id.h`). Next launch offers to restore them (`window/window_saved_windows.cpp`).
- Up to 3 accounts (6 with Premium), all online at once, switchable from the menu and the tray (`main/main_domain.h`, `tray_accounts_menu.cpp`).
- Tray icon shows the unread count, muted vs unmuted colour (`tray.cpp`, `platform/linux/tray_linux.cpp`). Close to tray, start minimised, autostart, mute toggle.
- Notifications: native per OS (Linux D-Bus with actions and inline reply, GNotification in Flatpak; Windows toasts; macOS), or custom popups with a reply field (`window/notifications_manager_default.cpp`). Delayed 100 ms (500 ms for forwards) and grouped per chat; albums wait 1 s. Privacy level (name, preview, nothing), corner and count, Windows quiet hours, all accounts or active only (`window/notifications_manager.cpp`, `core/core_settings.h`). Text typed in a notification reply is kept as the chat draft.
- Local passcode, auto-lock, Ctrl+L, optional system unlock (`systemUnlockEnabled`).

Look and input
- Themes: 510 named colours with fallbacks (`lib_ui/ui/colors.palette`). Day/night toggle, follow system dark mode and accent colour, `.tdesktop-theme` files, live palette editor (`window/themes/`).
- Interface scale 50–300 % (`lib_ui/ui/style/style_core_scale.h`). Every size comes from `.style` files, never hard-coded (`AGENTS.md`, "UI Styling").
- Drag and drop: drop zones "send as photo" vs "send as file" (`history/history_drag_area.cpp`); paste images; drag files out of messages (`HistoryInner::performDrag`); drop text in (`window/window_text_drop.cpp`).
- Drag across messages selects many; text selection inside one message.
- Media viewer: full-window overlay, album strip, streaming video, picture-in-picture (`media/view/`).
- Emoji, mention and command autocomplete, spellcheck (system or Hunspell), link previews (`chat_helpers/`, `lib_spellcheck`).

## 3. Architecture for a Rust core + QML UI

Copy

| tdesktop pattern (where) | signaal form |
|---|---|
| Identity map: one object per id (`data/data_session.h`) | Core `Store` keyed by id; QML and models hold ids, never pointers |
| Typed change bus, bit flags, one flush per loop turn (`data/data_changes.h`) | `bitflags!` per entity kind; core ORs into `HashMap<Id, Flags>`; one flush per frame to the Qt thread; flags map to model roles in `dataChanged` |
| Live values + scoped subscriptions (`rpl::variable`, `lifetime`) | `Q_PROPERTY` + `NOTIFY` via CXX-Qt; subscriptions end with the QObject |
| List = viewer of an id window around an anchor (`MessagesSlice`) | `QAbstractListModel` over a sliding window; core answers `slice(around, before, after)` from SQLite; grow at both ends |
| Two-phase layout cache (`history_view_object.h`) | Cache measured height per (message, width bucket) in the model |
| Scroll = anchor + offset (`ListMemento::ScrollTopState`) | Store per conversation in the core; restore across restarts |
| Section mementos + back stack (`window/section_memento.h`) | Navigation stack of plain Rust structs; QML `StackView` builds pages from them |
| Weak media + heavy-part unload (`unloadHeavyViewParts`) | Async image provider with `sourceSize`; `ListView` `reuseItems`; free decoded images off screen |
| Encrypted cache on a serial queue, tags, size and age limits (`lib_storage`) | SQLCipher for data; encrypted blob cache with limits and clear-by-type |
| Off-thread work, guarded return (`crl::async`, `crl::on_main(guard)`) | Core on its own runtime; results as messages to the Qt thread; dropped if the target is gone |
| Hold updates during animations (`MTP::details::pause`) | Use QML Animators (render thread); hold model flushes while a transition runs |
| One header, three backends: Windows, macOS, all-other (`platform/platform_*.h`) | One Rust trait per OS service (tray, notifications, badge, autostart), three modules |
| Shortcut command registry + JSON overrides (`core/shortcuts.cpp`) | `Command` enum, default keymap, user TOML/JSON, `?` legend |
| Area atlas with one job per directory (`SourceFiles/AGENTS.md`) | Enforce with crates: the UI crate cannot reach network or storage |

Do not copy
- The hand-painted QWidget kit (`lib_ui`): a decade of work. QML gives a GPU scene graph. Copy the ideas (virtual lists, caches), not the kit. Fallback if `ListView` is too heavy: one custom `QQuickItem` that paints visible messages, the tdesktop way.
- Two mirrored message lists (`HistoryInner` and `ListWidget`) and 7–12k-line files. Build one list component.
- No local message store: fine for a cloud chat, wrong for Signal. The local DB is the source of truth.
- Raw pointers with manual lifetime guards. `AGENTS.md` calls API callbacks that capture widgets "one of the easiest use-after-frees to write here". Use Rust ownership and ids.
- Settings as one append-only `QDataStream` blob (`AGENTS.md`, "Local Storage Serialization"): a field in the wrong place breaks old data. Use SQLite tables or serde with defaults and migrations.
- Global singletons (`Core::App()`, `cWorkingDir()`, `cScale()`). Pass a context; it keeps tests possible.
- Own codegen for styles and strings (`codegen/`, `.style`, `Resources/langs/lang.strings`). Use a QML theme singleton and Qt or Fluent i18n. Keep the rule: no hard-coded sizes.
- A patched Qt ("Qt 6 slightly patched", `README.md`; the Dockerfile applies `patches/qtbase_$QT`). Stay on stock Qt.
- Update discovery through the chat network (`MtpChecker`, channel `tdhbcfeed`). Not possible on Signal. Keep the signing design (§4).
- Feature sprawl: Stars, gifts, TON wallet, stories, mini apps, AI compose. Most of the atlas.
- Layer leaks: the atlas lists many "Today it also … belongs in X" cases. Rules in docs drift; crate boundaries do not.

## 4. Packaging and updates

Linux
- Official tarball `td-setup-linux-x64-<ver>.tar.xz`: `Telegram`, `Updater`, `TelegramWidgetHelper` (`build/build.sh`). x86-64 only. `README.md` calls it the "Linux static build".
- Built in Docker on Rocky Linux 8, so glibc 2.28 is the floor (`build/docker/centos_env/Dockerfile`). Qt 6.12 built static (`-DBUILD_SHARED_LIBS=OFF`, xcb and Wayland, D-Bus loaded at runtime). Static libstdc++ and libgcc; deps linked static via `pkg-config --static`. GL, EGL, Wayland, X11, VA and udev go through Implib.so stubs that load the system library on first use. One binary runs on most distros.
- First run installs a `.desktop` file and icons into `~/.local/share` (`InstallLauncher`, `platform/linux/specific_linux.cpp`). Desktop entry: `DBusActivatable=true`, `tg://` handler, Quit action (`lib/xdg/`). AppStream release notes come from `changelog.txt` (`build/changelog2appstream.py`).
- Snap: `snap/snapcraft.yaml` lives in the repo. Base core26, strict confinement, gnome extension, MPRIS slot. Publisher Telegram FZ-LLC (verified); channels stable and edge.
- Flatpak: Flathub `org.telegram.desktop`, developer Telegram FZ-LLC. The manifest lives in `github.com/flathub/org.telegram.desktop`, not in tdesktop. Built-in updater off; the app watches the Flatpak portal `UpdateMonitor` and offers a restart (`FlatpakChecker`, `core/update_checker.cpp`). Notifications switch to GNotification.
- Distros build with `DESKTOP_APP_USE_PACKAGED` and `DESKTOP_APP_DISABLE_AUTOUPDATE` (`cmake/telegram_options.cmake`).

macOS
- Notarized DMG for arm64 and x64 (or one universal), macOS 10.13+. `build.sh`: `codesign --options runtime`, `xcrun notarytool submit`, `stapler staple`. Self-updating.
- Mac App Store build (`macstore` target): sandboxed, no self-updater.

Windows
- Inno Setup installer (`build/setup.iss`) and a portable zip, for x64, x86 and ARM64. Authenticode-signed (`:sign` in `build/build.bat`). Windows 7+ (`README.md`).
- Microsoft Store AppX (`uwp*` targets, `Resources/uwp/`). The updater sends Store users to the Store.

Auto-updater (`core/update_checker.cpp`)
- Checks every 8–16 h: 8 h plus random 0–8 h (`config.h`, `Updater::start`). Canary builds check every 10–15 min. Only the first running instance updates.
- Two sources: HTTPS JSON at `https://td.telegram.org/current` (`HttpChecker`) and a Telegram channel whose posts carry the package (`MtpChecker`). If both offer a download, they alternate. Files land in `tdata/updates`.
- Format v2 (`core/update_verify.h`, `Resources/update/`): an envelope (`TDUP`) signs channel, OS, arch, version and the payload hash. A root Ed25519 key signs a key manifest with expiry and revocation. Each channel needs an AND-of-ORs set of signatures: a local Ed25519 key plus an ES256 key in Azure Key Vault (`build/sign_update.py`, `build/build.sh`).
- Verify and unpack run in `crl::async`. On restart a tiny separate `Updater` binary swaps files and relaunches (`_other/updater_linux.cpp`, `_other/updater_win.cpp`, `_other/updater_osx.m`). Root-owned installs re-verify in a root `-installupdate` step (`platform/linux/update_install_linux.cpp`).
- Off in Flatpak, Snap, store and distro builds.

## 5. Top 10 things signaal should copy
1. Paint from local state first: window, chat list and last chat from the DB before the network. tdesktop does this for settings and media; signaal can do it for messages too.
2. Identity map in the core plus a typed, flag-based change bus, flushed once per frame and mapped to model roles.
3. The message list as a viewer of a sliding id window around an anchor: preload at 2 screens, light items, drop heavy parts off screen.
4. Measure once, lay out cheaply: cache natural size and height-per-width per message; never re-parse text on resize.
5. Image ladder: blurHash → cached thumbnail → full image; decode off the UI thread; cache the scaled, rounded result per size.
6. Never block the UI thread: disk, crypto, decode and network on workers; results posted back with a guard; hold model updates during transitions.
7. Keyboard first: one command registry with the §2 defaults, user overrides, a `?` legend, type-to-search, ↑ to edit, Ctrl+↑/↓ to reply, Esc peels one layer, Ctrl+Tab switcher.
8. Remember everything: scroll anchor per chat, drafts with cursor and reply, reply-return stack, open windows, window geometry.
9. Calm UI rules: delayed "Connecting…", frozen list under the cursor, optimistic send, batched read receipts, notifications delayed and grouped.
10. Ship like them: static-ish Linux tarball built on an old glibc, plus Flatpak and Snap; notarized DMG; signed Windows installer and portable zip; a signed update manifest with key rotation, switched off in sandboxed and store builds.
