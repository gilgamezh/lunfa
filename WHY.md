# Why Lunfa

Telegram Desktop is the best desktop chat app. Signal is the most private messenger.
Signal's desktop app is built on Electron, is slow to start, and lacks basics Telegram has
had for years. Lunfa aims to combine Signal's security with Telegram Desktop's speed and
feel, and to add features neither of them has.

**Status: design.** Nothing is built yet; the Lunfa column is the plan in `SPEC.md`.
The name is short for *lunfardo*, the Buenos Aires slang that began as a private code.

## The apps

| | Telegram Desktop | Signal Desktop | Lunfa (planned) |
|---|---|---|---|
| Built with | C++ / Qt Widgets, native | Electron (Chromium + React), Rust libsignal inside | Rust + Qt Quick/QML, native |
| Startup | Fast: draws from cache, then fetches chats | Slow after time offline (#6604) | Chat list from the local database before connecting |
| RAM / CPU | Light | Heavy (#7706, #7983) | Light; measured against both |
| History on a new device | Everything, from the cloud | All text + 45 days of media, at link time | The same at link time, plus import from Signal's on-device backups |
| Backups | Export to HTML/JSON | Encrypted on-device backups (since 09/2026) | Scheduled encrypted backups in Signal's format |
| Works without the phone | Yes | No: a linked device | No: a linked device |
| Multiple accounts | 3 (6 with Premium) | No | Yes, all online at once |
| App lock | Passcode | No | Passphrase lock |
| Search | Global, with filters | Message text only, max 500 hits | Messages, people, files, links and voice transcripts, with filters and no cap |
| Scheduled sends | Yes, kept on the server | No (#4676) | Yes, while Lunfa is running |
| Silent sends | Yes | No | Silent where the recipient uses Lunfa (Signal's protocol has no silent flag) |
| Voice-to-text | Premium | No | Free: local Whisper, or a provider you configure |
| Translation | Premium | No | Free: local, or a provider you configure |
| Keyboard | Customisable, `?` cheat sheet, Ctrl+Tab | Fixed shortcuts, Ctrl+/ cheat sheet | Telegram's model |
| Folders | Yes | Yes | Yes, plus message tags |
| Pop-out chat windows | Yes | No | Later |
| Calls | Yes | 1:1 and group | No: "answer on your phone" |
| Read receipts for chosen people | No | No: all or nobody | Yes, for what you read in Lunfa |
| Bring your Telegram history | n/a | No | Yes, from Telegram Desktop's export, kept local |
| Bots / API | Full bot API | None | None |
| Group size / file size | 200,000 / 2 GB (4 GB Premium) | 1,000 / 100 MB | Signal's limits |
| Linux | Tarball, Flatpak, Snap | apt and AppImage (x86-64); unofficial Flatpak | Flatpak and AUR; CI builds for every OS |
| Price | Free, with a Premium subscription | Free | Free (AGPL), Premium-style features included |

## Signal's security principles that Telegram lacks

| Principle | Telegram | Signal Desktop | Lunfa |
|---|---|---|---|
| End-to-end encryption by default, everywhere | Only opt-in 1:1 Secret Chats, which Telegram Desktop doesn't have; groups never | Every chat, including groups and desktop | Same (libsignal) |
| Server keeps no message history | All cloud chats are stored on Telegram's servers | Messages live only on devices | Same |
| Sealed sender | The server sees sender, recipient and time | The server doesn't see the sender | Same |
| Private groups | The server knows every member | Membership is encrypted (zkgroup) | Same |
| Private contact discovery | Contacts are uploaded and stored | Looked up in a secure enclave and not stored | Same |
| Encrypted profiles | Name and photo visible to the server | Name and photo end-to-end encrypted | Same |
| Open, analysed protocol | Custom MTProto, criticised by cryptographers | Signal Protocol, formally analysed | Same |
| Post-quantum encryption | No | PQXDH + SPQR | Same (SPQR is required) |
| Minimal metadata | Stores contacts and IPs; since 09/2024 gives IP and phone number to authorities on valid orders | Can only produce account creation date and last connection | Same (same servers) |
| Key verification | Secret Chats only | Safety numbers, key-change alerts | Same |
| **Data at rest** | `tdata` is a known infostealer target; its key isn't wrapped unless you set a passcode | Key in the OS keystore, but plaintext on the unofficial Flatpak or when there's no keyring | **Keyring or passphrase, never plaintext without asking; app lock** |
| **Attack surface** | Native C++ | A browser engine renders messages (XSS-to-code-execution bugs in 2018) | **Native, Rust core, no web engine** |

## What Lunfa adds on top of both

- **Telegram Premium's best features, free.** Voice-to-text, translation, message tags,
  advanced folders, quick-reply templates and faster downloads.
- **AI that respects end-to-end encryption.**
  - Local by default.
  - A cloud provider only after you opt in to that provider.
  - Never for view-once or disappearing messages.
- **Backups you control,** in Signal's own format, so the official apps can restore them.
- **Multiple accounts,** all online at once.
- **Stronger protection at rest** than either app, and no browser engine in the message path.

## Where Lunfa will be behind

- **It's unofficial.** Signal doesn't vouch for third-party clients. Lunfa follows
  Signal's rules: its own name, its own user agent, full protocol support.
- **No calls, and no mobile app.** Lunfa is a desktop companion to the official phone
  app; calls stay on the phone.
- **Scheduled sends need Lunfa running.** Telegram keeps scheduled messages on its
  servers; Signal's servers can't.
- **Silent sends work only toward other Lunfa users,** because the protocol has no flag
  for them: the recipient's phone still rings.
- **No access to Signal's hosted Secure Backups.** Signal restores them only during a
  phone's first-time setup.
- **It depends on presage** keeping up with Signal's server changes.

---

Lunfa is not affiliated with Signal Messenger LLC or with Telegram. It talks to Signal's
servers using the open-source libsignal. The evidence behind these tables is in `research/`.
