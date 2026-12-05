# Qt Bridges for Rust: best practices for signaal

Research date: 05/12/2026. Read: `~/code/qtbridge-rust` at `b6c0d91` (25/11/2026), crate
version **0.4.1** (CHANGELOG, 29/10/2026). Also read: the Qt blog posts on the public beta, 0.3, and the
Technology Preview (27/10/2026), plus the Qt video tutorial by Matthias Rauter
(`research/video/qt-bridges-video-transcript.txt`, 02/11/2026).
Labels: **[read]** = stated in code, docs or a post. **[inferred]** = my conclusion; verify it before relying on it.

## 0. Status, in one paragraph

- 0.4.1 is a Technology Preview. The Qt blog says it is "ready for prototypes and evaluation projects" and that "APIs... can still change". Qt plans to leave preview in Q1 2027 "with a few more features". No 1.0 feature list is published. **[read]**
- Releases break the API: 0.2 replaced the macros, 0.3 changed the type library, and 0.4 removed `QmlMethodInvoker`. Budget one migration per release. **[read: CHANGELOG.md]**
- It "is not a full binding of Qt API". Networking, file I/O and crypto stay in Rust crates. **[read: TP blog]**

## 1. Toolchain and build setup

- Qt **6.10 or newer**, found through `qmake` on `PATH`. The workspace enables `qt-version` feature `qt_version_at_least_6_10`. **[read: README.md, Cargo.toml]**
- Rust stable **1.88 or newer**, edition 2024, and a C++17 toolchain, because it builds on `cxx`. **[read: Cargo.toml]**
- Platforms: Linux x86_64, Windows x64 (MSVC), macOS arm64 marked "experimental". No Linux arm64 and no macOS x86_64. **[read: README.md]**
- Linux packages include **private** headers: `qt6-base-private-dev` plus `qt6-declarative-private-dev` (Debian/Ubuntu), or `qt6-qtbase-private-devel` (Fedora). Arch's `qt6-base`/`qt6-declarative` already ship them. **[read: README; Arch: inferred]**
- A Qt in a custom location also needs `LD_LIBRARY_PATH` (Linux) or `DYLD_FRAMEWORK_PATH` (macOS). **[read: README]**
- Dependencies: `cxx-qt` / `cxx-qt-lib` 0.10 underneath. Since 0.3, compile times "increased substantially"; Qt plans to reduce them. **[read: Cargo.toml, 0.3 blog]**
- If an upgrade fails with linker errors, delete `Cargo.lock` and `target/`. **[read: 0.3 blog]**
- Editor: VS Code with rust-analyzer and the Qt "Qt QML" extension (from the Qt Group), so both languages get highlighting and errors. **[read: video]** QML tooling does not yet know the types generated in Rust; this is on the roadmap. **[read: README "Future plans"]**
- Pin the exact version: `qtbridge = { version = "=0.4.1", features = ["serde_json"] }`. The README's `"*"` is fine for demos, not for apps. **[inferred]**
- Features: `linkme` registers every `#[qobject]` type automatically; `serde_json` lets `serde_json::Value` cross to QML as JSON. Both are off by default. **[read: README]**

## 2. Project layout for signaal

- Workspace with a hard boundary **[inferred]**:
  - `crates/core`: presage, tokio, SQLCipher, the domain model. **No qtbridge dependency.** Tested with plain `cargo test`.
  - `crates/ui-bridge`: the only crate that depends on qtbridge. Holds the `#[qobject]` types, the list models, and the code that turns core events into model updates.
  - `app/` (binary): `main.rs` plus `qml/`.
- This keeps a later switch to CXX-Qt (or a qtbridge API break) confined to one crate. It matches the TL;DR of `rust-qt-signal-stack.md`. **[inferred]**
- The QML module name is the **Cargo package name** (`import signaal`). Rename the package and every import breaks. **[read: lib.rs docs, video]**
- Ship QML as Qt resources, the way `apps/color_palette/src/main.rs` does **[read]**:
  - `include_bytes_qml!("qml", "qt/qml")` embeds a directory recursively (since 0.3).
  - `.add_import_path("qrc:/qt/qml")` then `.load_qml_from_file("qrc:/qt/qml/signaal/Main.qml")`.
  - Add a `qmldir` listing the QML files (`color_palette/qmldir`, "only exists for qmake").
- During development, load from disk instead (`load_qml_from_file` with a file path) so QML edits need no recompile. **[inferred]**
- Use `QQuickStyle` Fusion: it follows dark/light mode on Windows. The examples use Fusion. **[read: video, CHANGELOG 0.3]**
- `QApp::qml_engine()` (0.4) returns the `QQmlEngine`, for translation setup. `application_name()` sets the app name. **[read: qapp.rs]**

## 3. Exposing Rust to QML

- Put `#[qobject]` on **one** `impl` block, or on a `mod` that holds the struct and its impls. Every `#[qslot]`, `#[qsignal]` and `qproperty!` must sit in that block. **[read: lib.rs]**
- Options: `Singleton`, `NoQmlElement` (not creatable from QML, no `Default` needed), `Base = QListModel | QTableModel | QParserStatus` (one per type), `ConvertToCamelCase`. **[read]**
- Names stay as written by default: `fn value_changed` → `onValue_changed` in QML. Use `ConvertToCamelCase` or `qml_name = "valueChanged"` on each item, and pick one convention for the whole app. **[read]**
- `#[qslot]`: takes `&self` or `&mut self` and has a body. Prefer `&self` for reads. **[read]**
- `#[qsignal]`: takes `&mut self` and has **no body**. The macro writes it. So **only `&mut self` code can emit**. **[read, video]**
- `qproperty!("name", Member = f, Notify = sig)`, or with `Read = get` / `Write = set`. Use `Constant` when nothing changes it, and `Default` for the QML default (child) property. **[read]**
- Qt emits the notify signal automatically only when **QML** writes a member property. When Rust changes the value, call the signal yourself. Forgetting this is the most common "UI doesn't update" bug. **[read: lib.rs]**
- A setter should do nothing if the value is unchanged (`apps/color_palette/src/paginated_source.rs::set_page`). This avoids binding loops. **[read]**
- Use **singletons** for app-wide services: `AccountManager`, `Settings`, `Notifications`. Use **instantiable elements** for per-view objects. To hand QML one Rust-built object, use `QApp::set_initial_object(name, Rc<RefCell<T>>)`. **[read: qapp.rs]**
- `QParserStatus::component_complete` runs after QML has set all properties. Wire up dependencies there, as `rest_service.rs` injects its `Service` into child objects. **[read]**
- Types that can cross the boundary **[read: qmetatype_compatible.rs, qvariant_convert.rs]**:
  - `bool`, all fixed-width integers (`usize`/`isize` map to 64-bit), `f32`, `f64`, `String`, and `Vec` of each of these.
  - `Rc<RefCell<T: #[qobject]>>` and `Vec<Rc<RefCell<T>>>`, the latter as a `QQmlListProperty`.
  - `serde_json::Value`, with the feature enabled.
  - **Not supported**: `Option`, `Result`, enums, plain structs, `QUrl`, `QDateTime`, `QColor`, `QImage`. Send timestamps as `i64` ms, URLs as `String`, and small records as `serde_json::Value` or a `#[qobject]`.
- Calling a QML function from Rust was removed in 0.4. **Rust → QML goes through signals only.** **[read: CHANGELOG 0.4]**

## 4. List models (chat list, message timeline)

- Use `#[qobject(Base = QListModel)]` and implement `QListModel`: `type Item: QModelItem + Default + Clone`, `len()`, `get(i) -> Option<&Item>`. Add `*_unnotified` methods for each mutation you need. **[read: qlist_model/proxy_rust.rs]**
- Mutate only through `QListModelBase`: `push`, `insert`, `set`, `remove`, `pop`, `reset`. These emit `beginInsertRows`/`dataChanged`/... for you. Never call `*_unnotified` yourself. **[read]**
- The default `insert_unnotified`, `remove_unnotified` and `reset_unnotified` **panic**. Implement every one that QML or your code can reach. **[read]**
- `#[derive(QModelItem)]` turns each field into a role. QML delegates read them with `required property string body`. The trait has slots `T0..T14`, so the limit is **15 roles per item**. **[read: qmodelitem.rs; limit inferred from the code]**
- Missing compared with a C++ `QAbstractListModel` **[read: trait list; consequences inferred]**:
  - **No range insert.** `insert` is one row per call, which means one signal pair per row. Loading 50 older messages means 50 inserts or one `reset` (a reset loses the scroll position).
  - **No `canFetchMore`/`fetchMore`.** Page history yourself: a QML `ListView.onAtYBeginningChanged` calls a slot that loads the next page.
  - **No `moveRows`** in the public trait, although the proxy has `base_begin_move_rows`. Moving a chat to the top of the list is `remove` plus `insert`.
  - `get` returns a reference, so **every row lives in memory**. `data()` converts the role on every call.
- What this means for signaal **[inferred]**:
  - Keep a **window** of rows (for example 200–500 messages) in the model and the full history in SQLCipher. Shift the window as the user scrolls.
  - Keep items small: ids, text, a timestamp, an attachment *path*. No blobs.
  - Model the timeline newest-first and use `ListView { verticalLayoutDirection: ListView.BottomToTop }`. Then new messages go in with `insert(0, ..)` and older pages go in with `push`, which is cheap.
  - Set `reuseItems: true` and keep delegates light. This is standard Qt Quick advice.
  - Use one chat-list model per account, or one merged model with an `account` role.
- `QTableModel` exists for `TableView`, which signaal probably won't need. Avoid `Vec<serde_json::Value>` as a "model" for big lists: it is a plain property and rebuilds everything on each change (`paginated_source.rs` does this for tiny pages). **[read + inferred]**

## 5. Threading and tokio

- Every `#[qobject]` lives on the **Qt (GUI) thread**. It is held in `Rc<RefCell<T>>`, which is not `Send`. **[read]**
- Bridge from background threads with `QThreadHandle<T>` (0.4) **[read: qthreadhandle.rs]**:
  - Get it **on the Qt thread**: `let h = self.get_thread_handle();` in a slot, or with `obj.borrow().get_thread_handle()` before `run()`.
  - `h.invoke(|t| ..)` gives shared access; `h.invoke_mut(|t| ..)` gives mutable access. The closure is posted to the event loop and must be `Send + 'static`.
  - If the target has been deleted, the closure is silently dropped. Without a running app it is dropped too.
  - `QThreadHandle::default().invoke(|| ..)` has no target, can be created on any thread, and runs a closure on the Qt thread.
- The pattern from `apps/host_monitor/src/main.rs`: a slot clones its inputs, takes a handle, calls `runtime.spawn(async move { ...; handle.invoke_mut(move |b| b.update(..)) })`. The `update` method sets fields and emits. **[read]**
- Never `block_on`, sleep, open the DB, or wait on the network inside a slot, property getter or `invoke` closure. That freezes the UI. **[inferred]**
- Recommended shape for signaal **[inferred]**:
  - Create **one** tokio runtime in `main` (or in the core crate) **outside** any `#[qobject]`. The examples keep it inside the struct, which ties the runtime's life to a QML object. Keep it running for the whole app.
  - presage `Manager` futures are often `!Send`. Plan for a dedicated core thread running a `current_thread` runtime plus a `LocalSet`, with one task per account. Check this against flare-backend.
  - Commands go UI → core over a `tokio::sync::mpsc` channel (slots only `try_send`). Events go core → UI as plain-data enums, delivered by `invoke_mut` on a single `UiHub` object that updates the models.
  - Batch events: under load, collect events for about 16 ms, then send one `invoke_mut` per batch, not one per message.
- Use `Arc`/`Send` types in core and `Rc<RefCell>` in the UI crate. Don't let them mix. **[inferred]**

## 6. Ownership and borrow pitfalls

- Model: QML calls into Rust and borrows the `RefCell` for the duration of the call. `&mut self` slots and property writes borrow exclusively; reads and `&self` slots share the borrow. Re-entry through **the same object** reuses that borrow. A **fresh** borrow while another is active panics (or aborts). **[read: README, rust_object_access.rs]**
- Situations that crash **[read: tests + docs; examples inferred]**:
  - A `&self` slot does something that makes QML call a `&mut` slot on the same object. Result: `BorrowConflict`.
  - Rust holds `obj.borrow_mut()` and calls something that reaches `obj` through another path, such as a second `Rc` clone or another object's slot. Result: `BorrowMutError`.
  - `invoke_mut` is delivered while the object is mutably borrowed, for example during a nested event loop (a modal dialog `exec`). Result: **the process aborts**. **[read: qthreadhandle.rs]**
  - A panic inside a slot crosses the C++ boundary. I found no `catch_unwind`, so **expect an abort**. **[inferred]**
- Rules **[inferred]**:
  - Keep borrows short and scoped: `{ let x = rc.borrow().field.clone(); }` and then act.
  - Never hold a `borrow()`/`borrow_mut()` across a signal emit on *another* object, across a model mutation of *another* model, or across an `.await` (an await can't happen on the GUI side anyway).
  - Avoid object graphs that call back into each other. Have one `UiHub` own the models and push data down to them, never pull up.
  - Prefer `&mut self` slots when the slot emits signals. A `&self` slot cannot emit.
  - Use `try_borrow_mut()` in Rust-initiated paths and log on failure, instead of panicking.
- Lifetime: since 0.3, a registry keeps objects alive while they are in flight to QML. Once Rust drops its last `Rc`, QML takes ownership, and QML GC frees them; `qtbridge::collect_garbage()` forces this. If QML deletes the `QObject`, the Rust value lives on, but emits become no-ops until the object is exposed again. **[read: CHANGELOG 0.3, lib.rs]**
- Keep long-lived objects (models, singletons) referenced from Rust so QML GC never collects them. **[inferred]**
- Sharing `Vec<Rc<RefCell<Person>>>` with QML is "the Rust way of sharing" (video). It is fine for small trees. For big lists use `QListModel`. **[read: video; advice inferred]**

## 7. Error handling

- Slots cannot return `Result` or `Option`. Report failures **with signals**: `#[qsignal] fn error_occurred(&mut self, message: String)`, as `paginated_source.rs` does. **[read]**
- For operations, add an `i64` request id argument and emit `op_finished(id, ok, message)`. QML can then match the reply to its request. **[inferred]**
- Expose state as properties (`connectionState: String`, `syncing: bool`) rather than throwing errors at QML. **[inferred]**
- Never `unwrap()` in slots, getters, `component_complete`, or `invoke` closures. A panic there aborts the app (§6). Use `anyhow` in core and map errors to user text at the bridge. **[inferred]**
- A wrong QVariant type written to a property panics: "Failed to convert QVariant for qproperty". Type QML properties strictly. **[read: qproperty_info.rs]**

## 8. Images (no image providers)

- qtbridge has no `QQuickImageProvider` and no `QImage`/`QByteArray` type in its API. `Vec<u8>` maps to a list of numbers, not to image bytes. **[read: no matches in crates/; mapping inferred]**
- Workarounds, best first **[all inferred]**:
  1. **Decrypted cache files**: core writes thumbnails and attachments to a private cache, and the model role is a `String` path (`file:///...`). `Image { source: model.thumb; asynchronous: true; sourceSize.width: 320 }`. To limit plaintext on disk, use `$XDG_RUNTIME_DIR` (tmpfs) or an app cache with 0700 permissions and wipe it on lock. Signal Desktop also keeps attachments decrypted locally, but check its current behaviour.
  2. `data:image/png;base64,...` strings for tiny images such as avatars. Qt Quick `Image` should accept data URLs. Test it, and never use this for full-size photos.
  3. Later: a C++ image provider via CXX-Qt, once qtbridge/CXX-Qt interop lands. This is "Future plans" in the README; the TP blog says the two "can coexist". `QApp::qml_engine()` is the hook.
- Always generate thumbnails in core (the `image` crate), on worker threads. Never decode in the UI. Set `sourceSize` so QML doesn't keep full-resolution textures. **[inferred]**

## 9. Testing

- Logic: plain `cargo test` in `crates/core`, without Qt. This is the main reason for the split in §2. **[inferred]**
- Bridge objects: `#[qobject]` types are plain Rust values until first exposed. You can unit-test their methods directly, and emits without a QObject are no-ops. **[read: CHANGELOG 0.3]**
- QML + Rust: the repo uses an in-repo `quicktest` crate (QtQuickTest `TestCase`) with `harness = false` test targets. See `test/quick/tst_qlistmodel/` (Rust model + `qml/tst_qlistmodel.qml` checks that `ListView` matches the model). The crate is version 0.1.0 and only a path dependency, so it is not usable from crates.io. Copy the pattern, or vendor it. **[read; publish status inferred]**
- Run headless in CI with `QT_QPA_PLATFORM=offscreen`. **[inferred]**
- Write a "model sync" test for each `QListModel`, in the style of `tst_qlistmodel.qml`. It catches unnotified mutations. **[inferred]**

## 10. Packaging and the private-header coupling

- qtbridge compiles against Qt **private** headers: `qobject_p.h`, `qqmldata_p.h`, `qmetaobjectbuilder_p.h` (`crates/qtbridge-runtime/src/cpp/*`, `qt_build.rs` with `add_private`). Qt makes **no compatibility promise** for private APIs. A binary is tied to the Qt **minor** version it was built with, and maybe the patch version. **[read: includes; consequence inferred]**
- So: **bundle or pin Qt per platform**, and never link against a Qt that floats independently of the binary. Rebuild on every Qt update. **[inferred]**
- Flatpak: build and run on the **same** KDE runtime branch (for example 6.10 or later). The SDK should include the private headers; verify this. Rebuild when the runtime branch changes. **[inferred]**
- macOS: arm64 only, marked "experimental". Bundle with `macdeployqt -qmldir=app/qml`, sign, and notarize. **[read: platform; tools inferred]**
- Windows: MSVC x64, `windeployqt --qmldir app\qml`. The README shows `PATH` setup for `C:\Qt\6.10.1\msvc2022_64\bin`. **[read + inferred]**
- QML embedded in qrc does not need a QML directory at runtime, but the deploy tools still need `-qmldir` to find which Qt QML modules to copy. **[inferred]**
- `crates/qt-artifacts` lists minimal prebuilt Qt 6.10.0 zips for Windows, Linux and macOS. The build does not use them yet. They support "Reduce the manual steps for installing Qt" in "Future plans". **[read]**
- License: qtbridge is `LGPL-3.0-only` or commercial, and Rust links it statically. signaal will be AGPL (presage), which meets LGPL relinking terms in practice. Check with the Qt license FAQ. **[read: Cargo.toml; compliance inferred]**

## 11. Limits compared with CXX-Qt, and what's coming

- Qt Bridges, today **[read: README, CHANGELOG, code]**:
  - Qt Quick/QML only: no Widgets, no C++ classes of your own, no access to C++-only Qt modules. The README says to use CXX-Qt for those.
  - No image providers, no `QAbstractItemModel` overrides beyond `QListModel`/`QTableModel` (`QAbstractItemModel` is `doc(hidden)`), no range inserts, no fetchMore.
  - Small type set (§3). No calls into QML functions. One `impl` block per type. A single GUI thread.
  - Long compile times (0.3 blog). macOS is experimental, and the build depends on private headers.
- CXX-Qt (KDAB) offers mixed C++/Rust, a full `QAbstractListModel` with C++ overrides, any C++ type, and Widgets. It costs more boilerplate and needs C++ knowledge. **[inferred from general knowledge]**
- Planned **[read: README "Future plans"; blogs]**: streamline the API, CXX-Qt interop (since 0.3 both share `cxx-qt-lib` types), VS Code/QML language server that understands Rust types, easier Qt install, `QString` in slot signatures, lower compile times, leaving preview in Q1 2027.
- Not announced anywhere I read: image providers, range model operations, or async slots. **[read: absence]**

## 12. Learning with LLMs

- Training data barely covers qtbridge (2026, fast-changing). LLMs will hallucinate the CXX-Qt or 0.2 API (`#[qobject_impl]`, `QmlMethodInvoker`, `QVec`). **[inferred]**
- Always paste the relevant source into the prompt: `crates/qtbridge/src/lib.rs` (macro docs), `qthreadhandle.rs`, `qlist_model/proxy_rust.rs`, and one example. Run `cargo doc --features linkme,serde_json --no-deps --open` for local docs. **[read: README for cargo doc]**
- Learn QML on its own first (QML Book, Qt Academy, try.qt.io; README links). Most of signaal's UI work is plain QML. **[read]**

## Top 10 rules

1. Keep qtbridge in one crate (`ui-bridge`). Core has no Qt, and all logic is tested with `cargo test`.
2. Pin `qtbridge = "=0.4.1"` and Qt ≥ 6.10. Bundle the exact Qt you built against, because of the private headers.
3. Never block the GUI thread. All I/O runs in tokio on core threads, and results come back with `QThreadHandle::invoke_mut`.
4. Use one long-lived runtime outside every `#[qobject]`. Commands go in over channels, and events come out in batches.
5. Rust → QML only through signals and properties. Emit the notify signal whenever Rust changes a property.
6. Keep `RefCell` borrows short. Never hold one across emits, model mutations on other objects, or nested event loops.
7. No `unwrap`/panic in slots, getters or closures: a panic aborts. Report errors with signals carrying a request id.
8. Big lists use `QListModel` with a windowed `Vec` of small items, fed from SQLCipher. Implement every `*_unnotified` you call. Never put big lists in a `Vec<Value>` property.
9. Images are decrypted, pre-thumbnailed cache files exposed as `file://` paths, loaded with `asynchronous` and `sourceSize`.
10. Treat each qtbridge release as a migration. Read CHANGELOG.md, and feed the real source to the LLM, not its memory.
