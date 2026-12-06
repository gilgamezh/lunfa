//! `UiHub`: the one object QML talks to.
//!
//! - QML calls slots; each slot builds a core [`Command`] and queues it with `try_submit`.
//!   It never blocks and never does I/O (research/qt-bridges-best-practices.md §5).
//! - Core [`Event`]s arrive in batches on the Qt thread through [`UiHub::apply_events`],
//!   which updates properties and emits their notify signals.
//! - Nothing here may panic: a panic in a slot aborts the app (§6, §7). Failures become
//!   the `lastError` property and the `errorOccurred` signal.

use std::collections::HashMap;
use std::time::Instant;

use lunfa_core::{Command, CommandSender, Event, RequestId};
use qtbridge::qobject;

/// UI state for the main window. Created in Rust and handed to QML as `hub`.
pub(crate) struct UiHub {
    commands: CommandSender,
    next_request: u64,
    pending_pings: HashMap<RequestId, Instant>,
    version: String,
    backend: String,
    server: String,
    startup_state: String,
    accounts: String,
    last_ping: String,
    last_error: String,
}

impl std::fmt::Debug for UiHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UiHub")
            .field("next_request", &self.next_request)
            .field("startup_state", &self.startup_state)
            .finish_non_exhaustive()
    }
}

impl UiHub {
    /// A hub that sends its commands to this core.
    #[must_use]
    pub(crate) fn new(commands: CommandSender) -> Self {
        let waiting = String::from("…");
        Self {
            commands,
            next_request: 1,
            pending_pings: HashMap::new(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            backend: waiting.clone(),
            server: String::new(),
            startup_state: waiting.clone(),
            accounts: waiting,
            last_ping: String::from("never"),
            last_error: String::new(),
        }
    }
}

#[qobject(NoQmlElement, ConvertToCamelCase)]
impl UiHub {
    qproperty!("version", Member = version, Constant);
    qproperty!("backend", Member = backend, Notify = backend_changed);
    // "staging", "production", or "" when the backend talks to no servers.
    qproperty!("server", Member = server, Notify = server_changed);
    qproperty!(
        "startupState",
        Member = startup_state,
        Notify = startup_state_changed
    );
    qproperty!("accounts", Member = accounts, Notify = accounts_changed);
    qproperty!("lastPing", Member = last_ping, Notify = last_ping_changed);
    qproperty!(
        "lastError",
        Member = last_error,
        Notify = last_error_changed
    );

    #[qsignal]
    fn backend_changed(&mut self);
    #[qsignal]
    fn server_changed(&mut self);
    #[qsignal]
    fn startup_state_changed(&mut self);
    #[qsignal]
    fn accounts_changed(&mut self);
    #[qsignal]
    fn last_ping_changed(&mut self);
    #[qsignal]
    fn last_error_changed(&mut self);

    /// A command failed. `request_id` matches the id the slot used.
    #[qsignal]
    fn error_occurred(&mut self, request_id: i64, message: String);

    /// Asks the core for everything the window shows.
    #[qslot]
    fn refresh(&mut self) {
        let info = self.request_id();
        self.submit(Command::GetInfo { request_id: info });
        let startup = self.request_id();
        self.submit(Command::GetStartupState {
            request_id: startup,
        });
        let accounts = self.request_id();
        self.submit(Command::ListAccounts {
            request_id: accounts,
        });
    }

    /// Times a round trip to the core.
    #[qslot]
    fn ping(&mut self) {
        let request_id = self.request_id();
        self.pending_pings.insert(request_id, Instant::now());
        self.submit(Command::Ping { request_id });
    }

    /// Applies a batch of core events. Runs on the Qt thread.
    pub(crate) fn apply_events(&mut self, events: Vec<Event>) {
        for event in events {
            self.apply(event);
        }
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Pong { request_id } => {
                if let Some(sent) = self.pending_pings.remove(&request_id) {
                    let micros = sent.elapsed().as_micros();
                    self.last_ping = format!("answered in {micros} µs");
                    self.last_ping_changed();
                }
            }
            Event::Info {
                backend, server, ..
            } => {
                if self.backend != backend {
                    self.backend = backend;
                    self.backend_changed();
                }
                let server = server.map(|s| s.as_str().to_owned()).unwrap_or_default();
                if self.server != server {
                    self.server = server;
                    self.server_changed();
                }
            }
            // The window cannot link yet (M1); lunfa-cli can.
            Event::LinkUrl { .. } | Event::Linked { .. } => {}
            // Chats and messages: the UI team's first task draws these.
            Event::Chats { .. }
            | Event::Messages { .. }
            | Event::MessageSent { .. }
            | Event::MessageAdded { .. }
            | Event::MessageUpdated { .. }
            | Event::ChatUpdated { .. } => {}
            Event::StartupState { state, .. } => {
                let state = state.as_str().to_owned();
                if self.startup_state != state {
                    self.startup_state = state;
                    self.startup_state_changed();
                }
            }
            Event::Accounts { accounts, .. } => {
                let text = match accounts.len() {
                    0 => String::from("none linked"),
                    n => n.to_string(),
                };
                if self.accounts != text {
                    self.accounts = text;
                    self.accounts_changed();
                }
            }
            Event::Error {
                request_id,
                message,
                ..
            } => {
                if let Some(id) = request_id {
                    self.pending_pings.remove(&id);
                }
                self.report_error(request_id, message);
            }
        }
    }

    fn request_id(&mut self) -> RequestId {
        let id = RequestId(self.next_request);
        self.next_request = self.next_request.saturating_add(1);
        id
    }

    fn submit(&mut self, command: Command) {
        if let Err(err) = self.commands.try_submit(command) {
            self.apply(err.into_event());
        }
    }

    fn report_error(&mut self, request_id: Option<RequestId>, message: String) {
        tracing::warn!(request_id = ?request_id, "command failed");
        // QML has no u64; ids start at 1 and count up, so -1 means "no id".
        let qml_id = request_id
            .and_then(|id| i64::try_from(id.0).ok())
            .unwrap_or(-1);
        self.last_error.clone_from(&message);
        self.last_error_changed();
        self.error_occurred(qml_id, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lunfa_core::{AccountId, AccountSummary, Core, ErrorCode, FakeBackend, StartupState};

    /// A hub wired to a real core on the fake backend. No Qt app runs: qtbridge makes
    /// signal emits no-ops until the object is exposed to QML.
    fn hub_and_core() -> (UiHub, Core, tokio::sync::mpsc::Receiver<Event>) {
        let (core, events) = Core::spawn(FakeBackend::new).unwrap();
        (UiHub::new(core.sender()), core, events)
    }

    #[test]
    fn refresh_sends_commands_whose_answers_fill_the_window() {
        let (mut hub, core, mut events) = hub_and_core();
        hub.refresh();
        let mut got = Vec::new();
        // The pushed startup state, then three answers.
        for _ in 0..4 {
            got.push(events.blocking_recv().unwrap());
        }
        hub.apply_events(got);
        assert_eq!(hub.backend, "fake (no Signal connection)");
        assert_eq!(hub.server, "", "the fake talks to no servers");
        assert_eq!(hub.startup_state, StartupState::Ready.as_str());
        assert_eq!(hub.accounts, "none linked");
        assert_eq!(hub.last_error, "");
        core.shutdown().unwrap();
    }

    #[test]
    fn ping_records_a_round_trip_only_for_its_own_request() {
        let (mut hub, core, mut events) = hub_and_core();
        hub.ping();
        let _startup = events.blocking_recv().unwrap();
        let pong = events.blocking_recv().unwrap();
        assert!(matches!(pong, Event::Pong { .. }));

        hub.apply_events(vec![Event::Pong {
            request_id: RequestId(999),
        }]);
        assert_eq!(hub.last_ping, "never", "a pong nobody asked for is ignored");

        hub.apply_events(vec![pong]);
        assert!(
            hub.last_ping.starts_with("answered in "),
            "{}",
            hub.last_ping
        );
        core.shutdown().unwrap();
    }

    #[test]
    fn a_stopped_core_shows_an_error_instead_of_panicking() {
        let (mut hub, core, events) = hub_and_core();
        drop(events);
        core.shutdown().unwrap();
        hub.ping();
        assert_eq!(hub.last_error, "the core has stopped");
        assert!(hub.pending_pings.is_empty());
    }

    #[test]
    fn server_comes_from_info() {
        let (mut hub, core, _events) = hub_and_core();
        hub.apply_events(vec![Event::Info {
            request_id: RequestId(1),
            core_version: "0".into(),
            api_version: 2,
            backend: "presage".into(),
            server: Some(lunfa_core::Server::Staging),
        }]);
        assert_eq!(hub.server, "staging");
        core.shutdown().unwrap();
    }

    #[test]
    fn account_count_text() {
        let (mut hub, core, _events) = hub_and_core();
        let accounts = vec![AccountSummary {
            id: AccountId::try_from("acc-1").unwrap(),
        }];
        hub.apply_events(vec![Event::Accounts {
            request_id: RequestId(1),
            accounts,
        }]);
        assert_eq!(hub.accounts, "1");
        hub.apply_events(vec![Event::Error {
            request_id: None,
            code: ErrorCode::Backend,
            message: "boom".into(),
        }]);
        assert_eq!(hub.last_error, "boom");
        core.shutdown().unwrap();
    }
}
