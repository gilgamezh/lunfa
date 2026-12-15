//! What may reach the logs.
//!
//! Lunfa's own code never logs message text, phone numbers or keys
//! (`research/rust-best-practices.md` §8). The libraries under it are not as careful:
//! libsignal-service logs whole message bodies at `debug` and `trace` (for example
//! `src/sender.rs`, "not syncing to self", at rev bd40cb4). So the binaries pass every
//! log event through [`may_log`]: Lunfa's own crates at any level the user asks for,
//! everything else at `info` or above only.
//!
//! The binaries also keep this run's newest lines in memory ([`memory_layer`]), for the
//! startup screen's Show log ([`Command::GetLog`](crate::Command::GetLog)). Nothing is
//! written to disk for it.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use tracing::{Level, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::registry::LookupSpan;

use crate::api::LOG_LINES_MAX;

/// This run's newest log lines, oldest first, at most [`LOG_LINES_MAX`].
static LINES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Whether an event or span may be logged, whatever level the user asked for.
///
/// ```
/// use tracing::Level;
/// // Lunfa's crates log at any level; libraries only at info and above.
/// assert!(lunfa_core::logging::target_may_log("lunfa_presage", Level::TRACE));
/// assert!(!lunfa_core::logging::target_may_log("libsignal_service::sender", Level::DEBUG));
/// assert!(lunfa_core::logging::target_may_log("presage::manager", Level::WARN));
/// ```
#[must_use]
pub fn may_log(metadata: &Metadata<'_>) -> bool {
    target_may_log(metadata.target(), *metadata.level())
}

/// [`may_log`] for a target and level.
#[must_use]
pub fn target_may_log(target: &str, level: Level) -> bool {
    is_lunfa(target) || level <= Level::INFO
}

fn is_lunfa(target: &str) -> bool {
    let krate = target.split("::").next().unwrap_or(target);
    krate == "lunfa" || krate.starts_with("lunfa_")
}

/// A layer that keeps the newest [`LOG_LINES_MAX`] lines at `info` and above in memory,
/// for [`recent_lines`]. Add it next to the [`may_log`] filter, which applies to it too.
///
/// ```
/// use tracing_subscriber::layer::SubscriberExt as _;
///
/// let subscriber = tracing_subscriber::registry()
///     .with(tracing_subscriber::filter::filter_fn(lunfa_core::logging::may_log))
///     .with(lunfa_core::logging::memory_layer());
/// tracing::subscriber::with_default(subscriber, || tracing::info!("kept in memory"));
/// let lines = lunfa_core::logging::recent_lines(10);
/// assert!(lines.iter().any(|line| line.ends_with("kept in memory")));
/// ```
#[must_use]
pub fn memory_layer<S>() -> impl Layer<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(|| LineWriter(Vec::new()))
        .with_filter(LevelFilter::INFO)
}

/// The newest `limit` lines kept by [`memory_layer`], oldest first. Empty when no
/// memory layer is installed.
#[must_use]
pub fn recent_lines(limit: usize) -> Vec<String> {
    let lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    let skip = lines.len().saturating_sub(limit);
    lines.iter().skip(skip).cloned().collect()
}

/// Collects one formatted event and keeps its lines when dropped.
struct LineWriter(Vec<u8>);

impl std::io::Write for LineWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for LineWriter {
    fn drop(&mut self) {
        keep(&String::from_utf8_lossy(&self.0));
    }
}

fn keep(text: &str) {
    let max = usize::try_from(LOG_LINES_MAX).unwrap_or(usize::MAX);
    let mut lines = LINES.lock().unwrap_or_else(PoisonError::into_inner);
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        if lines.len() >= max {
            lines.pop_front();
        }
        lines.push_back(line.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_log_keeps_the_newest_lines_only() {
        let max = usize::try_from(LOG_LINES_MAX).unwrap();
        for i in 0..max + 5 {
            keep(&format!("test-line {i}\n"));
        }
        let lines = recent_lines(max * 2);
        assert_eq!(lines.len(), max);
        let last = recent_lines(1);
        assert_eq!(last, [format!("test-line {}", max + 4)]);
    }

    #[test]
    fn only_lunfa_crates_log_below_info() {
        for target in ["lunfa_core", "lunfa_core::engine", "lunfa_cli", "lunfa"] {
            assert!(target_may_log(target, Level::TRACE), "{target}");
        }
        for target in ["presage", "libsignal_service::sender", "lunfafake", "tokio"] {
            assert!(!target_may_log(target, Level::DEBUG), "{target}");
            assert!(target_may_log(target, Level::INFO), "{target}");
            assert!(target_may_log(target, Level::ERROR), "{target}");
        }
    }
}
