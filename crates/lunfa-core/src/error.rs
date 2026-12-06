//! Errors from starting and stopping the core.

/// Failure to start or stop the core thread.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CoreError {
    /// The tokio runtime could not be built.
    #[error("could not build the core runtime")]
    Runtime(#[source] std::io::Error),
    /// The OS refused to start the core thread.
    #[error("could not start the core thread")]
    Thread(#[source] std::io::Error),
    /// The core thread panicked. This is a bug.
    #[error("the core thread panicked")]
    Panicked,
}
