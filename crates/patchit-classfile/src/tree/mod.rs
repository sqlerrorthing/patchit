//! ASM-style tree representation of a class.

pub(crate) mod insn;

use crate::access::AccessFlags;
use crate::jstr::JStr;
use crate::pool::ConstantPool;
use std::borrow::Cow;

pub use insn::*;

/// An attribute that is kept as raw bytes.
///
/// Attributes that the tree does not model (annotations, `Record`,
/// `Module`, `SourceDebugExtension`, custom attributes, ...) are stored as
/// they appear in the file. Constant pool indices inside them stay valid
/// because the writer keeps the original constant pool (see
/// [`ClassNode`]). Do not move raw attributes between classes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribute<'a> {
    pub name: JStr<'a>,
    pub data: Cow<'a, [u8]>,
}

/// An `InnerClasses` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnerClass<'a> {
    pub name: JStr<'a>,
    pub outer_name: Option<JStr<'a>>,
    pub inner_name: Option<JStr<'a>>,
    pub access: AccessFlags,
}

/// The `EnclosingMethod` attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnclosingMethod<'a> {
    pub owner: JStr<'a>,
    /// `None` when the class is enclosed by an initializer.
    pub method: Option<(JStr<'a>, JStr<'a>)>,
}

/// A class, in a form that is convenient to inspect and modify.
///
/// Strings borrow the input buffer (`'a`). Unknown attributes are kept raw.
///
/// When a node is created by [`ClassNode::parse`], it remembers the original
/// constant pool and bootstrap methods; [`ClassNode::to_bytes`] starts the
/// new pool from a verbatim copy of the old one (like ASM's
/// `ClassWriter(ClassReader, ...)`), which keeps raw attributes valid and
/// makes writing an unmodified class cheap.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassNode<'a> {
    pub minor_version: u16,
    pub major_version: u16,
    pub access: AccessFlags,
    /// Internal name, e.g. `com/example/Foo`.
    pub name: JStr<'a>,
    /// `None` only for `java/lang/Object` and `module-info`.
    pub super_name: Option<JStr<'a>>,
    pub interfaces: Vec<JStr<'a>>,
    pub signature: Option<JStr<'a>>,
    pub source_file: Option<JStr<'a>>,
    pub inner_classes: Vec<InnerClass<'a>>,
    pub enclosing_method: Option<EnclosingMethod<'a>>,
    pub nest_host: Option<JStr<'a>>,
    pub nest_members: Vec<JStr<'a>>,
    pub permitted_subclasses: Vec<JStr<'a>>,
    pub fields: Vec<FieldNode<'a>>,
    pub methods: Vec<MethodNode<'a>>,
    /// Other class attributes, raw.
    pub attributes: Vec<Attribute<'a>>,
    pub(crate) origin: Origin<'a>,
}

/// A field.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldNode<'a> {
    pub access: AccessFlags,
    pub name: JStr<'a>,
    pub desc: JStr<'a>,
    pub signature: Option<JStr<'a>>,
    /// Value of the `ConstantValue` attribute.
    pub constant_value: Option<Constant<'a>>,
    pub attributes: Vec<Attribute<'a>>,
}

/// A method.
#[derive(Debug, Clone, PartialEq)]
pub struct MethodNode<'a> {
    pub access: AccessFlags,
    pub name: JStr<'a>,
    pub desc: JStr<'a>,
    pub signature: Option<JStr<'a>>,
    /// Internal names from the `Exceptions` attribute.
    pub exceptions: Vec<JStr<'a>>,
    /// `None` for abstract and native methods.
    pub code: Option<Code<'a>>,
    pub attributes: Vec<Attribute<'a>>,
}

/// The body of a method.
#[derive(Debug, Clone, PartialEq)]
pub struct Code<'a> {
    pub max_stack: u16,
    pub max_locals: u16,
    pub insns: Vec<Insn<'a>>,
    pub try_catch_blocks: Vec<TryCatchBlock<'a>>,
    pub local_variables: Vec<LocalVariable<'a>>,
    /// Other `Code` attributes, raw. Note that bytecode offsets inside them
    /// (e.g. in `RuntimeVisibleTypeAnnotations`) are **not** remapped when
    /// the instructions change.
    pub attributes: Vec<Attribute<'a>>,
    pub(crate) next_label: u32,
}

impl<'a> Code<'a> {
    /// An empty method body.
    pub fn new() -> Self {
        Code {
            max_stack: 0,
            max_locals: 0,
            insns: Vec::new(),
            try_catch_blocks: Vec::new(),
            local_variables: Vec::new(),
            attributes: Vec::new(),
            next_label: 0,
        }
    }

    /// Allocates a fresh label (not yet placed).
    pub fn new_label(&mut self) -> Label {
        let l = Label(self.next_label);
        self.next_label += 1;
        l
    }

    /// Index in [`insns`](Self::insns) of the `Insn::Label` that places `label`.
    pub fn label_position(&self, label: Label) -> Option<usize> {
        self.insns
            .iter()
            .position(|i| matches!(i, Insn::Label(l) if *l == label))
    }

    /// Iterates over real instructions only (skips labels, line numbers and
    /// frames), with their index in [`insns`](Self::insns).
    pub fn real_insns(&self) -> impl Iterator<Item = (usize, &Insn<'a>)> {
        self.insns
            .iter()
            .enumerate()
            .filter(|(_, i)| !i.is_pseudo())
    }

    /// Copies borrowed strings. Raw attributes are left out, as they refer
    /// to the constant pool of the class.
    pub fn into_owned(self) -> Code<'static> {
        Code {
            max_stack: self.max_stack,
            max_locals: self.max_locals,
            insns: self.insns.into_iter().map(Insn::into_owned).collect(),
            try_catch_blocks: self
                .try_catch_blocks
                .into_iter()
                .map(|t| TryCatchBlock {
                    start: t.start,
                    end: t.end,
                    handler: t.handler,
                    catch_type: t.catch_type.map(JStr::into_owned),
                })
                .collect(),
            local_variables: self
                .local_variables
                .into_iter()
                .map(|v| LocalVariable {
                    name: v.name.into_owned(),
                    desc: v.desc.into_owned(),
                    signature: v.signature.map(JStr::into_owned),
                    start: v.start,
                    end: v.end,
                    index: v.index,
                })
                .collect(),
            attributes: Vec::new(),
            next_label: self.next_label,
        }
    }

    /// Inserts `insns` at `index`, giving every label they use a fresh id
    /// so they can't clash with this method's labels. Use it to splice code
    /// taken from another method. Returns the number of inserted elements.
    pub fn insert_relabeled(&mut self, index: usize, mut insns: Vec<Insn<'a>>) -> usize {
        let mut map = std::collections::HashMap::new();
        let mut next = self.next_label;
        for insn in &mut insns {
            insn.labels_mut(|l| {
                *l = *map.entry(*l).or_insert_with(|| {
                    let n = Label(next);
                    next += 1;
                    n
                });
            });
        }
        self.next_label = next;
        let n = insns.len();
        self.insns.splice(index..index, insns);
        n
    }
}

impl Default for Code<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ClassNode<'a> {
    /// A new, empty class with no original constant pool.
    pub fn new(name: impl Into<JStr<'a>>, super_name: Option<JStr<'a>>) -> Self {
        ClassNode {
            minor_version: 0,
            major_version: 52,
            access: AccessFlags::PUBLIC | AccessFlags::SUPER,
            name: name.into(),
            super_name,
            interfaces: Vec::new(),
            signature: None,
            source_file: None,
            inner_classes: Vec::new(),
            enclosing_method: None,
            nest_host: None,
            nest_members: Vec::new(),
            permitted_subclasses: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            attributes: Vec::new(),
            origin: Origin::default(),
        }
    }

    /// Finds a method by name and descriptor.
    pub fn method(&self, name: &str, desc: &str) -> Option<&MethodNode<'a>> {
        self.methods
            .iter()
            .find(|m| m.name == name && m.desc == desc)
    }

    /// Finds a method by name and descriptor, mutably.
    pub fn method_mut(&mut self, name: &str, desc: &str) -> Option<&mut MethodNode<'a>> {
        self.methods
            .iter_mut()
            .find(|m| m.name == name && m.desc == desc)
    }

    /// Finds a field by name.
    pub fn field(&self, name: &str) -> Option<&FieldNode<'a>> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// The constant pool of the class file this node was read from, to
    /// decode raw attributes.
    pub fn original_pool(&self) -> Option<&ConstantPool<'a>> {
        self.origin.pool.as_ref()
    }

    /// Forgets the original constant pool, so the writer builds a fresh,
    /// compact one. Raw attributes that reference the pool (annotations,
    /// `Record`, ...) are dropped, because their indices would be invalid.
    pub fn discard_original_pool(&mut self) {
        if self.origin.pool.is_none() {
            return;
        }
        self.origin = Origin::default();
        let keep = |a: &Attribute<'_>| crate::write::attribute_is_pool_free(a);
        self.attributes.retain(keep);
        for f in &mut self.fields {
            f.attributes.retain(keep);
        }
        for m in &mut self.methods {
            m.attributes.retain(keep);
            if let Some(code) = &mut m.code {
                code.attributes.retain(keep);
            }
        }
    }
}

/// The constant pool and bootstrap methods of the class a node was read
/// from. Ignored by `PartialEq`.
#[derive(Debug, Clone, Default)]
pub(crate) struct Origin<'a> {
    pub pool: Option<ConstantPool<'a>>,
    /// Raw `BootstrapMethods` attribute body.
    pub bootstrap_methods: Option<&'a [u8]>,
}

impl PartialEq for Origin<'_> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
