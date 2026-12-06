//! The core thread end to end: startup event, every registry command answered once,
//! errors carried back, clean shutdown.

#![cfg(test)]

use lunfa_core::{
    AccountId, AccountSummary, Command, Core, ErrorCode, Event, FakeBackend, RequestId,
    StartupState, registry,
};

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
    let (core, mut events) = Core::spawn(FakeBackend::new).unwrap();
    let sender = core.sender();
    let _startup = events.blocking_recv().unwrap();

    for (n, info) in registry().enumerate() {
        let id = RequestId(u64::try_from(n).unwrap() + 100);
        sender.submit_blocking(info.kind.example(id)).unwrap();
        let answer = events.blocking_recv().unwrap();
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
    assert_eq!(
        events.blocking_recv(),
        None,
        "no extra events after the answers"
    );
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
        if let Err(event) = sender.try_submit(Command::Ping {
            request_id: RequestId(i),
        }) {
            busy = Some(event);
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
        .unwrap_err();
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
