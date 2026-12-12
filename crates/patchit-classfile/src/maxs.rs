//! Computing `max_stack` and `max_locals`.

use std::collections::HashMap;

use crate::access::AccessFlags;
use crate::descriptor::{method_sizes, type_size};
use crate::error::{Error, Result};
use crate::opcode::Opcode;
use crate::tree::{Code, Insn, Label, VType};

/// Stack effect of an instruction without operands.
fn simple_effect(op: Opcode) -> i32 {
    use Opcode::*;
    match op {
        Nop | Ineg | Lneg | Fneg | Dneg | I2f | L2d | F2i | D2l | I2b | I2c | I2s | Swap
        | Arraylength | Laload | Daload => 0,
        AconstNull | IconstM1 | Iconst0 | Iconst1 | Iconst2 | Iconst3 | Iconst4 | Iconst5
        | Fconst0 | Fconst1 | Fconst2 | Dup | DupX1 | DupX2 | I2l | I2d | F2l | F2d => 1,
        Lconst0 | Lconst1 | Dconst0 | Dconst1 | Dup2 | Dup2X1 | Dup2X2 => 2,
        Iaload | Faload | Aaload | Baload | Caload | Saload | Pop | Iadd | Fadd | Isub | Fsub
        | Imul | Fmul | Idiv | Fdiv | Irem | Frem | Ishl | Lshl | Ishr | Lshr | Iushr | Lushr
        | Iand | Ior | Ixor | L2i | L2f | D2i | D2f | Fcmpl | Fcmpg | Monitorenter
        | Monitorexit | Ireturn | Freturn | Areturn | Athrow => -1,
        Pop2 | Ladd | Dadd | Lsub | Dsub | Lmul | Dmul | Ldiv | Ddiv | Lrem | Drem | Land | Lor
        | Lxor | Lreturn | Dreturn => -2,
        Iastore | Fastore | Aastore | Bastore | Castore | Sastore | Lcmp | Dcmpl | Dcmpg => -3,
        Lastore | Dastore => -4,
        _ => 0,
    }
}

fn effect(insn: &Insn<'_>) -> Result<i32> {
    use Opcode::*;
    Ok(match insn {
        Insn::Label(_) | Insn::LineNumber { .. } | Insn::Frame(_) => 0,
        Insn::Simple(op) => simple_effect(*op),
        Insn::Int(op, _) => (*op != Newarray) as i32,
        Insn::Var(op, _) => match op {
            Iload | Fload | Aload => 1,
            Lload | Dload => 2,
            Istore | Fstore | Astore => -1,
            Lstore | Dstore => -2,
            _ => 0,
        },
        Insn::Type(op, _) => (*op == New) as i32,
        Insn::Field { op, desc, .. } => {
            let s = type_size(desc.as_bytes()) as i32;
            match op {
                Getstatic => s,
                Putstatic => -s,
                Getfield => s - 1,
                _ => -s - 1,
            }
        }
        Insn::Method { op, desc, .. } => {
            let (args, ret) = method_sizes(desc.as_bytes())?;
            ret as i32 - args as i32 - (*op != Invokestatic) as i32
        }
        Insn::InvokeDynamic { desc, .. } => {
            let (args, ret) = method_sizes(desc.as_bytes())?;
            ret as i32 - args as i32
        }
        Insn::Jump(op, _) => match op {
            Goto | GotoW => 0,
            Jsr | JsrW => 1,
            IfIcmpeq | IfIcmpne | IfIcmplt | IfIcmpge | IfIcmpgt | IfIcmple | IfAcmpeq
            | IfAcmpne => -2,
            _ => -1,
        },
        Insn::Ldc(c) => 1 + c.is_wide() as i32,
        Insn::Iinc { .. } => 0,
        Insn::TableSwitch { .. } | Insn::LookupSwitch { .. } => -1,
        Insn::MultiANewArray { dims, .. } => 1 - *dims as i32,
    })
}

fn vtype_size(v: &VType<'_>) -> u32 {
    match v {
        VType::Long | VType::Double => 2,
        _ => 1,
    }
}

/// Computes `(max_stack, max_locals)` for a method body.
pub fn compute_maxs(code: &Code<'_>, access: AccessFlags, desc: &[u8]) -> Result<(u16, u16)> {
    let insns = &code.insns;
    let mut labels: HashMap<Label, usize> = HashMap::new();
    for (i, insn) in insns.iter().enumerate() {
        if let Insn::Label(l) = insn {
            labels.insert(*l, i);
        }
    }
    let pos = |l: &Label| labels.get(l).copied().ok_or(Error::UnplacedLabel(l.0));

    // max_locals
    let (args, _) = method_sizes(desc)?;
    let mut max_locals = args as u32 + (!access.contains(AccessFlags::STATIC)) as u32;
    for insn in insns {
        let used = match insn {
            Insn::Var(op, v) => {
                let wide = matches!(
                    op,
                    Opcode::Lload | Opcode::Dload | Opcode::Lstore | Opcode::Dstore
                );
                *v as u32 + 1 + wide as u32
            }
            Insn::Iinc { var, .. } => *var as u32 + 1,
            Insn::Frame(f) => f.locals.iter().map(vtype_size).sum(),
            _ => 0,
        };
        max_locals = max_locals.max(used);
    }
    for v in &code.local_variables {
        let size = if v.desc.is_empty() {
            1
        } else {
            type_size(v.desc.as_bytes()) as u32
        };
        max_locals = max_locals.max(v.index as u32 + size);
    }

    // max_stack: walk every reachable path once.
    let mut height = vec![-1i32; insns.len()];
    let mut work: Vec<(usize, i32)> = vec![(0, 0)];
    for t in &code.try_catch_blocks {
        work.push((pos(&t.handler)?, 1));
    }
    let mut max_stack = 0i32;
    while let Some((mut i, mut h)) = work.pop() {
        while i < insns.len() && height[i] < 0 {
            height[i] = h;
            let insn = &insns[i];
            h += effect(insn)?;
            if h < 0 {
                return Err(Error::InvalidInstruction("operand stack underflow"));
            }
            max_stack = max_stack.max(h);
            match insn {
                Insn::Jump(op, target) => {
                    work.push((pos(target)?, h));
                    if matches!(op, Opcode::Jsr | Opcode::JsrW) {
                        // The subroutine consumes the return address.
                        h -= 1;
                    }
                }
                Insn::TableSwitch {
                    default, targets, ..
                } => {
                    work.push((pos(default)?, h));
                    for t in targets {
                        work.push((pos(t)?, h));
                    }
                }
                Insn::LookupSwitch { default, pairs } => {
                    work.push((pos(default)?, h));
                    for (_, t) in pairs {
                        work.push((pos(t)?, h));
                    }
                }
                _ => {}
            }
            if insn.opcode().is_some_and(|op| op.ends_block()) {
                break;
            }
            i += 1;
        }
    }
    let max_stack =
        u16::try_from(max_stack).map_err(|_| Error::InvalidInstruction("max_stack overflow"))?;
    let max_locals =
        u16::try_from(max_locals).map_err(|_| Error::InvalidInstruction("max_locals overflow"))?;
    Ok((max_stack, max_locals))
}

impl crate::tree::MethodNode<'_> {
    /// Recomputes `max_stack` and `max_locals` of this method's code, if any.
    pub fn compute_maxs(&mut self) -> Result<()> {
        if let Some(code) = &mut self.code {
            let (s, l) = compute_maxs(code, self.access, self.desc.as_bytes())?;
            code.max_stack = s;
            code.max_locals = l;
        }
        Ok(())
    }
}
