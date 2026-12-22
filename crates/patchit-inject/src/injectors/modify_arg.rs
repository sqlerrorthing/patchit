use patchit_classfile::Insn;
use patchit_classfile::descriptor::method_types;

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};

/// Changes one argument of a method call (Mixin's `@ModifyArg`). The
/// points must be `invoke*` instructions, e.g. [`At::invoke`](crate::At::invoke).
///
/// Handler descriptor: `(T)T` for argument `index` of type `T`, or, with
/// `all_args`, `(A0 A1 ... An)T` — it sees every argument and returns the
/// new value of the one at `index`.
#[derive(Debug, Clone)]
pub struct ModifyArg {
    pub handler: Handler,
    pub index: usize,
    pub all_args: bool,
}

impl ModifyArg {
    pub fn new(handler: Handler, index: usize) -> Self {
        ModifyArg {
            handler,
            index,
            all_args: false,
        }
    }

    pub fn all_args(mut self) -> Self {
        self.all_args = true;
        self
    }
}

impl Injector for ModifyArg {
    fn name(&self) -> &str {
        "modify_arg"
    }

    fn takes_operands(&self) -> bool {
        true
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        for &h in targets {
            let Some(Insn::Method { desc, .. } | Insn::InvokeDynamic { desc, .. }) = cx.insn(h)
            else {
                return Err(ErrorKind::UnsupportedTarget {
                    injector: self.name().into(),
                    insn: format!("{:?}", cx.insn(h)),
                }
                .into());
            };
            let desc = desc.to_string();
            let (params, _) = method_types(desc.as_bytes())?;
            let params: Vec<String> = params
                .into_iter()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .collect();
            let Some(ty) = params.get(self.index).cloned() else {
                return Err(ErrorKind::Unsupported(format!(
                    "{desc} has no argument #{}",
                    self.index
                ))
                .into());
            };
            let hdesc = if self.all_args {
                format!("({}){ty}", params.concat())
            } else {
                format!("({ty}){ty}")
            };
            let callee = cx.handler(&self.handler, &hdesc)?;
            let mut b = cx.before(h);
            if !self.all_args && self.index + 1 == params.len() {
                // The argument is on top of the stack.
                callee.emit(&mut b);
                continue;
            }
            // Spill the arguments, then reload them with the one replaced.
            let vars: Vec<u16> = params.iter().map(|p| b.new_local(p)).collect();
            for (p, v) in params.iter().zip(&vars).rev() {
                b.store(p, *v);
            }
            for (i, (p, v)) in params.iter().zip(&vars).enumerate() {
                if i != self.index {
                    b.load(p, *v);
                    continue;
                }
                if self.all_args {
                    for (q, w) in params.iter().zip(&vars) {
                        b.load(q, *w);
                    }
                } else {
                    b.load(p, *v);
                }
                callee.emit(&mut b);
            }
        }
        Ok(())
    }
}
