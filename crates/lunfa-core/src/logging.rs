//! What may reach the logs.
//!
//! Lunfa's own code never logs message text, phone numbers or keys
//! (`research/rust-best-practices.md` §8). The libraries under it are not as careful:
//! libsignal-service logs whole message bodies at `debug` and `trace` (for example
//! `src/sender.rs`, "not syncing to self", at rev bd40cb4). So the binaries pass every
//! log event through [`may_log`]: Lunfa's own crates at any level the user asks for,
//! everything else at `info` or above only.

use tracing::{Level, Metadata};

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

#[cfg(test)]
mod tests {
    use super::*;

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
