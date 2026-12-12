use patchit_classfile::Opcode;

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

/// Calls a handler before each point (Mixin's `@Inject`).
///
/// The handler receives the target instance (`with_this`, ignored for
/// static methods) and the target method's arguments (`with_args`). If
/// `cancellable`, it returns `boolean`: `true` makes the target method
/// return right away.
///
/// Cancelling a method that returns a value needs a `CallbackInfoReturnable`
/// object and is not supported yet.
///
/// In a constructor, `this` is uninitialized before the `super(...)` call:
/// do not pass it at `HEAD` there.
#[derive(Debug, Clone)]
pub struct Inject {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
    pub cancellable: bool,
}

impl Inject {
    pub fn new(handler: Handler) -> Self {
        Inject {
            handler,
            with_this: true,
            with_args: true,
            cancellable: false,
        }
    }

    pub fn cancellable(mut self) -> Self {
        self.cancellable = true;
        self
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

impl Injector for Inject {
    fn name(&self) -> &str {
        "inject"
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let (_, ret) = cx.signature()?;
        if self.cancellable && ret != "V" {
            return Err(ErrorKind::Unsupported(
                "cancellable inject into a method that returns a value is not supported yet".into(),
            )
            .into());
        }
        let loads = cx.this_and_args(self.with_this, self.with_args)?;
        let desc = format!(
            "({}){}",
            loads.desc,
            if self.cancellable { "Z" } else { "V" }
        );
        let callee = cx.handler(&self.handler, &desc)?;
        for &h in targets {
            let mut b = cx.before(h);
            loads.emit(&mut b);
            callee.emit(&mut b);
            if self.cancellable {
                let go_on = b.new_label();
                b.ifeq(go_on).op(Opcode::Return).place(go_on);
            }
        }
        Ok(())
    }
}
