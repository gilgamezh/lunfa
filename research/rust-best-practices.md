# Rust best practices for signaal

What the Rust community treats as MUST-follow, applied to signaal: a Rust workspace
(`signaal-core` with tokio + presage + SQLCipher, `signaal-cli`, `signaal-qt` with CXX-Qt)
and a QML UI. Written for an owner new to Rust who will write much of the code with an
LLM, so each section also lists the mistakes LLM-written Rust makes most often.
Researched 05/12/2026. Format: rule. Why. Source.

## 0. What upstream does (read-only look at ~/code clones)

- **presage** (commit `529da9b`, 28/11/2026): virtual workspace, `resolver = "2"`.
  Crates mix editions: `presage` and `presage-cli` on 2021, `presage-store-sqlite` on 2024.
  No `rust-version`, no `[workspace.lints]`, no deny/audit in CI.
  CI: build + test `--all-targets --all-features`, `cargo test --doc`, `cargo fmt -- --check`,
  plain `cargo clippy` (warnings do not fail). Stable toolchain only.
- presage `[patch.crates-io]`: `libsqlite3-sys` → whisperfish/rusqlite fork (pinned rev),
  `quickcheck_async` → git rev. `[profile.dev.package.libcrux-ml-kem] opt-level = 3`
  because unoptimised ML-KEM can overflow the stack when decrypting PQXDH prekey messages.
- presage pins `libsignal-service` by git `rev`. libsignal-service pins Signal's
  `libsignal` crates by git `tag = "v0.108.2"`. Neither is on crates.io.
- presage-store-sqlite features: `bundled-sqlcipher` (default), `unbundled-sqlcipher`, `cdsi`.
- **libsignal-service-rs** (commit `bd40cb4`): single crate, edition 2021, `rust-toolchain`
  = `stable`. MSRV **1.93.1**, set by libsignal-protocol (README); CI matrix stable, beta, 1.93.1.
  Crate-level `#![deny(clippy::dbg_macro)]`; generated protobuf code gets `#![allow(clippy::all)]`.
  rustfmt: `max_width = 80`, `merge_imports`, `wrap_comments`. presage uses `reorder_imports`.
- Both have an `AGENTS.md` asking for short PR descriptions with upstream links. Follow it
  when sending patches upstream.
- **Consequences for signaal (MUST):**
  - Copy presage's `[patch.crates-io]` entries and the `libcrux-ml-kem` profile into
    signaal's **root** `Cargo.toml`. Cargo ignores `[patch]` and `[profile]` in dependencies.
    Why: without them the SQLCipher build or PQXDH decryption breaks. [Cargo: patch](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html#the-patch-section), [profiles](https://doc.rust-lang.org/cargo/reference/profiles.html#overrides)
  - Set `rust-version` to at least 1.93.1 (libsignal's MSRV). Why: lower is a lie. [Cargo: rust-version](https://doc.rust-lang.org/cargo/reference/rust-version.html)
  - Pin presage by git `rev`, not branch. Why: reproducible builds; a branch moves under you. [Cargo: git deps](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#specifying-dependencies-from-git-repositories)
  - Git dependencies mean signaal crates cannot go to crates.io. Mark them `publish = false`. [Cargo: publish](https://doc.rust-lang.org/cargo/reference/manifest.html#the-publish-field)
  - Never commit a `[patch]` to a local path (presage says so in its Cargo.toml).

## 1. Workspace and Cargo

- Use a virtual workspace with `members = ["crates/*"]` and `resolver = "3"` (edition 2024 default).
  Why: one lockfile, one target dir, MSRV-aware dependency picks. [Cargo: workspaces](https://doc.rust-lang.org/cargo/reference/workspaces.html), [resolver](https://doc.rust-lang.org/cargo/reference/resolver.html#resolver-versions)
- New crates use `edition = "2024"`. Why: current edition; mixing editions across crates is fine. [Edition Guide](https://doc.rust-lang.org/edition-guide/rust-2024/index.html)
- Put shared metadata in `[workspace.package]` and versions in `[workspace.dependencies]`;
  members use `foo.workspace = true`. Why: one place to bump tokio or presage. [Cargo: workspace.dependencies](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-dependencies-table)
- Commit `Cargo.lock`. Build CI and releases with `--locked`. Why: Cargo's guidance since 2023 is to commit it; the lockfile is the reproducible build. [Cargo FAQ](https://doc.rust-lang.org/cargo/faq.html#why-have-cargolock-in-version-control)
- Features must be additive. Never use a feature to turn something *off*. Why: Cargo unifies features across the graph. [Cargo: feature unification](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification)
- Set `default-features = false` on heavy deps and enable only what you use (tokio, reqwest). Why: smaller attack surface, faster builds. [Cargo: features](https://doc.rust-lang.org/cargo/reference/features.html#dependency-features)
- Dependency direction is one-way: `signaal-qt` → `signaal-core`, `signaal-cli` → `signaal-core`.
  Core never imports Qt (SPEC rule 1). Why: core stays testable headless. [API Guidelines: flexibility](https://rust-lang.github.io/api-guidelines/flexibility.html)
- Pin the toolchain in `rust-toolchain.toml` (channel + `components = ["rustfmt", "clippy"]`). Why: same compiler locally and in CI. [rustup: overrides](https://rust-lang.github.io/rustup/overrides.html#the-toolchain-file)
- Release profile: `lto = "thin"`, `codegen-units = 1`, `panic` left at `unwind` (CXX-Qt and tokio
  recover per task). Keep `debug = "line-tables-only"` for usable crash traces. [Cargo: profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)
- LLM traps: invents crate names or feature names (check crates.io and docs.rs); adds a dep for
  one helper function; adds `version = "*"`; edits `Cargo.lock` by hand; adds a dep in a
  member without `workspace = true`.

## 2. Formatting and lints

- `cargo fmt --all --check` must pass. Keep `rustfmt.toml` minimal and stable-only options. Why: no style debates; nightly-only options silently do nothing on stable. [rustfmt](https://rust-lang.github.io/rustfmt/)
- Declare lints once in `[workspace.lints]`; every member has `[lints] workspace = true`. Why: one policy, no `#![deny]` scattered in files. [Cargo: lints](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-lints-table)
- CI runs `cargo clippy --workspace --all-targets --all-features -- -D warnings`. Why: warnings that do not fail get ignored (see presage). [Clippy usage](https://doc.rust-lang.org/clippy/usage.html)
- Do not use `#![deny(warnings)]` in source. Why: a new compiler release breaks the build; deny in CI instead. [Rust Design Patterns: anti-pattern](https://rust-unofficial.github.io/patterns/anti_patterns/deny-warnings.html)
- Every `#[allow]` / `#[expect]` has a `reason = "..."`. Prefer `#[expect]` (warns when no longer needed). [Reference: lint reasons](https://doc.rust-lang.org/reference/attributes/diagnostics.html#lint-check-attributes)
- Generated code (protobuf, CXX-Qt bridges) gets a scoped `#[allow]`, like libsignal-service's `proto.rs`.
- Do not enable `clippy::pedantic` or `restriction` wholesale. Pick lints. Why: Clippy docs say restriction is not meant to be enabled as a group. [Clippy lint groups](https://doc.rust-lang.org/clippy/lints.html)

### Ready-to-paste root `Cargo.toml`

```toml
[workspace]
members = ["crates/*"]
resolver = "3"

[workspace.package]
edition = "2024"
rust-version = "1.93.1"          # libsignal MSRV; raise deliberately
license = "AGPL-3.0-or-later"
publish = false

[workspace.lints.rust]
unsafe_code = "deny"             # signaal-qt overrides with #[allow(unsafe_code, reason = ...)] at bridge
unsafe_op_in_unsafe_fn = "deny"
missing_debug_implementations = "warn"
unreachable_pub = "warn"
unused_must_use = "deny"
rust_2018_idioms = { level = "warn", priority = -1 }

[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
unwrap_used = "warn"             # tests may allow
expect_used = "warn"
panic = "warn"
todo = "warn"
unimplemented = "warn"
dbg_macro = "deny"
print_stdout = "warn"            # use tracing; signaal-cli allows
print_stderr = "warn"
large_futures = "warn"           # presage enables this too
await_holding_lock = "deny"
await_holding_refcell_ref = "deny"
let_underscore_future = "deny"
indexing_slicing = "warn"
as_conversions = "warn"          # use From/TryFrom
undocumented_unsafe_blocks = "deny"
mem_forget = "deny"
string_slice = "warn"
missing_errors_doc = "warn"
clone_on_ref_ptr = "warn"

[profile.dev.package.libcrux-ml-kem]
opt-level = 3                    # from presage: avoids stack overflow in PQXDH

# [patch.crates-io] — copy presage's entries verbatim, same revs.
```

Member crates: `[lints] workspace = true` and `edition.workspace = true` etc.
Allow `unwrap_used`/`expect_used` in tests via `clippy.toml`: `allow-unwrap-in-tests = true`,
`allow-expect-in-tests = true`. [Clippy config](https://doc.rust-lang.org/clippy/lint_configuration.html)

## 3. Errors and panics

- Library crates (`signaal-core`, `signaal-qt`) return typed errors built with `thiserror`. Why: callers can match on causes. [thiserror](https://docs.rs/thiserror), [API Guidelines C-GOOD-ERR](https://rust-lang.github.io/api-guidelines/interoperability.html#c-good-err)
- Binaries (`signaal-cli`, the app `main`) use `anyhow` with `.context("...")`. Why: rich reports, no ceremony. [anyhow](https://docs.rs/anyhow)
- Never expose `anyhow::Error` from core's public API. Why: callers lose the ability to react. [anyhow docs: library vs app](https://docs.rs/anyhow/latest/anyhow/#comparison-to-thiserror)
- Use `?` to propagate. No `unwrap()` / `expect()` in non-test code unless an invariant makes failure impossible; then `expect("why this cannot fail")`. [Book ch. 9](https://doc.rust-lang.org/book/ch09-03-to-panic-or-not-to-panic.html)
- Panics are bugs, not error handling. Network, disk, decrypt and parse failures are `Result`. [Book ch. 9](https://doc.rust-lang.org/book/ch09-00-error-handling.html)
- Error messages: lowercase, no trailing period, no secrets or message bodies. [API Guidelines C-GOOD-ERR](https://rust-lang.github.io/api-guidelines/interoperability.html#c-good-err)
- Keep the source chain: `#[error("...")] Db(#[from] sqlx::Error)` or `#[source]`. Do not stringify errors with `format!("{e}")`. Why: the cause gets lost.
- A panic must never cross the FFI boundary into Qt (it is UB or an abort). Catch at the bridge and turn into an error signal. [Nomicon: FFI and unwinding](https://doc.rust-lang.org/nomicon/ffi.html#ffi-and-unwinding)
- LLM traps: `.unwrap()` everywhere; `Box<dyn Error>` in library APIs; `Result<T, String>`; swallowing errors with `let _ = ...` or `.ok()`; `unwrap_or_default()` hiding a real failure.

## 4. Async and tokio

- Never block inside async code: no `std::thread::sleep`, `std::fs`, sync SQLite calls, heavy crypto loops or `block_on` in a task. Why: one blocked worker stalls every task on it. [tokio: blocking](https://docs.rs/tokio/latest/tokio/task/index.html#blocking-and-yielding)
- Use `tokio::task::spawn_blocking` for blocking or CPU-heavy work (thumbnailing, large decrypts, Argon2). [tokio: spawn_blocking](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)
- Never call `Runtime::block_on` or `Handle::block_on` from inside the runtime. It panics. Qt thread → core goes via a channel or `Handle::spawn`. [tokio: block_on](https://docs.rs/tokio/latest/tokio/runtime/struct.Runtime.html#method.block_on)
- One runtime, owned by the app, created at startup. Not one per call. Why: presage's receive stream and sends share connections. [tokio: Runtime](https://docs.rs/tokio/latest/tokio/runtime/index.html)
- Do not hold a `std::sync::Mutex` guard across `.await`. Use a scoped block, or `tokio::sync::Mutex` only when the guard must live across an await. [tokio: which Mutex](https://docs.rs/tokio/latest/tokio/sync/struct.Mutex.html#which-kind-of-mutex-should-you-use)
- Know which futures are cancellation safe before putting them in `tokio::select!`. A dropped branch loses its progress (half-read message, half-written row). [tokio: select cancellation safety](https://docs.rs/tokio/latest/tokio/macro.select.html#cancellation-safety)
- Every `spawn` has an owner: keep the `JoinHandle` or use a `JoinSet`/`TaskTracker`, and check its result. Why: a dropped handle detaches the task and hides its panic. [tokio: JoinSet](https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html), [TaskTracker](https://docs.rs/tokio-util/latest/tokio_util/task/task_tracker/struct.TaskTracker.html)
- Structured shutdown: a `CancellationToken` passed to every long task; on quit, cancel, then wait for tasks, then close the DB. Why: no lost writes, no corrupted store. [tokio: graceful shutdown](https://tokio.rs/tokio/topics/shutdown)
- Use bounded channels (`mpsc::channel(n)`) between core and UI. Why: backpressure instead of unbounded memory growth during a big sync. [tokio: channels](https://tokio.rs/tokio/tutorial/channels)
- Put timeouts on network calls (`tokio::time::timeout`). Why: a hung socket should not hang the app. [tokio: timeout](https://docs.rs/tokio/latest/tokio/time/fn.timeout.html)
- presage futures are large and often `!Send`; check whether a task needs `LocalSet`/`spawn_local`. Box large futures (`Box::pin`) when `clippy::large_futures` fires. [tokio: LocalSet](https://docs.rs/tokio/latest/tokio/task/struct.LocalSet.html)
- LLM traps: `#[tokio::main]` in a library; `block_on` inside async; `std::sync::Mutex` across `.await`; `tokio::spawn` with the handle thrown away; `select!` over `read_exact`; `Arc<Mutex<_>>` around everything instead of message passing.

## 5. API design and code style

- Follow the naming rules: `snake_case` functions, `CamelCase` types, `as_`/`to_`/`into_` conversions, no `get_` prefix on getters. [API Guidelines: naming](https://rust-lang.github.io/api-guidelines/naming.html)
- Public types derive `Debug` (redacting secrets by hand) and, where sensible, `Clone`, `PartialEq`, `Eq`. [API Guidelines C-COMMON-TRAITS](https://rust-lang.github.io/api-guidelines/interoperability.html#c-common-traits)
- Use newtypes for IDs (`AccountId`, `ThreadId`, `ServiceId` wrappers) instead of bare `String`/`Uuid`. Why: the compiler stops you mixing them up. [API Guidelines C-NEWTYPE](https://rust-lang.github.io/api-guidelines/type-safety.html#c-newtype)
- Use enums, not booleans or strings, for states (`LinkState::{Unlinked, Linking, Linked}`). [API Guidelines C-CUSTOM-TYPE](https://rust-lang.github.io/api-guidelines/type-safety.html#c-custom-type)
- Make illegal states unrepresentable; validate at construction (`TryFrom`), not at every use. [Book ch. 17/18 patterns](https://doc.rust-lang.org/book/ch18-03-oo-design-patterns.html)
- Take `&str`/`&[T]`/`impl AsRef<_>` in parameters; return owned types. Avoid `.clone()` to silence the borrow checker; restructure ownership instead. [API Guidelines C-CALLER-CONTROL](https://rust-lang.github.io/api-guidelines/flexibility.html#c-caller-control)
- Keep `pub` minimal; use `pub(crate)`. Why: a smaller surface is easier to change. [Reference: visibility](https://doc.rust-lang.org/reference/visibility-and-privacy.html)
- Document every public item; `# Errors` and `# Panics` sections where they apply. [API Guidelines C-FAILURE](https://rust-lang.github.io/api-guidelines/documentation.html#c-failure)
- Mark result-carrying types and important functions `#[must_use]`. [Reference: must_use](https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-must_use-attribute)
- Use `TryFrom`/`From` and checked arithmetic, not `as` casts, for lengths, timestamps and counts. Why: `as` silently truncates. [Reference: numeric casts](https://doc.rust-lang.org/reference/expressions/operator-expr.html#numeric-cast)
- LLM traps: `.clone()` sprinkled to fix borrow errors; `Rc<RefCell<_>>`/`Arc<Mutex<_>>` by reflex; `String` for every ID; giant `match` with `_ => {}` that swallows new variants; stale APIs from old crate versions (check docs.rs for the version in `Cargo.lock`).

## 6. unsafe and FFI (signaal-qt only)

- `unsafe_code = "deny"` workspace-wide. Only `signaal-qt` may allow it, and only in the bridge module. [Reference: unsafe](https://doc.rust-lang.org/reference/unsafety.html)
- Prefer CXX-Qt's safe generated bridge; hand-written `unsafe` should be near zero. [CXX-Qt book](https://kdab.github.io/cxx-qt/book/), [CXX safety](https://cxx.rs/)
- Every `unsafe` block gets a `// SAFETY:` comment saying which invariant holds. Enforced by `undocumented_unsafe_blocks`. [Clippy](https://rust-lang.github.io/rust-clippy/master/#undocumented_unsafe_blocks)
- Never touch Qt objects off the Qt thread. Send results back with CXX-Qt's `qt_thread().queue(...)`. Why: Qt objects are not thread-safe. [CXX-Qt: threading](https://kdab.github.io/cxx-qt/book/bridge/traits.html)
- Run Miri on any crate with real `unsafe` that Miri can execute. [Miri](https://github.com/rust-lang/miri)
- Read the Nomicon before writing `unsafe`. [Rustonomicon](https://doc.rust-lang.org/nomicon/)
- LLM traps: `unsafe { std::mem::transmute(...) }` to fix a type error; `static mut`; raw pointers to dodge lifetimes; `unsafe impl Send` without proof.

## 7. Secrets and crypto (messaging app)

- Never roll your own crypto. Use libsignal (via presage) for protocol and SQLCipher for storage. [RustCrypto README](https://github.com/RustCrypto), [Signal docs](https://signal.org/docs/)
- Wrap keys, passphrases and tokens in `secrecy::SecretBox`/`SecretString`. Why: no accidental `Debug`/`Display`/serialize. [secrecy](https://docs.rs/secrecy)
- Wipe secret buffers on drop with `zeroize` (`Zeroizing<Vec<u8>>`, `#[derive(ZeroizeOnDrop)]`). [zeroize](https://docs.rs/zeroize)
- Know the limit: moves and reallocations copy memory, so zeroize is best-effort. Avoid `String` growth and `clone()` on secrets. [zeroize docs: caveats](https://docs.rs/zeroize/latest/zeroize/#what-guarantees-does-this-crate-provide)
- The SQLCipher key comes from the OS keyring (Secret Service / Keychain / Credential Manager), never a file or env var. [keyring crate](https://docs.rs/keyring)
- Compare secrets and MACs in constant time (`subtle::ConstantTimeEq`), never `==`. [subtle](https://docs.rs/subtle)
- Randomness only from the OS CSPRNG (`rand::rngs::OsRng` / `getrandom`). Never a seeded or `thread_rng` for keys. [rand book: security](https://rust-random.github.io/book/guide-rngs.html)
- TLS via rustls with pinned Signal certificates as libsignal-service ships them. No `danger_accept_invalid_certs`, ever. [rustls](https://docs.rs/rustls)
- Treat all network input as hostile: bound sizes before allocating, use `TryFrom` on lengths, fuzz parsers you write. [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html)
- Write a threat model and a `SECURITY.md` with a private disclosure address. [GitHub: security policy](https://docs.github.com/en/code-security/getting-started/adding-a-security-policy-to-your-repository)

## 8. Logging (tracing)

- Use `tracing` in all crates; only binaries install a subscriber (`tracing-subscriber` + `EnvFilter`). Why: libraries must not decide output. [tracing](https://docs.rs/tracing), [tracing-subscriber](https://docs.rs/tracing-subscriber)
- Never log message bodies, phone numbers, contact names, keys, tokens or attachment URLs. Log IDs (hashed if needed). Why: logs leak and get pasted into bug reports.
- Use `#[instrument(skip_all, fields(...))]` and add fields deliberately. Why: plain `#[instrument]` logs every argument with `Debug`, including secrets. [tracing: instrument skip](https://docs.rs/tracing/latest/tracing/attr.instrument.html)
- Default level `info` for signaal, `warn` for dependencies. No `println!` outside `signaal-cli` output.
- LLM traps: `println!("{:?}", msg)` debugging left in; `log` and `tracing` mixed; `#[instrument]` on functions taking a key.

## 9. Testing

- Unit tests in `#[cfg(test)] mod tests` next to the code; integration tests in `tests/` against the public API. [Book ch. 11](https://doc.rust-lang.org/book/ch11-03-test-organization.html)
- Doc examples compile and run (`cargo test --doc`). [rustdoc: doctests](https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html)
- Use `proptest` for parsers, serialisation round-trips and state machines. [proptest book](https://proptest-rs.github.io/proptest/)
- Use `insta` snapshots for view-model output and CLI output; review with `cargo insta review`, never blind-accept. [insta](https://insta.rs/docs/)
- Async tests: `#[tokio::test]`; use `tokio::time::pause()` for time-based logic instead of real sleeps. [tokio: testing](https://tokio.rs/tokio/topics/testing)
- Core must be testable without Signal's servers: hide presage behind a trait and fake it in tests. Never hit production Signal in CI.
- Use `cargo nextest` in CI for speed and per-test isolation (it does not run doctests; run those separately). [nextest](https://nexte.st/)
- Test the DB migrations up from every released schema.
- LLM traps: tests that assert nothing or only `is_ok()`; tests rewritten to match buggy output; `#[ignore]` added to make CI green; snapshots accepted without reading.

## 10. Supply chain

- `cargo deny check` in CI: advisories, bans (duplicates, `openssl` if you want rustls only), licenses (AGPL-compatible allowlist), sources (crates.io + allowlisted git: signalapp/libsignal, whisperfish/*). [cargo-deny](https://embarkstudios.github.io/cargo-deny/)
- RustSec advisories via cargo-deny (or `cargo audit`), plus a scheduled daily run so new advisories fail fast. [RustSec](https://rustsec.org/), [cargo-audit](https://crates.io/crates/cargo-audit)
- Review new dependencies before adding: maintainer, downloads, `unsafe` count, recent activity. Consider `cargo vet` later. [cargo-vet](https://mozilla.github.io/cargo-vet/)
- Update deps on a schedule (Dependabot/Renovate), one PR per bump, read changelogs for presage and libsignal.
- Check MSRV in CI with the declared `rust-version` toolchain. [Cargo: rust-version](https://doc.rust-lang.org/cargo/reference/rust-version.html)
- Use `cargo machete` or `cargo udeps` occasionally to drop unused deps.

## 11. Releases and versioning

- Follow SemVer for any crate others might use; the app version follows SemVer too. [Cargo: SemVer compatibility](https://doc.rust-lang.org/cargo/reference/semver.html)
- Run `cargo semver-checks` before releasing a library crate. [cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks)
- Keep a `CHANGELOG.md` (Keep a Changelog format), tagged releases, reproducible builds from `--locked`. [Keep a Changelog](https://keepachangelog.com/)
- AGPL: every file or the crate declares `license = "AGPL-3.0-or-later"` (SPDX); ship the license and source offer; check dependency licenses with cargo-deny. [SPDX](https://spdx.org/licenses/AGPL-3.0-or-later.html), [Cargo: license](https://doc.rust-lang.org/cargo/reference/manifest.html#the-license-and-license-file-fields)
- Note: presage and libsignal-service are `AGPL-3.0-only`. Pick signaal's licence so it is compatible (`-only` or `-or-later` both combine with `-only` deps, but the combined work is effectively AGPL-3.0).
- Sign release tags and artifacts; publish checksums.

## 12. CI checklist (every PR, all required to merge)

- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`
- [ ] `cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings` (feature combos build)
- [ ] `cargo nextest run --workspace --all-features --locked` (or `cargo test`)
- [ ] `cargo test --doc --workspace --locked`
- [ ] `cargo deny check` (advisories, bans, licenses, sources)
- [ ] MSRV job: `cargo +1.93.1 check --workspace --locked`
- [ ] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`
- [ ] Build `signaal-qt` with Qt 6 on Linux (and macOS/Windows when targeted)
- [ ] Miri on crates with `unsafe` (when it can run them)
- [ ] Scheduled: daily `cargo deny check advisories`; weekly beta toolchain build
- [ ] `Swatinem/rust-cache` for speed; pin action versions by SHA
- [ ] Optional: `cargo-semver-checks` on release branches; `cargo machete` weekly

## 13. Working with an LLM on this code

- Ask for small diffs. Read every line. Run fmt, clippy and tests before accepting. Why: clippy catches most LLM idiom errors.
- Give the LLM this file and the crate versions from `Cargo.lock`. Why: models default to old APIs (tokio 0.2, thiserror 1, rand 0.8).
- Reject code that adds `unwrap`, `unsafe`, `allow(...)`, `#[ignore]`, `clone()` storms or new deps without a reason.
- Check every crate name and feature on crates.io/docs.rs. Hallucinated crates are a typosquat risk. [RustSec: typosquatting advisories](https://rustsec.org/)
- When the compiler complains, understand the error (`rustc --explain E0xxx`) before letting the LLM "fix" it. [rustc error index](https://doc.rust-lang.org/error_codes/error-index.html)
- Learn the basics first: the Book chapters 4 (ownership), 9 (errors), 10 (traits), 16 (concurrency), 17 (async). [The Book](https://doc.rust-lang.org/book/)

## Top 15 MUST rules

1. Commit `Cargo.lock`; build CI and releases with `--locked`.
2. Copy presage's `[patch.crates-io]` and `libcrux-ml-kem` profile into the root `Cargo.toml`.
3. Pin presage by git `rev`; `rust-version` ≥ 1.93.1; MSRV checked in CI.
4. One `[workspace.lints]` policy; `clippy -D warnings` and `fmt --check` gate every PR.
5. Libraries return `thiserror` enums; binaries use `anyhow` with context.
6. No `unwrap`/`expect`/`panic!` in non-test code without a written invariant.
7. Never block the tokio runtime; use `spawn_blocking` for sync or CPU work.
8. Never hold a `std::sync::Mutex` guard or `RefCell` borrow across `.await`.
9. Every spawned task has an owner, a cancellation token and an awaited shutdown.
10. Only cancellation-safe futures in `select!`; timeouts on every network call.
11. `unsafe` only in the `signaal-qt` bridge, each block with a `// SAFETY:` comment; no panic crosses FFI.
12. Qt objects are touched only on the Qt thread; core never imports Qt.
13. Secrets in `secrecy` + `zeroize`; DB key from the OS keyring; constant-time compares; OS RNG.
14. Never log message content, phone numbers, keys or tokens; `#[instrument(skip_all)]`.
15. `cargo deny check` (advisories, licences, git sources) in CI and on a daily schedule.
