//! Injection points: *where* in a method an injector acts (Mixin's `@At`).
//!
//! An [`InjectionPoint`] scans a method body and reports the positions of
//! the instructions it matches. [`At`] wraps a point with the modifiers that
//! every point supports — [`Slice`], `ordinal` and [`Shift`] — so point
//! implementations only have to answer "which instructions match?".
//!
//! Built-in points live in this module ([`Head`], [`CtorHead`], [`Return`],
//! [`Tail`], [`Invoke`], [`InvokeAssign`], [`FieldAccess`], [`New`], [`ConstantPoint`],
//! [`VarAccess`], [`OpcodePoint`]).
//! Custom ones implement [`InjectionPoint`] (or wrap a closure with
//! [`from_fn`]) and can be registered by name in a
//! [`PointRegistry`](crate::PointRegistry).

use std::fmt;
use std::sync::Arc;

use patchit_classfile::hierarchy::{ClassInfo, from_fn as hierarchy_fn};
use patchit_classfile::{
    ClassHierarchy, ClassNode, Code, Constant, Insn, JStr, MethodNode, Opcode, SlotTypes, VType,
};

use crate::concat;
use crate::error::{ErrorKind, Result};
use crate::injector::{InjectContext, InsnHandle};
use crate::member::MemberRef;

/// What a point sees while searching: the class, the method and its code.
#[derive(Debug, Clone, Copy)]
pub struct PointContext<'c, 'a> {
    pub class: &'c ClassNode<'a>,
    pub method: &'c MethodNode<'a>,
    pub code: &'c Code<'a>,
}

/// Finds instructions in a method body.
///
/// `find` appends to `out` the indices (into
/// [`Code::insns`](patchit_classfile::Code)) of every matching element, in
/// ascending order. Usually these are real instructions, but a point may
/// also return a pseudo instruction (e.g. a label) — the injector then acts
/// right before it.
///
/// Points must not assume anything about instructions they did not match:
/// the method may already contain code injected by patches with a higher
/// priority, and pseudo-instructions (labels used as anchors) may appear
/// anywhere.
pub trait InjectionPoint: fmt::Debug + Send + Sync {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()>;

    /// Called for each point found, before any code is injected, if the
    /// injector [takes operands](crate::Injector::takes_operands). A point
    /// that stands for an operation of several instructions turns it into
    /// one that takes all operands here. It must leave alone targets it did
    /// not find.
    fn make_operation(&self, cx: &mut InjectContext<'_, '_>, target: InsnHandle) -> Result<()> {
        let _ = (cx, target);
        Ok(())
    }
}

impl<T: InjectionPoint + ?Sized> InjectionPoint for Arc<T> {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        (**self).find(cx, out)
    }

    fn make_operation(&self, cx: &mut InjectContext<'_, '_>, target: InsnHandle) -> Result<()> {
        (**self).make_operation(cx, target)
    }
}

/// An injection point defined by a closure; see [`from_fn`].
pub struct FnPoint<F> {
    name: &'static str,
    f: F,
}

impl<F> fmt::Debug for FnPoint<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FnPoint({})", self.name)
    }
}

impl<F> InjectionPoint for FnPoint<F>
where
    F: Fn(&PointContext<'_, '_>, &mut Vec<usize>) -> Result<()> + Send + Sync,
{
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        (self.f)(cx, out)
    }
}

/// Makes an injection point out of a closure. `name` is used in debug
/// output only.
///
/// ```
/// use patchit_inject::point::{self, At};
/// use patchit_classfile::{Insn, Opcode};
///
/// // every `arraylength`
/// let at = At::new(point::from_fn("arraylength", |cx, out| {
///     out.extend(cx.code.real_insns()
///         .filter(|(_, i)| matches!(i, Insn::Simple(Opcode::Arraylength)))
///         .map(|(n, _)| n));
///     Ok(())
/// }));
/// # let _ = at;
/// ```
pub fn from_fn<F>(name: &'static str, f: F) -> FnPoint<F>
where
    F: Fn(&PointContext<'_, '_>, &mut Vec<usize>) -> Result<()> + Send + Sync,
{
    FnPoint { name, f }
}

/// Moves the matched position (Mixin's `At.Shift`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shift {
    /// Inject right before the matched instruction.
    #[default]
    None,
    /// Inject before the previous real instruction.
    Before,
    /// Inject right after the matched instruction (before whatever follows
    /// it, including a label that other code may jump to).
    After,
    /// Move by this many real instructions (negative = backwards).
    By(i32),
}

/// Restricts the search to a range of the method (Mixin's `@Slice`).
///
/// The range starts at the first match of `from` and ends at the last
/// match of `to`, both inclusive. A missing bound means the start or end of
/// the method. If a bound matches nothing, the slice is empty.
#[derive(Debug, Clone, Default)]
pub struct Slice {
    pub from: Option<At>,
    pub to: Option<At>,
}

/// An injection point together with the modifiers that apply to every
/// point (Mixin's `@At`).
#[derive(Debug, Clone)]
pub struct At {
    pub point: Arc<dyn InjectionPoint>,
    pub shift: Shift,
    /// Only the n-th match (0-based) after slicing.
    pub ordinal: Option<usize>,
    pub slice: Option<Box<Slice>>,
}

impl At {
    pub fn new(point: impl InjectionPoint + 'static) -> Self {
        At::from_arc(Arc::new(point))
    }

    pub fn from_arc(point: Arc<dyn InjectionPoint>) -> Self {
        At {
            point,
            shift: Shift::None,
            ordinal: None,
            slice: None,
        }
    }

    /// The beginning of the method.
    pub fn head() -> Self {
        At::new(Head)
    }

    /// The start of a constructor body, after `super(...)`/`this(...)`.
    pub fn ctor_head() -> Self {
        At::new(CtorHead)
    }

    /// Every `return` instruction.
    pub fn return_() -> Self {
        At::new(Return)
    }

    /// The last `return` instruction.
    pub fn tail() -> Self {
        At::new(Tail)
    }

    /// Calls of a method, e.g. `invoke("Lcom/x/Hud;draw()V")`.
    pub fn invoke(target: &str) -> Result<Self> {
        Ok(At::new(Invoke::new(MemberRef::parse(target)?)))
    }

    /// Right after calls of a method that returns a value, and after the
    /// store of that value to a local variable if one follows (Mixin's
    /// `INVOKE_ASSIGN`), e.g. `invoke_assign("Lcom/x/Hud;width()I")`.
    pub fn invoke_assign(target: &str) -> Result<Self> {
        Ok(At::new(InvokeAssign::new(MemberRef::parse(target)?)))
    }

    /// Reads and writes of a field, e.g. `field("Lcom/x/P;speed:F")`.
    pub fn field(target: &str) -> Result<Self> {
        Ok(At::new(FieldAccess::new(MemberRef::parse(target)?)))
    }

    /// Reads (`Get`), writes (`Set`) or the length of the arrays held by a
    /// field, e.g. `array(ArrayOp::Get, "Lcom/x/Inv;slots")`. See
    /// [`ArrayAccess`] for other arrays.
    pub fn array(op: ArrayOp, field: &str) -> Result<Self> {
        Ok(At::new(ArrayAccess {
            field: Some(MemberRef::parse(field)?),
            ..ArrayAccess::new(op)
        }))
    }

    /// `new` of the given class (internal name), e.g.
    /// `new_instance("java/util/ArrayList")` (Mixin's `NEW`).
    pub fn new_instance(class: &str) -> Self {
        At::new(New {
            class: Some(class.replace('.', "/")),
            desc: None,
        })
    }

    /// `new` of the given class whose constructor has the given descriptor,
    /// e.g. `new_with("java/util/ArrayList", "(I)V")`.
    pub fn new_with(class: &str, ctor_desc: &str) -> Self {
        At::new(New {
            class: Some(class.replace('.', "/")),
            desc: Some(ctor_desc.to_owned()),
        })
    }

    /// Every `new`, whatever the class.
    pub fn any_new() -> Self {
        At::new(New::default())
    }

    /// `invokedynamic` instructions by name and type; the owner is the class
    /// of the bootstrap method. See [`InvokeDynamic`].
    pub fn invokedynamic(target: &str) -> Result<Self> {
        Ok(At::new(InvokeDynamic {
            target: MemberRef::parse(target)?,
        }))
    }

    /// Where lambdas and method references for this functional interface
    /// (internal name) are created, e.g. `lambda("java/lang/Runnable")`.
    pub fn lambda(interface: &str) -> Self {
        At::new(Lambda {
            interface: Some(interface.replace('.', "/")),
            method: None,
        })
    }

    /// String concatenations (`a + b`), see [`Concat`].
    pub fn concat() -> Self {
        At::new(Concat)
    }

    /// Instructions that push the constant, whatever their encoding:
    /// `constant(42)`, `constant("hello")`, `constant(1.5f32)`
    /// (Mixin's `CONSTANT`).
    pub fn constant(value: impl Into<ConstValue>) -> Self {
        At::new(ConstantPoint(value.into()))
    }

    /// Every instruction with this opcode, e.g. `opcode(Opcode::Athrow)`.
    pub fn opcode(op: Opcode) -> Self {
        At::new(OpcodePoint(vec![op]))
    }

    /// Every jump, or only those with the given opcode (Mixin's `JUMP`).
    pub fn jump(op: Option<Opcode>) -> Result<Self> {
        Ok(At::new(jump(op)?))
    }

    /// Loads of the local variable in slot `index` (Mixin's `LOAD`).
    pub fn load(index: u16) -> Self {
        At::new(VarAccess::load().index(index))
    }

    /// Stores to the local variable in slot `index` (Mixin's `STORE`).
    pub fn store(index: u16) -> Self {
        At::new(VarAccess::store().index(index))
    }

    /// Only the first match; same as `with_ordinal(0)`.
    pub fn first(self) -> Self {
        self.with_ordinal(0)
    }

    pub fn with_shift(mut self, shift: Shift) -> Self {
        self.shift = shift;
        self
    }

    pub fn with_ordinal(mut self, ordinal: usize) -> Self {
        self.ordinal = Some(ordinal);
        self
    }

    pub fn with_slice(mut self, from: Option<At>, to: Option<At>) -> Self {
        self.slice = Some(Box::new(Slice { from, to }));
        self
    }

    /// Runs the point and applies slice, ordinal and shift. Returns
    /// ascending, de-duplicated indices into `code.insns`.
    pub fn resolve(&self, cx: &PointContext<'_, '_>) -> Result<Vec<usize>> {
        let mut found = Vec::new();
        self.point.find(cx, &mut found)?;
        found.sort_unstable();
        found.dedup();
        let len = cx.code.insns.len();
        found.retain(|&i| i < len);

        if let Some(slice) = &self.slice {
            let start = match &slice.from {
                Some(at) => at.resolve(cx)?.first().copied(),
                None => Some(0),
            };
            let end = match &slice.to {
                Some(at) => at.resolve(cx)?.last().copied(),
                None => len.checked_sub(1),
            };
            match (start, end) {
                (Some(s), Some(e)) => found.retain(|&i| s <= i && i <= e),
                _ => found.clear(),
            }
        }

        if let Some(n) = self.ordinal {
            found = found.get(n).copied().into_iter().collect();
        }

        if self.shift != Shift::None {
            found = found
                .into_iter()
                .map(|i| shift(cx.code, i, self.shift))
                .collect::<Result<_>>()?;
            found.sort_unstable();
            found.dedup();
        }
        Ok(found)
    }
}

fn shift(code: &Code<'_>, i: usize, shift: Shift) -> Result<usize> {
    let insns = &code.insns;
    let real = |j: usize| !insns[j].is_pseudo();
    let out = match shift {
        Shift::None => Some(i),
        Shift::After => (i + 1 < insns.len()).then_some(i + 1),
        Shift::Before => (0..i).rev().find(|&j| real(j)),
        Shift::By(n) => {
            let mut j = i;
            let mut left = n.unsigned_abs();
            let mut ok = true;
            while left > 0 {
                let next = if n > 0 {
                    (j + 1..insns.len()).find(|&k| real(k))
                } else {
                    (0..j).rev().find(|&k| real(k))
                };
                match next {
                    Some(k) => j = k,
                    None => {
                        ok = false;
                        break;
                    }
                }
                left -= 1;
            }
            ok.then_some(j)
        }
    };
    out.ok_or_else(|| ErrorKind::ShiftOutOfRange.into())
}

pub(crate) fn is_return(insn: &Insn<'_>) -> bool {
    matches!(
        insn,
        Insn::Simple(
            Opcode::Ireturn
                | Opcode::Lreturn
                | Opcode::Freturn
                | Opcode::Dreturn
                | Opcode::Areturn
                | Opcode::Return
        )
    )
}

/// The very beginning of the method (Mixin's `HEAD`).
///
/// In a constructor this is *before* the `super(...)`/`this(...)` call, so
/// `this` is still uninitialized there.
#[derive(Debug, Clone, Copy, Default)]
pub struct Head;

impl InjectionPoint for Head {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        if !cx.code.insns.is_empty() {
            out.push(0);
        }
        Ok(())
    }
}

/// Every `*return` instruction (Mixin's `RETURN`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Return;

impl InjectionPoint for Return {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        out.extend(
            cx.code
                .real_insns()
                .filter(|(_, i)| is_return(i))
                .map(|(n, _)| n),
        );
        Ok(())
    }
}

/// The last `*return` instruction (Mixin's `TAIL`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Tail;

impl InjectionPoint for Tail {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        out.extend(
            cx.code
                .real_insns()
                .filter(|(_, i)| is_return(i))
                .map(|(n, _)| n)
                .last(),
        );
        Ok(())
    }
}

/// Method calls (`invokevirtual`, `invokespecial`, `invokestatic`,
/// `invokeinterface`) whose owner/name/descriptor match (Mixin's `INVOKE`).
#[derive(Debug, Clone)]
pub struct Invoke {
    pub target: MemberRef,
    /// Restrict to one `invoke*` opcode.
    pub opcode: Option<Opcode>,
}

impl Invoke {
    pub fn new(target: MemberRef) -> Self {
        Invoke {
            target,
            opcode: None,
        }
    }
}

impl InjectionPoint for Invoke {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if let Insn::Method {
                op,
                owner,
                name,
                desc,
                ..
            } = insn
            {
                if self.opcode.is_none_or(|o| o == *op) && self.target.matches(owner, name, desc) {
                    out.push(n);
                }
            }
        }
        Ok(())
    }
}

/// The instruction right after a call of a method that returns a value; if
/// the call is followed by a store to a local variable, the instruction
/// after that store (Mixin's `INVOKE_ASSIGN`). Calls of `void` methods are
/// skipped.
///
/// Use it to act on the result once it is assigned, e.g. an
/// [`Inject`](crate::injectors::Inject) that reads the new local.
#[derive(Debug, Clone)]
pub struct InvokeAssign(pub Invoke);

impl InvokeAssign {
    pub fn new(target: MemberRef) -> Self {
        InvokeAssign(Invoke::new(target))
    }
}

impl InjectionPoint for InvokeAssign {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        let mut calls = Vec::new();
        self.0.find(cx, &mut calls)?;
        let insns = &cx.code.insns;
        for i in calls {
            let Some(Insn::Method { desc, .. }) = insns.get(i) else {
                continue;
            };
            if desc.as_bytes().ends_with(b")V") {
                continue;
            }
            let next_real = (i + 1..insns.len()).find(|&j| !insns[j].is_pseudo());
            let stored = next_real.filter(|&j| {
                matches!(&insns[j], Insn::Var(op, _) if var_family(*op).is_some_and(|(st, _)| st))
            });
            let at = match stored {
                Some(j) => j + 1,
                None => i + 1,
            };
            if at < insns.len() {
                out.push(at);
            }
        }
        Ok(())
    }
}

/// Field accesses whose owner/name/type match (Mixin's `FIELD`).
#[derive(Debug, Clone)]
pub struct FieldAccess {
    pub target: MemberRef,
    /// Restrict to one of `getfield`, `putfield`, `getstatic`, `putstatic`.
    pub opcode: Option<Opcode>,
}

impl FieldAccess {
    pub fn new(target: MemberRef) -> Self {
        FieldAccess {
            target,
            opcode: None,
        }
    }

    pub fn with_opcode(mut self, op: Opcode) -> Self {
        self.opcode = Some(op);
        self
    }
}

impl InjectionPoint for FieldAccess {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if let Insn::Field {
                op,
                owner,
                name,
                desc,
            } = insn
            {
                if self.opcode.is_none_or(|o| o == *op) && self.target.matches(owner, name, desc) {
                    out.push(n);
                }
            }
        }
        Ok(())
    }
}

/// What is done with an array, see [`ArrayAccess`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayOp {
    /// `a[i]`
    Get,
    /// `a[i] = v`
    Set,
    /// `a.length`
    Length,
}

impl ArrayOp {
    /// What `op` does with an array, if anything.
    pub fn of(op: Opcode) -> Option<ArrayOp> {
        use Opcode::*;
        Some(match op {
            Iaload | Laload | Faload | Daload | Aaload | Baload | Caload | Saload => ArrayOp::Get,
            Iastore | Lastore | Fastore | Dastore | Aastore | Bastore | Castore | Sastore => {
                ArrayOp::Set
            }
            Arraylength => ArrayOp::Length,
            _ => return None,
        })
    }
}

/// The type of the array `op` is about to access, as a descriptor. `None`
/// if it is not an array for certain (`null`).
pub(crate) fn accessed_array(op: Opcode, types: &SlotTypes<'_>) -> Option<String> {
    let depth = match ArrayOp::of(op)? {
        ArrayOp::Length => 1,
        ArrayOp::Get => 2,
        ArrayOp::Set if matches!(op, Opcode::Lastore | Opcode::Dastore) => 4,
        ArrayOp::Set => 3,
    };
    let slot = types.stack.len().checked_sub(depth)?;
    match &types.stack[slot] {
        VType::Object(t) if t.as_bytes().first() == Some(&b'[') => Some(t.to_string()),
        _ => None,
    }
}

/// Reads and writes of array elements, and reads of the length (Mixin's
/// `FIELD` with `args = "array=get"`, `"array=set"` or `"array=length"`).
///
/// Which array it is follows from data flow, so an array that was first
/// put into a local variable is found too.
#[derive(Debug, Clone)]
pub struct ArrayAccess {
    pub op: ArrayOp,
    /// Only arrays read from this field in the same method, including the
    /// arrays inside an array of arrays.
    pub field: Option<MemberRef>,
    /// Only arrays of this type, e.g. `[I`.
    pub ty: Option<String>,
}

impl ArrayAccess {
    pub fn new(op: ArrayOp) -> Self {
        ArrayAccess {
            op,
            field: None,
            ty: None,
        }
    }
}

/// For analyses that do not depend on the types of objects: every class
/// extends `Object`.
pub(crate) fn any_class() -> impl ClassHierarchy {
    hierarchy_fn(|_| {
        Some(ClassInfo {
            super_name: Some("java/lang/Object".into()),
            is_interface: false,
        })
    })
}

/// Class that stands for the elements of the arrays of the field looked for.
const FROM_FIELD: &str = "patchit/$FromField";

impl InjectionPoint for ArrayAccess {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        let mut found: Vec<(usize, Opcode)> = cx
            .code
            .real_insns()
            .filter_map(|(n, i)| Some((n, i.opcode()?)))
            .filter(|(_, op)| ArrayOp::of(*op) == Some(self.op))
            .collect();
        if found.is_empty() || self.field.is_none() && self.ty.is_none() {
            out.extend(found.into_iter().map(|(n, _)| n));
            return Ok(());
        }
        let types = |field: Option<&MemberRef>| -> Result<Vec<Option<String>>> {
            let mut m = cx.method.clone();
            let code = m.code.insert(cx.code.clone());
            for insn in &mut code.insns {
                let Insn::Field {
                    op: Opcode::Getfield | Opcode::Getstatic,
                    owner,
                    name,
                    desc,
                } = insn
                else {
                    continue;
                };
                if field.is_some_and(|f| f.matches(owner, name, desc)) {
                    let d = desc.to_string();
                    let dims = d.len() - d.trim_start_matches('[').len();
                    if dims > 0 {
                        *desc = JStr::from(format!("{}L{FROM_FIELD};", "[".repeat(dims)));
                    }
                }
            }
            let mut labels = Vec::new();
            for (n, _) in found.iter().rev() {
                let l = code.new_label();
                code.insns.insert(*n, Insn::Label(l));
                labels.push(l);
            }
            labels.reverse();
            // Only arrays matter.
            let types = m.types_at(&labels, &cx.class.name, &any_class())?;
            Ok(found
                .iter()
                .zip(types)
                .map(|((_, op), t)| accessed_array(*op, &t?))
                .collect())
        };
        let mut keep = vec![true; found.len()];
        if let Some(f) = &self.field {
            for (k, t) in keep.iter_mut().zip(types(Some(f))?) {
                *k &= t.is_some_and(|t| t.trim_start_matches('[') == format!("L{FROM_FIELD};"));
            }
        }
        if let Some(want) = &self.ty {
            for (k, t) in keep.iter_mut().zip(types(None)?) {
                *k &= t.as_ref() == Some(want);
            }
        }
        let mut keep = keep.into_iter();
        found.retain(|_| keep.next().unwrap());
        out.extend(found.into_iter().map(|(n, _)| n));
        Ok(())
    }
}

/// Object creation: the `new` instruction of the given class, or of any
/// class (Mixin's `NEW`). With `desc`, only objects created with that
/// constructor (`(I)V`; `(I)` matches too).
#[derive(Debug, Clone, Default)]
pub struct New {
    pub class: Option<String>,
    pub desc: Option<String>,
}

impl InjectionPoint for New {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if let Insn::Type(Opcode::New, t) = insn {
                if !self.class.as_deref().is_none_or(|c| *t == *c) {
                    continue;
                }
                if let Some(want) = &self.desc {
                    let init = crate::injectors::constructor_call(cx.code, n);
                    let ok = init.is_some_and(|k| match &cx.code.insns[k] {
                        Insn::Method { desc, .. } => {
                            let d = desc.to_string();
                            d == *want || want.ends_with(')') && d.starts_with(want.as_str())
                        }
                        _ => false,
                    });
                    if !ok {
                        continue;
                    }
                }
                out.push(n);
            }
        }
        Ok(())
    }
}

/// `invokedynamic` instructions whose name and type match; the owner, if
/// given, is the class of the bootstrap method. [`Lambda`] and [`Concat`]
/// find what `javac` uses them for.
#[derive(Debug, Clone, Default)]
pub struct InvokeDynamic {
    pub target: MemberRef,
}

impl InjectionPoint for InvokeDynamic {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if let Insn::InvokeDynamic {
                name,
                desc,
                bootstrap,
                ..
            } = insn
            {
                if self.target.matches(&bootstrap.owner, name, desc) {
                    out.push(n);
                }
            }
        }
        Ok(())
    }
}

/// Creation of lambdas and method references: the `invokedynamic` that
/// takes the captured values and gives the function object.
///
/// The body of a lambda is a method of the class (`lambda$tick$0`), to be
/// patched like any other.
#[derive(Debug, Clone, Default)]
pub struct Lambda {
    /// Internal name of the functional interface.
    pub interface: Option<String>,
    /// The method the function object calls: the referenced method of
    /// `Foo::bar`, or the one with the body of the lambda.
    pub method: Option<MemberRef>,
}

impl InjectionPoint for Lambda {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            let Insn::InvokeDynamic {
                desc,
                bootstrap,
                args,
                ..
            } = insn
            else {
                continue;
            };
            if bootstrap.owner != "java/lang/invoke/LambdaMetafactory" {
                continue;
            }
            let interface = self
                .interface
                .as_ref()
                .is_none_or(|i| desc.to_string().ends_with(&format!(")L{i};")));
            // (erased type, implementation, type, ..)
            let method = self.method.as_ref().is_none_or(|m| {
                matches!(args.get(1), Some(Constant::MethodHandle(h))
                    if m.matches(&h.owner, &h.name, &h.desc))
            });
            if interface && method {
                out.push(n);
            }
        }
        Ok(())
    }
}

/// String concatenations (`"hp: " + hp`). The operands are the parts that
/// are not constants.
///
/// In classes compiled for Java 9 or later it is an `invokedynamic`. In
/// older ones it is a chain `new StringBuilder().append(..)...toString()`
/// (so one written by hand counts too), and the target is the `toString`.
/// For an injector that [takes operands](crate::Injector::takes_operands),
/// the chain is first made one call that takes them all. Their types are
/// those of the `append` methods: `Object` for all objects but strings, and
/// `int` for `byte` and `short`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Concat;

impl InjectionPoint for Concat {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        out.extend(cx.code.real_insns().filter_map(|(n, insn)| match insn {
            Insn::InvokeDynamic { bootstrap, .. }
                if bootstrap.owner == "java/lang/invoke/StringConcatFactory" =>
            {
                Some(n)
            }
            _ => concat::is_merged(insn).then_some(n),
        }));
        out.extend(
            concat::chains(cx.class, cx.method, cx.code)?
                .iter()
                .map(|c| c.end),
        );
        out.sort_unstable();
        Ok(())
    }

    fn make_operation(&self, cx: &mut InjectContext<'_, '_>, target: InsnHandle) -> Result<()> {
        concat::merge(cx, target)
    }
}

/// A constant value to look for with [`ConstantPoint`].
#[derive(Debug, Clone, PartialEq)]
pub enum ConstValue {
    Null,
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    /// A class literal (internal name).
    Class(String),
}

impl From<i32> for ConstValue {
    fn from(v: i32) -> Self {
        ConstValue::Int(v)
    }
}

impl From<i64> for ConstValue {
    fn from(v: i64) -> Self {
        ConstValue::Long(v)
    }
}

impl From<f32> for ConstValue {
    fn from(v: f32) -> Self {
        ConstValue::Float(v)
    }
}

impl From<f64> for ConstValue {
    fn from(v: f64) -> Self {
        ConstValue::Double(v)
    }
}

impl From<&str> for ConstValue {
    fn from(v: &str) -> Self {
        ConstValue::String(v.to_owned())
    }
}

impl From<String> for ConstValue {
    fn from(v: String) -> Self {
        ConstValue::String(v)
    }
}

impl ConstValue {
    /// The constant pushed by `insn`, if it is a constant-loading
    /// instruction (`aconst_null`, `iconst_*`, `bipush`, `ldc`, ...).
    pub fn of(insn: &Insn<'_>) -> Option<ConstValue> {
        use Opcode::*;
        Some(match insn {
            Insn::Simple(op) => match op {
                AconstNull => ConstValue::Null,
                IconstM1 | Iconst0 | Iconst1 | Iconst2 | Iconst3 | Iconst4 | Iconst5 => {
                    ConstValue::Int(*op as i32 - Iconst0 as i32)
                }
                Lconst0 => ConstValue::Long(0),
                Lconst1 => ConstValue::Long(1),
                Fconst0 => ConstValue::Float(0.0),
                Fconst1 => ConstValue::Float(1.0),
                Fconst2 => ConstValue::Float(2.0),
                Dconst0 => ConstValue::Double(0.0),
                Dconst1 => ConstValue::Double(1.0),
                _ => return None,
            },
            Insn::Int(Bipush | Sipush, v) => ConstValue::Int(*v),
            Insn::Ldc(c) => match c {
                Constant::Int(v) => ConstValue::Int(*v),
                Constant::Long(v) => ConstValue::Long(*v),
                Constant::Float(v) => ConstValue::Float(*v),
                Constant::Double(v) => ConstValue::Double(*v),
                Constant::String(s) => ConstValue::String(s.to_string()),
                Constant::Class(s) => ConstValue::Class(s.to_string()),
                _ => return None,
            },
            _ => return None,
        })
    }

    fn same(&self, other: &ConstValue) -> bool {
        match (self, other) {
            (ConstValue::Float(a), ConstValue::Float(b)) => a.to_bits() == b.to_bits(),
            (ConstValue::Double(a), ConstValue::Double(b)) => a.to_bits() == b.to_bits(),
            _ => self == other,
        }
    }
}

/// Instructions that push a given constant, whatever their encoding
/// (Mixin's `CONSTANT`).
#[derive(Debug, Clone)]
pub struct ConstantPoint(pub ConstValue);

impl InjectionPoint for ConstantPoint {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if ConstValue::of(insn).is_some_and(|c| c.same(&self.0)) {
                out.push(n);
            }
        }
        Ok(())
    }
}

/// Every instruction with one of the given opcodes (generalizes Mixin's
/// `JUMP` and `opcode = ...`).
#[derive(Debug, Clone)]
pub struct OpcodePoint(pub Vec<Opcode>);

impl InjectionPoint for OpcodePoint {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if insn.opcode().is_some_and(|op| self.0.contains(&op)) {
                out.push(n);
            }
        }
        Ok(())
    }
}

/// Every jump instruction, or only those with the given opcode (Mixin's
/// `JUMP`).
pub fn jump(opcode: Option<Opcode>) -> Result<OpcodePoint> {
    Ok(OpcodePoint(match opcode {
        Some(op) if op.is_jump() => vec![op],
        Some(op) => {
            return Err(ErrorKind::BadPointArgs {
                point: "JUMP".into(),
                reason: format!("{} is not a jump", op.mnemonic()),
            }
            .into());
        }
        None => (0..=255u8)
            .filter_map(Opcode::from_u8)
            .filter(|o| o.is_jump())
            .collect(),
    }))
}

/// The start of a constructor's body: right after the `super(...)` or
/// `this(...)` call, where `this` is initialized (Mixin's `CTOR_HEAD`
/// with `enforce = POST_DELEGATE`). In other methods it is the same as
/// [`Head`].
///
/// The call is found by matching `new`s with `invokespecial <init>`s, so
/// objects created while computing the super constructor's arguments are
/// skipped.
#[derive(Debug, Clone, Copy, Default)]
pub struct CtorHead;

impl InjectionPoint for CtorHead {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        if cx.method.name != "<init>" {
            return Head.find(cx, out);
        }
        let mut pending_new = 0usize;
        for (i, insn) in cx.code.real_insns() {
            match insn {
                Insn::Type(Opcode::New, _) => pending_new += 1,
                Insn::Method {
                    op: Opcode::Invokespecial,
                    name,
                    ..
                } if *name == "<init>" => {
                    if pending_new == 0 {
                        if i + 1 < cx.code.insns.len() {
                            out.push(i + 1);
                        }
                        return Ok(());
                    }
                    pending_new -= 1;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// The kind of a local variable access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarOp {
    Load,
    Store,
}

/// Loads or stores of local variables (Mixin's `LOAD` / `STORE`),
/// optionally only of one slot and/or one type.
///
/// `iinc` counts as neither. Used with
/// [`ModifyVariable`](crate::injectors::ModifyVariable), which then picks the
/// variable.
#[derive(Debug, Clone)]
pub struct VarAccess {
    pub op: VarOp,
    pub index: Option<u16>,
    /// A field type (`I`, `J`, `Ljava/lang/String;`, ...); matches the
    /// opcode family (`iload` for `I`, `Z`, `B`, `C`, `S`; `aload` for any
    /// reference).
    pub ty: Option<String>,
}

impl VarAccess {
    pub fn load() -> Self {
        VarAccess {
            op: VarOp::Load,
            index: None,
            ty: None,
        }
    }

    pub fn store() -> Self {
        VarAccess {
            op: VarOp::Store,
            ..Self::load()
        }
    }

    pub fn of_type(mut self, ty: &str) -> Self {
        self.ty = Some(ty.to_owned());
        self
    }

    pub fn index(mut self, index: u16) -> Self {
        self.index = Some(index);
        self
    }
}

/// The load opcode for a field type.
pub(crate) fn load_opcode(ty: &str) -> Opcode {
    match ty.as_bytes().first() {
        Some(b'J') => Opcode::Lload,
        Some(b'F') => Opcode::Fload,
        Some(b'D') => Opcode::Dload,
        Some(b'L' | b'[') => Opcode::Aload,
        _ => Opcode::Iload,
    }
}

/// `(is store, load-family opcode)` of a variable access.
pub(crate) fn var_family(op: Opcode) -> Option<(bool, Opcode)> {
    let v = op as u8;
    match v {
        21..=25 => Some((false, op)),
        54..=58 => Opcode::from_u8(v - 33).map(|l| (true, l)),
        _ => None,
    }
}

impl InjectionPoint for VarAccess {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        let want = self.ty.as_deref().map(load_opcode);
        for (n, insn) in cx.code.real_insns() {
            if let Insn::Var(op, var) = insn {
                let Some((store, family)) = var_family(*op) else {
                    continue;
                };
                if store == (self.op == VarOp::Store)
                    && self.index.is_none_or(|i| i == *var)
                    && want.is_none_or(|w| w == family)
                {
                    out.push(n);
                }
            }
        }
        Ok(())
    }
}
