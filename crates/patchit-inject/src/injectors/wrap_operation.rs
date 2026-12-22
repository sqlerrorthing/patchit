use patchit_classfile::{Constant, Handle, HandleKind, Insn, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::runtime::OPERATION;

/// Wraps a method call or a field access in a handler that decides whether
/// and how to run it (MixinExtras' `@WrapOperation`).
///
/// The handler takes the operands of the operation, an
/// [`Operation`](crate::runtime) that performs the original operation
/// when called, and the target instance last (`with_this`, ignored for
/// static methods). It returns what the operation would have returned:
///
/// | Operation | Handler descriptor |
/// |-----------|--------------------|
/// | `invokestatic O.m(A)R` | `(A Operation [this])R` |
/// | `invokevirtual`/`invokeinterface`/`invokespecial O.m(A)R` | `(LO; A Operation [this])R` |
/// | `getfield O.f:T` | `(LO; Operation [this])T` |
/// | `putfield O.f:T` | `(LO; T Operation [this])V` |
/// | `getstatic O.f:T` | `(Operation [this])T` |
/// | `putstatic O.f:T` | `(T Operation [this])V` |
///
/// `Operation.call(Object[])` takes the operands (receiver first, boxed)
/// and returns the result (boxed, `null` for `void`). The handler may call
/// it with other operands, several times, or not at all. Unlike
/// [`Redirect`](super::Redirect), the original operation stays reachable,
/// so other code that wraps the same call keeps working.
///
/// The operation is passed as a `MethodHandle` constant loaded in the
/// target class, so it may refer to private members and works when only
/// method bodies may change (retransformation). That needs class file
/// version 51 (Java 7) or later. Constructor calls (`<init>`) cannot be
/// wrapped, and two wraps or redirects of the same instruction are a
/// conflict.
#[derive(Debug, Clone)]
pub struct WrapOperation {
    pub handler: Handler,
    pub with_this: bool,
}

impl WrapOperation {
    pub fn new(handler: Handler) -> Self {
        WrapOperation {
            handler,
            with_this: false,
        }
    }

    pub fn with_this(mut self, yes: bool) -> Self {
        self.with_this = yes;
        self
    }
}

/// The operands, the result and the method handle of an operation.
fn operation<'a>(insn: Option<&Insn<'a>>) -> Result<(String, String, Handle<'a>)> {
    let unsupported = || {
        crate::Error::from(ErrorKind::UnsupportedTarget {
            injector: "wrap_operation".into(),
            insn: format!("{insn:?}"),
        })
    };
    Ok(match insn {
        Some(Insn::Method {
            op,
            owner,
            name,
            desc,
            interface,
        }) => {
            if *name == "<init>" {
                return Err(unsupported());
            }
            let d = desc.to_string();
            let close = d.find(')').ok_or_else(unsupported)?;
            let (kind, recv) = match op {
                Opcode::Invokestatic => (HandleKind::InvokeStatic, String::new()),
                Opcode::Invokevirtual => (HandleKind::InvokeVirtual, format!("L{owner};")),
                Opcode::Invokeinterface => (HandleKind::InvokeInterface, format!("L{owner};")),
                Opcode::Invokespecial => (HandleKind::InvokeSpecial, format!("L{owner};")),
                _ => return Err(unsupported()),
            };
            (
                format!("{recv}{}", &d[1..close]),
                d[close + 1..].to_owned(),
                Handle {
                    kind,
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: desc.clone(),
                    interface: *interface,
                },
            )
        }
        Some(Insn::Field {
            op,
            owner,
            name,
            desc,
        }) => {
            let (kind, params, ret) = match op {
                Opcode::Getfield => (HandleKind::GetField, format!("L{owner};"), desc.to_string()),
                Opcode::Putfield => (
                    HandleKind::PutField,
                    format!("L{owner};{desc}"),
                    "V".to_owned(),
                ),
                Opcode::Getstatic => (HandleKind::GetStatic, String::new(), desc.to_string()),
                Opcode::Putstatic => (HandleKind::PutStatic, desc.to_string(), "V".to_owned()),
                _ => return Err(unsupported()),
            };
            (
                params,
                ret,
                Handle {
                    kind,
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: desc.clone(),
                    interface: false,
                },
            )
        }
        _ => return Err(unsupported()),
    })
}

impl Injector for WrapOperation {
    fn name(&self) -> &str {
        "wrap_operation"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        if cx.class().major_version < 51 {
            return Err(ErrorKind::Unsupported(
                "wrap_operation needs class file version 51 (Java 7) or later".into(),
            )
            .into());
        }
        let this = (self.with_this && !cx.is_static()).then(|| cx.class_type());
        for &h in targets {
            let (params, ret, handle) = operation(cx.insn(h))?;
            cx.require_runtime(OPERATION);
            let desc = format!(
                "({params}L{OPERATION};{}){ret}",
                this.as_deref().unwrap_or("")
            );
            let callee = cx.handler(&self.handler, &desc)?;
            // The operands stay on the stack; the operation goes on top.
            let mut b = cx.replace(h)?;
            b.emit(Insn::Ldc(Constant::MethodHandle(handle)));
            b.invokestatic(
                OPERATION,
                "of",
                "(Ljava/lang/invoke/MethodHandle;)Lpatchit/runtime/Operation;",
            );
            if this.is_some() {
                b.aload(0);
            }
            callee.emit(&mut b);
        }
        Ok(())
    }
}
