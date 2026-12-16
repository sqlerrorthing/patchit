//! What instructions take from and leave on the operand stack, for the
//! MixinExtras-style injectors.

use patchit_classfile::descriptor::method_types;
use patchit_classfile::{Code, Insn, Opcode};

use crate::error::{ErrorKind, Result};
use crate::injector::InjectContext;
use crate::point::ConstValue;

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A method call or field access: its operands (receiver first, if any)
/// and its result (`V` for none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Operation {
    pub operands: Vec<String>,
    pub result: String,
    /// Whether the first operand is a receiver (`invokevirtual`,
    /// `invokeinterface`, `invokespecial`, `getfield`, `putfield`).
    pub has_receiver: bool,
}

/// The operation `insn` performs, if it is a call (but not of a
/// constructor) or a field access.
pub(crate) fn operation(insn: &Insn<'_>) -> Option<Operation> {
    match insn {
        Insn::Method {
            op,
            owner,
            name,
            desc,
            ..
        } => {
            if *name == "<init>" || *name == "<clinit>" {
                return None;
            }
            let d = desc.to_string();
            let (params, ret) = method_types(d.as_bytes()).ok()?;
            let has_receiver = *op != Opcode::Invokestatic;
            let mut operands = Vec::with_capacity(params.len() + 1);
            if has_receiver {
                operands.push(format!("L{owner};"));
            }
            operands.extend(params.into_iter().map(s));
            Some(Operation {
                operands,
                result: s(ret),
                has_receiver,
            })
        }
        Insn::Field {
            op, owner, desc, ..
        } => {
            let recv = format!("L{owner};");
            let ty = desc.to_string();
            let (operands, result, has_receiver) = match op {
                Opcode::Getfield => (vec![recv], ty, true),
                Opcode::Putfield => (vec![recv, ty], "V".to_owned(), true),
                Opcode::Getstatic => (vec![], ty, false),
                Opcode::Putstatic => (vec![ty], "V".to_owned(), false),
                _ => return None,
            };
            Some(Operation {
                operands,
                result,
                has_receiver,
            })
        }
        _ => None,
    }
}

/// The type of the value an instruction pushes, and the index of the
/// instruction after which that value is on the stack (the matching
/// `invokespecial <init>` for a `new`).
///
/// Supported: calls of non-void methods, field reads, constants, `new`
/// (followed by `dup`), `instanceof`, `checkcast` and `arraylength`.
pub(crate) fn expression(code: &Code<'_>, index: usize) -> Option<(String, usize)> {
    let insn = code.insns.get(index)?;
    if let Some(op) = operation(insn) {
        return (op.result != "V").then_some((op.result, index));
    }
    if let Some(c) = ConstValue::of(insn) {
        return Some((const_type(&c).to_owned(), index));
    }
    match insn {
        Insn::Type(Opcode::New, class) => {
            let dup = code.real_insns().find(|(i, _)| *i > index)?;
            if !matches!(dup.1, Insn::Simple(Opcode::Dup)) {
                return None;
            }
            let init = constructor_call(code, index)?;
            Some((format!("L{class};"), init))
        }
        Insn::Type(Opcode::Instanceof, _) => Some(("Z".to_owned(), index)),
        Insn::Type(Opcode::Checkcast, class) => {
            let t = if class.as_bytes().first() == Some(&b'[') {
                class.to_string()
            } else {
                format!("L{class};")
            };
            Some((t, index))
        }
        Insn::Simple(Opcode::Arraylength) => Some(("I".to_owned(), index)),
        _ => None,
    }
}

/// The type of a constant as it is on the stack.
pub(crate) fn const_type(c: &ConstValue) -> &'static str {
    match c {
        ConstValue::Null => "Ljava/lang/Object;",
        ConstValue::Int(_) => "I",
        ConstValue::Long(_) => "J",
        ConstValue::Float(_) => "F",
        ConstValue::Double(_) => "D",
        ConstValue::String(_) => "Ljava/lang/String;",
        ConstValue::Class(_) => "Ljava/lang/Class;",
    }
}

/// The `invokespecial <init>` that initializes the object created by the
/// `new` at `index` (skipping objects created for its arguments).
pub(crate) fn constructor_call(code: &Code<'_>, index: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, insn) in code.real_insns().filter(|(i, _)| *i > index) {
        match insn {
            Insn::Type(Opcode::New, _) => depth += 1,
            Insn::Method {
                op: Opcode::Invokespecial,
                name,
                ..
            } if *name == "<init>" => {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    None
}

/// Whether a handler that takes `values` values (operands, then maybe the
/// target method's parameters) wants the parameters, at a point with
/// `operands` operands. `None` keeps `default`.
pub(crate) fn wants_args(
    cx: &InjectContext<'_, '_>,
    injector: &str,
    values: Option<usize>,
    operands: usize,
    default: bool,
) -> Result<bool> {
    let Some(n) = values else {
        return Ok(default);
    };
    let params = cx.signature()?.0.len();
    if n == operands {
        Ok(false)
    } else if n == operands + params {
        Ok(true)
    } else {
        Err(ErrorKind::Unsupported(format!(
            "{injector}: the handler takes {n} values, but the operation has {operands} \
             operands and the target method {params} parameters"
        ))
        .into())
    }
}
