use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{path}: {msg}")]
    Jar { path: String, msg: String },
    #[error("{path}: {source}")]
    Class {
        path: String,
        source: patchit_classfile::Error,
    },
    #[error("mappings: {0}")]
    Mappings(#[from] patchit_mappings::Error),
    #[error("{path}: {source}")]
    MappingsFile {
        path: String,
        source: patchit_mappings::Error,
    },
    /// More than one feature-gated mapping set is enabled.
    #[error("mapping sets {0} are enabled at the same time; enable at most one of these features")]
    ConflictingMappingSets(String),
    #[error("no inputs: add a jar or a directory of classes")]
    NoInputs,
    #[error("{0}")]
    Other(String),
}
