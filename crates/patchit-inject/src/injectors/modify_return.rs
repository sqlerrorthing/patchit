use patchit_classfile::{Insn, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

/// Passes the value about to be returned through a handler (MixinExtras'
/// `@ModifyReturnValue`). The points must be `*return` instructions, e.g.
/// [`At::return_`](crate::At::return_).
///
/// Handler descriptor: `(R [this] [args...])R`.
#[derive(Debug, Clone)]
pub struct ModifyReturnValue {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
}

impl ModifyReturnValue {
    pub fn new(handler: Handler) -> Self {
        ModifyReturnValue {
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

impl Injector for ModifyReturnValue {
    fn name(&self) -> &str {
        "modify_return_value"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let (_, ret) = cx.signature()?;
        if ret == "V" {
            return Err(ErrorKind::Unsupported("the target method returns void".into()).into());
        }
        let loads = cx.this_and_args(self.with_this, self.with_args)?;
        let desc = format!("({ret}{}){ret}", loads.desc);
        let callee = cx.handler(&self.handler, &desc)?;
        for &h in targets {
            match cx.insn(h) {
                Some(Insn::Simple(
                    Opcode::Ireturn
                    | Opcode::Lreturn
                    | Opcode::Freturn
                    | Opcode::Dreturn
                    | Opcode::Areturn,
                )) => {}
                other => {
                    return Err(ErrorKind::UnsupportedTarget {
                        injector: self.name().into(),
                        insn: format!("{other:?}"),
                    }
                    .into());
                }
            }
            let mut b = cx.before(h);
            loads.emit(&mut b);
            callee.emit(&mut b);
        }
        Ok(())
    }
}
