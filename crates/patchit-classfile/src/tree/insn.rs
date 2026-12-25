//! Instructions, labels and constants of the tree API.

use crate::jstr::JStr;
use crate::opcode::Opcode;

/// A position in a method's instruction list.
///
/// Labels replace raw bytecode offsets: branch targets, exception ranges,
/// line numbers, local variable ranges and `uninitialized` frame entries all
/// refer to labels, so instructions can be inserted and removed freely. A
/// label is *placed* by an [`Insn::Label`] in [`Code::insns`](crate::Code).
///
/// Labels are plain ids, unique within one [`Code`](crate::Code); create new
/// ones with [`Code::new_label`](crate::Code::new_label).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Label(pub(crate) u32);

impl Label {
    #[inline]
    pub const fn id(self) -> u32 {
        self.0
    }

    #[inline]
    pub const fn from_id(id: u32) -> Self {
        Label(id)
    }
}

impl std::fmt::Display for Label {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "L{}", self.0)
    }
}

/// Kinds of method handles (`CONSTANT_MethodHandle.reference_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HandleKind {
    GetField = 1,
    GetStatic = 2,
    PutField = 3,
    PutStatic = 4,
    InvokeVirtual = 5,
    InvokeStatic = 6,
    InvokeSpecial = 7,
    NewInvokeSpecial = 8,
    InvokeInterface = 9,
}

impl HandleKind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::GetField,
            2 => Self::GetStatic,
            3 => Self::PutField,
            4 => Self::PutStatic,
            5 => Self::InvokeVirtual,
            6 => Self::InvokeStatic,
            7 => Self::InvokeSpecial,
            8 => Self::NewInvokeSpecial,
            9 => Self::InvokeInterface,
            _ => return None,
        })
    }

    pub const fn is_field(self) -> bool {
        (self as u8) <= 4
    }
}

/// A method handle constant.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Handle<'a> {
    pub kind: HandleKind,
    pub owner: JStr<'a>,
    pub name: JStr<'a>,
    pub desc: JStr<'a>,
    /// Whether `owner` is an interface (the reference is an
    /// `InterfaceMethodref`).
    pub interface: bool,
}

impl Handle<'_> {
    /// Copies borrowed strings.
    pub fn into_owned(self) -> Handle<'static> {
        Handle {
            kind: self.kind,
            owner: self.owner.into_owned(),
            name: self.name.into_owned(),
            desc: self.desc.into_owned(),
            interface: self.interface,
        }
    }
}

/// A dynamically-computed constant (`CONSTANT_Dynamic`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConstantDynamic<'a> {
    pub name: JStr<'a>,
    pub desc: JStr<'a>,
    pub bootstrap: Handle<'a>,
    pub args: Vec<Constant<'a>>,
}

/// A loadable constant: the operand of `ldc`, a bootstrap method argument
/// or a field's `ConstantValue`.
#[derive(Debug, Clone)]
pub enum Constant<'a> {
    Int(i32),
    Float(f32),
    Long(i64),
    Double(f64),
    String(JStr<'a>),
    /// A class literal: internal name (`java/lang/String`) or array
    /// descriptor (`[I`).
    Class(JStr<'a>),
    /// A method type, given by its descriptor.
    MethodType(JStr<'a>),
    MethodHandle(Handle<'a>),
    Dynamic(Box<ConstantDynamic<'a>>),
}

impl Constant<'_> {
    /// Whether the constant takes two stack slots (`long`, `double` or a
    /// dynamic constant of type `J`/`D`).
    pub fn is_wide(&self) -> bool {
        match self {
            Constant::Long(_) | Constant::Double(_) => true,
            Constant::Dynamic(d) => matches!(d.desc.as_bytes(), b"J" | b"D"),
            _ => false,
        }
    }

    /// Copies borrowed strings.
    pub fn into_owned(self) -> Constant<'static> {
        match self {
            Constant::Int(v) => Constant::Int(v),
            Constant::Float(v) => Constant::Float(v),
            Constant::Long(v) => Constant::Long(v),
            Constant::Double(v) => Constant::Double(v),
            Constant::String(s) => Constant::String(s.into_owned()),
            Constant::Class(s) => Constant::Class(s.into_owned()),
            Constant::MethodType(s) => Constant::MethodType(s.into_owned()),
            Constant::MethodHandle(h) => Constant::MethodHandle(h.into_owned()),
            Constant::Dynamic(d) => Constant::Dynamic(Box::new(ConstantDynamic {
                name: d.name.into_owned(),
                desc: d.desc.into_owned(),
                bootstrap: d.bootstrap.into_owned(),
                args: d.args.into_iter().map(Constant::into_owned).collect(),
            })),
        }
    }
}

/// Floats compare by bit pattern so that constants are `Eq` and NaN
/// payloads survive a round trip.
impl PartialEq for Constant<'_> {
    fn eq(&self, other: &Self) -> bool {
        use Constant::*;
        match (self, other) {
            (Int(a), Int(b)) => a == b,
            (Float(a), Float(b)) => a.to_bits() == b.to_bits(),
            (Long(a), Long(b)) => a == b,
            (Double(a), Double(b)) => a.to_bits() == b.to_bits(),
            (String(a), String(b)) | (Class(a), Class(b)) | (MethodType(a), MethodType(b)) => {
                a == b
            }
            (MethodHandle(a), MethodHandle(b)) => a == b,
            (Dynamic(a), Dynamic(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Constant<'_> {}

impl std::hash::Hash for Constant<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Constant::Int(v) => v.hash(state),
            Constant::Float(v) => v.to_bits().hash(state),
            Constant::Long(v) => v.hash(state),
            Constant::Double(v) => v.to_bits().hash(state),
            Constant::String(s) | Constant::Class(s) | Constant::MethodType(s) => s.hash(state),
            Constant::MethodHandle(h) => h.hash(state),
            Constant::Dynamic(d) => d.hash(state),
        }
    }
}

/// A verification type in a stack map frame.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum VType<'a> {
    Top,
    Integer,
    Float,
    /// Occupies two local slots / stack slots but is a single entry.
    Long,
    /// Occupies two local slots / stack slots but is a single entry.
    Double,
    Null,
    UninitializedThis,
    /// An initialized reference: internal name or array descriptor.
    Object(JStr<'a>),
    /// The result of a `new` instruction placed right after this label,
    /// before its constructor was called.
    Uninitialized(Label),
}

impl VType<'_> {
    /// Copies borrowed strings.
    pub fn into_owned(self) -> VType<'static> {
        match self {
            VType::Top => VType::Top,
            VType::Integer => VType::Integer,
            VType::Float => VType::Float,
            VType::Long => VType::Long,
            VType::Double => VType::Double,
            VType::Null => VType::Null,
            VType::UninitializedThis => VType::UninitializedThis,
            VType::Object(n) => VType::Object(n.into_owned()),
            VType::Uninitialized(l) => VType::Uninitialized(l),
        }
    }
}

/// A stack map frame in *expanded* form: the full list of locals and stack
/// entries at this point. The writer compresses frames automatically.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Frame<'a> {
    pub locals: Vec<VType<'a>>,
    pub stack: Vec<VType<'a>>,
}

impl Frame<'_> {
    /// Visits the labels of `uninitialized` entries.
    pub fn uninitialized_labels(&self, mut f: impl FnMut(Label)) {
        for v in self.locals.iter().chain(&self.stack) {
            if let VType::Uninitialized(l) = v {
                f(*l);
            }
        }
    }

    /// Like [`uninitialized_labels`](Self::uninitialized_labels), but allows
    /// rewriting them.
    pub fn uninitialized_labels_mut(&mut self, mut f: impl FnMut(&mut Label)) {
        for v in self.locals.iter_mut().chain(&mut self.stack) {
            if let VType::Uninitialized(l) = v {
                f(l);
            }
        }
    }
}

/// One element of a method's instruction list.
///
/// Like ObjectWeb ASM's `AbstractInsnNode` hierarchy, the list contains
/// real instructions as well as *pseudo instructions* ([`Insn::Label`],
/// [`Insn::LineNumber`], [`Insn::Frame`]) that occupy no bytes.
///
/// Opcodes are normalized: `iload_0` is `Var(Iload, 0)`, `goto_w` is
/// `Jump(Goto, ..)`, `ldc_w`/`ldc2_w` are [`Insn::Ldc`], and `wide` is
/// implied by the operand values. The writer picks the shortest encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Insn<'a> {
    /// Places a label at this position.
    Label(Label),
    /// Source line number for the code starting at `start`.
    LineNumber {
        line: u16,
        start: Label,
    },
    /// Stack map frame for the next instruction.
    Frame(Frame<'a>),

    /// An instruction without operands (`iadd`, `areturn`, `athrow`, ...).
    Simple(Opcode),
    /// `bipush`, `sipush` or `newarray` (operand is the array type, see
    /// [`array_type`](crate::opcode::array_type)).
    Int(Opcode, i32),
    /// Local variable load/store or `ret`.
    Var(Opcode, u16),
    /// `new`, `anewarray`, `checkcast` or `instanceof`.
    Type(Opcode, JStr<'a>),
    /// `getstatic`, `putstatic`, `getfield` or `putfield`.
    Field {
        op: Opcode,
        owner: JStr<'a>,
        name: JStr<'a>,
        desc: JStr<'a>,
    },
    /// `invokevirtual`, `invokespecial`, `invokestatic` or `invokeinterface`.
    Method {
        op: Opcode,
        owner: JStr<'a>,
        name: JStr<'a>,
        desc: JStr<'a>,
        interface: bool,
    },
    InvokeDynamic {
        name: JStr<'a>,
        desc: JStr<'a>,
        bootstrap: Handle<'a>,
        args: Vec<Constant<'a>>,
    },
    /// Conditional jumps, `goto` and `jsr`.
    Jump(Opcode, Label),
    /// `ldc`, `ldc_w` and `ldc2_w`.
    Ldc(Constant<'a>),
    Iinc {
        var: u16,
        incr: i16,
    },
    TableSwitch {
        low: i32,
        high: i32,
        default: Label,
        targets: Vec<Label>,
    },
    LookupSwitch {
        default: Label,
        pairs: Vec<(i32, Label)>,
    },
    MultiANewArray {
        desc: JStr<'a>,
        dims: u8,
    },
}

/// Shared body of [`Insn::labels`] and [`Insn::labels_mut`].
macro_rules! for_each_label {
    ($insn:expr, $f:expr, $iter:ident) => {{
        let mut f = $f;
        match $insn {
            Insn::Label(l) | Insn::LineNumber { start: l, .. } | Insn::Jump(_, l) => f(l),
            Insn::Frame(frame) => frame
                .locals
                .$iter()
                .chain(frame.stack.$iter())
                .for_each(|v| {
                    if let VType::Uninitialized(l) = v {
                        f(l)
                    }
                }),
            Insn::TableSwitch {
                default, targets, ..
            } => {
                f(default);
                targets.$iter().for_each(f);
            }
            Insn::LookupSwitch { default, pairs } => {
                f(default);
                pairs.$iter().for_each(|(_, l)| f(l));
            }
            _ => {}
        }
    }};
}

impl<'a> Insn<'a> {
    /// The opcode of a real instruction, `None` for pseudo instructions.
    pub fn opcode(&self) -> Option<Opcode> {
        Some(match self {
            Insn::Label(_) | Insn::LineNumber { .. } | Insn::Frame(_) => return None,
            Insn::Simple(op)
            | Insn::Int(op, _)
            | Insn::Var(op, _)
            | Insn::Type(op, _)
            | Insn::Field { op, .. }
            | Insn::Method { op, .. }
            | Insn::Jump(op, _) => *op,
            Insn::InvokeDynamic { .. } => Opcode::Invokedynamic,
            Insn::Ldc(_) => Opcode::Ldc,
            Insn::Iinc { .. } => Opcode::Iinc,
            Insn::TableSwitch { .. } => Opcode::Tableswitch,
            Insn::LookupSwitch { .. } => Opcode::Lookupswitch,
            Insn::MultiANewArray { .. } => Opcode::Multianewarray,
        })
    }

    /// Whether this is a pseudo instruction (label, line number, frame).
    pub fn is_pseudo(&self) -> bool {
        matches!(
            self,
            Insn::Label(_) | Insn::LineNumber { .. } | Insn::Frame(_)
        )
    }

    /// Copies borrowed strings.
    pub fn into_owned(self) -> Insn<'static> {
        match self {
            Insn::Label(l) => Insn::Label(l),
            Insn::LineNumber { line, start } => Insn::LineNumber { line, start },
            Insn::Frame(f) => Insn::Frame(Frame {
                locals: f.locals.into_iter().map(VType::into_owned).collect(),
                stack: f.stack.into_iter().map(VType::into_owned).collect(),
            }),
            Insn::Simple(op) => Insn::Simple(op),
            Insn::Int(op, v) => Insn::Int(op, v),
            Insn::Var(op, v) => Insn::Var(op, v),
            Insn::Type(op, t) => Insn::Type(op, t.into_owned()),
            Insn::Field {
                op,
                owner,
                name,
                desc,
            } => Insn::Field {
                op,
                owner: owner.into_owned(),
                name: name.into_owned(),
                desc: desc.into_owned(),
            },
            Insn::Method {
                op,
                owner,
                name,
                desc,
                interface,
            } => Insn::Method {
                op,
                owner: owner.into_owned(),
                name: name.into_owned(),
                desc: desc.into_owned(),
                interface,
            },
            Insn::InvokeDynamic {
                name,
                desc,
                bootstrap,
                args,
            } => Insn::InvokeDynamic {
                name: name.into_owned(),
                desc: desc.into_owned(),
                bootstrap: bootstrap.into_owned(),
                args: args.into_iter().map(Constant::into_owned).collect(),
            },
            Insn::Jump(op, l) => Insn::Jump(op, l),
            Insn::Ldc(c) => Insn::Ldc(c.into_owned()),
            Insn::Iinc { var, incr } => Insn::Iinc { var, incr },
            Insn::TableSwitch {
                low,
                high,
                default,
                targets,
            } => Insn::TableSwitch {
                low,
                high,
                default,
                targets,
            },
            Insn::LookupSwitch { default, pairs } => Insn::LookupSwitch { default, pairs },
            Insn::MultiANewArray { desc, dims } => Insn::MultiANewArray {
                desc: desc.into_owned(),
                dims,
            },
        }
    }

    /// Calls `f` on every label this element refers to (including the
    /// label placed by [`Insn::Label`]).
    pub fn labels(&self, mut f: impl FnMut(Label)) {
        for_each_label!(self, |l: &Label| f(*l), iter);
    }

    /// Like [`labels`](Self::labels), but allows rewriting them.
    pub fn labels_mut(&mut self, mut f: impl FnMut(&mut Label)) {
        for_each_label!(self, |l: &mut Label| f(l), iter_mut);
    }
}

/// An entry of the exception table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TryCatchBlock<'a> {
    /// Start of the protected range (inclusive).
    pub start: Label,
    /// End of the protected range (exclusive).
    pub end: Label,
    pub handler: Label,
    /// Internal name of the caught exception class; `None` catches all
    /// (`finally`).
    pub catch_type: Option<JStr<'a>>,
}

/// A local variable debug entry (`LocalVariableTable` and
/// `LocalVariableTypeTable` merged, as in ASM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalVariable<'a> {
    pub name: JStr<'a>,
    pub desc: JStr<'a>,
    /// Generic signature from `LocalVariableTypeTable`.
    pub signature: Option<JStr<'a>>,
    pub start: Label,
    pub end: Label,
    pub index: u16,
}
