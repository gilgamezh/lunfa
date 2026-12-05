# Lunfa

A native, cross-platform Signal desktop client: Rust core, Qt 6 / QML UI, with Telegram
Desktop's speed and feel.

The name is short for *lunfardo*, the Buenos Aires slang that began as a way to talk
without being understood by outsiders. Its working code name was "signaal", Dutch for
"signal", which Signal's trademark rules wouldn't allow for a shipped app.

- `WHY.md`: how it compares with Telegram Desktop and Signal Desktop, and why it should exist.
- `SPEC.md`: the design, short on purpose.
- `AGENTS.md`: the rules for writing code here, for people and AI agents.
- `CLAUDE.md`: project context for Claude (decisions, build traps, reference checkouts).
- `docs/commands.md`: every command the core accepts (generated).
- `research/`: background reports on Telegram Desktop, Signal-Desktop and the Rust/Qt stack.

Unofficial: not affiliated with Signal Messenger LLC. Licence: AGPL-3.0-only.

## Status

A skeleton: the core's command API on a fake backend (no Signal connection yet), a
headless CLI, a small Qt window, tests and CI. Next is milestone M0 (`SPEC.md`).

## Build and run

Needs Rust (rustup; the toolchain is pinned in `rust-toolchain.toml`) and Qt 6.10+ with
Qt Quick (Arch: `qt6-base qt6-declarative`). For `make test` and `make deny`:
`cargo-nextest` and `cargo-deny`.

```sh
make build       # everything
make run         # the desktop app
make cli ARGS=info
echo '{"type":"ping","request_id":1}' | make session
make test        # all tests
make smoke       # offscreen run, screenshot in target/screenshots/
make ci          # what CI checks on Linux
```
