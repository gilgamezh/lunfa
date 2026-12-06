//! The core thread: owns the backend, runs commands one at a time, sends events.
//!
//! Shape from `research/rust-best-practices.md` §4 and `research/qt-bridges-best-practices.md`
//! §5: one dedicated thread with a `current_thread` runtime and a `LocalSet` (presage is
//! `!Send`), bounded channels both ways, and a cancellation token for shutdown.

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::api::{API_VERSION, Command, ErrorCode, Event, StartupState};
use crate::backend::Backend;
use crate::error::CoreError;

/// How many commands may wait for the core before senders get [`ErrorCode::Busy`].
pub const COMMAND_QUEUE: usize = 64;
/// How many events may wait for the UI or CLI before the core waits for them.
pub const EVENT_QUEUE: usize = 256;

/// Runs one command against a backend and returns its one answer.
///
/// This is the only place commands are carried out. The return type guarantees that every
/// command gets exactly one event.
///
/// ```
/// use lunfa_core::{dispatch, Command, Event, FakeBackend, RequestId};
///
/// let rt = tokio::runtime::Builder::new_current_thread().build()?;
/// let event = rt.block_on(dispatch(&FakeBackend::new(), Command::Ping { request_id: RequestId(1) }));
/// assert_eq!(event, Event::Pong { request_id: RequestId(1) });
/// # Ok::<(), std::io::Error>(())
/// ```
pub async fn dispatch<B: Backend>(backend: &B, command: Command) -> Event {
    match command {
        Command::Ping { request_id } => Event::Pong { request_id },
        Command::GetInfo { request_id } => Event::Info {
            request_id,
            core_version: env!("CARGO_PKG_VERSION").to_owned(),
            api_version: API_VERSION,
            backend: backend.name().to_owned(),
        },
        // Startup is a single step until presage lands: the backend exists, so we are ready.
        Command::GetStartupState { request_id } => Event::StartupState {
            request_id: Some(request_id),
            state: StartupState::Ready,
        },
        Command::ListAccounts { request_id } => match backend.accounts().await {
            Ok(accounts) => Event::Accounts {
                request_id,
                accounts,
            },
            Err(err) => Event::Error {
                request_id: Some(request_id),
                code: ErrorCode::Backend,
                message: err.message,
            },
        },
    }
}

/// A handle for sending commands to the core. Cheap to clone.
#[derive(Debug, Clone)]
pub struct CommandSender {
    tx: mpsc::Sender<Command>,
}

impl CommandSender {
    /// Queues a command without waiting. Safe to call from the Qt thread.
    ///
    /// # Errors
    ///
    /// If the command cannot be queued, returns the [`Event::Error`] to report for it:
    /// [`ErrorCode::Busy`] when the queue is full, [`ErrorCode::Unavailable`] when the core
    /// has stopped.
    pub fn try_submit(&self, command: Command) -> Result<(), Event> {
        let request_id = command.request_id();
        self.tx.try_send(command).map_err(|err| {
            let (code, message) = match err {
                mpsc::error::TrySendError::Full(_) => (ErrorCode::Busy, "the core is busy"),
                mpsc::error::TrySendError::Closed(_) => {
                    (ErrorCode::Unavailable, "the core has stopped")
                }
            };
            Event::Error {
                request_id: Some(request_id),
                code,
                message: message.to_owned(),
            }
        })
    }

    /// Queues a command, waiting for room. For plain threads only (the CLI): it must not
    /// be called from async code.
    ///
    /// # Errors
    ///
    /// If the core has stopped, returns the [`Event::Error`] ([`ErrorCode::Unavailable`])
    /// to report for the command.
    pub fn submit_blocking(&self, command: Command) -> Result<(), Event> {
        let request_id = command.request_id();
        self.tx.blocking_send(command).map_err(|_| Event::Error {
            request_id: Some(request_id),
            code: ErrorCode::Unavailable,
            message: "the core has stopped".to_owned(),
        })
    }
}

/// The running core. Dropping it without [`Core::shutdown`] or [`Core::finish`] leaves the
/// thread running until every [`CommandSender`] is gone.
#[derive(Debug)]
#[must_use = "a core that is never shut down keeps its thread running"]
pub struct Core {
    commands: CommandSender,
    cancel: CancellationToken,
    thread: std::thread::JoinHandle<()>,
}

impl Core {
    /// Starts the core thread. `make_backend` runs on that thread, so the backend never
    /// has to be `Send`.
    ///
    /// The first event is always [`Event::StartupState`] with no request id. Events then
    /// arrive on the returned receiver; read them with `blocking_recv` from a plain thread
    /// or `recv` from async code.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] if the runtime or the thread cannot be created.
    pub fn spawn<B, F>(make_backend: F) -> Result<(Self, mpsc::Receiver<Event>), CoreError>
    where
        B: Backend + 'static,
        F: FnOnce() -> B + Send + 'static,
    {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_QUEUE);
        let (event_tx, event_rx) = mpsc::channel(EVENT_QUEUE);
        let cancel = CancellationToken::new();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(CoreError::Runtime)?;

        let thread_cancel = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("lunfa-core".to_owned())
            .spawn(move || {
                let local = tokio::task::LocalSet::new();
                local.block_on(
                    &runtime,
                    run(make_backend, command_rx, event_tx, thread_cancel),
                );
            })
            .map_err(CoreError::Thread)?;

        let core = Self {
            commands: CommandSender { tx: command_tx },
            cancel,
            thread,
        };
        Ok((core, event_rx))
    }

    /// A new handle for sending commands.
    #[must_use]
    pub fn sender(&self) -> CommandSender {
        self.commands.clone()
    }

    /// Stops the core now: commands still queued are dropped unanswered.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Panicked`] if the core thread panicked.
    pub fn shutdown(self) -> Result<(), CoreError> {
        self.cancel.cancel();
        self.thread.join().map_err(|_| CoreError::Panicked)
    }

    /// Lets the core answer every queued command, then stops it. Blocks until every
    /// [`CommandSender`] has been dropped.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Panicked`] if the core thread panicked.
    pub fn finish(self) -> Result<(), CoreError> {
        drop(self.commands);
        self.thread.join().map_err(|_| CoreError::Panicked)
    }
}

async fn run<B, F>(
    make_backend: F,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::Sender<Event>,
    cancel: CancellationToken,
) where
    B: Backend,
    F: FnOnce() -> B,
{
    let backend = make_backend();
    tracing::info!(backend = backend.name(), "core started");

    let ready = Event::StartupState {
        request_id: None,
        state: StartupState::Ready,
    };
    if !send(&events, &cancel, ready).await {
        return;
    }

    loop {
        // `recv` and `cancelled` are both cancellation safe.
        let command = tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            command = commands.recv() => match command {
                Some(command) => command,
                None => break,
            },
        };
        tracing::debug!(kind = <&str>::from(command.kind()), request_id = %command.request_id(), "command");
        let event = dispatch(&backend, command).await;
        if !send(&events, &cancel, event).await {
            break;
        }
    }
    tracing::info!("core stopped");
}

/// Sends an event unless the receiver is gone or shutdown was requested. Returns whether
/// the core should keep running.
async fn send(events: &mpsc::Sender<Event>, cancel: &CancellationToken, event: Event) -> bool {
    tokio::select! {
        biased;
        () = cancel.cancelled() => false,
        sent = events.send(event) => sent.is_ok(),
    }
}
