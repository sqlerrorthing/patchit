use std::fmt;

/// Errors produced while reading or writing a class file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The input ended before a structure was complete.
    UnexpectedEof { offset: usize },
    /// The file does not start with `0xCAFEBABE`.
    BadMagic(u32),
    /// A constant pool index is zero, out of range or points into the
    /// second slot of a `long`/`double`.
    BadConstantIndex(u16),
    /// An unknown constant pool tag.
    BadConstantTag { index: u16, tag: u8 },
    /// A constant pool entry has a different type than the one required.
    WrongConstantType { index: u16, expected: &'static str },
    /// An unknown or misplaced opcode inside a `Code` attribute.
    BadOpcode { offset: u32, opcode: u8 },
    /// A branch, exception range, frame or debug entry points outside the
    /// code or into the middle of an instruction.
    BadCodeOffset { offset: u32 },
    /// An attribute is malformed.
    BadAttribute { name: &'static str },
    /// A field or method descriptor is malformed.
    BadDescriptor,
    /// Other structural problems.
    Malformed(&'static str),

    /// The constant pool would exceed 65535 entries.
    TooManyConstants,
    /// The bytecode of a method would exceed 65535 bytes.
    CodeTooLarge,
    /// A label used by an instruction was never placed in the instruction list.
    UnplacedLabel(u32),
    /// A conditional jump does not fit into 16 bits in a method that has
    /// stack map frames; widening it would require frame computation.
    JumpTooFar,
    /// An instruction carries an opcode that does not belong to its kind.
    InvalidInstruction(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnexpectedEof { offset } => write!(f, "unexpected end of data at offset {offset}"),
            Error::BadMagic(m) => write!(f, "bad magic 0x{m:08X}"),
            Error::BadConstantIndex(i) => write!(f, "bad constant pool index {i}"),
            Error::BadConstantTag { index, tag } => {
                write!(f, "unknown constant pool tag {tag} at index {index}")
            }
            Error::WrongConstantType { index, expected } => {
                write!(f, "constant pool entry {index} is not a {expected}")
            }
            Error::BadOpcode { offset, opcode } => {
                write!(f, "bad opcode 0x{opcode:02X} at bytecode offset {offset}")
            }
            Error::BadCodeOffset { offset } => write!(f, "bad bytecode offset {offset}"),
            Error::BadAttribute { name } => write!(f, "malformed {name} attribute"),
            Error::BadDescriptor => f.write_str("malformed descriptor"),
            Error::Malformed(what) => write!(f, "malformed class file: {what}"),
            Error::TooManyConstants => f.write_str("constant pool exceeds 65535 entries"),
            Error::CodeTooLarge => f.write_str("method code exceeds 65535 bytes"),
            Error::UnplacedLabel(l) => write!(f, "label L{l} is used but never placed"),
            Error::JumpTooFar => f.write_str(
                "conditional jump offset does not fit in 16 bits and the method has stack map frames",
            ),
            Error::InvalidInstruction(what) => write!(f, "invalid instruction: {what}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T, E = Error> = std::result::Result<T, E>;
