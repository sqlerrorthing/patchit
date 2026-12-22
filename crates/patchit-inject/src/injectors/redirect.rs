use patchit_classfile::{Insn, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

/// Replaces a method call or a field access with a handler call (Mixin's
/// `@Redirect`).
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
///
/// Constructor calls (`<init>`) cannot be redirected. Two redirects of the
/// same instruction are a conflict.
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

    /// The handler descriptor without `this`, as `(params, return)`.
    fn operation(&self, insn: Option<&Insn<'_>>) -> Result<(String, String)> {
        let unsupported = || {
            crate::Error::from(ErrorKind::UnsupportedTarget {
                injector: "redirect".into(),
                insn: format!("{insn:?}"),
            })
        };
        Ok(match insn {
            Some(Insn::Method {
                op,
                owner,
                name,
                desc,
                ..
            }) => {
                if *name == "<init>" {
                    return Err(unsupported());
                }
                let desc = desc.to_string();
                let close = desc.find(')').ok_or_else(unsupported)?;
                let params = &desc[1..close];
                let ret = &desc[close + 1..];
                let recv = if *op == Opcode::Invokestatic {
                    String::new()
                } else {
                    format!("L{owner};")
                };
                (format!("{recv}{params}"), ret.to_owned())
            }
            Some(Insn::Field {
                op, owner, desc, ..
            }) => match op {
                Opcode::Getfield => (format!("L{owner};"), desc.to_string()),
                Opcode::Putfield => (format!("L{owner};{desc}"), "V".into()),
                Opcode::Getstatic => (String::new(), desc.to_string()),
                Opcode::Putstatic => (desc.to_string(), "V".into()),
                _ => return Err(unsupported()),
            },
            _ => return Err(unsupported()),
        })
    }
}

impl Injector for Redirect {
    fn name(&self) -> &str {
        "redirect"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let this = (self.with_this && !cx.is_static()).then(|| cx.class_type());
        for &h in targets {
            let (params, ret) = self.operation(cx.insn(h))?;
            let desc = format!("({params}{}){ret}", this.as_deref().unwrap_or(""));
            let callee = cx.handler(&self.handler, &desc)?;
            let mut b = cx.replace(h)?;
            if this.is_some() {
                b.aload(0);
            }
            callee.emit(&mut b);
        }
        Ok(())
    }
}
