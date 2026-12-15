//! Lunfa's Signal backend: [`lunfa_core::Backend`] on [presage].
//!
//! This is the only crate that knows presage (`cargo xtask layers` enforces it). The
//! core drives a [`PresageBackend`] on its own thread inside a tokio `LocalSet`, because
//! presage's futures are `!Send`; faro does the same (`crates/faro-presage`, its D30/D39).
//!
//! Receiving starts by itself once an account is linked: the first time the core asks
//! for an update ([`Backend::next_update`]), a task on the core's `LocalSet` opens the
//! connection and keeps it open (`src/receive.rs`). Text messages come out as
//! [`Update::MessageAdded`] plus [`Update::ChatUpdated`]; chat ids are described in
//! `src/convert.rs`.
//!
//! M0 scope, and what is not done yet:
//! - One account per server, in the slot [`ACCOUNT_SLOT`]. Several accounts come in M1.
//! - Out: text only. In: texts with their quotes and mentions, stickers (emoji only), story
//!   replies and group changes (#32). Sending to groups, delivery receipts, reactions,
//!   edits, deletes and attachments come later.
//! - Read state: Lunfa keeps a read mark per chat in its own small file
//!   (`src/marks.rs`) until the app database lands (M1). Marking a chat read tells our
//!   other devices, and sends read receipts if the account's Signal setting allows them;
//!   our devices' read syncs move the marks too.
//! - The account store is **plain SQLite, not encrypted**: the passphrase will come from
//!   the OS keyring (M1). Until then, [`PresageBackend::link_device`] refuses production
//!   servers, so no real account's keys are written to disk unencrypted.
//! - presage sends its own user agent (`presage-rs-<version>`); Lunfa's own needs a
//!   patch (`SPEC.md`, D2).
//! - Link & Sync (`src/transfer.rs`, `src/archive.rs`): with
//!   [`PresageBackend::with_history_transfer`], linking asks the phone for message
//!   history, then downloads and decrypts the archive and imports it into the account's
//!   app database (D5).

mod archive;
mod convert;
mod history;
mod import;
mod marks;
mod mirror;
mod receive;
mod transfer;

pub use archive::{ArchiveError, ArchiveSummary};
pub use import::ImportReport;
pub use marks::MARKS_FILE;

/// Written in the account directory once presage's store has been copied into the app
/// database in full; after that, startup copies only what's new.
pub const BACKFILL_MARKER: &str = "app-db-backfilled";
pub use transfer::{HistoryReport, HistoryTransfer};

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::channel::oneshot;
use lunfa_core::db::AppDb;
use lunfa_core::{
    AccountId, AccountSummary, Backend, BackendError, CatchUp, ChatId, ChatSummary,
    ConnectionState, Message, MessageId, MessagePage, MessageStatus, Server, Update,
};
use presage::Manager;
use presage::libsignal_service::configuration::SignalServers;
use presage::libsignal_service::protocol::{Aci, ServiceId};
use presage::model::identity::OnNewIdentity;
use presage::proto::{DataMessage, ReceiptMessage, SyncMessage, receipt_message, sync_message};
use presage::store::{ContentsStore as _, StateStore};
use presage_store_sqlite::SqliteStore;
use tokio::sync::{Mutex, mpsc, watch};

use crate::convert::{Chat, Target};
use crate::marks::Marks;

/// A linked account's presage manager.
type Registered = Manager<SqliteStore, presage::manager::Registered>;

/// How many updates may wait for the core before the receive loop waits.
const UPDATE_QUEUE: usize = 1024;
/// How long a send waits for the receive loop to catch up with queued messages.
const SEND_CATCH_UP: Duration = Duration::from_secs(20);
/// At most this many messages are reported read by one `mark_read`, newest first; a
/// longer backlog is still marked read here, but older messages get no receipt.
const READ_REPORT_CAP: usize = 1000;
/// Timestamps per receipt or read sync, like Signal Desktop's batches.
const READ_BATCH: usize = 100;

// Only here for its vendored-OpenSSL feature on Windows (see Cargo.toml).
#[cfg(windows)]
use libsqlite3_sys as _;

/// The one account slot used until Lunfa supports several accounts (M1).
pub const ACCOUNT_SLOT: &str = "acc-1";
/// The account store's file inside an account directory.
pub const STORE_FILE: &str = "presage.sqlite";

/// The presage backend for one Signal server.
///
/// Must be driven inside a tokio `LocalSet` (as the core does): receiving runs as a
/// local task.
#[derive(Debug)]
pub struct PresageBackend {
    server: Server,
    server_dir: PathBuf,
    /// The linked account, once loaded; receiving runs while this is set.
    live: RefCell<Option<Live>>,
    /// The receive loop's end of the update queue (cloned into each loop).
    updates_tx: mpsc::Sender<Update>,
    /// The core's end. A tokio mutex, so [`Backend::next_update`] stays cancellation
    /// safe: dropping a waiting `recv` loses nothing.
    updates_rx: Mutex<mpsc::Receiver<Update>>,
    /// Where to report a Link & Sync transfer; `None` means linking does not ask for
    /// history.
    history: Option<std::sync::mpsc::Sender<HistoryReport>>,
    /// The running transfer, stopped if the backend goes away first.
    transfer: RefCell<Option<Transfer>>,
    /// The account's app database, once the core opens it ([`Backend::attach_app_db`]).
    /// A watch, so a transfer that started first can wait for it.
    app_db: watch::Sender<Option<AppDb>>,
    /// Keeps the app database in step ([`mirror`]) once it and the account are both
    /// open: a task that copies presage's store, then saves each update queued here.
    /// Stopped if the backend goes away first.
    mirror: RefCell<Option<(mpsc::UnboundedSender<mirror::Job>, Transfer)>>,
    /// The mirror's end of the receive loop's side queue, until the mirror starts.
    side: RefCell<Option<mpsc::Receiver<mirror::Side>>>,
}

/// A history transfer running on the core's `LocalSet`; aborted when dropped.
#[derive(Debug)]
struct Transfer(tokio::task::JoinHandle<()>);

impl Drop for Transfer {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A loaded account and its receive loop.
#[derive(Debug)]
struct Live {
    handle: Handle,
    task: tokio::task::JoinHandle<()>,
}

/// What commands need from a loaded account. Cheap to clone.
#[derive(Clone)]
struct Handle {
    manager: Registered,
    me: Aci,
    /// `true` while connected and caught up (see [`receive::run`]).
    drained: watch::Receiver<bool>,
    /// The connection state the receive loop last pushed.
    connection: watch::Receiver<ConnectionState>,
    /// What the receive loop hands the mirror beside the updates (#32).
    side: mpsc::Sender<mirror::Side>,
    marks: Marks,
    store_path: PathBuf,
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the manager: it holds the account's keys.
        f.debug_struct("Handle")
            .field("drained", &*self.drained.borrow())
            .field("connection", &*self.connection.borrow())
            .finish_non_exhaustive()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl PresageBackend {
    /// A backend for `server` keeping its data in `server_dir`, which must come from
    /// [`lunfa_core::storage::open_server_dir`] for the same server. Touches nothing until
    /// a command needs it.
    #[must_use]
    pub fn new(server: Server, server_dir: PathBuf) -> Self {
        let (updates_tx, updates_rx) = mpsc::channel(UPDATE_QUEUE);
        Self {
            server,
            server_dir,
            live: RefCell::new(None),
            updates_tx,
            updates_rx: Mutex::new(updates_rx),
            history: None,
            transfer: RefCell::new(None),
            app_db: watch::Sender::new(None),
            mirror: RefCell::new(None),
            side: RefCell::new(None),
        }
    }

    /// Makes [`Backend::link_device`] ask the phone for message history (Link & Sync).
    ///
    /// Once linked, the backend waits for the phone's archive, downloads it, decrypts
    /// it and imports it into the account's app database on the core's `LocalSet`, then
    /// sends one [`HistoryReport`] to `report`: counts only. The account is linked
    /// whatever the transfer's outcome. Keep the core running until the report
    /// arrives: stopping it stops the transfer.
    #[must_use]
    pub fn with_history_transfer(mut self, report: std::sync::mpsc::Sender<HistoryReport>) -> Self {
        self.history = Some(report);
        self
    }

    /// Pushes the end state of a transfer that ended before it started.
    fn push_history_end(&self, account: AccountId, ended: &HistoryReport) {
        let progress = transfer::end_state(ended, None);
        if self
            .updates_tx
            .try_send(Update::HistoryImport { account, progress })
            .is_err()
        {
            tracing::warn!("the update queue is full: the history import's end not pushed");
        }
    }

    /// Starts the history transfer the phone offered when linking `manager`, or reports
    /// that it offered none.
    fn start_transfer(
        &self,
        account: AccountId,
        manager: &Registered,
        report: std::sync::mpsc::Sender<HistoryReport>,
    ) {
        let pending = match transfer::Pending::from_linked(manager) {
            Ok(Some(pending)) => pending,
            Ok(None) => {
                tracing::info!("the phone did not offer message history");
                let ended = Ok(HistoryTransfer::NotOffered);
                self.push_history_end(account, &ended);
                send_report(&report, ended);
                return;
            }
            Err(err) => {
                let ended = Err(err);
                self.push_history_end(account, &ended);
                send_report(&report, ended);
                return;
            }
        };
        let app_db = self.app_db.subscribe();
        let progress = transfer::Progress::new(self.updates_tx.clone(), account);
        let task = tokio::task::spawn_local(async move {
            send_report(&report, pending.run(app_db, &progress).await);
        });
        *self.transfer.borrow_mut() = Some(Transfer(task));
    }

    /// Starts the task that keeps the app database in step, once it and the account are
    /// both open, and only once per run.
    fn start_mirror(&self, live: &Handle) {
        if self.mirror.borrow().is_some() {
            return;
        }
        let Some(db) = self.app_db.borrow().clone() else {
            return;
        };
        let Ok(account) = Self::account() else { return };
        let marker =
            lunfa_core::storage::account_dir(&self.server_dir, &account).join(BACKFILL_MARKER);
        let Some(side) = self.side.borrow_mut().take() else {
            return;
        };
        let (jobs_tx, jobs) = mpsc::unbounded_channel();
        let task = tokio::task::spawn_local(mirror::run(
            live.clone(),
            db,
            marker,
            jobs,
            side,
            self.updates_tx.clone(),
        ));
        *self.mirror.borrow_mut() = Some((jobs_tx, Transfer(task)));
    }

    /// The app database, once it holds everything presage's store does: attached, and
    /// one full copy finished ([`BACKFILL_MARKER`]). Until then the chat list and
    /// timeline read presage's store, so nothing disappears while the first copy runs.
    fn readable_db(&self, account: &AccountId) -> Option<AppDb> {
        let slot = Self::account().ok()?;
        if &slot != account {
            return None;
        }
        let db = self.app_db.borrow().clone()?;
        let marker =
            lunfa_core::storage::account_dir(&self.server_dir, &slot).join(BACKFILL_MARKER);
        marker.exists().then_some(db)
    }

    /// Hands a job to the mirror task, if it runs. Never waits.
    fn queue_mirror(&self, job: mirror::Job) {
        if let Some((jobs, _)) = self.mirror.borrow().as_ref() {
            // Fails only once the task is gone; the next backfill copies what's missed.
            let _ = jobs.send(job);
        }
    }

    /// The linked account, starting the receive loop the first time. `None` if no
    /// account is linked. Cancellation safe: nothing is kept until the end.
    async fn live(&self) -> Result<Option<Handle>, BackendError> {
        if let Some(live) = self.live.borrow().as_ref() {
            return Ok(Some(live.handle.clone()));
        }
        let account = Self::account()?;
        let path = self.store_path(&account);
        if !path.exists() {
            return Ok(None);
        }
        let store = Self::open_store(&path).await?;
        if !store.is_registered().await {
            return Ok(None);
        }
        let manager = Box::pin(Manager::load_registered(store))
            .await
            .map_err(|err| BackendError::new(format!("could not load the account: {err}")))?;
        let me = manager.registration_data().service_ids.aci();
        let marks = Marks::open(
            &lunfa_core::storage::account_dir(&self.server_dir, &account).join(MARKS_FILE),
        )
        .await?;
        let (drained_tx, drained) = watch::channel(false);
        // `offline` until the loop starts, so its first `connecting` is pushed.
        let (connection_tx, connection) = watch::channel(ConnectionState::Offline);
        let (side, side_rx) = mpsc::channel(mirror::SIDE_QUEUE);
        *self.side.borrow_mut() = Some(side_rx);
        let handle = Handle {
            manager,
            me,
            drained,
            connection,
            side,
            marks,
            store_path: path,
        };
        let task = tokio::task::spawn_local(receive::run(
            handle.clone(),
            account.clone(),
            self.updates_tx.clone(),
            drained_tx,
            connection_tx,
        ));
        tracing::info!(%account, server = %self.server, "receiving");
        *self.live.borrow_mut() = Some(Live {
            handle: handle.clone(),
            task,
        });
        Ok(Some(handle))
    }

    /// Checks the account is the one this backend holds and returns it.
    async fn linked(&self, account: &AccountId) -> Result<Handle, BackendError> {
        if *account != Self::account()? {
            return Err(BackendError::not_found(format!("no account {account}")));
        }
        self.live()
            .await?
            .ok_or_else(|| BackendError::not_found(format!("{account} is not linked")))
    }

    fn account() -> Result<AccountId, BackendError> {
        AccountId::try_from(ACCOUNT_SLOT).map_err(|_| BackendError::new("bad account slot"))
    }

    fn store_path(&self, account: &AccountId) -> PathBuf {
        lunfa_core::storage::account_dir(&self.server_dir, account).join(STORE_FILE)
    }

    async fn open_store(path: &Path) -> Result<SqliteStore, BackendError> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|err| {
                BackendError::new(format!("could not create the account directory: {err}"))
            })?;
        }
        let url = store_url(path)?;
        SqliteStore::open(&url, OnNewIdentity::Trust)
            .await
            .map_err(|err| BackendError::new(format!("could not open the account store: {err}")))
    }
}

/// The URL presage's store expects for a database file.
fn store_url(path: &Path) -> Result<String, BackendError> {
    let text = path
        .to_str()
        .ok_or_else(|| BackendError::new("the data directory path is not valid UTF-8"))?;
    // sqlx reads `?` as the start of connection options.
    if text.contains('?') {
        return Err(BackendError::new(
            "the data directory path contains '?', which SQLite URLs cannot hold",
        ));
    }
    Ok(format!("sqlite://{text}"))
}

fn signal_servers(server: Server) -> SignalServers {
    match server {
        Server::Staging => SignalServers::Staging,
        Server::Production => SignalServers::Production,
    }
}

impl Backend for PresageBackend {
    fn name(&self) -> &'static str {
        "presage"
    }

    fn server(&self) -> Option<Server> {
        Some(self.server)
    }

    async fn accounts(&self) -> Result<Vec<AccountSummary>, BackendError> {
        let account = Self::account()?;
        let path = self.store_path(&account);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let store = Self::open_store(&path).await?;
        if store.is_registered().await {
            Ok(vec![AccountSummary {
                id: account,
                name: None,
            }])
        } else {
            Ok(Vec::new())
        }
    }

    async fn link_device(
        &self,
        device_name: &str,
        on_url: &mut dyn FnMut(String),
    ) -> Result<AccountSummary, BackendError> {
        if self.server == Server::Production {
            return Err(BackendError::new(
                "linking to production is not allowed yet: the account store is not \
                 encrypted until the keyring lands (M1). Use --servers staging.",
            ));
        }
        let account = Self::account()?;
        let path = self.store_path(&account);
        let store = Self::open_store(&path).await?;
        // presage's link_secondary_device starts by wiping the store's registration, so
        // relinking would silently drop a working account.
        if store.is_registered().await {
            return Err(BackendError::new(format!(
                "{account} is already linked on {}; Lunfa holds one account per server \
                 until M1",
                self.server
            )));
        }

        let (url_tx, url_rx) = oneshot::channel();
        let link = Manager::link_secondary_device(
            store,
            signal_servers(self.server),
            device_name.to_owned(),
            url_tx,
        );
        let offer_history = self.history.is_some();
        let show_url = async {
            // An Err here means linking failed before it had a URL; `link` reports why.
            if let Ok(url) = url_rx.await {
                let url = if offer_history {
                    transfer::offer_history(&url)
                } else {
                    url
                };
                on_url(url.to_string());
            }
        };
        let (linked, ()) = futures::join!(link, show_url);
        match linked {
            Ok(manager) => {
                tracing::info!(%account, server = %self.server, "linked");
                if let Some(report) = &self.history {
                    self.start_transfer(account.clone(), &manager, report.clone());
                }
                Ok(AccountSummary {
                    id: account,
                    name: None,
                })
            }
            Err(err) => Err(BackendError::new(format!("linking failed: {err}"))),
        }
    }

    async fn chats(&self, account: &AccountId) -> Result<Vec<ChatSummary>, BackendError> {
        if let Some(db) = self.readable_db(account) {
            return db.chats().await.map_err(read_failed);
        }
        let live = self.linked(account).await?;
        let newest = history::newest_texts(live.store(), &live.store_path, live.me).await?;
        let mut rows = Vec::with_capacity(newest.len());
        for (chat, text) in &newest {
            let unread = live.unread(chat).await?;
            if let Some(row) = history::chat_row(live.store(), chat, text, unread).await {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    async fn messages(
        &self,
        account: &AccountId,
        chat: &ChatId,
        before: Option<&MessageId>,
        limit: u32,
    ) -> Result<MessagePage, BackendError> {
        if let Some(db) = self.readable_db(account) {
            return db.messages(chat, before, limit).await.map_err(read_failed);
        }
        let live = self.linked(account).await?;
        let (_, thread) = live.resolve(chat).await?;
        let before_time = match before {
            None => None,
            Some(id) => Some(live.check_message(&thread, chat, id).await?),
        };
        let want = usize::try_from(limit).unwrap_or(usize::MAX);
        let (texts, has_more) =
            history::texts_before(live.store(), &thread, live.me, before_time, want).await?;
        let mut names = history::Names::default();
        let mut messages = Vec::with_capacity(texts.len());
        for text in texts {
            if let Some(message) = history::message(live.store(), &mut names, live.me, text).await {
                messages.push(message);
            }
        }
        Ok(MessagePage { messages, has_more })
    }

    async fn send_text(
        &self,
        account: &AccountId,
        chat: &ChatId,
        text: &str,
    ) -> Result<Message, BackendError> {
        let live = self.linked(account).await?;
        let (manager, me, mut drained) = (live.manager.clone(), live.me, live.drained.clone());
        let recipient: ServiceId = match convert::parse_chat(chat) {
            Some(Target::NoteToSelf) => me.into(),
            Some(Target::Direct(person)) => person,
            Some(Target::Group(_)) => {
                return Err(BackendError::unsupported(
                    "sending to groups on presage is not built yet",
                ));
            }
            None => return Err(BackendError::not_found(format!("no chat {chat}"))),
        };
        // presage advises sending only after the queued messages are in, so sessions and
        // keys are current. Do not wait forever: the send itself reports a dead network.
        if tokio::time::timeout(SEND_CATCH_UP, drained.wait_for(|caught_up| *caught_up))
            .await
            .is_err()
        {
            tracing::warn!(%account, "sending before catching up with queued messages");
        }

        let sent_at_ms = now_ms()?;
        let message = DataMessage {
            body: Some(text.to_owned()),
            timestamp: Some(sent_at_ms),
            ..Default::default()
        };
        let mut sender = manager.clone();
        Box::pin(sender.send_message(recipient, message, sent_at_ms))
            .await
            .map_err(|err| BackendError::new(format!("sending failed: {err}")))?;
        tracing::info!(%account, %chat, "sent a message");

        let target = if recipient == ServiceId::from(me) {
            Chat::NoteToSelf
        } else {
            Chat::Direct(recipient)
        };
        let id = convert::message_id(sent_at_ms, &me.into())
            .ok_or_else(|| BackendError::new("could not build the message id (a bug)"))?;
        let message = Message {
            id,
            chat: chat.clone(),
            from_me: true,
            sender_name: None,
            text: text.to_owned(),
            sent_at_ms,
            status: Some(MessageStatus::Sent),
            attachments: Vec::new(),
            extras: lunfa_core::MessageExtras::default(),
        };
        let row = ChatSummary {
            id: chat.clone(),
            kind: target.kind(),
            title: history::chat_title(manager.store(), &target).await,
            last_message_preview: Some(convert::preview(text)),
            last_activity_ms: sent_at_ms,
            unread_count: live.unread(&target).await.unwrap_or(0),
        };
        // The chat list follows; never wait here, the core is the one reading.
        if self
            .updates_tx
            .try_send(Update::ChatUpdated {
                account: account.clone(),
                chat: row,
            })
            .is_err()
        {
            tracing::warn!(%account, "dropped a chat update: the update queue is full");
        }
        self.queue_mirror(mirror::Job::Sent(message.clone()));
        Ok(message)
    }

    async fn mark_read(
        &self,
        account: &AccountId,
        chat: &ChatId,
        up_to: &MessageId,
    ) -> Result<(), BackendError> {
        let live = self.linked(account).await?;
        let (target, thread) = live.resolve(chat).await?;
        let time = match self.readable_db(account) {
            // The chat shows the app database's messages, imported ones included, which
            // presage's store may not have.
            Some(db) => {
                Box::pin(db.messages(chat, Some(up_to), 1))
                    .await
                    .map_err(read_failed)?;
                convert::message_time(up_to)
                    .ok_or_else(|| BackendError::not_found(format!("no message {up_to}")))?
            }
            None => live.check_message(&thread, chat, up_to).await?,
        };
        let before = live.marks.raise(chat, time).await?;
        if time > before {
            let read = history::incoming_between(
                live.store(),
                &thread,
                live.me,
                before,
                time,
                READ_REPORT_CAP,
            )
            .await?;
            if !read.is_empty() {
                // Marked read here already; a failed report is logged, not an error.
                if let Err(err) = live.report_read(&read).await {
                    tracing::warn!(%account, error = %err, "could not report messages as read");
                }
            }
        }
        if let Some(row) = live.row(&target).await?
            && self
                .updates_tx
                .try_send(Update::ChatUpdated {
                    account: account.clone(),
                    chat: row,
                })
                .is_err()
        {
            tracing::warn!(%account, "dropped a chat update: the update queue is full");
        }
        Ok(())
    }

    async fn connection_state(&self, account: &AccountId) -> Result<ConnectionState, BackendError> {
        let live = self.linked(account).await?;
        let state = *live.connection.borrow();
        Ok(state)
    }

    async fn next_update(&self) -> Update {
        match self.live().await {
            Ok(Some(live)) => self.start_mirror(&live),
            Ok(None) => {}
            Err(err) => tracing::warn!(error = %err, "could not start receiving"),
        }
        let mut updates = self.updates_rx.lock().await;
        let update = match updates.recv().await {
            Some(update) => update,
            // Never: this backend holds a sender. Nothing more will come.
            None => std::future::pending().await,
        };
        // Queued, not awaited: nothing may await between taking the update and returning
        // it, or a command arriving would lose it (cancellation safety).
        self.queue_mirror(mirror::Job::Update(update.clone()));
        update
    }

    /// Follows the receive loop's connection state: `connecting` (and `offline` between
    /// attempts) is connecting, `catching_up` is draining, `connected` is drained. With
    /// no account linked there is nothing to catch up with: drained. Cancellation safe:
    /// it only reads a watch.
    async fn catch_up(&self, seen: Option<CatchUp>) -> Result<CatchUp, BackendError> {
        let Some(live) = self.live().await? else {
            return Ok(CatchUp::Drained);
        };
        let mut state = live.connection;
        loop {
            let now = match *state.borrow_and_update() {
                ConnectionState::Offline | ConnectionState::Connecting => CatchUp::Connecting,
                ConnectionState::CatchingUp => CatchUp::Draining,
                ConnectionState::Connected => CatchUp::Drained,
            };
            if Some(now) != seen {
                return Ok(now);
            }
            if state.changed().await.is_err() {
                return Err(BackendError::new(
                    "Lunfa stopped receiving from Signal: this device may have been unlinked. \
                     Show log has the reason; link again to receive.",
                ));
            }
        }
    }

    fn attach_app_db(&self, account: &AccountId, db: AppDb) {
        // One account per server until #27.
        if Self::account().is_ok_and(|slot| &slot == account) {
            self.app_db.send_replace(Some(db));
        }
    }
}

impl Handle {
    fn store(&self) -> &SqliteStore {
        self.manager.store()
    }

    /// The chat and the store thread behind a chat id; `not_found` if there is none.
    async fn resolve(&self, chat: &ChatId) -> Result<(Chat, presage::store::Thread), BackendError> {
        let no_chat = || BackendError::not_found(format!("no chat {chat}"));
        let target = convert::parse_chat(chat).ok_or_else(no_chat)?;
        let thread = match target {
            Target::Group(_) => {
                let threads = history::threads(&self.store_path).await?;
                convert::thread_of(target, self.me, history::group_keys(&threads))
            }
            _ => convert::thread_of(target, self.me, []),
        }
        .ok_or_else(no_chat)?;
        Ok((convert::chat_of_thread(&thread, self.me), thread))
    }

    /// The store time of message `id` in `thread`; `not_found` unless that text is there.
    async fn check_message(
        &self,
        thread: &presage::store::Thread,
        chat: &ChatId,
        id: &MessageId,
    ) -> Result<u64, BackendError> {
        let no_message = || BackendError::not_found(format!("no message {id} in {chat}"));
        let time = convert::message_time(id).ok_or_else(no_message)?;
        let stored = self
            .store()
            .message(thread, time)
            .await
            .map_err(|err| BackendError::new(format!("could not read messages: {err}")))?;
        let same = stored
            .and_then(|content| convert::text(&content, self.me))
            .and_then(|text| text.id())
            .is_some_and(|found| found == *id);
        if same { Ok(time) } else { Err(no_message()) }
    }

    /// How many texts from others in `chat` are newer than its read mark.
    async fn unread(&self, chat: &Chat) -> Result<u32, BackendError> {
        let Some(id) = chat.id() else {
            return Ok(0);
        };
        let mark = self.marks.get(&id).await?;
        history::unread(self.store(), &chat.thread(self.me), self.me, mark).await
    }

    /// The chat's list row as it is now; `None` if it holds no text.
    async fn row(&self, chat: &Chat) -> Result<Option<ChatSummary>, BackendError> {
        let (mut newest, _) =
            history::texts_before(self.store(), &chat.thread(self.me), self.me, None, 1).await?;
        let Some(newest) = newest.pop() else {
            return Ok(None);
        };
        let unread = self.unread(chat).await?;
        Ok(history::chat_row(self.store(), chat, &newest, unread).await)
    }

    /// Tells our other devices these texts were read and, if the account's Signal
    /// setting allows read receipts, tells their senders too.
    ///
    /// presage has no public call for this (its `mark_story_viewed` does the same for
    /// stories with private helpers), so it goes through `send_message`. Sent to our own
    /// ACI, libsignal-service delivers a sync message to our devices twice; receivers
    /// treat repeated read syncs as one. A presage patch could avoid it (SPEC.md, D2).
    async fn report_read(&self, read: &[convert::Text]) -> Result<(), BackendError> {
        let failed = |err| BackendError::new(format!("sending failed: {err}"));
        let mut by_sender: std::collections::BTreeMap<Aci, Vec<u64>> = Default::default();
        for text in read {
            if let ServiceId::Aci(sender) = text.author {
                by_sender.entry(sender).or_default().push(text.sent_at_ms);
            }
        }
        let mut manager = self.manager.clone();

        let entries: Vec<sync_message::Read> = by_sender
            .iter()
            .flat_map(|(sender, times)| {
                times.iter().map(|time| sync_message::Read {
                    sender_aci: Some(sender.service_id_string()),
                    sender_aci_binary: Some(sender.service_id_binary()),
                    timestamp: Some(*time),
                })
            })
            .collect();
        for batch in entries.chunks(READ_BATCH) {
            let sync = SyncMessage {
                read: batch.to_vec(),
                ..SyncMessage::with_padding(&mut rand::rng())
            };
            Box::pin(manager.send_message(self.me, sync, now_ms()?))
                .await
                .map_err(failed)?;
        }

        if manager.settings().read_receipts {
            for (sender, times) in &by_sender {
                for batch in times.chunks(READ_BATCH) {
                    let receipt = ReceiptMessage {
                        r#type: Some(receipt_message::Type::Read.into()),
                        timestamp: batch.to_vec(),
                    };
                    Box::pin(manager.send_message(*sender, receipt, now_ms()?))
                        .await
                        .map_err(failed)?;
                }
            }
        }
        tracing::info!(
            messages = read.len(),
            senders = by_sender.len(),
            receipts = manager.settings().read_receipts,
            "reported messages as read"
        );
        Ok(())
    }
}

/// Sends a transfer report; nobody waiting for it is not an error.
/// A failed read from the app database, as the core reports it.
fn read_failed(err: lunfa_core::db::DbError) -> BackendError {
    match err {
        lunfa_core::db::DbError::NotFound(what) => {
            BackendError::not_found(format!("no such {what}"))
        }
        other => BackendError::new(format!("could not read the app database: {other}")),
    }
}

fn send_report(report: &std::sync::mpsc::Sender<HistoryReport>, outcome: HistoryReport) {
    if report.send(outcome).is_err() {
        tracing::info!("a history transfer ended with nobody waiting for its report");
    }
}

fn now_ms() -> Result<u64, BackendError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .ok_or_else(|| BackendError::new("the system clock is before 1970"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend(server: Server) -> (tempfile::TempDir, PresageBackend) {
        let root = tempfile::tempdir().unwrap();
        let dir = lunfa_core::storage::open_server_dir(root.path(), server).unwrap();
        (root, PresageBackend::new(server, dir))
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&rt, future)
    }

    #[test]
    fn chats_and_messages_come_from_the_app_db_once_it_holds_everything() {
        use lunfa_core::db::{APP_DB_FILE, DbKey, NewChat, NewMessage, RecipientId};
        let (_root, b) = backend(Server::Staging);
        block_on(async {
            let account = PresageBackend::account().unwrap();
            let dir = lunfa_core::storage::account_dir(&b.server_dir, &account);
            std::fs::create_dir_all(&dir).unwrap();
            let db = AppDb::open(&dir.join(APP_DB_FILE), &DbKey::from_bytes([6; 32]))
                .await
                .unwrap();
            let chat = ChatId::try_from("note-to-self").unwrap();
            db.save_chat(&NewChat {
                id: chat.clone(),
                kind: lunfa_core::ChatKind::NoteToSelf,
                title: "Note to Self".into(),
            })
            .await
            .unwrap();
            db.save_message(&NewMessage {
                id: MessageId::try_from("5:me").unwrap(),
                chat: chat.clone(),
                author: RecipientId::try_from("aci:me").unwrap(),
                from_me: true,
                sent_at_ms: 5,
                received_at_ms: 5,
                body: Some("yerba".into()),
                status: Some(MessageStatus::Sent),
                attachments: Vec::new(),
                extras: lunfa_core::db::NewExtras::default(),
            })
            .await
            .unwrap();
            b.attach_app_db(&account, db.clone());

            // The first full copy hasn't finished: presage's store answers (no account).
            assert!(Box::pin(b.chats(&account)).await.is_err());

            std::fs::write(dir.join(BACKFILL_MARKER), b"").unwrap();
            let chats = Box::pin(b.chats(&account)).await.unwrap();
            assert_eq!(chats.len(), 1);
            assert_eq!(chats[0].last_message_preview.as_deref(), Some("yerba"));
            let page = Box::pin(b.messages(&account, &chat, None, 10))
                .await
                .unwrap();
            assert_eq!(page.messages[0].text, "yerba");

            let unknown = ChatId::try_from("aci:nobody").unwrap();
            let err = Box::pin(b.messages(&account, &unknown, None, 10))
                .await
                .unwrap_err();
            assert_eq!(err.kind, lunfa_core::BackendErrorKind::NotFound);
            db.close().await;
        });
    }

    #[test]
    fn says_which_server_it_uses() {
        let (_root, b) = backend(Server::Staging);
        assert_eq!(b.server(), Some(Server::Staging));
        assert_eq!(b.name(), "presage");
    }

    #[test]
    fn a_fresh_data_dir_has_no_accounts_and_creates_no_store() {
        let (_root, b) = backend(Server::Staging);
        assert_eq!(block_on(b.accounts()).unwrap(), Vec::new());
        let path = b.store_path(&PresageBackend::account().unwrap());
        assert!(!path.exists(), "listing accounts must not create a store");
    }

    #[test]
    fn an_unregistered_store_opens_and_lists_no_accounts() {
        let (_root, b) = backend(Server::Staging);
        let path = b.store_path(&PresageBackend::account().unwrap());
        block_on(async {
            let store = PresageBackend::open_store(&path).await.unwrap();
            presage::store::Store::close(&store).await.unwrap();
            assert!(path.exists());
            assert_eq!(b.accounts().await.unwrap(), Vec::new());
        });
    }

    #[test]
    fn production_linking_is_refused_before_touching_the_network_or_disk() {
        let (_root, b) = backend(Server::Production);
        let mut urls = Vec::new();
        let err = block_on(b.link_device("Lunfa", &mut |url| urls.push(url))).unwrap_err();
        assert!(err.message.contains("not encrypted"), "{err}");
        assert!(urls.is_empty());
        assert!(!b.store_path(&PresageBackend::account().unwrap()).exists());
    }

    #[test]
    fn production_linking_with_history_is_refused_and_reports_nothing() {
        let root = tempfile::tempdir().unwrap();
        let dir = lunfa_core::storage::open_server_dir(root.path(), Server::Production).unwrap();
        let (report_tx, report_rx) = std::sync::mpsc::channel();
        let b = PresageBackend::new(Server::Production, dir).with_history_transfer(report_tx);
        let mut urls = Vec::new();
        let err = block_on(b.link_device("Lunfa", &mut |url| urls.push(url))).unwrap_err();
        assert!(err.message.contains("not encrypted"), "{err}");
        assert!(urls.is_empty());
        assert!(b.transfer.borrow().is_none());
        assert!(report_rx.try_recv().is_err());
    }

    #[test]
    fn with_no_account_nothing_is_received_and_no_store_is_created() {
        let (_root, b) = backend(Server::Staging);
        block_on(async {
            let waited =
                tokio::time::timeout(std::time::Duration::from_millis(50), b.next_update()).await;
            assert!(waited.is_err(), "nothing can arrive without an account");
        });
        assert!(!b.store_path(&PresageBackend::account().unwrap()).exists());
    }

    #[test]
    fn sending_without_a_linked_account_is_not_found() {
        let (_root, b) = backend(Server::Staging);
        let chat = ChatId::try_from(convert::NOTE_TO_SELF).unwrap();
        let err =
            block_on(b.send_text(&PresageBackend::account().unwrap(), &chat, "x")).unwrap_err();
        assert_eq!(err.kind, lunfa_core::BackendErrorKind::NotFound, "{err}");
        let other = AccountId::try_from("acc-2").unwrap();
        let err = block_on(b.send_text(&other, &chat, "x")).unwrap_err();
        assert_eq!(err.kind, lunfa_core::BackendErrorKind::NotFound, "{err}");
    }

    #[test]
    fn marking_read_without_a_linked_account_is_not_found_and_writes_nothing() {
        let (_root, b) = backend(Server::Staging);
        let account = PresageBackend::account().unwrap();
        let chat = ChatId::try_from(convert::NOTE_TO_SELF).unwrap();
        let up_to = MessageId::try_from("1:x").unwrap();
        let err = block_on(b.mark_read(&account, &chat, &up_to)).unwrap_err();
        assert_eq!(err.kind, lunfa_core::BackendErrorKind::NotFound, "{err}");
        let dir = lunfa_core::storage::account_dir(&b.server_dir, &account);
        assert!(!dir.join(MARKS_FILE).exists());
    }

    #[test]
    fn store_urls() {
        assert_eq!(
            store_url(Path::new("/d/acc-1/presage.sqlite")).unwrap(),
            "sqlite:///d/acc-1/presage.sqlite"
        );
        assert!(store_url(Path::new("/d?x/presage.sqlite")).is_err());
    }

    #[test]
    fn servers_map_one_to_one() {
        assert!(matches!(
            signal_servers(Server::Staging),
            SignalServers::Staging
        ));
        assert!(matches!(
            signal_servers(Server::Production),
            SignalServers::Production
        ));
    }
}
