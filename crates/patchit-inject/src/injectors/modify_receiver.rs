use patchit_classfile::{Insn, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

use super::operand::{operation, wants_args};

/// Changes the object a method is called on or whose field is accessed
/// (MixinExtras' `@ModifyReceiver`).
///
/// The handler takes the receiver and the other operands and returns the
/// receiver to use instead:
///
/// | Operation | Handler descriptor |
/// |-----------|--------------------|
/// | `invokevirtual`/`invokeinterface`/`invokespecial O.m(A)R` | `(LO; A [args...] [this])LO;` |
/// | `getfield O.f:T` | `(LO; [args...] [this])LO;` |
/// | `putfield O.f:T` | `(LO; T [args...] [this])LO;` |
///
/// Static calls and fields have no receiver, and `super.m(..)` calls must
/// keep `this`. Several handlers can modify
/// the same receiver, each getting what the previous one returned.
#[derive(Debug, Clone)]
pub struct ModifyReceiver {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
    /// See [`values`](Self::values).
    pub values: Option<usize>,
}

impl ModifyReceiver {
    pub fn new(handler: Handler) -> Self {
        ModifyReceiver {
            handler,
            with_this: false,
            with_args: false,
            values: None,
        }
    }

    pub fn with_this(mut self, yes: bool) -> Self {
        self.with_this = yes;
        self
    }

    pub fn with_args(mut self, yes: bool) -> Self {
        self.with_args = yes;
        self
    }

    /// Decides [`with_args`](Self::with_args) per point from the number of
    /// values the handler takes (not counting `this`): the operation's
    /// operands, or the operands and the target method's parameters. For
    /// handlers that do not know the operation in advance (macros).
    pub fn values(mut self, n: usize) -> Self {
        self.values = Some(n);
        self
    }
}

impl Injector for ModifyReceiver {
    fn name(&self) -> &str {
        "modify_receiver"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        for &h in targets {
            // `invokespecial` of a super method needs `this` itself.
            let super_call = matches!(
                cx.insn(h),
                Some(Insn::Method { op: Opcode::Invokespecial, owner, .. })
                    if *owner != cx.class().name
            );
            let op = cx.insn(h).and_then(operation);
            let Some(op) = op.filter(|o| o.has_receiver && !super_call) else {
                return Err(ErrorKind::UnsupportedTarget {
                    injector: self.name().into(),
                    insn: format!("{:?}", cx.insn(h)),
                }
                .into());
            };
            let recv = &op.operands[0];
            let args = wants_args(
                cx,
                self.name(),
                self.values,
                op.operands.len(),
                self.with_args,
            )?;
            // Operation-based injectors take `this` last.
            let mut loads = cx.this_and_args(false, args)?;
            if self.with_this && !cx.is_static() {
                loads.push(cx.class_type(), 0);
            }
            let desc = format!("({}{}){recv}", op.operands.concat(), loads.desc);
            let callee = cx.handler(&self.handler, &desc)?;
            let mut b = cx.before(h);
            if op.operands.len() == 1 {
                // Only the receiver is on the stack.
                loads.emit(&mut b);
                callee.emit(&mut b);
                continue;
            }
            // Spill everything, call with all operands, then reload the
            // arguments on top of the new receiver.
            let vars: Vec<u16> = op.operands.iter().map(|t| b.new_local(t)).collect();
            for (t, v) in op.operands.iter().zip(&vars).rev() {
                b.store(t, *v);
            }
            for (t, v) in op.operands.iter().zip(&vars) {
                b.load(t, *v);
            }
            loads.emit(&mut b);
            callee.emit(&mut b);
            for (t, v) in op.operands.iter().zip(&vars).skip(1) {
                b.load(t, *v);
            }
        }
        Ok(())
    }
}
