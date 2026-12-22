use crate::error::Result;
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle, Replaces};

use super::operand::{replace, replaceable};

/// Replaces a method call, a field access or the creation of an object with
/// a handler call (Mixin's `@Redirect`).
///
/// The handler takes what the operation would have taken from the stack
/// and returns what it would have pushed, plus the target instance last
/// (`with_this`, ignored for static methods):
///
/// | Operation | Handler descriptor |
/// |-----------|--------------------|
/// | `invokestatic O.m(A)R` | `(A [this])R` |
/// | `invokevirtual`/`invokeinterface`/`invokespecial O.m(A)R` | `(LO;A [this])R` |
/// | `getfield O.f:T` | `(LO; [this])T` |
/// | `putfield O.f:T` | `(LO;T [this])V` |
/// | `getstatic O.f:T` | `([this])T` |
/// | `putstatic O.f:T` | `(T [this])V` |
/// | `a[i]` of a `T[]` | `([T I [this])T` |
/// | `a[i] = v` | `([T I T [this])V` |
/// | `a.length` | `([T [this])I` |
/// | `new O(A)` | `(A [this])LO;` |
/// | `invokedynamic m(A)R` | `(A [this])R` |
///
/// The point of an object creation is its `new`
/// ([`At::new_instance`](crate::At::new_instance)) or its constructor call;
/// `super(..)` and `this(..)` calls cannot be redirected. Two redirects of
/// the same instruction are a conflict.
#[derive(Debug, Clone)]
pub struct Redirect {
    pub handler: Handler,
    pub with_this: bool,
}

impl Redirect {
    pub fn new(handler: Handler) -> Self {
        Redirect {
            handler,
            with_this: false,
        }
    }

    pub fn with_this(mut self, yes: bool) -> Self {
        self.with_this = yes;
        self
    }
}

impl Injector for Redirect {
    fn name(&self) -> &str {
        "redirect"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn takes_operands(&self) -> bool {
        true
    }

    fn replaces(&self) -> Replaces {
        Replaces::Target
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let this = (self.with_this && !cx.is_static()).then(|| cx.class_type());
        for &h in targets {
            let (op, _) = replaceable(cx, self.name(), h)?;
            let desc = format!(
                "({}{}){}",
                op.operands.concat(),
                this.as_deref().unwrap_or(""),
                op.result
            );
            let callee = cx.handler(&self.handler, &desc)?;
            let mut b = replace(cx, h)?;
            if this.is_some() {
                b.aload(0);
            }
            callee.emit(&mut b);
        }
        Ok(())
    }
}
