//! Runs the real `lunfa-cli` binary, the way an agent or a script would.

#![cfg(test)]

use std::io::Write;
use std::process::{Command, Stdio};

fn run(args: &[&str], stdin: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lunfa-cli"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LUNFA_LOG", "off")
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn info() {
    insta::assert_snapshot!(run(&["info"], ""));
}

#[test]
fn commands_table() {
    insta::assert_snapshot!(run(&["commands"], ""));
}

#[test]
fn commands_json_examples_are_accepted_by_session() {
    let list: serde_json::Value = serde_json::from_str(&run(&["commands", "--json"], "")).unwrap();
    let list = list.as_array().unwrap();
    assert!(!list.is_empty());

    // Feed every example back through a session: each must be answered by its reply.
    let input: String = list.iter().map(|c| format!("{}\n", c["example"])).collect();
    let output = run(&["session"], &input);
    let events: Vec<serde_json::Value> = output
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        events.len(),
        list.len() + 1,
        "startup event plus one answer each"
    );
    for (command, event) in list.iter().zip(&events[1..]) {
        assert_eq!(
            event["type"], command["reply"],
            "{} -> {}",
            command["name"], event
        );
        assert_eq!(event["request_id"], command["example"]["request_id"]);
    }
}

#[test]
fn session_transcript() {
    let input = r#"{"type":"ping","request_id":1}
{"type":"get_info","request_id":2}

{"type":"list_accounts","request_id":3}
{"type":"fly","request_id":4}
not json
{"type":"ping","request_id":5,"extra":true}
{"type":"get_startup_state","request_id":6}
"#;
    insta::assert_snapshot!(run(&["session"], input));
}

#[test]
fn session_with_no_input_still_reports_startup() {
    let out = run(&["session"], "");
    assert_eq!(
        out,
        "{\"type\":\"startup_state\",\"request_id\":null,\"state\":\"ready\"}\n"
    );
}
