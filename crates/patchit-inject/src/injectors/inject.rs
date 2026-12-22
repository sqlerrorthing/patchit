use patchit_classfile::{Constant, Insn, JStr, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::Handler;
use crate::injector::{InjectContext, Injector, InsnHandle};
use crate::runtime::{CALLBACK_INFO, CALLBACK_INFO_RETURNABLE, boxing};

/// Calls a handler before each point (Mixin's `@Inject`).
///
/// The handler receives the target instance (`with_this`, ignored for
/// static methods), the target method's arguments (`with_args`) and,
/// depending on [`callback_info`](Self::callback_info):
///
/// * **without** callback info: nothing more. If `cancellable`, the handler
///   returns `boolean` and `true` makes the method return right away; this
///   only works for `void` methods. Descriptor `([this] [args])V` or `Z`.
/// * **with** callback info: a `CallbackInfo` (void methods) or
///   `CallbackInfoReturnable` (others) from [`crate::runtime`] as the last
///   parameter, exactly like Mixin. `cancel()` / `setReturnValue(v)` make
///   the method return (`v`, unboxed). At a `*return` point the returnable
///   already holds the value being returned (boxed). Descriptor
///   `([this] [args] Lpatchit/runtime/CallbackInfo[Returnable];)V`.
///
/// In a constructor, `this` is uninitialized before the `super(...)` call:
/// use [`CtorHead`](crate::point::CtorHead) rather than `HEAD` when passing
/// it.
#[derive(Debug, Clone)]
pub struct Inject {
    pub handler: Handler,
    pub with_this: bool,
    pub with_args: bool,
    pub cancellable: bool,
    pub callback_info: bool,
}

impl Inject {
    pub fn new(handler: Handler) -> Self {
        Inject {
            handler,
            with_this: true,
            with_args: true,
            cancellable: false,
            callback_info: false,
        }
    }

    pub fn cancellable(mut self) -> Self {
        self.cancellable = true;
        self
    }

    /// Pass a `CallbackInfo`/`CallbackInfoReturnable` to the handler.
    pub fn callback_info(mut self) -> Self {
        self.callback_info = true;
        self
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

fn is_value_return(insn: Option<&Insn<'_>>) -> bool {
    matches!(
        insn,
        Some(Insn::Simple(
            Opcode::Ireturn | Opcode::Lreturn | Opcode::Freturn | Opcode::Dreturn | Opcode::Areturn
        ))
    )
}

impl Injector for Inject {
    fn name(&self) -> &str {
        "inject"
    }

    fn uses_this(&self) -> bool {
        self.with_this
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        let (_, ret) = cx.signature()?;
        let loads = cx.this_and_args(self.with_this, self.with_args)?;

        if !self.callback_info {
            if self.cancellable && ret != "V" {
                return Err(ErrorKind::Unsupported(
                    "cancelling a method that returns a value needs callback_info()".into(),
                )
                .into());
            }
            let desc = format!(
                "({}){}",
                loads.desc,
                if self.cancellable { "Z" } else { "V" }
            );
            let callee = cx.handler(&self.handler, &desc)?;
            for &h in targets {
                let mut b = cx.before(h);
                loads.emit(&mut b);
                callee.emit(&mut b);
                if self.cancellable {
                    let go_on = b.new_label();
                    b.ifeq(go_on).op(Opcode::Return).place(go_on);
                }
            }
            return Ok(());
        }

        let returnable = ret != "V";
        let ci = if returnable {
            cx.require_runtime(CALLBACK_INFO);
            cx.require_runtime(CALLBACK_INFO_RETURNABLE);
            CALLBACK_INFO_RETURNABLE
        } else {
            cx.require_runtime(CALLBACK_INFO);
            CALLBACK_INFO
        };
        let desc = format!("({}L{ci};)V", loads.desc);
        let callee = cx.handler(&self.handler, &desc)?;
        let id = cx.method().name.to_string();
        let ret_desc = format!("(){ret}");
        for &h in targets {
            let at_return = returnable && is_value_return(cx.insn(h));
            let mut b = cx.before(h);
            let saved = at_return.then(|| {
                let tmp = b.new_local(&ret);
                b.store(&ret, tmp);
                tmp
            });
            b.new_(ci)
                .dup()
                .emit(Insn::Ldc(Constant::String(JStr::from(id.clone()))))
                .iconst(self.cancellable as i32);
            if let Some(tmp) = saved {
                b.load(&ret, tmp);
                boxing::box_value(&mut b, &ret);
                b.invokespecial(ci, "<init>", "(Ljava/lang/String;ZLjava/lang/Object;)V");
            } else {
                b.invokespecial(ci, "<init>", "(Ljava/lang/String;Z)V");
            }
            let info = b.new_local("Ljava/lang/Object;");
            b.astore(info);
            loads.emit(&mut b);
            b.aload(info);
            callee.emit(&mut b);
            if self.cancellable {
                let go_on = b.new_label();
                b.aload(info)
                    .invokevirtual(CALLBACK_INFO, "isCancelled", "()Z")
                    .ifeq(go_on);
                if returnable {
                    b.aload(info).invokevirtual(
                        CALLBACK_INFO_RETURNABLE,
                        "getReturnValue",
                        "()Ljava/lang/Object;",
                    );
                    boxing::unbox_value(&mut b, &ret);
                }
                b.return_value(&ret_desc).place(go_on);
            }
            if let Some(tmp) = saved {
                b.load(&ret, tmp);
            }
        }
        Ok(())
    }
}
