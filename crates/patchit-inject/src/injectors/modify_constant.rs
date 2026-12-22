use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::point::ConstValue;

/// Passes a constant through a handler (Mixin's `@ModifyConstant`). The
/// points must be constant-loading instructions, usually found with
/// [`ConstantPoint`](crate::point::ConstantPoint).
///
/// Handler descriptor: `(T [this] [args])T`, where `T` is the constant's
/// type: `I`, `J`, `F`, `D`, `Ljava/lang/String;`, `Ljava/lang/Class;`, or
/// `Ljava/lang/Object;` for `null`.
#[derive(Debug, Clone)]
pub struct ModifyConstant {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
}

impl ModifyConstant {
    pub fn new(handler: Handler) -> Self {
        ModifyConstant {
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

impl Injector for ModifyConstant {
    fn name(&self) -> &str {
        "modify_constant"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let loads = cx.this_and_args(self.with_this, self.with_args)?;
        for &h in targets {
            let ty = match cx.insn(h).and_then(ConstValue::of) {
                Some(ConstValue::Null) => "Ljava/lang/Object;",
                Some(ConstValue::Int(_)) => "I",
                Some(ConstValue::Long(_)) => "J",
                Some(ConstValue::Float(_)) => "F",
                Some(ConstValue::Double(_)) => "D",
                Some(ConstValue::String(_)) => "Ljava/lang/String;",
                Some(ConstValue::Class(_)) => "Ljava/lang/Class;",
                None => {
                    return Err(ErrorKind::UnsupportedTarget {
                        injector: self.name().into(),
                        insn: format!("{:?}", cx.insn(h)),
                    }
                    .into());
                }
            };
            let callee = cx.handler(&self.handler, &format!("({ty}{}){ty}", loads.desc))?;
            let mut b = cx.after(h);
            loads.emit(&mut b);
            callee.emit(&mut b);
        }
        Ok(())
    }
}
