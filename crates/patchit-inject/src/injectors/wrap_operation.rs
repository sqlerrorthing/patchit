use patchit_classfile::{CodeBuilder, Constant, Handle, HandleKind, Insn, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::point::ArrayOp;
use crate::runtime::{OPERATION, OPERATION_BOOTSTRAP};

use super::operand::replaceable;
use super::replacement::Step;

/// Wraps a method call, a field access or the creation of an object in a
/// handler that decides whether and how to run it (MixinExtras'
/// `@WrapOperation`).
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
/// | `a[i]` of a `T[]` | `([T I Operation [this])T` |
/// | `a[i] = v` | `([T I T Operation [this])V` |
/// | `a.length` | `([T Operation [this])I` |
/// | `new O(A)` | `(A Operation [this])LO;` |
/// | `invokedynamic m(A)R` | `(A Operation [this])R` |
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
/// version 51 (Java 7) or later. `super(..)` and `this(..)` calls cannot be
/// wrapped.
///
/// Several wraps of one operation, also of different patches, nest: one
/// that is applied later gets an `Operation` that calls the handler of the
/// one before, so the patch with the highest priority is the outermost. The
/// innermost gets the original operation or, if it is redirected, the
/// handler of the [`Redirect`](super::Redirect).
///
/// The `Operation` of an `invokedynamic` gives a string concatenation its
/// parts and a lambda the values it captures; the original call site is
/// linked once, as without the wrap.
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

/// The method handle that performs what `insn` does; `None` for an
/// `invokedynamic`.
fn method_handle<'a>(insn: &Insn<'a>) -> Option<Handle<'a>> {
    Some(match insn {
        Insn::Method {
            op,
            owner,
            name,
            desc,
            interface,
        } => Handle {
            kind: match op {
                _ if *name == "<init>" => HandleKind::NewInvokeSpecial,
                Opcode::Invokestatic => HandleKind::InvokeStatic,
                Opcode::Invokeinterface => HandleKind::InvokeInterface,
                Opcode::Invokespecial => HandleKind::InvokeSpecial,
                _ => HandleKind::InvokeVirtual,
            },
            owner: owner.clone(),
            name: name.clone(),
            desc: desc.clone(),
            interface: *interface,
        },
        Insn::Field {
            op,
            owner,
            name,
            desc,
        } => Handle {
            kind: match op {
                Opcode::Getfield => HandleKind::GetField,
                Opcode::Putfield => HandleKind::PutField,
                Opcode::Getstatic => HandleKind::GetStatic,
                _ => HandleKind::PutStatic,
            },
            owner: owner.clone(),
            name: name.clone(),
            desc: desc.clone(),
            interface: false,
        },
        // `MethodHandles.arrayLength` is newer (Java 9).
        Insn::Simple(Opcode::Arraylength) => Handle {
            kind: HandleKind::InvokeStatic,
            owner: "java/lang/reflect/Array".into(),
            name: "getLength".into(),
            desc: "(Ljava/lang/Object;)I".into(),
            interface: false,
        },
        _ => return None,
    })
}

/// Pushes the method handle that performs the call or field access `insn`.
pub(crate) fn push_method_handle<'a>(b: &mut CodeBuilder<'_, 'a>, insn: &Insn<'a>) {
    if let Some(handle) = method_handle(insn) {
        b.emit(Insn::Ldc(Constant::MethodHandle(handle)));
    }
}

/// Pushes the `Operation` that does what `insn` does, whose operands are
/// `operands`.
pub(super) fn push_original<'a>(b: &mut CodeBuilder<'_, 'a>, insn: Insn<'a>, operands: &[String]) {
    let array = insn.opcode().and_then(ArrayOp::of);
    if let Some(access @ (ArrayOp::Get | ArrayOp::Set)) = array {
        b.emit(Insn::Ldc(Constant::Class(operands[0].clone().into())))
            .invokestatic(
                "java/lang/invoke/MethodHandles",
                match access {
                    ArrayOp::Get => "arrayElementGetter",
                    _ => "arrayElementSetter",
                },
                "(Ljava/lang/Class;)Ljava/lang/invoke/MethodHandle;",
            )
            .invokestatic(
                OPERATION,
                "of",
                "(Ljava/lang/invoke/MethodHandle;)Lpatchit/runtime/Operation;",
            );
        return;
    }
    if let Some(handle) = method_handle(&insn) {
        b.emit(Insn::Ldc(Constant::MethodHandle(handle)));
        b.invokestatic(
            OPERATION,
            "of",
            "(Ljava/lang/invoke/MethodHandle;)Lpatchit/runtime/Operation;",
        );
    } else if let Insn::InvokeDynamic {
        name,
        desc,
        bootstrap,
        args,
    } = insn
    {
        // Links the original call site once, when this one is linked, with
        // the target class's own access rights.
        let mut all = vec![
            Constant::MethodHandle(bootstrap),
            Constant::String(name),
            Constant::MethodType(desc),
        ];
        all.extend(args);
        b.invokedynamic(
            "operation",
            "()Lpatchit/runtime/Operation;",
            Handle {
                kind: HandleKind::InvokeStatic,
                owner: OPERATION.into(),
                name: "bootstrap".into(),
                desc: OPERATION_BOOTSTRAP.into(),
                interface: false,
            },
            all,
        );
    }
}

impl Injector for WrapOperation {
    fn name(&self) -> &str {
        "wrap_operation"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn takes_operands(&self) -> bool {
        true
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
            let (op, _) = replaceable(cx, self.name(), h)?;
            cx.require_runtime(OPERATION);
            let desc = format!(
                "({}L{OPERATION};{}){}",
                op.operands.concat(),
                this.as_deref().unwrap_or(""),
                op.result
            );
            let callee = cx.handler(&self.handler, &desc)?;
            let with_this = this.is_some();
            cx.wrap(h, op, Step { callee, with_this })?;
        }
        Ok(())
    }
}
