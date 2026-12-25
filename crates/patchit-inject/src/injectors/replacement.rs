//! What handlers take the place of an operation: at most one `redirect` and
//! any number of `wrap_operation`s, of any patches.
//!
//! The injectors only record their handlers. The original instruction stays
//! in the code until all patches are applied, so later injections find it
//! and may still change its operands and its result. Then [`apply`] puts
//! the calls in its place.

use patchit_classfile::{CodeBuilder, Constant, Handle, HandleKind, Insn, Label};

use crate::error::{ErrorKind, Result};
use crate::foreign::Bound;
use crate::handler::{Callee, Cells};
use crate::injector::{InjectContext, InsnHandle};
use crate::runtime::{OPERATION, boxing};

use super::operand::{Operation, operation_anchor, replace, replaceable};
use super::wrap_operation::push_original;

/// A handler that takes the place of an operation.
#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub callee: Callee,
    /// The target instance is passed after the operands (and the
    /// `Operation`), before the captured locals.
    pub with_this: bool,
}

/// The handlers of one operation.
#[derive(Debug)]
pub(crate) struct Replacement {
    operation: Operation,
    /// Takes the place of the original operation.
    redirect: Option<Step>,
    /// The first is the innermost.
    wraps: Vec<Step>,
}

impl InjectContext<'_, '_> {
    fn replacement(&mut self, h: InsnHandle, operation: Operation) -> Result<&mut Replacement> {
        let key = operation_anchor(self, h).label();
        if self.anchors.replaced.contains(&key) {
            return Err(ErrorKind::Conflict.into());
        }
        let all = &mut self.anchors.replacements;
        let i = match all.iter().position(|(l, _)| *l == key) {
            Some(i) => i,
            None => {
                all.push((
                    key,
                    Replacement {
                        operation,
                        redirect: None,
                        wraps: Vec::new(),
                    },
                ));
                all.len() - 1
            }
        };
        Ok(&mut all[i].1)
    }

    /// Replaces the operation at `h`, which is `operation`.
    pub(crate) fn redirect(
        &mut self,
        h: InsnHandle,
        operation: Operation,
        step: Step,
    ) -> Result<()> {
        let redirect = &mut self.replacement(h, operation)?.redirect;
        if redirect.is_some() {
            return Err(ErrorKind::Conflict.into());
        }
        *redirect = Some(step);
        Ok(())
    }

    /// Wraps the operation at `h`, which is `operation`, with the wraps it
    /// already has.
    pub(crate) fn wrap(&mut self, h: InsnHandle, operation: Operation, step: Step) -> Result<()> {
        self.replacement(h, operation)?.wraps.push(step);
        Ok(())
    }
}

/// Emits the replacements recorded in the method.
pub(crate) fn apply(cx: &mut InjectContext<'_, '_>) -> Result<()> {
    for (label, r) in std::mem::take(&mut cx.anchors.replacements) {
        emit(cx, label, &r)?;
    }
    // Calls of other tools' handlers nobody replaced go back.
    for (label, bound) in std::mem::take(&mut cx.anchors.substitutes) {
        if !cx.anchors.replaced.contains(&label) {
            bound.call(&mut cx.replace(InsnHandle(label))?);
        }
    }
    Ok(())
}

fn emit(cx: &mut InjectContext<'_, '_>, label: Label, r: &Replacement) -> Result<()> {
    let h = InsnHandle(label);
    let (operation, original) = replaceable(cx, "wrap_operation", h)?;
    if operation != r.operation {
        // Someone else changed the instruction.
        return Err(ErrorKind::Conflict.into());
    }
    let substitutes = &mut cx.anchors.substitutes;
    let bound = substitutes
        .iter()
        .position(|(l, _)| *l == label)
        .map(|i| substitutes.remove(i).1);
    let original = match &bound {
        Some(b) => Original::Substitute(b),
        None => Original::Insn(original),
    };
    let mut b = replace(cx, h)?;
    let steps = || r.redirect.iter().chain(&r.wraps);
    let mut cells = Cells::default();
    for step in steps() {
        cells.create(&mut b, &step.callee.locals);
    }

    // The operands stay on the stack, the operation goes on top.
    let Some((outer, inner)) = r.wraps.split_last() else {
        if let Some(step) = &r.redirect {
            call(&mut b, step, &cells);
        }
        return Ok(());
    };
    push_operation(&mut b, original, r, inner, &cells);
    call(&mut b, outer, &cells);
    Ok(())
}

/// What the innermost handler gets as the original operation.
enum Original<'c, 'a> {
    Insn(Insn<'a>),
    /// Another tool's handler, which had taken its place before.
    Substitute(&'c Bound),
}

/// Calls the handler of `step`; what comes before the target instance is on
/// the stack.
fn call(b: &mut CodeBuilder<'_, '_>, step: &Step, cells: &Cells) {
    if step.with_this {
        b.aload(0);
    }
    for l in &step.callee.locals {
        cells.load(b, l);
    }
    step.callee.invoke(b);
    cells.store(b);
}

/// Pushes the `Operation` that runs the last of `wraps`, or what is left
/// without wraps: the redirect or the original.
fn push_operation<'a>(
    b: &mut CodeBuilder<'_, 'a>,
    original: Original<'_, 'a>,
    r: &Replacement,
    wraps: &[Step],
    cells: &Cells,
) {
    let (step, inner) = match (wraps.split_last(), &r.redirect) {
        (Some((step, inner)), _) => (step, Some(inner)),
        (None, Some(step)) => (step, None),
        (None, None) => {
            return match original {
                Original::Insn(insn) => push_original(b, insn, &r.operation.operands),
                Original::Substitute(bound) => bound.push_operation(b),
            };
        }
    };
    // Operation.bind(handler, new Object[] {operation, this, locals...})
    let c = &step.callee;
    b.emit(Insn::Ldc(Constant::MethodHandle(Handle {
        kind: HandleKind::InvokeStatic,
        owner: c.owner.clone().into(),
        name: c.name.clone().into(),
        desc: c.desc.clone().into(),
        interface: c.interface,
    })));
    if let Some(desc) = c.cast_desc() {
        // Checks the result, as the call of the outermost handler does.
        b.emit(Insn::Ldc(Constant::MethodType(desc.into())))
            .invokevirtual(
                "java/lang/invoke/MethodHandle",
                "asType",
                "(Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/MethodHandle;",
            );
    }
    let count = inner.is_some() as usize + step.with_this as usize + c.locals.len();
    b.iconst(count as i32).anewarray("java/lang/Object");
    let mut i = 0;
    let mut next = |b: &mut CodeBuilder<'_, 'a>| {
        b.dup().iconst(i);
        i += 1;
    };
    if let Some(inner) = inner {
        next(b);
        push_operation(b, original, r, inner, cells);
        b.aastore();
    }
    if step.with_this {
        next(b);
        b.aload(0).aastore();
    }
    for l in &c.locals {
        next(b);
        cells.load(b, l);
        boxing::box_value(b, l.param());
        b.aastore();
    }
    b.invokestatic(
        OPERATION,
        "bind",
        "(Ljava/lang/invoke/MethodHandle;[Ljava/lang/Object;)Lpatchit/runtime/Operation;",
    );
}
