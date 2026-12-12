use std::fmt;

/// Errors of handlers and of setting mixins up.
///
/// A handler that returns `Err` makes the patched method throw a
/// `java.lang.RuntimeException` with the error's message, unless a Java
/// exception is already pending (e.g. thrown by a Java method the handler
/// called), which then propagates as is.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Jni(#[from] jni::errors::Error),
    #[error(transparent)]
    Inject(#[from] patchit_inject::Error),
    /// A native method whose descriptor differs from its handler's.
    #[error(
        "handler {handler} has descriptor {handler_desc}, but {class}.{method} needs {method_desc}"
    )]
    DescriptorMismatch {
        handler: String,
        handler_desc: String,
        class: String,
        method: String,
        method_desc: String,
    },
    /// A native method whose handler is not part of the [`Mixins`](crate::Mixins).
    #[error("no handler {0} is registered")]
    UnknownHandler(String),
    #[error("{0}")]
    Msg(String),
}

impl Error {
    /// An error with a message, thrown to Java as a `RuntimeException`.
    pub fn msg(msg: impl fmt::Display) -> Self {
        Error::Msg(msg.to_string())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
