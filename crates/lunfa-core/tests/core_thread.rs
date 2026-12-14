//! The core thread end to end: startup event, every registry command answered once,
//! errors carried back, clean shutdown.

#![cfg(test)]

use std::time::{Duration, Instant};

use lunfa_core::{
    AccountId, AccountSummary, Command, Core, ErrorCode, Event, FAKE_LINK_URL, FakeBackend,
    RequestId, StartupState, registry,
};

fn link(request_id: u64, timeout_secs: u32) -> Command {
    Command::LinkDevice {
        request_id: RequestId(request_id),
        device_name: "Lunfa".into(),
        timeout_secs,
    }
}

#[test]
fn link_sends_the_url_first_then_the_answer_and_the_account_is_listed() {
    let (core, mut events) = Core::spawn(FakeBackend::new).unwrap();
    let _startup = events.blocking_recv().unwrap();
    let sender = core.sender();
    sender.submit_blocking(link(1, 5)).unwrap();
    assert_eq!(
        events.blocking_recv(),
        Some(Event::LinkUrl {
            for_request: RequestId(1),
            url: FAKE_LINK_URL.into()
        })
    );
    let Some(Event::Linked {
        request_id,
        account,
    }) = events.blocking_recv()
    else {
        panic!("expected linked");
    };
    assert_eq!(request_id, RequestId(1));
    sender
        .submit_blocking(Command::ListAccounts {
            request_id: RequestId(2),
        })
        .unwrap();
    assert_eq!(
        events.blocking_recv(),
        Some(Event::Accounts {
            request_id: RequestId(2),
            accounts: vec![account]
        })
    );
    core.shutdown().unwrap();
}

#[test]
fn a_phone_that_never_scans_times_out() {
    let (core, mut events) = Core::spawn(FakeBackend::hanging_link).unwrap();
    let _startup = events.blocking_recv().unwrap();
    core.sender().submit_blocking(link(1, 1)).unwrap();
    assert!(matches!(
        events.blocking_recv(),
        Some(Event::LinkUrl { .. })
    ));
    let started = Instant::now();
    let answer = events.blocking_recv();
    assert!(
        matches!(
            answer,
            Some(Event::Error {
                request_id: Some(RequestId(1)),
                code: ErrorCode::Timeout,
                ..
            })
        ),
        "{answer:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    core.shutdown().unwrap();
}

#[test]
fn shutdown_interrupts_a_link_in_progress() {
    let (core, mut events) = Core::spawn(FakeBackend::hanging_link).unwrap();
    let _startup = events.blocking_recv().unwrap();
    core.sender().submit_blocking(link(1, 900)).unwrap();
    assert!(matches!(
        events.blocking_recv(),
        Some(Event::LinkUrl { .. })
    ));
    let started = Instant::now();
    core.shutdown().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown waited for the link"
    );
}

#[test]
fn first_event_is_the_pushed_startup_state() {
    let (core, mut events) = Core::spawn(FakeBackend::new).unwrap();
    assert_eq!(
        events.blocking_recv(),
        Some(Event::StartupState {
            request_id: None,
            state: StartupState::Ready
        })
    );
    core.shutdown().unwrap();
}

#[test]
fn every_registry_command_gets_exactly_its_reply() {
    // The examples use the demo account; the static demo pushes nothing on its own
    // except the chat row after send_text and the attachment's new state after
    // load_attachment, which are checked below.
    let (core, mut events) = Core::spawn(FakeBackend::demo_static).unwrap();
    let sender = core.sender();
    let _startup = events.blocking_recv().unwrap();

    for (n, info) in registry().enumerate() {
        let id = RequestId(u64::try_from(n).unwrap() + 100);
        sender.submit_blocking(info.kind.example(id)).unwrap();
        let mut answer = events.blocking_recv().unwrap();
        while answer.request_id().is_none() {
            if let Event::LinkUrl { for_request, .. } = &answer {
                assert_eq!(*for_request, id, "progress names its command");
            }
            answer = events.blocking_recv().unwrap();
        }
        assert_eq!(answer.request_id(), Some(id), "{}", info.name);
        assert_eq!(
            answer.kind(),
            info.reply,
            "{} answered with {:?}",
            info.name,
            answer
        );
    }
    drop(sender);
    core.finish().unwrap();
    while let Some(extra) = events.blocking_recv() {
        assert!(
            matches!(
                extra,
                Event::ChatUpdated { .. } | Event::MessageUpdated { .. }
            ),
            "only pushed rows and messages may follow the answers: {extra:?}"
        );
    }
}

#[test]
fn backend_updates_are_pushed_without_a_request() {
    let (core, mut events) = Core::spawn(FakeBackend::demo).unwrap();
    let _startup = events.blocking_recv().unwrap();
    core.sender()
        .submit_blocking(Command::SendText {
            request_id: RequestId(1),
            account: AccountId::try_from(lunfa_core::DEMO_ACCOUNT).unwrap(),
            chat: lunfa_core::ChatId::try_from("chat-martin").unwrap(),
            text: "dale".into(),
        })
        .unwrap();
    let mut seen = Vec::new();
    while seen.len() < 4 {
        let event = events.blocking_recv().unwrap();
        seen.push(event.kind());
    }
    use lunfa_core::EventKind as K;
    assert_eq!(
        seen,
        [
            K::MessageSent,
            K::ChatUpdated,
            K::MessageUpdated,
            K::MessageUpdated
        ],
        "answer, the chat row, then delivered and read"
    );
    core.shutdown().unwrap();
}

#[test]
fn backend_failures_become_error_events_with_the_request_id() {
    let (core, mut events) = Core::spawn(|| FakeBackend::failing("disk on fire")).unwrap();
    let _startup = events.blocking_recv().unwrap();
    core.sender()
        .submit_blocking(Command::ListAccounts {
            request_id: RequestId(5),
        })
        .unwrap();
    assert_eq!(
        events.blocking_recv(),
        Some(Event::Error {
            request_id: Some(RequestId(5)),
            code: ErrorCode::Backend,
            message: "disk on fire".into()
        })
    );
    core.shutdown().unwrap();
}

#[test]
fn accounts_come_back_in_order() {
    let accounts: Vec<_> = ["acc-1", "acc-2"]
        .into_iter()
        .map(|id| AccountSummary {
            id: AccountId::try_from(id).unwrap(),
            name: None,
        })
        .collect();
    let expected = accounts.clone();
    let (core, mut events) = Core::spawn(move || FakeBackend::with_accounts(accounts)).unwrap();
    let _startup = events.blocking_recv().unwrap();
    core.sender()
        .submit_blocking(Command::ListAccounts {
            request_id: RequestId(1),
        })
        .unwrap();
    assert_eq!(
        events.blocking_recv(),
        Some(Event::Accounts {
            request_id: RequestId(1),
            accounts: expected
        })
    );
    core.shutdown().unwrap();
}

#[test]
fn a_full_queue_says_busy_instead_of_blocking() {
    let (core, events) = Core::spawn(FakeBackend::new).unwrap();
    let sender = core.sender();
    // Nobody reads events, so the core stalls and the command queue fills up.
    let mut busy = None;
    for i in 0..10_000 {
        if let Err(err) = sender.try_submit(Command::Ping {
            request_id: RequestId(i),
        }) {
            busy = Some(err.into_event());
            break;
        }
    }
    let Some(Event::Error {
        code, request_id, ..
    }) = busy
    else {
        panic!("queue never filled: {busy:?}");
    };
    assert_eq!(code, ErrorCode::Busy);
    assert!(request_id.is_some());
    core.shutdown().unwrap();
    drop(events);
}

#[test]
fn after_shutdown_submits_say_unavailable() {
    let (core, _events) = Core::spawn(FakeBackend::new).unwrap();
    let sender = core.sender();
    core.shutdown().unwrap();
    let err = sender
        .try_submit(Command::Ping {
            request_id: RequestId(1),
        })
        .unwrap_err()
        .into_event();
    assert!(
        matches!(
            err,
            Event::Error {
                code: ErrorCode::Unavailable,
                ..
            }
        ),
        "{err:?}"
    );
}

/// Uses about `depth` × 64 KiB of stack, the way presage's deep futures do when a
/// message is decrypted in a debug build.
#[inline(never)]
fn deep(depth: u32) -> u8 {
    let frame = std::hint::black_box([depth.to_le_bytes()[0]; 64 * 1024]);
    if depth == 0 {
        return frame[0];
    }
    deep(depth - 1).wrapping_add(std::hint::black_box(frame[frame.len() - 1]))
}

#[test]
fn the_core_thread_has_room_for_deep_futures() {
    // 48 frames of at least 64 KiB (more in debug builds, which copy the buffer): far
    // past the default 2 MiB thread stack, well inside the core's.
    let (core, mut events) = Core::spawn(|| {
        std::hint::black_box(deep(48));
        FakeBackend::new()
    })
    .unwrap();
    assert!(matches!(
        events.blocking_recv(),
        Some(Event::StartupState { .. })
    ));
    core.shutdown().unwrap();
}

#[test]
fn a_stuck_blocking_call_does_not_hang_shutdown() {
    // A keyring call on macOS or Windows runs on the blocking pool and can't be
    // cancelled; dropping the runtime would wait for it forever.
    let (core, mut events) = Core::spawn(|| {
        drop(tokio::task::spawn_blocking(|| {
            std::thread::sleep(Duration::from_secs(3_600));
        }));
        FakeBackend::new()
    })
    .unwrap();
    let _startup = events.blocking_recv().unwrap();
    let started = Instant::now();
    core.shutdown().unwrap();
    assert!(
        started.elapsed() < lunfa_core::engine::RUNTIME_SHUTDOWN_LIMIT + Duration::from_secs(5),
        "shutdown took {:?}",
        started.elapsed()
    );
}

mod startup {
    use super::*;
    use lunfa_core::SendAllowList;
    use lunfa_core::Server;
    use lunfa_core::db::APP_DB_FILE;
    use lunfa_core::secrets::MemorySecretStore;
    use lunfa_core::startup::StartupPlan;

    fn accounts() -> Vec<AccountSummary> {
        vec![AccountSummary {
            id: AccountId::try_from("acc-1").unwrap(),
            name: None,
        }]
    }

    /// Starts a core with the keyring `store` over `dir`; returns the events up to ready.
    fn start(dir: &std::path::Path, store: MemorySecretStore) -> (Core, Vec<Event>) {
        let plan = StartupPlan {
            server: Server::Staging,
            server_dir: dir.to_owned(),
            store,
        };
        let (core, mut events) =
            Core::spawn_with_startup(SendAllowList::default(), Some(plan), || {
                FakeBackend::with_accounts(accounts())
            })
            .unwrap();
        let mut seen = Vec::new();
        loop {
            let event = events.blocking_recv().unwrap();
            let ready = matches!(
                event,
                Event::StartupState {
                    state: StartupState::Ready,
                    ..
                }
            );
            seen.push(event);
            if ready {
                return (core, seen);
            }
        }
    }

    fn states(events: &[Event]) -> Vec<StartupState> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::StartupState { state, .. } => Some(*state),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn startup_opens_each_account_s_database_with_its_keyring_key() {
        let dir = tempfile::tempdir().unwrap();
        let (core, events) = start(dir.path(), MemorySecretStore::new());
        assert_eq!(
            states(&events),
            [
                StartupState::Keyring,
                StartupState::OpenDatabase,
                StartupState::Ready
            ]
        );
        assert!(events.iter().all(|e| !matches!(e, Event::Error { .. })));
        assert!(dir.path().join("acc-1").join(APP_DB_FILE).exists());
        core.shutdown().unwrap();
    }

    #[test]
    fn a_database_whose_key_is_gone_is_reported_and_startup_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = start(dir.path(), MemorySecretStore::new());
        core.shutdown().unwrap();
        // Same files, empty keyring: the key is gone.
        let (core, events) = start(dir.path(), MemorySecretStore::new());
        let errors: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::Error {
                    request_id: None,
                    code,
                    message,
                } => Some((*code, message.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(errors.len(), 1, "{events:?}");
        assert_eq!(errors[0].0, ErrorCode::Backend);
        assert!(errors[0].1.contains("acc-1"), "{}", errors[0].1);
        assert!(errors[0].1.contains("has no key"), "{}", errors[0].1);
        assert_eq!(states(&events).last(), Some(&StartupState::Ready));
        core.shutdown().unwrap();
    }

    #[test]
    fn linking_opens_the_new_account_s_database() {
        let dir = tempfile::tempdir().unwrap();
        let plan = StartupPlan {
            server: Server::Staging,
            server_dir: dir.path().to_owned(),
            store: MemorySecretStore::new(),
        };
        let (core, mut events) =
            Core::spawn_with_startup(SendAllowList::default(), Some(plan), || {
                FakeBackend::with_accounts(accounts())
            })
            .unwrap();
        let sender = core.sender();
        sender
            .submit_blocking(Command::LinkDevice {
                request_id: RequestId(1),
                device_name: "test".into(),
                timeout_secs: 5,
            })
            .unwrap();
        // Commands run in order: the ping is answered after the new database opened.
        sender
            .submit_blocking(Command::Ping {
                request_id: RequestId(2),
            })
            .unwrap();
        let mut linked = None;
        loop {
            match events.blocking_recv().unwrap() {
                Event::Linked { account, .. } => linked = Some(account.id),
                Event::Pong { .. } => break,
                Event::Error { message, .. } => panic!("{message}"),
                _ => {}
            }
        }
        let account = linked.unwrap();
        assert_eq!(account.as_str(), "fake-2");
        assert!(dir.path().join("fake-2").join(APP_DB_FILE).exists());
        core.shutdown().unwrap();
    }
}
