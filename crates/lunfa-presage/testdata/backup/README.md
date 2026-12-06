# Backup test vectors

Copied unchanged from libsignal (<https://github.com/signalapp/libsignal>), tag
v0.108.2, `rust/message-backup/tests/res/test-cases/valid-encrypted/`.
Copyright (C) Signal Messenger, LLC. Licensed AGPL-3.0-only, like Lunfa.

| File | What it is |
|---|---|
| `legacy-account.binproto.encrypted` | An encrypted backup with no header and no forward-secrecy token: the format Link & Sync uses. |
| `new-account.binproto.encrypted` | The same kind of account with the `SBACKUP\x01` header and a forward-secrecy token. |
| `*.source.jsonproto` | The frames each file holds, as libsignal's tests check them. |

They hold fake data only. libsignal's `tests/test_cases.rs` makes their keys from:

- account entropy pool: `m` repeated 64 times;
- ACI: 16 bytes of `0x11`;
- forward-secrecy token (`new-account` only): 32 bytes of `0xAB`.

`crates/lunfa-presage/src/archive.rs` decrypts and counts both.
