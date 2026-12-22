//! Zero-copy Java class file parser with an ASM-style tree API and writer.
//!
//! Two layers:
//!
//! * [`ClassFile`] — a structural view that only records where things are.
//!   Nothing is decoded or copied; use it to cheaply inspect a class (name,
//!   super class, members) before deciding whether to transform it.
//! * [`ClassNode`] — a tree modelled after ObjectWeb ASM's `tree` package.
//!   Method bodies are lists of [`Insn`]s where branch targets, exception
//!   ranges, line numbers, local variable ranges and stack map frames refer
//!   to [`Label`]s instead of byte offsets, so code can be edited freely and
//!   written back with [`ClassNode::to_bytes`]. All names, descriptors and
//!   string constants are [`JStr`]s that borrow the input buffer.
//!
//! New classes and code are generated with [`ClassBuilder`] and
//! [`CodeBuilder`]; stack map frames, `max_stack` and `max_locals` are
//! computed from scratch by [`ClassNode::compute_frames`] or
//! [`WriteOptions::frames`], given a [`ClassHierarchy`].
//!
//! ```no_run
//! use patchit_classfile::{ClassNode, Insn, Opcode};
//!
//! # fn main() -> patchit_classfile::Result<()> {
//! let bytes = std::fs::read("Foo.class").unwrap();
//! let mut class = ClassNode::parse(&bytes)?;
//! let method = class.method_mut("run", "()V").unwrap();
//! let code = method.code.as_mut().unwrap();
//! // Insert `System.out.println("hi")` at the start of the method.
//! let at = code.insns.iter().position(|i| !i.is_pseudo()).unwrap();
//! code.insns.splice(at..at, [
//!     Insn::Field { op: Opcode::Getstatic, owner: "java/lang/System".into(), name: "out".into(), desc: "Ljava/io/PrintStream;".into() },
//!     Insn::Ldc(patchit_classfile::Constant::String("hi".into())),
//!     Insn::Method { op: Opcode::Invokevirtual, owner: "java/io/PrintStream".into(), name: "println".into(), desc: "(Ljava/lang/String;)V".into(), interface: false },
//! ]);
//! method.compute_maxs()?;
//! let out = class.to_bytes()?;
//! # Ok(()) }
//! ```

mod access;
mod build;
mod cursor;
pub mod descriptor;
mod error;
mod frames;
pub mod hierarchy;
pub mod jstr;
mod maxs;
pub mod opcode;
pub mod pool;
pub mod raw;
mod read;
mod tree;
mod write;

pub use access::AccessFlags;
pub use build::{ClassBuilder, CodeBuilder, java_version};
pub use error::{Error, Result};
pub use frames::{SlotTypes, compute_frames};
pub use hierarchy::{ClassHierarchy, ClassHierarchyExt, Hierarchy};
pub use jstr::JStr;
pub use maxs::compute_maxs;
pub use opcode::Opcode;
pub use pool::ConstantPool;
pub use raw::ClassFile;
pub use read::ParseOptions;
pub use tree::*;
pub use write::WriteOptions;
