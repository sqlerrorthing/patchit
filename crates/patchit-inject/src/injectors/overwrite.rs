use crate::error::Result;
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle, Replaces};

/// Replaces the whole body of the target method with a call to a handler
/// (Mixin's `@Overwrite`). The point only has to match once; use
/// [`At::head`](crate::At::head).
///
/// Handler descriptor: `([this] args...)R`, the method's own descriptor with
/// the instance prepended for instance methods.
///
/// Other injections of the same patch into the same method should run after
/// it (give it a lower [`order`](crate::Injection::order)).
#[derive(Debug, Clone)]
pub struct Overwrite {
    pub handler: Handler,
}

impl Overwrite {
    pub fn new(handler: Handler) -> Self {
        Overwrite { handler }
    }
}

impl Injector for Overwrite {
    fn name(&self) -> &str {
        "overwrite"
    }

    fn replaces(&self) -> Replaces {
        Replaces::Body
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, _targets: &[InsnHandle]) -> Result<()> {
        let (_, ret) = cx.signature()?;
        let loads = cx.this_and_args(true, true)?;
        let callee = cx.handler(&self.handler, &format!("({}){ret}", loads.desc))?;
        let ret_desc = format!("(){ret}");
        cx.replace_body(|b| {
            loads.emit(b);
            callee.emit(b);
            b.return_value(&ret_desc);
        });
        Ok(())
    }
}
