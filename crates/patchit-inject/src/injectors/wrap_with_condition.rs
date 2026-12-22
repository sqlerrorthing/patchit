use patchit_classfile::Opcode;

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

use super::operand::{operation_at, wants_args};

/// Runs a call of a `void` method or a field write only if a handler
/// returns `true` (MixinExtras' `@WrapWithCondition`).
///
/// The handler takes the operands of the operation and returns `Z`:
///
/// | Operation | Handler descriptor |
/// |-----------|--------------------|
/// | `invokestatic O.m(A)V` | `(A [args...] [this])Z` |
/// | `invokevirtual`/`invokeinterface`/`invokespecial O.m(A)V` | `(LO; A [args...] [this])Z` |
/// | `putfield O.f:T` | `(LO; T [args...] [this])Z` |
/// | `putstatic O.f:T` | `(T [args...] [this])Z` |
/// | `a[i] = v` of a `T[]` | `([T I T [args...] [this])Z` |
///
/// When it returns `false`, the operands are dropped and the operation is
/// skipped. Several conditions on the same operation all have to agree;
/// they combine with [`WrapOperation`](super::WrapOperation),
/// [`Redirect`](super::Redirect) and [`ModifyArg`](super::ModifyArg) of the
/// same instruction.
#[derive(Debug, Clone)]
pub struct WrapWithCondition {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
    /// See [`values`](Self::values).
    pub values: Option<usize>,
}

impl WrapWithCondition {
    pub fn new(handler: Handler) -> Self {
        WrapWithCondition {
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

impl Injector for WrapWithCondition {
    fn name(&self) -> &str {
        "wrap_with_condition"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        for &h in targets {
            let op = operation_at(cx, h)?;
            let Some(op) = op.filter(|o| o.result == "V") else {
                return Err(ErrorKind::UnsupportedTarget {
                    injector: self.name().into(),
                    insn: format!("{:?}", cx.insn(h)),
                }
                .into());
            };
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
            let desc = format!("({}{})Z", op.operands.concat(), loads.desc);
            let callee = cx.handler(&self.handler, &desc)?;

            // Before: spill the operands, ask the handler, reload them.
            //   store operands; load operands; [this] [args]; call
            //   ifeq skip; load operands
            // <operation>
            // skip:
            let skip = {
                let mut b = cx.before(h);
                let vars: Vec<u16> = op.operands.iter().map(|t| b.new_local(t)).collect();
                for (t, v) in op.operands.iter().zip(&vars).rev() {
                    b.store(t, *v);
                }
                for (t, v) in op.operands.iter().zip(&vars) {
                    b.load(t, *v);
                }
                loads.emit(&mut b);
                callee.emit(&mut b);
                let skip = b.new_label();
                b.jump(Opcode::Ifeq, skip);
                for (t, v) in op.operands.iter().zip(&vars) {
                    b.load(t, *v);
                }
                skip
            };
            cx.after(h).place(skip);
        }
        Ok(())
    }
}
