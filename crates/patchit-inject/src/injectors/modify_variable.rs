use patchit_classfile::Insn;

use crate::error::Result;
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::local::LocalSelector;
use crate::point::{At, InjectionPoint, PointContext, VarOp, load_opcode, var_family};

/// Changes a local variable through a handler (Mixin's `@ModifyVariable`).
///
/// Handler descriptor: `(T [this] [args])T`. What happens at a point:
///
/// * a load of the variable ([`VarAccess::load`](crate::point::VarAccess)):
///   the loaded value passes through the handler (the variable itself is
///   unchanged);
/// * a store to it ([`VarAccess::store`](crate::point::VarAccess)): the
///   value passes through the handler before being stored;
/// * any other point (e.g. `HEAD` for a parameter): the variable is read,
///   passed through the handler and written back.
///
/// To act on the variable's loads or stores, use [`ModifyVariable::at_load`]
/// / [`ModifyVariable::at_store`], which match only accesses of the
/// selected variable (Mixin's `LOAD`/`STORE` with the injector's
/// discriminators). A plain [`VarAccess`](crate::point::VarAccess) also
/// matches other variables, which then get the read-modify-write treatment.
#[derive(Debug, Clone)]
pub struct ModifyVariable {
    pub handler: Handler,
    pub local: LocalSelector,
    pub with_this: bool,
    pub with_args: bool,
}

impl ModifyVariable {
    pub fn new(handler: Handler, local: LocalSelector) -> Self {
        ModifyVariable {
            handler,
            local,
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

impl Injector for ModifyVariable {
    fn name(&self) -> &str {
        "modify_variable"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let ty = self.local.ty.clone();
        let loads = cx.this_and_args(self.with_this, self.with_args)?;
        let callee = cx.handler(&self.handler, &format!("({ty}{}){ty}", loads.desc))?;
        let family = load_opcode(&ty);
        for &h in targets {
            let access = match cx.insn(h) {
                Some(Insn::Var(op, v)) => var_family(*op).map(|(store, fam)| (store, fam, *v)),
                _ => None,
            };
            let var = match access {
                // A variable's debug range starts after its first store,
                // and before it the slot may hold anything.
                Some((true, _, _)) => {
                    self.local
                        .resolve(cx.method(), cx.code(), cx.index(h) + 1)?
                }
                _ => cx.local(h, &self.local)?,
            };
            match access {
                Some((false, fam, v)) if v == var && fam == family => {
                    let mut b = cx.after(h);
                    loads.emit(&mut b);
                    callee.emit(&mut b);
                }
                Some((true, fam, v)) if v == var && fam == family => {
                    let mut b = cx.before(h);
                    loads.emit(&mut b);
                    callee.emit(&mut b);
                }
                _ => {
                    let mut b = cx.before(h);
                    b.load(&ty, var);
                    loads.emit(&mut b);
                    callee.emit(&mut b);
                    b.store(&ty, var);
                }
            }
        }
        Ok(())
    }
}

impl ModifyVariable {
    /// Loads of the selected variable.
    pub fn at_load(&self) -> At {
        At::new(LocalAccess {
            op: VarOp::Load,
            local: self.local.clone(),
        })
    }

    /// Stores to the selected variable.
    pub fn at_store(&self) -> At {
        At::new(LocalAccess {
            op: VarOp::Store,
            local: self.local.clone(),
        })
    }
}

/// Loads or stores of the variable a [`LocalSelector`] picks.
#[derive(Debug, Clone)]
pub struct LocalAccess {
    pub op: VarOp,
    pub local: LocalSelector,
}

impl InjectionPoint for LocalAccess {
    fn find(&self, cx: &PointContext<'_, '_>, out: &mut Vec<usize>) -> Result<()> {
        let family = load_opcode(&self.local.ty);
        for (n, insn) in cx.code.real_insns() {
            let Insn::Var(op, v) = insn else { continue };
            let Some((store, fam)) = var_family(*op) else {
                continue;
            };
            if store != (self.op == VarOp::Store) || fam != family {
                continue;
            }
            // Ranges that don't resolve here are simply not this variable.
            if let Ok(var) = self.local.resolve(cx.method, cx.code, n + store as usize) {
                if var == *v {
                    out.push(n);
                }
            }
        }
        Ok(())
    }
}
