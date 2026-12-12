//! Injection points: *where* in a method an injector acts (Mixin's `@At`).
//!
//! An [`InjectionPoint`] scans a method body and reports the positions of
//! the instructions it matches. [`At`] wraps a point with the modifiers that
//! every point supports — [`Slice`], `ordinal` and [`Shift`] — so point
//! implementations only have to answer "which instructions match?".
//!
//! Built-in points live in this module ([`Head`], [`Return`], [`Tail`],
//! [`Invoke`], [`FieldAccess`], [`New`], [`ConstantPoint`], [`OpcodePoint`]).
//! Custom ones implement [`InjectionPoint`] (or wrap a closure with
//! [`from_fn`]) and can be registered by name in a
//! [`PointRegistry`](crate::PointRegistry).

use std::fmt;
use std::sync::Arc;

use patchit_classfile::{ClassNode, Code, Constant, Insn, MethodNode, Opcode};

use crate::error::{ErrorKind, Result};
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
}

impl<T: InjectionPoint + ?Sized> InjectionPoint for Arc<T> {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        (**self).find(cx, out)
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

    /// Reads and writes of a field, e.g. `field("Lcom/x/P;speed:F")`.
    pub fn field(target: &str) -> Result<Self> {
        Ok(At::new(FieldAccess::new(MemberRef::parse(target)?)))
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

fn is_return(insn: &Insn<'_>) -> bool {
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

/// Object creation: the `new` instruction of the given class, or of any
/// class (Mixin's `NEW`).
#[derive(Debug, Clone, Default)]
pub struct New {
    pub class: Option<String>,
}

impl InjectionPoint for New {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        for (n, insn) in cx.code.real_insns() {
            if let Insn::Type(Opcode::New, t) = insn {
                if self.class.as_deref().is_none_or(|c| *t == *c) {
                    out.push(n);
                }
            }
        }
        Ok(())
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
