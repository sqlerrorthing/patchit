/// Errors produced while reading or writing a class file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The input ended before a structure was complete.
    #[error("unexpected end of data at offset {offset}")]
    UnexpectedEof { offset: usize },
    /// The file does not start with `0xCAFEBABE`.
    #[error("bad magic 0x{0:08X}")]
    BadMagic(u32),
    /// A constant pool index is zero, out of range or points into the
    /// second slot of a `long`/`double`.
    #[error("bad constant pool index {0}")]
    BadConstantIndex(u16),
    /// An unknown constant pool tag.
    #[error("unknown constant pool tag {tag} at index {index}")]
    BadConstantTag { index: u16, tag: u8 },
    /// A constant pool entry has a different type than the one required.
    #[error("constant pool entry {index} is not a {expected}")]
    WrongConstantType { index: u16, expected: &'static str },
    /// An unknown or misplaced opcode inside a `Code` attribute.
    #[error("bad opcode 0x{opcode:02X} at bytecode offset {offset}")]
    BadOpcode { offset: u32, opcode: u8 },
    /// A branch, exception range, frame or debug entry points outside the
    /// code or into the middle of an instruction.
    #[error("bad bytecode offset {offset}")]
    BadCodeOffset { offset: u32 },
    /// An attribute is malformed.
    #[error("malformed {name} attribute")]
    BadAttribute { name: &'static str },
    /// A field or method descriptor is malformed.
    #[error("malformed descriptor")]
    BadDescriptor,
    /// Other structural problems.
    #[error("malformed class file: {0}")]
    Malformed(&'static str),

    /// The constant pool would exceed 65535 entries.
    #[error("constant pool exceeds 65535 entries")]
    TooManyConstants,
    /// The bytecode of a method would exceed 65535 bytes.
    #[error("method code exceeds 65535 bytes")]
    CodeTooLarge,
    /// A label used by an instruction was never placed in the instruction list.
    #[error("label L{0} is used but never placed")]
    UnplacedLabel(u32),
    /// A conditional jump does not fit into 16 bits in a method that has
    /// stack map frames; widening it would require frame computation.
    #[error("conditional jump offset does not fit in 16 bits and the method has stack map frames")]
    JumpTooFar,
    /// Frame computation failed at the given index of the instruction list.
    #[error("cannot compute frames at instruction {insn}: {reason}")]
    Frames { insn: usize, reason: &'static str },
    /// Frame computation needed the super class of a class that the
    /// [`ClassHierarchy`](crate::hierarchy::ClassHierarchy) doesn't know.
    #[error("class {0} is not in the class hierarchy")]
    UnknownClass(String),
    /// An instruction carries an opcode that does not belong to its kind.
    #[error("invalid instruction: {0}")]
    InvalidInstruction(&'static str),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
