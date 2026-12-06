//! The JSON-lines wire format shared by `lunfa-cli session`, tests and (later) the MCP
//! server: one [`Command`] per input line, one [`Event`] per output line.
//!
//! Input is untrusted: it may come from a script, an agent or a stranger's message pasted
//! into one. Decoding never panics, bounds the line length before parsing, and turns every
//! failure into an [`Event::Error`] the caller can print.

use crate::api::{Command, ErrorCode, Event};
use crate::ids::RequestId;

/// The longest input line accepted, in bytes.
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// Why a line is not a command.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DecodeError {
    /// The request id, if the line had a readable one, so the caller can match the error.
    pub request_id: Option<RequestId>,
    /// [`ErrorCode::InvalidCommand`] or [`ErrorCode::TooLarge`].
    pub code: ErrorCode,
    /// For people.
    pub message: String,
}

impl DecodeError {
    /// The error as an event, ready to send back.
    #[must_use]
    pub fn into_event(self) -> Event {
        Event::Error {
            request_id: self.request_id,
            code: self.code,
            message: self.message,
        }
    }
}

/// Reads one command from one line of JSON.
///
/// ```
/// use lunfa_core::session::decode_command;
/// use lunfa_core::{Command, ErrorCode, RequestId};
///
/// let cmd = decode_command(r#"{"type":"ping","request_id":1}"#)?;
/// assert_eq!(cmd, Command::Ping { request_id: RequestId(1) });
///
/// let err = decode_command(r#"{"type":"fly","request_id":2}"#).unwrap_err();
/// assert_eq!(err.code, ErrorCode::InvalidCommand);
/// assert_eq!(err.request_id, Some(RequestId(2)));
/// # Ok::<(), lunfa_core::session::DecodeError>(())
/// ```
///
/// # Errors
///
/// Returns [`DecodeError`] if the line is too long or is not a valid command. Its message
/// may quote the caller's own input back to them, so it must not be logged.
pub fn decode_command(line: &str) -> Result<Command, DecodeError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(DecodeError {
            request_id: None,
            code: ErrorCode::TooLarge,
            message: format!(
                "line is {} bytes; the limit is {MAX_LINE_BYTES}",
                line.len()
            ),
        });
    }
    serde_json::from_str(line).map_err(|err| DecodeError {
        request_id: salvage_request_id(line),
        code: ErrorCode::InvalidCommand,
        message: format!("not a valid command: {err}"),
    })
}

/// Best effort: the `request_id` of a line that is JSON but not a valid command.
fn salvage_request_id(line: &str) -> Option<RequestId> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    value.get("request_id")?.as_u64().map(RequestId)
}

/// Writes one event as one line of JSON, without the newline.
#[must_use]
pub fn encode_event(event: &Event) -> String {
    match serde_json::to_string(event) {
        Ok(line) => line,
        // Not reachable with today's types (no maps with non-string keys, no failing
        // Serialize impls), but if it ever happens the caller still gets valid JSON.
        Err(err) => {
            tracing::error!(error = %err, "could not encode an event");
            String::from(
                r#"{"type":"error","request_id":null,"code":"backend","message":"could not encode event"}"#,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_long_lines_are_refused_before_parsing() {
        let line = format!(
            r#"{{"type":"ping","request_id":1,"pad":"{}"}}"#,
            "x".repeat(MAX_LINE_BYTES)
        );
        let err = decode_command(&line).unwrap_err();
        assert_eq!(err.code, ErrorCode::TooLarge);
        assert_eq!(err.request_id, None);
    }

    #[test]
    fn garbage_is_an_invalid_command_without_id() {
        let err = decode_command("not json").unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidCommand);
        assert_eq!(err.request_id, None);
    }

    #[test]
    fn encoded_events_decode_back() {
        let ev = Event::Error {
            request_id: Some(RequestId(9)),
            code: ErrorCode::Busy,
            message: "x".into(),
        };
        let back: Event = serde_json::from_str(&encode_event(&ev)).unwrap();
        assert_eq!(back, ev);
    }
}
