use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    /// A line that does not fit the format.
    #[error("{format} line {line}: {msg}")]
    Syntax {
        format: &'static str,
        line: usize,
        msg: String,
    },
    #[error("could not detect the mappings format")]
    UnknownFormat,
    #[error("no namespace `{0}` (have: {1})")]
    NoNamespace(String, String),
    #[error("mappings have no namespace in common ({0} / {1})")]
    NoSharedNamespace(String, String),
    #[error("duplicate namespace `{0}`")]
    DuplicateNamespace(String),
    #[error("bad descriptor `{0}`")]
    BadDescriptor(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Error {
    pub(crate) fn syntax(format: &'static str, line: usize, msg: impl Into<String>) -> Self {
        Error::Syntax {
            format,
            line,
            msg: msg.into(),
        }
    }
}
