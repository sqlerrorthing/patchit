use patchit_classfile::descriptor::{method_types, type_size};
use patchit_classfile::{AccessFlags, Code, Insn, MethodNode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::point::{At, InjectionPoint, PointContext, VarOp, load_opcode, var_family};

/// Which local variable [`ModifyVariable`] changes (Mixin's
/// discriminators). Only variables of type [`ty`](Self::ty) are considered.
///
/// Resolution, at each point: an explicit `index` wins; then `name`, looked
/// up in the `LocalVariableTable` entries that cover the point; then
/// `ordinal`, the n-th variable of the type in slot order (among the
/// parameters if `args_only` or if the method has no
/// `LocalVariableTable`, otherwise among the table entries that cover the
/// point; for a store, the range must cover the instruction after it).
/// With none given, the variable must be the only one of its type.
#[derive(Debug, Clone, Default)]
pub struct LocalSelector {
    /// Field type, e.g. `I` or `Ljava/lang/String;`.
    pub ty: String,
    pub index: Option<u16>,
    pub name: Option<String>,
    pub ordinal: Option<usize>,
    pub args_only: bool,
}

impl LocalSelector {
    pub fn of_type(ty: &str) -> Self {
        LocalSelector {
            ty: ty.to_owned(),
            ..Default::default()
        }
    }

    pub fn index(mut self, index: u16) -> Self {
        self.index = Some(index);
        self
    }

    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_owned());
        self
    }

    pub fn ordinal(mut self, n: usize) -> Self {
        self.ordinal = Some(n);
        self
    }

    pub fn args_only(mut self) -> Self {
        self.args_only = true;
        self
    }

    /// The slot of the selected variable at index `at` of the method's code.
    pub fn resolve(&self, method: &MethodNode<'_>, code: &Code<'_>, at: usize) -> Result<u16> {
        if let Some(i) = self.index {
            return Ok(i);
        }
        let not_found = |why: &str| {
            crate::Error::from(ErrorKind::Unsupported(format!(
                "cannot find local variable of type {}: {why}",
                self.ty
            )))
        };
        let covering: Vec<(u16, String)> = code
            .local_variables
            .iter()
            .filter(|v| v.desc == *self.ty)
            .filter(
                |v| match (code.label_position(v.start), code.label_position(v.end)) {
                    (Some(s), Some(e)) => s <= at && at < e,
                    _ => false,
                },
            )
            .map(|v| (v.index, v.name.to_string()))
            .collect();
        if let Some(name) = &self.name {
            return covering
                .iter()
                .find(|(_, n)| n == name)
                .map(|(i, _)| *i)
                .ok_or_else(|| not_found(&format!("no variable named {name} here")));
        }
        let mut candidates: Vec<u16> = if self.args_only || code.local_variables.is_empty() {
            let desc = method.desc.to_string();
            let (params, _) = method_types(desc.as_bytes())?;
            let mut var = (!method.access.contains(AccessFlags::STATIC)) as u16;
            let mut out = Vec::new();
            for p in params {
                if p == self.ty.as_bytes() {
                    out.push(var);
                }
                var += type_size(p);
            }
            out
        } else {
            covering.iter().map(|(i, _)| *i).collect()
        };
        candidates.sort_unstable();
        candidates.dedup();
        match self.ordinal {
            Some(n) => candidates
                .get(n)
                .copied()
                .ok_or_else(|| not_found(&format!("no variable #{n}"))),
            None if candidates.len() == 1 => Ok(candidates[0]),
            None => Err(not_found(&format!(
                "{} candidates, give an index, name or ordinal",
                candidates.len()
            ))),
        }
    }
}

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
            // A variable's debug range starts after its first store.
            let at = cx.index(h) + matches!(access, Some((true, _, _))) as usize;
            let var = self.local.resolve(cx.method(), cx.code(), at)?;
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
