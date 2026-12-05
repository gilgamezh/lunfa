# Third-party Signal clients (survey, 05/12/2026)

Found through the AUR RPC, GitHub search and shallow clones. Each client's backend was
read from its build files. Stars and dates are as of 05/12/2026.

## The headline

- **2026 brought a wave of new clients, most of them Rust on presage, several openly
  built with AI:** faro, siggy, vernam, petunia, piccione, sigmo, Corvus,
  signal-rune and sigwin.
- **Each pins its own presage revision:** about 9 different revisions across 6
  clients. Everyone patches the same gaps alone, which is the real waste in this
  ecosystem.
- **Two Qt clients already exist,** and four native desktop clients overlap with
  signaal.

## Desktop GUI clients

| Client | Stack | Backend | Since | ★ | Notes |
|---|---|---|---|---|---|
| [Flare](https://gitlab.com/schmiddi-on-mobile/flare) | Rust + GTK4/libadwaita | presage | 2022 | (GitLab) | The most established native client; on Flathub and AUR (`flare`, 9 votes) |
| [vernam](https://github.com/knpwrs/vernam) | Rust + GPUI | presage (vendored, patched) | 10/2026 | 3 | 337 commits; the closest to signaal's goal, but macOS only; see below |
| [petunia](https://github.com/apothecary103/petunia) | Rust + GPUI (Zed's look) | presage | 07/2026 | 2 | 132 commits; GPL-3.0; macOS build (Metal, Nix); quiet since 02/08/2026 |
| [foghorn](https://github.com/foghorn-rs/foghorn) | Rust + Iced | presage | 04/2025 | 26 | 171 commits |
| [piccione](https://github.com/calibrae/piccione) | Rust + Tauri 2 + Svelte | presage | 05/2026 | 2 | A web view, so not native |
| [Corvus](https://github.com/ada-h00k/Corvus) | **C++ + Qt** (Breeze) | its own signal-cli fork (`corvus-cli`) | 10/2026 | 5 | 543 commits; encrypted local history; Linux, Windows and macOS |
| [signal-rune](https://github.com/rampagege/signal-rune) | Rust + Rune UI | presage | 11/2026 | 2 | For the author's own use, macOS |
| [sigwin](https://github.com/yusifaliyevpro/sigwin) | WinUI 3 + Rust core | | 07/2026 | 3 | One commit: a placeholder |
| [Whisperfish](https://github.com/whisperfish/whisperfish) | Rust + Qt5/QML | libsignal-service-rs | 2016 | | Sailfish OS phones only |
| [sigmo](https://github.com/masterxq/sigmo) | Rust + **Qt 6/Kirigami** (cxx) | presage | 11/2026 | 0 | Linux phones (Plasma Mobile); "built with the help of AI; review and approval are done by a human" |

## Terminal clients

| Client | Stack | Backend | ★ | Notes |
|---|---|---|---|---|
| [gurk](https://github.com/boxdot/gurk-rs) | Rust + ratatui | presage | 1,418 | The most popular third-party client |
| [siggy](https://github.com/johnsideserf/siggy) | Rust + ratatui | signal-cli over JSON-RPC (presage too) | 198 | 654 commits since 02/2026; vim keybindings; on AUR |
| [faro](https://github.com/harababurel/faro) | Rust + ratatui | presage + a patched libsignal-service-rs | 55 | See below |
| scli, siggo | Python, Go | signal-cli | | Older, little activity |

## Libraries, daemons, bridges and tools

- **Libraries and daemons:**
  - **signal-cli** (Java, 35 AUR votes, plus a GraalVM native build): the most-used
    unofficial backend.
  - **signald**: deprecated.
  - **presage** (287 ★) and **libsignal-service-rs**.
  - **foxl-ai/signal-cli**: a Rust signal-cli on presage *with MCP support*, the only
    other Signal + MCP project found.
  - **wnoronha/signal-cli**: a Rust drop-in replacement for signal-cli.
- **Bridges:**
  - **mautrix-signal**: Matrix.
  - **purple-presage** (54 ★) and libpurple-signald: Pidgin.
  - **slidgnal**: XMPP.
- **Export and backup tools:**
  - **sigtop**: exports from Signal Desktop.
  - **signal-export**: exports to markdown.
  - **signalbackup-tools**: works with backup files.
  - **signal-message-scheduler**: a CLI that schedules messages.
- **Android forks:** Molly (hardened), Signal-FOSS.
- **Stale list:** [exquo/signal-soft](https://github.com/exquo/signal-soft), last
  updated 2021.

## faro in detail (cloned at 80662a2, 02/12/2026)

- **Code:** a Rust TUI by harababurel, AGPL-3.0, 337 commits since 09/10/2026, and
  agent-built (`AGENTS.md`, a 1,806-line `DECISIONS.md`).
- **Backend:**
  - Upstream presage behind a `Backend` trait (D5/D6) in the crate `faro-presage`.
  - Its own domain types, its own SQLite database (sqlx) beside presage's store.
  - A reducer core that never awaits.
  - presage runs in a `LocalSet` (D30/D39), the same `!Send` constraint our Rust
    report found.
- **Fork:** it patches libsignal-service-rs, and its fork is 16 commits behind
  upstream. The patch fixes a panic when another linked presage client sends a
  contact list (D159).
- **It already imports history at link time** (D164, `crates/faro-presage/src/transfer.rs`,
  2,604 lines):
  - It asks for `capabilities=backup5` when linking and long-polls
    `/v1/devices/transfer_archive`.
  - It derives the backup keys and decrypts the archive.
  - It decodes a lenient subset of `backup.proto` with prost, because libsignal's
    strict validator rejects fields added by newer phone releases.
  - No presage fork is needed: presage PR #442 exposes `ephemeral_backup_key`.
  - This is the M1 history-import work in our spec, already done and AGPL, so it can
    be reused with attribution.
- **Other ideas worth copying:**
  - An **allow-list guard** (D62) that wraps any backend and blocks sends to chats
    off the list. It's the same idea as our MCP grants, and it doubles as a safety
    net while testing with a real account.
  - At-rest encryption with a passphrase (`faro encrypt`).
  - Optional Whisper transcription, sent to a remote server only after consent.

## vernam in detail (cloned at 671cd81, 04/12/2026)

- **Who and how:** Ken Powers (knpwrs), AGPL-3.0, 337 commits since 14/10/2026,
  agent-built (`AGENTS.md`, `CLAUDE.md`). It was called "Signal GPUI", then "Ziggy".
- **Goal:** parity with Signal Desktop, following Desktop's source file by file.
- **Already done:**
  - 1:1 and group calls with screen sharing, through RingRTC.
  - Stories.
  - Link-and-sync history import.
  - Storage Service write-back.
  - Multiple accounts, each with its own backend thread and encrypted database.
  - Scheduled messages.
  - SQLCipher with full-text search.
  - Reply from a notification, lossless image optimisation, tracking removal from
    links.
- **Memory:** 121 MB, against Signal Desktop's 1,038 MB.
- **Architecture:** `app` (GPUI), `backend` (presage on its own tokio thread, commands
  and events), `store` (SQLCipher), `calls`, and a **vendored presage and
  libsignal-service-rs** carrying its own changes (stories, for example).
- **Limit:** macOS only in practice. The code has 104 `target_os = "macos"` blocks and
  no Linux or Windows code paths; it uses Keychain and Metal. GPUI itself runs on
  Linux, so a port is possible.
- **For signaal:** it's the strongest evidence that the plan is feasible, and the
  biggest overlap. What it lacks is everything signaal adds:
  - Linux and Windows.
  - Flatpak and AUR.
  - Telegram's UX.
  - MCP.
  - Local backups in Signal's format.

## What this means for signaal

1. **The niche is still open but narrowing.**
   - Nobody ships a Telegram-style Qt/QML desktop client with multiple accounts,
     scheduling and MCP.
   - vernam and petunia (GPUI) and Corvus (Qt, on signal-cli) are the nearest
     competitors to watch.
2. **The backend is the shared problem.** Six-plus clients each pin and patch presage
   alone. A shared, client-agnostic layer on presage would help everyone. Candidates:
   - flare-backend.
   - faro's `faro-presage` plus `transfer.rs`.
   - A new crate built with them.
3. **Reuse before rebuilding:** faro's history transfer and allow-list guard, and
   Flare's work. Everything is AGPL, so the code can be shared with credit.
4. **Talk to harababurel and the vernam author** before writing a backend. Both
   chose the same architecture we did.
