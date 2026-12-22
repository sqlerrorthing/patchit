use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

use super::operand::{expression, operation_at};

/// Passes the value of an expression through a handler (MixinExtras'
/// `@ModifyExpressionValue`).
///
/// The points must be instructions that push a value:
///
/// | Point | Value type `T` |
/// |-------|----------------|
/// | a call of a non-void method ([`At::invoke`](crate::At::invoke)) | its return type |
/// | an `invokedynamic` ([`At::concat`](crate::At::concat), [`At::lambda`](crate::At::lambda)) | its return type |
/// | a field read (`getfield`/`getstatic`) | the field type |
/// | an array element ([`At::array`](crate::At::array)) | the element type |
/// | a constant ([`At::constant`](crate::At::constant)) | as for [`ModifyConstant`](super::ModifyConstant) |
/// | `new` ([`At::new_instance`](crate::At::new_instance)) | the new object, after its constructor ran |
/// | `instanceof` / `checkcast` / `arraylength` | `Z` / the cast type / `I` |
///
/// Handler descriptor: `(T [this] [args...])T`.
///
/// Unlike [`Redirect`](super::Redirect), the original operation still
/// runs, and any number of handlers (from this or other patches) can modify
/// the same expression: each gets the value the previous one returned.
/// They also combine with a [`WrapOperation`](super::WrapOperation) of the
/// same call.
#[derive(Debug, Clone)]
pub struct ModifyExpressionValue {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
}

impl ModifyExpressionValue {
    pub fn new(handler: Handler) -> Self {
        ModifyExpressionValue {
            handler,
            with_this: false,
            with_args: false,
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
}

impl Injector for ModifyExpressionValue {
    fn name(&self) -> &str {
        "modify_expression_value"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let loads = cx.this_and_args(self.with_this, self.with_args)?;
        for &h in targets {
            let index = cx.index(h);
            let found = match expression(cx.code(), index) {
                None => operation_at(cx, h)?
                    .filter(|op| op.result != "V")
                    .map(|op| (op.result, index)),
                found => found,
            };
            let Some((ty, end)) = found else {
                return Err(ErrorKind::UnsupportedTarget {
                    injector: self.name().into(),
                    insn: format!("{:?}", cx.insn(h)),
                }
                .into());
            };
            let callee = cx.handler(&self.handler, &format!("({ty}{}){ty}", loads.desc))?;
            let at = if end == index { h } else { cx.handle_at(end) };
            let mut b = cx.after(at);
            loads.emit(&mut b);
            callee.emit(&mut b);
        }
        Ok(())
    }
}
