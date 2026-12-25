//! Errors of the injector.

use std::fmt;

/// Where an error happened: which patch, injection and target method.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Location {
    pub class: String,
    pub patch: Option<String>,
    pub injection: Option<String>,
    /// `name` + descriptor of the target method.
    pub method: Option<String>,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.class)?;
        if let Some(m) = &self.method {
            write!(f, ".{m}")?;
        }
        if let Some(p) = &self.patch {
            write!(f, " (patch {p}")?;
            if let Some(i) = &self.injection {
                write!(f, ", injection {i}")?;
            }
            write!(f, ")")?;
        }
        Ok(())
    }
}

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Reading or writing the class failed.
    #[error(transparent)]
    ClassFile(#[from] patchit_classfile::Error),
    /// A member reference string (`Lfoo/Bar;baz(I)V`) is malformed.
    #[error("malformed member reference {0:?}")]
    BadReference(String),
    /// An injection point name is not registered.
    #[error("unknown injection point {0:?}")]
    UnknownPoint(String),
    /// An injection point got an argument it does not understand or lacks
    /// a required one.
    #[error("bad arguments for injection point {point}: {reason}")]
    BadPointArgs { point: String, reason: String },
    /// Fewer injections than `require` succeeded.
    #[error("expected at least {required} injection(s), found {found}")]
    NotEnoughTargets { required: usize, found: usize },
    /// Fewer injections than `require` succeeded, because another tool,
    /// such as a mixin of the original Mixin, took out instructions they
    /// need.
    #[error("expected at least {required} injection(s), found {found}: {reason}")]
    Removed {
        required: usize,
        found: usize,
        reason: String,
    },
    /// More injections than `allow` were found.
    #[error("at most {allowed} injection(s) allowed, found {found}")]
    TooManyTargets { allowed: usize, found: usize },
    /// The point shift moved before the first or past the last instruction.
    #[error("shifted injection point falls outside the method")]
    ShiftOutOfRange,
    /// Two injectors want to replace the same instruction.
    #[error("instruction is already replaced by another injection")]
    Conflict,
    /// A new field or method would have to be added, but the class is
    /// already loaded and only its method bodies may change.
    #[error("cannot add or change member {0} when retransforming a loaded class")]
    SchemaChange(String),
    /// The target instruction is not one the injector can work with.
    #[error("{injector} cannot inject at {insn}")]
    UnsupportedTarget { injector: String, insn: String },
    /// The handler's own descriptor (see
    /// [`Patch::native`](crate::Patch::native)) is not the one the injector
    /// calls it with.
    #[error("handler {handler} has descriptor {found}, but {required} is needed here")]
    HandlerMismatch {
        handler: String,
        found: String,
        required: String,
    },
    /// The injector does not support the target method.
    #[error("{0}")]
    Unsupported(String),
}

/// An error with the place where it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKind,
    pub location: Box<Location>,
}

impl Error {
    pub fn new(kind: impl Into<ErrorKind>) -> Self {
        Error {
            kind: kind.into(),
            location: Box::default(),
        }
    }

    /// An error raised by a custom injector or injection point.
    pub fn custom(message: impl Into<String>) -> Self {
        Error::new(ErrorKind::Unsupported(message.into()))
    }

    pub(crate) fn fill(mut self, loc: &Location) -> Self {
        let l = &mut self.location;
        if l.class.is_empty() {
            l.class.clone_from(&loc.class);
        }
        if l.patch.is_none() {
            l.patch.clone_from(&loc.patch);
        }
        if l.injection.is_none() {
            l.injection.clone_from(&loc.injection);
        }
        if l.method.is_none() {
            l.method.clone_from(&loc.method);
        }
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.location.class.is_empty() {
            write!(f, "{}", self.kind)
        } else {
            write!(f, "{}: {}", self.location, self.kind)
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ErrorKind::ClassFile(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ErrorKind> for Error {
    fn from(kind: ErrorKind) -> Self {
        Error::new(kind)
    }
}

impl From<patchit_classfile::Error> for Error {
    fn from(e: patchit_classfile::Error) -> Self {
        Error::new(ErrorKind::ClassFile(e))
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
