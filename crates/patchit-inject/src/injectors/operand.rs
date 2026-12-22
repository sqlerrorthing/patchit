//! What instructions take from and leave on the operand stack, for the
//! MixinExtras-style injectors.

use patchit_classfile::descriptor::{method_types, type_size};
use patchit_classfile::{Code, CodeBuilder, Insn, Opcode, VType};

use crate::error::{ErrorKind, Result};
use crate::injector::{InjectContext, InsnHandle};
use crate::point::{ArrayOp, ConstValue, accessed_array};

fn s(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A method call, field access or `invokedynamic`: its operands (receiver
/// first, if any) and its result (`V` for none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Operation {
    pub operands: Vec<String>,
    pub result: String,
    /// Whether the first operand is a receiver (`invokevirtual`,
    /// `invokeinterface`, `invokespecial`, `getfield`, `putfield`).
    pub has_receiver: bool,
}

/// The operation `insn` performs, if it is a call (but not of a
/// constructor), a field access or an `invokedynamic`.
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
                let owner = owner.to_string();
                // `array.clone()` names the array type.
                operands.push(match owner.starts_with('[') {
                    true => owner,
                    false => format!("L{owner};"),
                });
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
        Insn::InvokeDynamic { desc, .. } => {
            let d = desc.to_string();
            let (params, ret) = method_types(d.as_bytes()).ok()?;
            Some(Operation {
                operands: params.into_iter().map(s).collect(),
                result: s(ret),
                has_receiver: false,
            })
        }
        _ => None,
    }
}

/// [`operation`] of the instruction at `h`, or its access of an array,
/// whose type data flow tells.
pub(crate) fn operation_at(cx: &InjectContext<'_, '_>, h: InsnHandle) -> Result<Option<Operation>> {
    let Some(insn) = cx.insn(h) else {
        return Ok(None);
    };
    let Some((op, access)) = insn.opcode().and_then(|op| Some((op, ArrayOp::of(op)?))) else {
        if writes_new_object(cx, h, insn)? {
            return Err(ErrorKind::Unsupported(
                "the constructor writes this field before it calls super(..), when the object \
                 cannot be passed to a handler yet: use modify_expression_value on the value, or \
                 pick other writes with ordinal or slice"
                    .into(),
            )
            .into());
        }
        return Ok(operation(insn));
    };
    let types = cx
        .method()
        .types_at(&[h.label()], &cx.class().name, cx.hierarchy.0)?
        .pop()
        .flatten();
    let Some(array) = types.and_then(|t| accessed_array(op, &t)) else {
        return Err(ErrorKind::Unsupported(format!(
            "the type of the array that {} accesses is not known",
            op.mnemonic()
        ))
        .into());
    };
    let elem = array[1..].to_owned();
    let (operands, result) = match access {
        ArrayOp::Get => (vec![array, "I".into()], elem),
        ArrayOp::Set => (vec![array, "I".into(), elem], "V".into()),
        ArrayOp::Length => (vec![array], "I".into()),
    };
    Ok(Some(Operation {
        operands,
        result,
        has_receiver: false,
    }))
}

/// Whether `insn`, at `h`, writes a field of an instance whose constructor
/// has not called `super(..)` yet (as inner classes do with what they
/// capture).
fn writes_new_object(cx: &InjectContext<'_, '_>, h: InsnHandle, insn: &Insn<'_>) -> Result<bool> {
    let Insn::Field {
        op: Opcode::Putfield,
        desc,
        ..
    } = insn
    else {
        return Ok(false);
    };
    if cx.method().name != "<init>" {
        return Ok(false);
    }
    let types = cx
        .method()
        .types_at(&[h.label()], &cx.class().name, cx.hierarchy.0)?
        .pop()
        .flatten();
    let depth = 1 + type_size(desc.as_bytes()) as usize;
    let receiver = types.and_then(|t| {
        let slot = t.stack.len().checked_sub(depth)?;
        Some(t.stack[slot] == VType::UninitializedThis)
    });
    Ok(receiver.unwrap_or(false))
}

/// The instructions that create an object: `new`, its `dup` and the
/// constructor call. `index` is that of the `new` or of the call. `None` if
/// the code there does something else, e.g. calls `super(..)`.
fn creation(code: &Code<'_>, index: usize) -> Option<[usize; 3]> {
    let new = match code.insns.get(index)? {
        Insn::Type(Opcode::New, _) => index,
        Insn::Method { name, .. } if *name == "<init>" => (0..index).rev().find(|&i| {
            matches!(code.insns[i], Insn::Type(Opcode::New, _))
                && constructor_call(code, i) == Some(index)
        })?,
        _ => return None,
    };
    let (dup, _) = code
        .real_insns()
        .find(|(i, _)| *i > new)
        .filter(|(_, i)| matches!(i, Insn::Simple(Opcode::Dup)))?;
    Some([new, dup, constructor_call(code, new)?])
}

/// The operation at `h` that a handler can take the place of, and the
/// instruction that performs it (the constructor call for an object
/// creation, whose operands are the constructor's and whose result is the
/// object).
pub(crate) fn replaceable<'a>(
    cx: &InjectContext<'_, 'a>,
    injector: &str,
    h: InsnHandle,
) -> Result<(Operation, Insn<'a>)> {
    let code = cx.code();
    let found = match creation(code, cx.index(h)) {
        Some([_, _, init]) => match &code.insns[init] {
            i @ Insn::Method { owner, desc, .. } => {
                let d = desc.to_string();
                let (params, _) = method_types(d.as_bytes())?;
                let op = Operation {
                    operands: params.into_iter().map(s).collect(),
                    result: format!("L{owner};"),
                    has_receiver: false,
                };
                Some((op, i.clone()))
            }
            _ => None,
        },
        None => operation_at(cx, h)?.and_then(|op| Some((op, cx.insn(h)?.clone()))),
    };
    found.ok_or_else(|| {
        ErrorKind::UnsupportedTarget {
            injector: injector.into(),
            insn: format!("{:?}", cx.insn(h)),
        }
        .into()
    })
}

/// The anchor of the instruction that performs the operation at `h`: for an
/// object creation, that of the constructor call.
pub(crate) fn operation_anchor(cx: &mut InjectContext<'_, '_>, h: InsnHandle) -> InsnHandle {
    match creation(cx.code(), cx.index(h)) {
        Some([_, _, init]) => cx.handle_at(init),
        None => h,
    }
}

/// Removes the operation [`replaceable`] found at `h`. The builder is where
/// its operands are on the stack.
pub(crate) fn replace<'c, 'a>(
    cx: &'c mut InjectContext<'_, 'a>,
    h: InsnHandle,
) -> Result<CodeBuilder<'c, 'a>> {
    let Some([new, dup, init]) = creation(cx.code(), cx.index(h)) else {
        return cx.replace(h);
    };
    // Later instructions first: anchors move what follows them.
    let init = cx.handle_at(init);
    cx.code_mut().insns.remove(dup);
    let new = cx.handle_at(new);
    // Other injections at the `new` must not take the instruction after it
    // for their target.
    cx.replace(new)?.emit(Insn::Simple(Opcode::Nop));
    cx.replace(init)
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
