use patchit_classfile::Insn;
use patchit_classfile::descriptor::method_types;

use super::operand::wants_args;
use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::runtime::boxing;

/// Changes all arguments of a method or constructor call at once (Mixin's
/// `@ModifyArgs`). The points must be `invoke*` instructions, e.g.
/// [`At::invoke`](crate::At::invoke).
///
/// Handler descriptor: `(A0 .. An [args...] [this])[Ljava/lang/Object;`. It
/// returns the new arguments, boxed, in order.
///
/// To change one argument, [`ModifyArg`](super::ModifyArg) is cheaper: it
/// boxes nothing.
#[derive(Debug, Clone)]
pub struct ModifyArgs {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
    /// See [`values`](Self::values).
    pub values: Option<usize>,
    /// How many arguments the handler returns, if known: the call must have
    /// as many.
    pub returns: Option<usize>,
}

impl ModifyArgs {
    pub fn new(handler: Handler) -> Self {
        ModifyArgs {
            handler,
            with_this: false,
            with_args: false,
            values: None,
            returns: None,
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
    /// values the handler takes (not counting `this`): the call's arguments,
    /// or those and the target method's parameters.
    pub fn values(mut self, n: usize) -> Self {
        self.values = Some(n);
        self
    }

    /// Sets [`returns`](Self::returns).
    pub fn returns(mut self, n: usize) -> Self {
        self.returns = Some(n);
        self
    }
}

impl Injector for ModifyArgs {
    fn name(&self) -> &str {
        "modify_args"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn takes_operands(&self) -> bool {
        true
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        for &h in targets {
            let desc = match cx.insn(h) {
                Some(Insn::Method { desc, .. } | Insn::InvokeDynamic { desc, .. }) => {
                    desc.to_string()
                }
                other => {
                    return Err(ErrorKind::UnsupportedTarget {
                        injector: self.name().into(),
                        insn: format!("{other:?}"),
                    }
                    .into());
                }
            };
            let (params, _) = method_types(desc.as_bytes())?;
            let params: Vec<String> = params
                .into_iter()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
            if params.is_empty() {
                return Err(ErrorKind::Unsupported("the call has no arguments".into()).into());
            }
            if let Some(n) = self.returns.filter(|n| *n != params.len()) {
                return Err(ErrorKind::Unsupported(format!(
                    "modify_args: the handler returns {n} argument(s), but the call takes {}",
                    params.len()
                ))
                .into());
            }
            let args = wants_args(cx, self.name(), self.values, params.len(), self.with_args)?;
            let mut loads = cx.this_and_args(false, args)?;
            if self.with_this && !cx.is_static() {
                loads.push(cx.class_type(), 0);
            }
            let hdesc = format!("({}{})[Ljava/lang/Object;", params.concat(), loads.desc);
            let callee = cx.handler(&self.handler, &hdesc)?;
            // The arguments are on top of the stack, in order.
            let mut b = cx.before(h);
            loads.emit(&mut b);
            callee.emit(&mut b);
            let array = b.new_local("[Ljava/lang/Object;");
            b.astore(array);
            for (i, p) in params.iter().enumerate() {
                b.aload(array).iconst(i as i32).aaload();
                boxing::unbox_value(&mut b, p);
            }
        }
        Ok(())
    }
}
