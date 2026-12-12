//! A convenient API for generating classes and code.
//!
//! * [`ClassBuilder`] builds a [`ClassNode`] fluently.
//! * [`CodeBuilder`] emits instructions into a [`Code`], either appending
//!   ([`Code::builder`], [`MethodNode::builder`]) or inserting at a position
//!   of existing code ([`Code::builder_at`]) — the latter is what bytecode
//!   injection uses.
//!
//! Frames and `max_stack`/`max_locals` never have to be given by hand:
//! [`ClassBuilder::to_bytes`] (or [`ClassNode::compute_frames`]) computes
//! them.
//!
//! ```
//! use patchit_classfile::{AccessFlags as A, ClassBuilder, Hierarchy, java_version};
//!
//! # fn main() -> patchit_classfile::Result<()> {
//! let bytes = ClassBuilder::new("demo/Hello")
//!     .version(java_version::V17)
//!     .default_constructor()
//!     .method(A::PUBLIC | A::STATIC, "main", "([Ljava/lang/String;)V", |c| {
//!         c.getstatic("java/lang/System", "out", "Ljava/io/PrintStream;")
//!             .ldc("Hello, world!")
//!             .invokevirtual("java/io/PrintStream", "println", "(Ljava/lang/String;)V")
//!             .return_();
//!     })
//!     .to_bytes(&Hierarchy::new())?;
//! # let _ = bytes; Ok(()) }
//! ```

use crate::access::AccessFlags;
use crate::descriptor::{method_sizes, method_types};
use crate::error::Result;
use crate::hierarchy::ClassHierarchy;
use crate::jstr::JStr;
use crate::opcode::Opcode;
use crate::tree::*;

/// Class file major versions.
pub mod java_version {
    pub const V1_6: u16 = 50;
    pub const V1_7: u16 = 51;
    pub const V1_8: u16 = 52;
    pub const V9: u16 = 53;
    pub const V11: u16 = 55;
    pub const V17: u16 = 61;
    pub const V21: u16 = 65;
    pub const V25: u16 = 69;
}

impl From<i32> for Constant<'_> {
    fn from(v: i32) -> Self {
        Constant::Int(v)
    }
}

impl From<i64> for Constant<'_> {
    fn from(v: i64) -> Self {
        Constant::Long(v)
    }
}

impl From<f32> for Constant<'_> {
    fn from(v: f32) -> Self {
        Constant::Float(v)
    }
}

impl From<f64> for Constant<'_> {
    fn from(v: f64) -> Self {
        Constant::Double(v)
    }
}

/// A string constant.
impl<'a> From<&'a str> for Constant<'a> {
    fn from(v: &'a str) -> Self {
        Constant::String(v.into())
    }
}

/// A string constant.
impl From<String> for Constant<'static> {
    fn from(v: String) -> Self {
        Constant::String(v.into())
    }
}

impl<'a> From<Handle<'a>> for Constant<'a> {
    fn from(v: Handle<'a>) -> Self {
        Constant::MethodHandle(v)
    }
}

impl<'a> FieldNode<'a> {
    pub fn new(access: AccessFlags, name: impl Into<JStr<'a>>, desc: impl Into<JStr<'a>>) -> Self {
        FieldNode {
            access,
            name: name.into(),
            desc: desc.into(),
            signature: None,
            constant_value: None,
            attributes: Vec::new(),
        }
    }
}

impl<'a> MethodNode<'a> {
    /// A method without code. Add a body with [`MethodNode::builder`].
    pub fn new(access: AccessFlags, name: impl Into<JStr<'a>>, desc: impl Into<JStr<'a>>) -> Self {
        MethodNode {
            access,
            name: name.into(),
            desc: desc.into(),
            signature: None,
            exceptions: Vec::new(),
            code: None,
            attributes: Vec::new(),
        }
    }

    /// A builder that appends to this method's code (creating it if the
    /// method has none). Its [`new_local`](CodeBuilder::new_local) starts
    /// after the parameters and every local the code already uses.
    pub fn builder(&mut self) -> CodeBuilder<'_, 'a> {
        let args = method_sizes(self.desc.as_bytes()).map_or(0, |(a, _)| a)
            + (!self.access.contains(AccessFlags::STATIC)) as u16;
        let code = self.code.get_or_insert_with(Code::new);
        let mut b = code.builder();
        b.next_local = b.next_local.max(args);
        b
    }
}

impl<'a> Code<'a> {
    /// A builder that appends instructions at the end.
    pub fn builder(&mut self) -> CodeBuilder<'_, 'a> {
        let at = self.insns.len();
        self.builder_at(at)
    }

    /// A builder that inserts instructions at `index` of
    /// [`insns`](Self::insns), shifting the following ones.
    pub fn builder_at(&mut self, index: usize) -> CodeBuilder<'_, 'a> {
        assert!(index <= self.insns.len(), "insertion index out of bounds");
        let mut next_local = self.max_locals;
        for insn in &self.insns {
            let used = match insn {
                Insn::Var(op, v) => {
                    v + 1
                        + matches!(
                            op,
                            Opcode::Lload | Opcode::Dload | Opcode::Lstore | Opcode::Dstore
                        ) as u16
                }
                Insn::Iinc { var, .. } => var + 1,
                _ => 0,
            };
            next_local = next_local.max(used);
        }
        CodeBuilder {
            code: self,
            at: index,
            next_local,
        }
    }
}

/// Emits instructions into a [`Code`].
///
/// Every method returns `&mut Self` so calls can be chained. Names follow
/// the JVM mnemonics; those that clash with Rust keywords get a trailing
/// underscore (`return_`, `new_`). Constants and local variable accesses
/// pick the shortest encoding automatically (the writer does that).
///
/// ```
/// use patchit_classfile::{Code, Opcode};
///
/// let mut code = Code::new();
/// let mut b = code.builder();
/// let done = b.new_label();
/// b.iload(0).ifle(done)
///     .iload(0).iconst(1).isub().ireturn()
///     .place(done)
///     .iconst(0).ireturn();
/// ```
#[derive(Debug)]
pub struct CodeBuilder<'c, 'a> {
    code: &'c mut Code<'a>,
    at: usize,
    next_local: u16,
}

macro_rules! simple_ops {
    ($($(#[$m:meta])* $name:ident => $op:ident,)*) => {
        $(
            $(#[$m])*
            #[doc = concat!("`", stringify!($name), "`")]
            pub fn $name(&mut self) -> &mut Self {
                self.emit(Insn::Simple(Opcode::$op))
            }
        )*
    };
}

macro_rules! var_ops {
    ($($name:ident => $op:ident,)*) => {
        $(
            #[doc = concat!("`", stringify!($name), " var`")]
            pub fn $name(&mut self, var: u16) -> &mut Self {
                self.emit(Insn::Var(Opcode::$op, var))
            }
        )*
    };
}

macro_rules! jump_ops {
    ($($name:ident => $op:ident,)*) => {
        $(
            #[doc = concat!("`", stringify!($name), " label`")]
            pub fn $name(&mut self, target: Label) -> &mut Self {
                self.emit(Insn::Jump(Opcode::$op, target))
            }
        )*
    };
}

macro_rules! member_ops {
    ($($name:ident => $op:ident, $kind:ident $(, $iface:literal)?;)*) => {
        $(
            #[doc = concat!("`", stringify!($name), " owner.name desc`")]
            pub fn $name(
                &mut self,
                owner: impl Into<JStr<'a>>,
                name: impl Into<JStr<'a>>,
                desc: impl Into<JStr<'a>>,
            ) -> &mut Self {
                member_ops!(@emit self, $op, $kind, owner, name, desc $(, $iface)?)
            }
        )*
    };
    (@emit $self:ident, $op:ident, field, $owner:ident, $name:ident, $desc:ident) => {
        $self.emit(Insn::Field {
            op: Opcode::$op,
            owner: $owner.into(),
            name: $name.into(),
            desc: $desc.into(),
        })
    };
    (@emit $self:ident, $op:ident, method, $owner:ident, $name:ident, $desc:ident, $iface:literal) => {
        $self.emit(Insn::Method {
            op: Opcode::$op,
            owner: $owner.into(),
            name: $name.into(),
            desc: $desc.into(),
            interface: $iface,
        })
    };
}

impl<'c, 'a> CodeBuilder<'c, 'a> {
    /// Emits any element (real or pseudo instruction).
    pub fn emit(&mut self, insn: Insn<'a>) -> &mut Self {
        self.code.insns.insert(self.at, insn);
        self.at += 1;
        self
    }

    /// Emits several elements.
    pub fn emit_all(&mut self, insns: impl IntoIterator<Item = Insn<'a>>) -> &mut Self {
        let tail = self.code.insns.split_off(self.at);
        self.code.insns.extend(insns);
        self.at = self.code.insns.len();
        self.code.insns.extend(tail);
        self
    }

    /// Emits an instruction without operands.
    pub fn op(&mut self, op: Opcode) -> &mut Self {
        self.emit(Insn::Simple(op))
    }

    /// Index in [`Code::insns`] where the next element goes.
    pub fn position(&self) -> usize {
        self.at
    }

    /// The code being built.
    pub fn code(&mut self) -> &mut Code<'a> {
        self.code
    }

    // ---- labels and debug info ----

    /// A fresh, unplaced label.
    pub fn new_label(&mut self) -> Label {
        self.code.new_label()
    }

    /// Places `label` at the current position.
    pub fn place(&mut self, label: Label) -> &mut Self {
        self.emit(Insn::Label(label))
    }

    /// Creates a label and places it at the current position.
    pub fn here(&mut self) -> Label {
        let l = self.new_label();
        self.place(l);
        l
    }

    /// Marks the following code as coming from source line `line`.
    pub fn line(&mut self, line: u16) -> &mut Self {
        let start = self.here();
        self.emit(Insn::LineNumber { line, start })
    }

    /// Adds an exception table entry. Entries are tried in the order they
    /// were added.
    pub fn try_catch(
        &mut self,
        start: Label,
        end: Label,
        handler: Label,
        catch_type: Option<JStr<'a>>,
    ) -> &mut Self {
        self.code.try_catch_blocks.push(TryCatchBlock {
            start,
            end,
            handler,
            catch_type,
        });
        self
    }

    /// Emits `body` protected by a handler for `catch_type` (`None` catches
    /// everything): `try { body } catch (catch_type e) { handler }`. The
    /// handler starts with the exception on the stack. Code after the
    /// handler runs after both the body and the handler, unless they
    /// return or throw.
    pub fn try_block(
        &mut self,
        catch_type: Option<&'a str>,
        body: impl FnOnce(&mut Self),
        handler: impl FnOnce(&mut Self),
    ) -> &mut Self {
        let (start, end, h, after) = (
            self.new_label(),
            self.new_label(),
            self.new_label(),
            self.new_label(),
        );
        self.place(start);
        body(self);
        self.place(end).goto(after).place(h);
        handler(self);
        self.place(after);
        self.try_catch(start, end, h, catch_type.map(JStr::new))
    }

    /// Adds a `LocalVariableTable` entry.
    pub fn local_variable(
        &mut self,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        start: Label,
        end: Label,
        index: u16,
    ) -> &mut Self {
        self.code.local_variables.push(LocalVariable {
            name: name.into(),
            desc: desc.into(),
            signature: None,
            start,
            end,
            index,
        });
        self
    }

    /// Reserves a local variable slot (two for `J`/`D`) that the code does
    /// not use yet, and returns its index.
    pub fn new_local(&mut self, desc: &str) -> u16 {
        let i = self.next_local;
        self.next_local += crate::descriptor::type_size(desc.as_bytes()).max(1);
        i
    }

    // ---- constants ----

    /// Pushes an `int`, using `iconst_*`, `bipush`, `sipush` or `ldc`.
    pub fn iconst(&mut self, v: i32) -> &mut Self {
        match v {
            -1..=5 => self.op(Opcode::from_u8((Opcode::Iconst0 as i32 + v) as u8).unwrap()),
            -128..=127 => self.emit(Insn::Int(Opcode::Bipush, v)),
            -32768..=32767 => self.emit(Insn::Int(Opcode::Sipush, v)),
            _ => self.emit(Insn::Ldc(Constant::Int(v))),
        }
    }

    /// Pushes a `long`.
    pub fn lconst(&mut self, v: i64) -> &mut Self {
        match v {
            0 => self.op(Opcode::Lconst0),
            1 => self.op(Opcode::Lconst1),
            _ => self.emit(Insn::Ldc(Constant::Long(v))),
        }
    }

    /// Pushes a `float`.
    pub fn fconst(&mut self, v: f32) -> &mut Self {
        match v.to_bits() {
            0 => self.op(Opcode::Fconst0),
            b if b == 1f32.to_bits() => self.op(Opcode::Fconst1),
            b if b == 2f32.to_bits() => self.op(Opcode::Fconst2),
            _ => self.emit(Insn::Ldc(Constant::Float(v))),
        }
    }

    /// Pushes a `double`.
    pub fn dconst(&mut self, v: f64) -> &mut Self {
        match v.to_bits() {
            0 => self.op(Opcode::Dconst0),
            b if b == 1f64.to_bits() => self.op(Opcode::Dconst1),
            _ => self.emit(Insn::Ldc(Constant::Double(v))),
        }
    }

    /// `ldc` of any loadable constant: numbers, strings (`&str`), or a
    /// [`Constant`] such as `Constant::Class("java/lang/String".into())`.
    pub fn ldc(&mut self, c: impl Into<Constant<'a>>) -> &mut Self {
        self.emit(Insn::Ldc(c.into()))
    }

    /// Pushes a class literal (`Foo.class`).
    pub fn class_literal(&mut self, name: impl Into<JStr<'a>>) -> &mut Self {
        self.emit(Insn::Ldc(Constant::Class(name.into())))
    }

    // ---- locals ----

    var_ops! {
        iload => Iload, lload => Lload, fload => Fload, dload => Dload, aload => Aload,
        istore => Istore, lstore => Lstore, fstore => Fstore, dstore => Dstore, astore => Astore,
    }

    /// `iinc var incr`
    pub fn iinc(&mut self, var: u16, incr: i16) -> &mut Self {
        self.emit(Insn::Iinc { var, incr })
    }

    /// Loads a local of the given field type (`I`, `J`, `Ljava/lang/String;`, ...).
    pub fn load(&mut self, desc: &str, var: u16) -> &mut Self {
        self.emit(Insn::Var(load_opcode(desc), var))
    }

    /// Stores into a local of the given field type.
    pub fn store(&mut self, desc: &str, var: u16) -> &mut Self {
        let op = Opcode::from_u8(load_opcode(desc) as u8 + 33).unwrap();
        self.emit(Insn::Var(op, var))
    }

    /// Loads `this` (unless `is_static`) and all parameters of a method
    /// with descriptor `desc`, in order — the usual prologue of a call that
    /// forwards a method's arguments.
    pub fn load_args(&mut self, is_static: bool, desc: &str) -> &mut Self {
        let mut var = 0;
        if !is_static {
            self.aload(0);
            var = 1;
        }
        if let Ok((params, _)) = method_types(desc.as_bytes()) {
            for p in params {
                let p = std::str::from_utf8(p).unwrap_or("L;");
                self.load(p, var);
                var += crate::descriptor::type_size(p.as_bytes());
            }
        }
        self
    }

    /// Returns from a method with descriptor `desc`, using the return
    /// instruction that matches its return type.
    pub fn return_value(&mut self, desc: &str) -> &mut Self {
        let ret = desc.rsplit(')').next().unwrap_or("V");
        let op = match ret.as_bytes().first() {
            Some(b'V') | None => Opcode::Return,
            _ => Opcode::from_u8(
                load_opcode(ret) as u8 - Opcode::Iload as u8 + Opcode::Ireturn as u8,
            )
            .unwrap(),
        };
        self.op(op)
    }

    // ---- objects, arrays and types ----

    /// `new class` — allocate an uninitialized object. Follow with `dup`,
    /// the constructor arguments and `invokespecial <init>`.
    pub fn new_(&mut self, class: impl Into<JStr<'a>>) -> &mut Self {
        self.emit(Insn::Type(Opcode::New, class.into()))
    }

    /// `new class; dup; <args>; invokespecial class.<init>(desc)` in one
    /// call: `args` emits the constructor arguments.
    pub fn new_object(
        &mut self,
        class: &'a str,
        ctor_desc: &'a str,
        args: impl FnOnce(&mut Self),
    ) -> &mut Self {
        self.new_(class).dup();
        args(self);
        self.invokespecial(class, "<init>", ctor_desc)
    }

    /// `anewarray` — array of references with the given element class.
    pub fn anewarray(&mut self, class: impl Into<JStr<'a>>) -> &mut Self {
        self.emit(Insn::Type(Opcode::Anewarray, class.into()))
    }

    /// `newarray` — array of a primitive type, see [`array_type`](crate::opcode::array_type).
    pub fn newarray(&mut self, ty: i32) -> &mut Self {
        self.emit(Insn::Int(Opcode::Newarray, ty))
    }

    /// `multianewarray desc dims`
    pub fn multianewarray(&mut self, desc: impl Into<JStr<'a>>, dims: u8) -> &mut Self {
        self.emit(Insn::MultiANewArray {
            desc: desc.into(),
            dims,
        })
    }

    pub fn checkcast(&mut self, class: impl Into<JStr<'a>>) -> &mut Self {
        self.emit(Insn::Type(Opcode::Checkcast, class.into()))
    }

    pub fn instanceof(&mut self, class: impl Into<JStr<'a>>) -> &mut Self {
        self.emit(Insn::Type(Opcode::Instanceof, class.into()))
    }

    // ---- fields and methods ----

    member_ops! {
        getstatic => Getstatic, field;
        putstatic => Putstatic, field;
        getfield => Getfield, field;
        putfield => Putfield, field;
        invokevirtual => Invokevirtual, method, false;
        invokespecial => Invokespecial, method, false;
        invokestatic => Invokestatic, method, false;
        invokeinterface => Invokeinterface, method, true;
    }

    /// Any `invoke*` except `invokedynamic`, with an explicit interface flag
    /// (needed e.g. for static or private interface methods).
    pub fn invoke(
        &mut self,
        op: Opcode,
        owner: impl Into<JStr<'a>>,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        interface: bool,
    ) -> &mut Self {
        self.emit(Insn::Method {
            op,
            owner: owner.into(),
            name: name.into(),
            desc: desc.into(),
            interface,
        })
    }

    pub fn invokedynamic(
        &mut self,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        bootstrap: Handle<'a>,
        args: Vec<Constant<'a>>,
    ) -> &mut Self {
        self.emit(Insn::InvokeDynamic {
            name: name.into(),
            desc: desc.into(),
            bootstrap,
            args,
        })
    }

    // ---- control flow ----

    jump_ops! {
        ifeq => Ifeq, ifne => Ifne, iflt => Iflt, ifge => Ifge, ifgt => Ifgt, ifle => Ifle,
        if_icmpeq => IfIcmpeq, if_icmpne => IfIcmpne, if_icmplt => IfIcmplt,
        if_icmpge => IfIcmpge, if_icmpgt => IfIcmpgt, if_icmple => IfIcmple,
        if_acmpeq => IfAcmpeq, if_acmpne => IfAcmpne,
        ifnull => Ifnull, ifnonnull => Ifnonnull,
        goto => Goto,
    }

    /// Any jump instruction.
    pub fn jump(&mut self, op: Opcode, target: Label) -> &mut Self {
        self.emit(Insn::Jump(op, target))
    }

    /// `tableswitch` for keys `low..low + targets.len()`.
    pub fn tableswitch(&mut self, low: i32, default: Label, targets: Vec<Label>) -> &mut Self {
        let high = low + targets.len() as i32 - 1;
        self.emit(Insn::TableSwitch {
            low,
            high,
            default,
            targets,
        })
    }

    /// `lookupswitch`; pairs are sorted by key automatically.
    pub fn lookupswitch(&mut self, default: Label, mut pairs: Vec<(i32, Label)>) -> &mut Self {
        pairs.sort_by_key(|p| p.0);
        self.emit(Insn::LookupSwitch { default, pairs })
    }

    simple_ops! {
        nop => Nop,
        aconst_null => AconstNull,
        iaload => Iaload, laload => Laload, faload => Faload, daload => Daload,
        aaload => Aaload, baload => Baload, caload => Caload, saload => Saload,
        iastore => Iastore, lastore => Lastore, fastore => Fastore, dastore => Dastore,
        aastore => Aastore, bastore => Bastore, castore => Castore, sastore => Sastore,
        pop => Pop, pop2 => Pop2, dup => Dup, dup_x1 => DupX1, dup_x2 => DupX2,
        dup2 => Dup2, dup2_x1 => Dup2X1, dup2_x2 => Dup2X2, swap => Swap,
        iadd => Iadd, ladd => Ladd, fadd => Fadd, dadd => Dadd,
        isub => Isub, lsub => Lsub, fsub => Fsub, dsub => Dsub,
        imul => Imul, lmul => Lmul, fmul => Fmul, dmul => Dmul,
        idiv => Idiv, ldiv => Ldiv, fdiv => Fdiv, ddiv => Ddiv,
        irem => Irem, lrem => Lrem, frem => Frem, drem => Drem,
        ineg => Ineg, lneg => Lneg, fneg => Fneg, dneg => Dneg,
        ishl => Ishl, lshl => Lshl, ishr => Ishr, lshr => Lshr, iushr => Iushr, lushr => Lushr,
        iand => Iand, land => Land, ior => Ior, lor => Lor, ixor => Ixor, lxor => Lxor,
        i2l => I2l, i2f => I2f, i2d => I2d, l2i => L2i, l2f => L2f, l2d => L2d,
        f2i => F2i, f2l => F2l, f2d => F2d, d2i => D2i, d2l => D2l, d2f => D2f,
        i2b => I2b, i2c => I2c, i2s => I2s,
        lcmp => Lcmp, fcmpl => Fcmpl, fcmpg => Fcmpg, dcmpl => Dcmpl, dcmpg => Dcmpg,
        ireturn => Ireturn, lreturn => Lreturn, freturn => Freturn, dreturn => Dreturn,
        areturn => Areturn, return_ => Return,
        arraylength => Arraylength, athrow => Athrow,
        monitorenter => Monitorenter, monitorexit => Monitorexit,
    }
}

/// The load opcode for a field type.
fn load_opcode(desc: &str) -> Opcode {
    match desc.as_bytes().first() {
        Some(b'Z' | b'B' | b'C' | b'S' | b'I') => Opcode::Iload,
        Some(b'J') => Opcode::Lload,
        Some(b'F') => Opcode::Fload,
        Some(b'D') => Opcode::Dload,
        _ => Opcode::Aload,
    }
}

impl<'a> ClassNode<'a> {
    /// Adds a field and returns it for further changes.
    pub fn add_field(
        &mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
    ) -> &mut FieldNode<'a> {
        self.fields.push(FieldNode::new(access, name, desc));
        self.fields.last_mut().unwrap()
    }

    /// Adds a method whose body is emitted by `body`, and returns it.
    pub fn add_method(
        &mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        body: impl FnOnce(&mut CodeBuilder<'_, 'a>),
    ) -> &mut MethodNode<'a> {
        let mut m = MethodNode::new(access, name, desc);
        body(&mut m.builder());
        self.methods.push(m);
        self.methods.last_mut().unwrap()
    }

    /// Adds a method without code (abstract or native).
    pub fn add_abstract_method(
        &mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
    ) -> &mut MethodNode<'a> {
        self.methods.push(MethodNode::new(access, name, desc));
        self.methods.last_mut().unwrap()
    }
}

/// Builds a [`ClassNode`] from scratch. See the [crate docs](crate).
///
/// Defaults: `public` (with `ACC_SUPER`), extends `java/lang/Object`,
/// class file version 52 (Java 8).
#[derive(Debug, Clone)]
pub struct ClassBuilder<'a> {
    node: ClassNode<'a>,
}

impl<'a> ClassBuilder<'a> {
    /// A class with the given internal name (`com/example/Foo`).
    pub fn new(name: impl Into<JStr<'a>>) -> Self {
        ClassBuilder {
            node: ClassNode::new(name, Some("java/lang/Object".into())),
        }
    }

    /// Starts from an existing node.
    pub fn from_node(node: ClassNode<'a>) -> Self {
        ClassBuilder { node }
    }

    /// Class file major version, see [`java_version`].
    pub fn version(mut self, major: u16) -> Self {
        self.node.major_version = major;
        self
    }

    pub fn access(mut self, access: AccessFlags) -> Self {
        self.node.access = access;
        self
    }

    /// Makes this an interface (`public abstract interface`, no `ACC_SUPER`).
    pub fn interface_kind(mut self) -> Self {
        self.node.access = AccessFlags::PUBLIC | AccessFlags::INTERFACE | AccessFlags::ABSTRACT;
        self
    }

    pub fn super_class(mut self, name: impl Into<JStr<'a>>) -> Self {
        self.node.super_name = Some(name.into());
        self
    }

    /// Adds an implemented interface.
    pub fn implements(mut self, name: impl Into<JStr<'a>>) -> Self {
        self.node.interfaces.push(name.into());
        self
    }

    pub fn signature(mut self, signature: impl Into<JStr<'a>>) -> Self {
        self.node.signature = Some(signature.into());
        self
    }

    pub fn source_file(mut self, file: impl Into<JStr<'a>>) -> Self {
        self.node.source_file = Some(file.into());
        self
    }

    pub fn field(
        mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
    ) -> Self {
        self.node.add_field(access, name, desc);
        self
    }

    /// Adds a field and lets `f` set the rest (constant value, signature).
    pub fn field_with(
        mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        f: impl FnOnce(&mut FieldNode<'a>),
    ) -> Self {
        f(self.node.add_field(access, name, desc));
        self
    }

    /// Adds a method with a body.
    pub fn method(
        mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        body: impl FnOnce(&mut CodeBuilder<'_, 'a>),
    ) -> Self {
        self.node.add_method(access, name, desc, body);
        self
    }

    /// Adds a method without a body (`abstract` or `native`).
    pub fn abstract_method(
        mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
    ) -> Self {
        self.node.add_abstract_method(access, name, desc);
        self
    }

    /// Adds a ready method.
    pub fn method_node(mut self, method: MethodNode<'a>) -> Self {
        self.node.methods.push(method);
        self
    }

    /// Adds `public <init>()` that calls the super class constructor.
    pub fn default_constructor(mut self) -> Self {
        let sup = self
            .node
            .super_name
            .clone()
            .unwrap_or_else(|| "java/lang/Object".into());
        self.node
            .add_method(AccessFlags::PUBLIC, "<init>", "()V", |c| {
                c.aload(0).invokespecial(sup, "<init>", "()V").return_();
            });
        self
    }

    /// Changes the node directly.
    pub fn with(mut self, f: impl FnOnce(&mut ClassNode<'a>)) -> Self {
        f(&mut self.node);
        self
    }

    pub fn build(self) -> ClassNode<'a> {
        self.node
    }

    /// Computes frames and maxs (see [`ClassNode::compute_frames`]) and
    /// serializes the class.
    pub fn to_bytes(self, hierarchy: &dyn ClassHierarchy) -> Result<Vec<u8>> {
        let mut node = self.node;
        node.compute_frames(hierarchy)?;
        node.to_bytes()
    }
}
