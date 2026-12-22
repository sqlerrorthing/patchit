//! Computing stack map frames, `max_stack` and `max_locals` from scratch
//! (ASM's `COMPUTE_FRAMES`).
//!
//! The analysis is a classic data-flow fixpoint over the instruction list:
//! every reachable instruction gets the types of its locals and operand
//! stack, states are merged where control flow joins, and a frame is
//! emitted at every point that needs one (jump targets, exception
//! handlers, code after an unconditional transfer). Unreachable code is
//! removed, because the verifier would require frames for it that cannot
//! be computed.

use std::collections::HashMap;

use crate::access::AccessFlags;
use crate::descriptor::{method_sizes, split_field_type, type_size};
use crate::error::{Error, Result};
use crate::hierarchy::{ClassHierarchy, Hierarchy, common_super_class};
use crate::jstr::JStr;
use crate::opcode::{Opcode, array_type};
use crate::tree::*;

const OBJECT: &[u8] = b"java/lang/Object";
const THROWABLE: &[u8] = b"java/lang/Throwable";

fn obj(name: &'static [u8]) -> VType<'static> {
    VType::Object(JStr::from_mutf8(name))
}

fn is_wide(v: &VType<'_>) -> bool {
    matches!(v, VType::Long | VType::Double)
}

fn fail(insn: usize, reason: &'static str) -> Error {
    Error::Frames { insn, reason }
}

/// The verification type of a field descriptor stored in `d[range]`.
fn desc_vtype<'a>(d: &JStr<'a>, start: usize, end: usize) -> VType<'a> {
    match d.as_bytes()[start] {
        b'B' | b'C' | b'I' | b'S' | b'Z' => VType::Integer,
        b'F' => VType::Float,
        b'J' => VType::Long,
        b'D' => VType::Double,
        b'L' => VType::Object(d.slice(start + 1..end - 1)),
        _ => VType::Object(d.slice(start..end)),
    }
}

fn field_vtype<'a>(d: &JStr<'a>) -> Result<VType<'a>> {
    let (t, rest) = split_field_type(d.as_bytes())?;
    if !rest.is_empty() || t.is_empty() {
        return Err(Error::BadDescriptor);
    }
    Ok(desc_vtype(d, 0, d.len()))
}

/// Parameter types (each with its byte range) and return type of a method
/// descriptor.
fn method_vtypes<'a>(d: &JStr<'a>) -> Result<(Vec<VType<'a>>, Option<VType<'a>>)> {
    let bytes = d.as_bytes();
    let mut i = 1;
    let mut params = Vec::new();
    if bytes.first() != Some(&b'(') {
        return Err(Error::BadDescriptor);
    }
    while bytes.get(i) != Some(&b')') {
        let (t, _) = split_field_type(&bytes[i..])?;
        params.push(desc_vtype(d, i, i + t.len()));
        i += t.len();
    }
    let ret = &bytes[i + 1..];
    let ret = if ret == b"V" {
        None
    } else {
        Some(desc_vtype(d, i + 1, bytes.len()))
    };
    Ok((params, ret))
}

/// Locals and operand stack, one entry per slot: a `long`/`double` is
/// followed by a `Top` for its second half.
#[derive(Debug, Clone, PartialEq)]
struct State<'a> {
    locals: Vec<VType<'a>>,
    stack: Vec<VType<'a>>,
}

impl<'a> State<'a> {
    fn push(&mut self, v: VType<'a>) {
        let wide = is_wide(&v);
        self.stack.push(v);
        if wide {
            self.stack.push(VType::Top);
        }
    }

    fn pop(&mut self, slots: usize, at: usize) -> Result<()> {
        if self.stack.len() < slots {
            return Err(fail(at, "operand stack underflow"));
        }
        self.stack.truncate(self.stack.len() - slots);
        Ok(())
    }

    fn pop1(&mut self, at: usize) -> Result<VType<'a>> {
        self.stack.pop().ok_or(fail(at, "operand stack underflow"))
    }

    fn local(&self, i: u16) -> VType<'a> {
        self.locals.get(i as usize).cloned().unwrap_or(VType::Top)
    }

    fn set_local(&mut self, i: u16, v: VType<'a>) {
        let i = i as usize;
        let wide = is_wide(&v);
        let need = i + 1 + wide as usize;
        if self.locals.len() < need {
            self.locals.resize(need, VType::Top);
        }
        if i > 0 && is_wide(&self.locals[i - 1]) {
            self.locals[i - 1] = VType::Top;
        }
        self.locals[i] = v;
        if wide {
            self.locals[i + 1] = VType::Top;
        }
    }

    /// `dup*` family: copies the top `n` slots and inserts them `depth`
    /// slots further down.
    fn dup(&mut self, n: usize, depth: usize, at: usize) -> Result<()> {
        let len = self.stack.len();
        if len < n + depth {
            return Err(fail(at, "operand stack underflow"));
        }
        let copy: Vec<_> = self.stack[len - n..].to_vec();
        let pos = len - n - depth;
        self.stack.splice(pos..pos, copy);
        Ok(())
    }

    /// Converts to the frame representation (wide types take one entry,
    /// trailing `Top` locals dropped).
    fn to_frame(&self) -> Frame<'a> {
        fn compact<'a>(slots: &[VType<'a>]) -> Vec<VType<'a>> {
            let mut out = Vec::with_capacity(slots.len());
            let mut i = 0;
            while i < slots.len() {
                let wide = is_wide(&slots[i]);
                out.push(slots[i].clone());
                i += 1 + wide as usize;
            }
            out
        }
        let mut locals = &self.locals[..];
        while let [rest @ .., VType::Top] = locals {
            // Keep the `Top` that is the second half of a long/double.
            if matches!(rest.last(), Some(v) if is_wide(v)) {
                break;
            }
            locals = rest;
        }
        Frame {
            locals: compact(locals),
            stack: compact(&self.stack),
        }
    }
}

struct Analyzer<'a, 'h> {
    hierarchy: &'h dyn ClassHierarchy,
    class_name: JStr<'a>,
    /// Class created by the `new` instruction placed at each label.
    new_types: HashMap<Label, JStr<'a>>,
}

impl<'a> Analyzer<'a, '_> {
    /// Common super type of two reference types (internal names or array
    /// descriptors).
    fn merge_refs(&self, a: &JStr<'a>, b: &JStr<'a>) -> Result<JStr<'a>> {
        let (x, y) = (a.as_bytes(), b.as_bytes());
        let (ax, ay) = (x.first() == Some(&b'['), y.first() == Some(&b'['));
        let merged = match (ax, ay) {
            (false, false) => common_super_class(self.hierarchy, x, y)?,
            (true, true) => {
                let dx = x.iter().take_while(|&&c| c == b'[').count();
                let dy = y.iter().take_while(|&&c| c == b'[').count();
                let k = dx.min(dy);
                let (ex, ey) = (&x[k..], &y[k..]);
                let (dims, elem) = if ex.len() == 1 || ey.len() == 1 {
                    // A primitive element type on either side.
                    (k - 1, OBJECT.to_vec())
                } else if ex[0] == b'L' && ey[0] == b'L' {
                    let c = common_super_class(
                        self.hierarchy,
                        &ex[1..ex.len() - 1],
                        &ey[1..ey.len() - 1],
                    )?;
                    (k, c)
                } else {
                    (k, OBJECT.to_vec())
                };
                if dims == 0 {
                    elem
                } else {
                    let mut d = vec![b'['; dims];
                    d.push(b'L');
                    d.extend_from_slice(&elem);
                    d.push(b';');
                    d
                }
            }
            _ => OBJECT.to_vec(),
        };
        if merged == x {
            Ok(a.clone())
        } else if merged == y {
            Ok(b.clone())
        } else {
            Ok(JStr::from_mutf8_owned(merged))
        }
    }

    fn merge_type(&self, a: &VType<'a>, b: &VType<'a>) -> Result<VType<'a>> {
        use VType::*;
        Ok(match (a, b) {
            _ if a == b => a.clone(),
            (Null, Object(_)) => b.clone(),
            (Object(_), Null) => a.clone(),
            (Object(x), Object(y)) => Object(self.merge_refs(x, y)?),
            _ => Top,
        })
    }

    /// Merges `incoming` into `target`; returns whether `target` changed.
    fn merge_into(
        &self,
        target: &mut Option<State<'a>>,
        incoming: &State<'a>,
        at: usize,
    ) -> Result<bool> {
        let Some(cur) = target else {
            *target = Some(incoming.clone());
            return Ok(true);
        };
        if cur.stack.len() != incoming.stack.len() {
            return Err(fail(
                at,
                "operand stack height differs where control flow joins",
            ));
        }
        let mut changed = false;
        for (c, n) in cur.stack.iter_mut().zip(&incoming.stack) {
            let m = self.merge_type(c, n)?;
            if m != *c {
                *c = m;
                changed = true;
            }
        }
        // A local missing on either side is `Top`.
        let len = cur.locals.len().max(incoming.locals.len());
        for i in 0..len {
            let n = incoming.locals.get(i).unwrap_or(&VType::Top);
            if i >= cur.locals.len() {
                // Was implicitly `Top`; stays `Top`.
                continue;
            }
            let m = self.merge_type(&cur.locals[i], n)?;
            if m != cur.locals[i] {
                cur.locals[i] = m;
                changed = true;
            }
        }
        // The second half of a long/double that no longer is one must be
        // `Top` already, so no fix-up is needed.
        Ok(changed)
    }

    /// Applies one real instruction to `s`.
    fn execute(
        &self,
        insn: &Insn<'a>,
        at: usize,
        new_label: Option<Label>,
        s: &mut State<'a>,
    ) -> Result<()> {
        use Opcode::*;
        match insn {
            Insn::Label(_) | Insn::LineNumber { .. } | Insn::Frame(_) => {}
            Insn::Simple(op) => self.simple(*op, at, s)?,
            Insn::Int(op, v) => match op {
                Bipush | Sipush => s.push(VType::Integer),
                Newarray => {
                    s.pop(1, at)?;
                    let d: &'static [u8] = match *v {
                        array_type::BOOLEAN => b"[Z",
                        array_type::CHAR => b"[C",
                        array_type::FLOAT => b"[F",
                        array_type::DOUBLE => b"[D",
                        array_type::BYTE => b"[B",
                        array_type::SHORT => b"[S",
                        array_type::INT => b"[I",
                        array_type::LONG => b"[J",
                        _ => return Err(fail(at, "bad newarray type")),
                    };
                    s.push(obj(d));
                }
                _ => return Err(Error::InvalidInstruction("Insn::Int with a wrong opcode")),
            },
            Insn::Var(op, var) => match op {
                Iload => s.push(VType::Integer),
                Lload => s.push(VType::Long),
                Fload => s.push(VType::Float),
                Dload => s.push(VType::Double),
                Aload => s.push(s.local(*var)),
                Istore | Fstore | Astore => {
                    let v = s.pop1(at)?;
                    s.set_local(*var, v);
                }
                Lstore => {
                    s.pop(2, at)?;
                    s.set_local(*var, VType::Long);
                }
                Dstore => {
                    s.pop(2, at)?;
                    s.set_local(*var, VType::Double);
                }
                _ => return Err(fail(at, "jsr/ret are not supported with computed frames")),
            },
            Insn::Iinc { var, .. } => s.set_local(*var, VType::Integer),
            Insn::Type(op, t) => match op {
                New => {
                    let l = new_label.ok_or(fail(at, "`new` without a label"))?;
                    s.push(VType::Uninitialized(l));
                }
                Anewarray => {
                    s.pop(1, at)?;
                    let mut d = vec![b'['];
                    if t.as_bytes().first() == Some(&b'[') {
                        d.extend_from_slice(t.as_bytes());
                    } else {
                        d.push(b'L');
                        d.extend_from_slice(t.as_bytes());
                        d.push(b';');
                    }
                    s.push(VType::Object(JStr::from_mutf8_owned(d)));
                }
                Checkcast => {
                    s.pop(1, at)?;
                    s.push(VType::Object(t.clone()));
                }
                Instanceof => {
                    s.pop(1, at)?;
                    s.push(VType::Integer);
                }
                _ => return Err(Error::InvalidInstruction("Insn::Type with a wrong opcode")),
            },
            Insn::Field { op, desc, .. } => {
                let size = type_size(desc.as_bytes()) as usize;
                match op {
                    Getstatic => s.push(field_vtype(desc)?),
                    Putstatic => s.pop(size, at)?,
                    Getfield => {
                        s.pop(1, at)?;
                        s.push(field_vtype(desc)?);
                    }
                    _ => s.pop(size + 1, at)?,
                }
            }
            Insn::Method { op, name, desc, .. } => {
                let (args, _) = method_sizes(desc.as_bytes())?;
                s.pop(args as usize, at)?;
                if *op != Invokestatic {
                    let receiver = s.pop1(at)?;
                    if *op == Invokespecial && *name == "<init>" {
                        let init = match &receiver {
                            VType::UninitializedThis => VType::Object(self.class_name.clone()),
                            VType::Uninitialized(l) => VType::Object(
                                self.new_types
                                    .get(l)
                                    .cloned()
                                    .ok_or(fail(at, "constructor call on an unknown `new`"))?,
                            ),
                            _ => VType::Top,
                        };
                        if init != VType::Top {
                            for v in s.locals.iter_mut().chain(s.stack.iter_mut()) {
                                if *v == receiver {
                                    *v = init.clone();
                                }
                            }
                        }
                    }
                }
                if let (_, Some(ret)) = method_vtypes(desc)? {
                    s.push(ret);
                }
            }
            Insn::InvokeDynamic { desc, .. } => {
                let (args, _) = method_sizes(desc.as_bytes())?;
                s.pop(args as usize, at)?;
                if let (_, Some(ret)) = method_vtypes(desc)? {
                    s.push(ret);
                }
            }
            Insn::Jump(op, _) => match op {
                Goto | GotoW => {}
                IfIcmpeq | IfIcmpne | IfIcmplt | IfIcmpge | IfIcmpgt | IfIcmple | IfAcmpeq
                | IfAcmpne => s.pop(2, at)?,
                Jsr | JsrW => {
                    return Err(fail(at, "jsr/ret are not supported with computed frames"));
                }
                _ => s.pop(1, at)?,
            },
            Insn::Ldc(c) => s.push(match c {
                Constant::Int(_) => VType::Integer,
                Constant::Float(_) => VType::Float,
                Constant::Long(_) => VType::Long,
                Constant::Double(_) => VType::Double,
                Constant::String(_) => obj(b"java/lang/String"),
                Constant::Class(_) => obj(b"java/lang/Class"),
                Constant::MethodType(_) => obj(b"java/lang/invoke/MethodType"),
                Constant::MethodHandle(_) => obj(b"java/lang/invoke/MethodHandle"),
                Constant::Dynamic(d) => field_vtype(&d.desc)?,
            }),
            Insn::TableSwitch { .. } | Insn::LookupSwitch { .. } => s.pop(1, at)?,
            Insn::MultiANewArray { desc, dims } => {
                s.pop(*dims as usize, at)?;
                s.push(VType::Object(desc.clone()));
            }
        }
        Ok(())
    }

    fn simple(&self, op: Opcode, at: usize, s: &mut State<'a>) -> Result<()> {
        use Opcode::*;
        use VType::*;
        let (pop, push): (usize, Option<VType<'a>>) = match op {
            Nop | Return => (0, None),
            AconstNull => (0, Some(Null)),
            IconstM1 | Iconst0 | Iconst1 | Iconst2 | Iconst3 | Iconst4 | Iconst5 => {
                (0, Some(Integer))
            }
            Lconst0 | Lconst1 => (0, Some(Long)),
            Fconst0 | Fconst1 | Fconst2 => (0, Some(Float)),
            Dconst0 | Dconst1 => (0, Some(Double)),
            Iaload | Baload | Caload | Saload => (2, Some(Integer)),
            Laload => (2, Some(Long)),
            Faload => (2, Some(Float)),
            Daload => (2, Some(Double)),
            Aaload => {
                s.pop(1, at)?;
                let elem = match s.pop1(at)? {
                    Object(d) if d.as_bytes().len() > 1 && d.as_bytes()[0] == b'[' => {
                        desc_vtype(&d, 1, d.len())
                    }
                    Null => Null,
                    _ => return Err(fail(at, "aaload on a value that is not an array")),
                };
                s.push(elem);
                return Ok(());
            }
            Iastore | Fastore | Aastore | Bastore | Castore | Sastore => (3, None),
            Lastore | Dastore => (4, None),
            Pop => (1, None),
            Pop2 => (2, None),
            Dup => return s.dup(1, 0, at),
            DupX1 => return s.dup(1, 1, at),
            DupX2 => return s.dup(1, 2, at),
            Dup2 => return s.dup(2, 0, at),
            Dup2X1 => return s.dup(2, 1, at),
            Dup2X2 => return s.dup(2, 2, at),
            Swap => {
                let len = s.stack.len();
                if len < 2 {
                    return Err(fail(at, "operand stack underflow"));
                }
                s.stack.swap(len - 1, len - 2);
                return Ok(());
            }
            Iadd | Isub | Imul | Idiv | Irem | Ishl | Ishr | Iushr | Iand | Ior | Ixor => {
                (2, Some(Integer))
            }
            Ladd | Lsub | Lmul | Ldiv | Lrem | Land | Lor | Lxor => (4, Some(Long)),
            Lshl | Lshr | Lushr => (3, Some(Long)),
            Fadd | Fsub | Fmul | Fdiv | Frem => (2, Some(Float)),
            Dadd | Dsub | Dmul | Ddiv | Drem => (4, Some(Double)),
            Ineg | I2b | I2c | I2s | F2i => (1, Some(Integer)),
            Lneg | D2l => (2, Some(Long)),
            Fneg | I2f => (1, Some(Float)),
            Dneg | L2d => (2, Some(Double)),
            I2l | F2l => (1, Some(Long)),
            I2d | F2d => (1, Some(Double)),
            L2i | D2i => (2, Some(Integer)),
            L2f | D2f => (2, Some(Float)),
            Lcmp | Dcmpl | Dcmpg => (4, Some(Integer)),
            Fcmpl | Fcmpg => (2, Some(Integer)),
            Ireturn | Freturn | Areturn | Athrow | Monitorenter | Monitorexit => (1, None),
            Lreturn | Dreturn => (2, None),
            Arraylength => (1, Some(Integer)),
            _ => {
                return Err(Error::InvalidInstruction(
                    "Insn::Simple with a wrong opcode",
                ));
            }
        };
        s.pop(pop, at)?;
        if let Some(v) = push {
            s.push(v);
        }
        Ok(())
    }
}

/// The locals on method entry, one entry per slot.
fn initial_state<'a>(
    class_name: &JStr<'a>,
    access: AccessFlags,
    name: &[u8],
    desc: &JStr<'a>,
) -> Result<State<'a>> {
    let mut s = State {
        locals: Vec::new(),
        stack: Vec::new(),
    };
    if !access.contains(AccessFlags::STATIC) {
        s.locals
            .push(if name == b"<init>" && class_name.as_bytes() != OBJECT {
                VType::UninitializedThis
            } else {
                VType::Object(class_name.clone())
            });
    }
    for p in method_vtypes(desc)?.0 {
        let wide = is_wide(&p);
        s.locals.push(p);
        if wide {
            s.locals.push(VType::Top);
        }
    }
    Ok(s)
}

/// Upper bound on the encoded size of an instruction, independent of the
/// constant pool and of its position.
fn max_insn_size(insn: &Insn<'_>) -> Result<u32> {
    Ok(match insn {
        Insn::Jump(..) => 8,
        Insn::Ldc(_) => 3,
        // At pc 0 a switch gets the maximum padding of 3 bytes.
        _ => crate::write::insn_size(insn, 0, false, 0)?,
    })
}

/// Rewrites conditional jumps that may not fit into a 16-bit offset as
/// `if<!cond> skip; goto_w target; skip:`. Frames must be computed after
/// this, since it adds a branch target.
fn widen_far_jumps(code: &mut Code<'_>) -> Result<()> {
    let mut offsets = Vec::with_capacity(code.insns.len() + 1);
    let mut pc = 0u64;
    for insn in &code.insns {
        offsets.push(pc);
        pc += max_insn_size(insn)? as u64;
    }
    offsets.push(pc);
    if pc <= i16::MAX as u64 {
        return Ok(());
    }
    let labels: HashMap<Label, usize> = code
        .insns
        .iter()
        .enumerate()
        .filter_map(|(i, x)| match x {
            Insn::Label(l) => Some((*l, i)),
            _ => None,
        })
        .collect();
    let mut far = Vec::new();
    for (i, insn) in code.insns.iter().enumerate() {
        if let Insn::Jump(op, target) = insn
            && op.is_conditional_jump()
        {
            let t = *labels.get(target).ok_or(Error::UnplacedLabel(target.0))?;
            let delta = offsets[t] as i64 - offsets[i] as i64;
            if i16::try_from(delta).is_err() {
                far.push(i);
            }
        }
    }
    for &i in far.iter().rev() {
        let Insn::Jump(op, target) = code.insns[i].clone() else {
            unreachable!()
        };
        let skip = code.new_label();
        let inv = op.invert_condition().expect("conditional jump");
        code.insns.splice(
            i..=i,
            [
                Insn::Jump(inv, skip),
                Insn::Jump(Opcode::Goto, target),
                Insn::Label(skip),
            ],
        );
    }
    Ok(())
}

/// Computes stack map frames, `max_stack` and `max_locals` for a method
/// body and stores them in `code`.
///
/// Existing [`Insn::Frame`]s are discarded and new ones inserted where the
/// verifier needs them. Unreachable instructions are removed (together with
/// exception table entries that only covered them). Conditional jumps that
/// could be too far for a 16-bit offset are rewritten through `goto_w`.
/// `jsr`/`ret` are not supported (they are forbidden in class files that
/// have frames anyway).
///
/// `class_name` is the internal name of the class that declares the
/// method. `hierarchy` is consulted when two different classes meet at a
/// join point; see [`crate::hierarchy`].
pub fn compute_frames<'a>(
    code: &mut Code<'a>,
    class_name: &JStr<'a>,
    access: AccessFlags,
    name: &[u8],
    desc: &JStr<'a>,
    hierarchy: &dyn ClassHierarchy,
) -> Result<()> {
    analyze(code, class_name, access, name, desc, hierarchy, &[]).map(drop)
}

/// The verification types of the local variable and operand stack slots at
/// one point of a method, see [`MethodNode::types_at`].
#[derive(Debug, Clone, PartialEq)]
pub struct SlotTypes<'a> {
    /// One entry per slot: a `long`/`double` is followed by [`VType::Top`].
    /// Slots past the end are unset.
    pub locals: Vec<VType<'a>>,
    /// Bottom first; a `long`/`double` is followed by [`VType::Top`].
    pub stack: Vec<VType<'a>>,
}

/// [`compute_frames`], also returning the types at the labels `probes`
/// (`None` for the unreachable ones).
fn analyze<'a>(
    code: &mut Code<'a>,
    class_name: &JStr<'a>,
    access: AccessFlags,
    name: &[u8],
    desc: &JStr<'a>,
    hierarchy: &dyn ClassHierarchy,
    probes: &[Label],
) -> Result<Vec<Option<SlotTypes<'a>>>> {
    code.insns.retain(|i| !matches!(i, Insn::Frame(_)));
    widen_far_jumps(code)?;

    // Make sure every `new` has a label at its position, for
    // `Uninitialized(label)` entries.
    let mut new_types = HashMap::new();
    let mut new_labels: HashMap<usize, Label> = HashMap::new();
    {
        let old = std::mem::take(&mut code.insns);
        let mut out = Vec::with_capacity(old.len() + 4);
        for insn in old {
            if let Insn::Type(Opcode::New, t) = &insn {
                let existing = out
                    .iter()
                    .rev()
                    .take_while(|i: &&Insn<'_>| i.is_pseudo())
                    .find_map(|i| match i {
                        Insn::Label(l) => Some(*l),
                        _ => None,
                    });
                let l = match existing {
                    Some(l) => l,
                    None => {
                        let l = code.new_label();
                        out.push(Insn::Label(l));
                        l
                    }
                };
                new_types.insert(l, t.clone());
                new_labels.insert(out.len(), l);
            }
            out.push(insn);
        }
        code.insns = out;
    }

    let insns = &code.insns;
    let n = insns.len();
    let mut labels: HashMap<Label, usize> = HashMap::new();
    for (i, insn) in insns.iter().enumerate() {
        if let Insn::Label(l) = insn {
            labels.insert(*l, i);
        }
    }
    let pos = |l: &Label| labels.get(l).copied().ok_or(Error::UnplacedLabel(l.0));
    let handlers = code
        .try_catch_blocks
        .iter()
        .map(|t| {
            let ty = match &t.catch_type {
                Some(c) => VType::Object(c.clone()),
                None => obj(THROWABLE),
            };
            Ok((pos(&t.start)?, pos(&t.end)?, pos(&t.handler)?, ty))
        })
        .collect::<Result<Vec<_>>>()?;

    let analyzer = Analyzer {
        hierarchy,
        class_name: class_name.clone(),
        new_types,
    };

    let mut states: Vec<Option<State<'a>>> = vec![None; n];
    let mut queued = vec![false; n];
    let mut work: Vec<usize> = Vec::new();
    if n == 0 {
        return Err(Error::InvalidInstruction("empty method body"));
    }
    states[0] = Some(initial_state(class_name, access, name, desc)?);
    work.push(0);
    queued[0] = true;
    let mut max_stack = 0usize;
    let mut max_locals = states[0].as_ref().unwrap().locals.len();
    // Indices of instructions that start a basic block and need a frame.
    let mut targets = vec![false; n];
    for &(_, _, h, _) in &handlers {
        targets[h] = true;
    }

    let flow_to = |states: &mut Vec<Option<State<'a>>>,
                   queued: &mut Vec<bool>,
                   work: &mut Vec<usize>,
                   to: usize,
                   s: &State<'a>,
                   at: usize|
     -> Result<()> {
        if to >= n {
            return Err(fail(at, "execution falls off the end of the code"));
        }
        if analyzer.merge_into(&mut states[to], s, at)? && !queued[to] {
            queued[to] = true;
            work.push(to);
        }
        Ok(())
    };

    while let Some(i) = work.pop() {
        queued[i] = false;
        let mut s = states[i].clone().expect("queued state");
        let insn = &insns[i];
        if insn.is_pseudo() {
            flow_to(&mut states, &mut queued, &mut work, i + 1, &s, i)?;
            continue;
        }
        for (start, end, handler, ty) in &handlers {
            if *start < i && i < *end {
                let hs = State {
                    locals: s.locals.clone(),
                    stack: vec![ty.clone()],
                };
                max_stack = max_stack.max(1);
                flow_to(&mut states, &mut queued, &mut work, *handler, &hs, i)?;
            }
        }
        analyzer.execute(insn, i, new_labels.get(&i).copied(), &mut s)?;
        max_stack = max_stack.max(s.stack.len());
        max_locals = max_locals.max(s.locals.len());
        let op = insn.opcode().expect("real instruction");
        match insn {
            Insn::Jump(op, t) => {
                let t = pos(t)?;
                targets[t] = true;
                flow_to(&mut states, &mut queued, &mut work, t, &s, i)?;
                if op.is_conditional_jump() {
                    flow_to(&mut states, &mut queued, &mut work, i + 1, &s, i)?;
                }
            }
            Insn::TableSwitch {
                default,
                targets: ts,
                ..
            } => {
                for t in std::iter::once(default).chain(ts) {
                    let t = pos(t)?;
                    targets[t] = true;
                    flow_to(&mut states, &mut queued, &mut work, t, &s, i)?;
                }
            }
            Insn::LookupSwitch { default, pairs } => {
                for t in std::iter::once(default).chain(pairs.iter().map(|(_, l)| l)) {
                    let t = pos(t)?;
                    targets[t] = true;
                    flow_to(&mut states, &mut queued, &mut work, t, &s, i)?;
                }
            }
            _ if op.ends_block() => {}
            _ => flow_to(&mut states, &mut queued, &mut work, i + 1, &s, i)?,
        }
    }

    let probed = probes
        .iter()
        .map(|l| {
            Ok(states[pos(l)?].as_ref().map(|s| SlotTypes {
                locals: s.locals.clone(),
                stack: s.stack.clone(),
            }))
        })
        .collect::<Result<Vec<_>>>()?;

    // Which real instructions need a frame: block starts that are jump
    // targets or handlers, and code right after an unconditional transfer.
    let mut need_frame = vec![false; n];
    let mut pending = false;
    let mut after_transfer = false;
    for (i, insn) in insns.iter().enumerate() {
        if targets[i] {
            pending = true;
        }
        if insn.is_pseudo() {
            continue;
        }
        let live = states[i].is_some();
        if live && (pending || after_transfer) {
            need_frame[i] = true;
        }
        pending = false;
        if live {
            after_transfer = insn.opcode().is_some_and(|op| op.ends_block());
        }
    }

    // Exception ranges that still cover live code.
    let keep_tcb: Vec<bool> = handlers
        .iter()
        .map(|(start, end, _, _)| {
            (start + 1..*end).any(|i| i < n && !insns[i].is_pseudo() && states[i].is_some())
        })
        .collect();

    // Rebuild the instruction list.
    let old = std::mem::take(&mut code.insns);
    let mut out = Vec::with_capacity(old.len() + 8);
    for (i, insn) in old.into_iter().enumerate() {
        if insn.is_pseudo() {
            out.push(insn);
            continue;
        }
        let Some(s) = &states[i] else { continue };
        if need_frame[i] {
            out.push(Insn::Frame(s.to_frame()));
        }
        out.push(insn);
    }
    // Drop debug entries that would start past the last instruction.
    let mut real_after = vec![false; out.len() + 1];
    for i in (0..out.len()).rev() {
        real_after[i] = real_after[i + 1] || !out[i].is_pseudo();
    }
    let mut keep = real_after.iter().copied();
    out.retain(|i| {
        let k = keep.next().unwrap();
        !matches!(i, Insn::LineNumber { .. }) || k
    });
    let label_live: HashMap<Label, bool> = {
        let mut real_after = vec![false; out.len() + 1];
        for i in (0..out.len()).rev() {
            real_after[i] = real_after[i + 1] || !out[i].is_pseudo();
        }
        out.iter()
            .enumerate()
            .filter_map(|(i, x)| match x {
                Insn::Label(l) => Some((*l, real_after[i])),
                _ => None,
            })
            .collect()
    };
    code.insns = out;
    let mut k = keep_tcb.into_iter();
    code.try_catch_blocks.retain(|_| k.next().unwrap());
    code.local_variables
        .retain(|v| label_live.get(&v.start).copied().unwrap_or(false));

    for v in &code.local_variables {
        let size = if v.desc.is_empty() {
            1
        } else {
            type_size(v.desc.as_bytes()) as usize
        };
        max_locals = max_locals.max(v.index as usize + size);
    }
    code.max_stack =
        u16::try_from(max_stack).map_err(|_| Error::InvalidInstruction("max_stack overflow"))?;
    code.max_locals =
        u16::try_from(max_locals).map_err(|_| Error::InvalidInstruction("max_locals overflow"))?;
    Ok(probed)
}

impl<'a> MethodNode<'a> {
    /// The verification types of the local variable slots at `label`, one
    /// entry per slot (a `long`/`double` is followed by [`VType::Top`];
    /// slots past the end are unset). `None` if the method has no code or
    /// the label is unreachable. The method is not changed.
    pub fn locals_at(
        &self,
        label: Label,
        class_name: &JStr<'a>,
        hierarchy: &dyn ClassHierarchy,
    ) -> Result<Option<Vec<VType<'a>>>> {
        let types = self.types_at(&[label], class_name, hierarchy)?.pop();
        Ok(types.flatten().map(|t| t.locals))
    }

    /// The verification types of the local variables and the operand stack
    /// at each of the labels; `None` for unreachable ones and if the method
    /// has no code. The method is not changed.
    pub fn types_at(
        &self,
        labels: &[Label],
        class_name: &JStr<'a>,
        hierarchy: &dyn ClassHierarchy,
    ) -> Result<Vec<Option<SlotTypes<'a>>>> {
        let Some(code) = &self.code else {
            return Ok(vec![None; labels.len()]);
        };
        analyze(
            &mut code.clone(),
            class_name,
            self.access,
            self.name.as_bytes(),
            &self.desc,
            hierarchy,
            labels,
        )
    }

    /// Computes frames and maxs for this method's code, if any. See
    /// [`compute_frames`].
    pub fn compute_frames(
        &mut self,
        class_name: &JStr<'a>,
        hierarchy: &dyn ClassHierarchy,
    ) -> Result<()> {
        if let Some(code) = &mut self.code {
            compute_frames(
                code,
                class_name,
                self.access,
                self.name.as_bytes(),
                &self.desc,
                hierarchy,
            )?;
        }
        Ok(())
    }
}

impl<'a> ClassNode<'a> {
    /// Computes frames and maxs for every method (see [`compute_frames`]).
    /// The class itself is added to `hierarchy`. For class files older than
    /// Java 6 (major version < 50) only maxs are computed.
    pub fn compute_frames(&mut self, hierarchy: &dyn ClassHierarchy) -> Result<()> {
        if self.major_version < 50 {
            for m in &mut self.methods {
                m.compute_maxs()?;
            }
            return Ok(());
        }
        let mut this = Hierarchy::new();
        this.add_node(self);
        let h = crate::hierarchy::Chain(&this, hierarchy);
        let name = self.name.clone();
        for m in &mut self.methods {
            m.compute_frames(&name, &h)?;
        }
        Ok(())
    }
}
