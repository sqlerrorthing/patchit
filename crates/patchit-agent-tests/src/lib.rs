//! Mixins for the classes in `java/t`, one per kind of target. The tests
//! load this library as an agent; see `tests/targets.rs`.

use patchit::Result;
use patchit::prelude::*;

patchit::java_class! { pub Base => t.Base, fields { k: jint } }
patchit::java_class! { pub MultiA => t.MultiA }
patchit::java_class! { pub MultiB => t.MultiB }
patchit::java_class! { pub Shared => t.Shared }
patchit::java_class! { pub CtorHead => t.CtorHead }
patchit::java_class! { pub CtorBody => t.CtorBody, fields { v: jint } }
patchit::java_class! { pub CovariantReturn => t.CovariantReturn }
patchit::java_class! { pub CovariantCount => t.CovariantCount, fields { static calls: jint } }
patchit::java_class! { pub BridgeOnly => t.BridgeOnly, fields { static calls: jint } }
patchit::java_class! { pub Generated => t.Generated }
patchit::java_class! { pub Arrays => "t.Arrays_" }

/// Several targets: `&self` is their common super class.
#[mixin(targets = [MultiA, MultiB], view = Base)]
struct MultiMixin;

#[mixin_impl]
impl MultiMixin {
    #[modify_return_value(method = "m")]
    fn m(&self, env: &mut Env, original: i32) -> Result<i32> {
        Ok(original * 10 + self.k(env)?)
    }
}

/// Several targets without a `view`: `&self` is a `JObject`.
#[mixin(targets = [MultiA, "t/MultiB"])]
struct MultiObjectMixin;

#[mixin_impl]
impl MultiObjectMixin {
    #[inject(method = "m", at = head, cancellable)]
    fn m(&self, env: &mut Env, ci: &mut CallbackInfoReturnable<i32>) -> Result<()> {
        assert!(!self.is_null() && !ci.is_cancelled(env)?);
        Ok(())
    }
}

/// `view` is not a super class of the target: refused.
#[mixin(target = "t/NotSub", view = Base)]
struct NotSubMixin;

#[mixin_impl]
impl NotSubMixin {
    #[modify_return_value(method = "m")]
    fn m(&self, original: i32) -> i32 {
        original + 1
    }
}

#[mixin(target = Shared)]
struct SharedGood;

#[mixin_impl]
impl SharedGood {
    #[modify_return_value(method = "a")]
    fn a(original: i32) -> i32 {
        original + 10
    }
}

/// Its second handler matches nothing, so the first does not apply either.
#[mixin(target = Shared, priority = 900)]
struct SharedTypo;

#[mixin_impl]
impl SharedTypo {
    #[modify_return_value(method = "b")]
    fn b(original: i32) -> i32 {
        original + 100
    }

    #[modify_return_value(method = "typo")]
    fn typo(original: i32) -> i32 {
        original
    }
}

/// Wrong type for the return value.
#[mixin(target = Shared)]
struct SharedMismatch;

#[mixin_impl]
impl SharedMismatch {
    #[modify_return_value(method = "a")]
    fn a(original: i64) -> i64 {
        original
    }
}

/// A point before `super(..)` the macro cannot see through (`opcode`).
#[mixin(target = CtorHead)]
struct CtorHeadMixin;

#[mixin_impl]
impl CtorHeadMixin {
    #[inject(method = "<init>", at = opcode(opcode = aload, ordinal = 0))]
    fn init(&self) {}
}

#[mixin(target = CtorBody)]
struct CtorBodyMixin;

#[mixin_impl]
impl CtorBodyMixin {
    #[inject(method = "<init>", at = ctor_head)]
    fn init(&self, env: &mut Env) -> Result<()> {
        Ok(self.set_v(env, 50)?)
    }
}

#[mixin(target = CovariantReturn)]
struct CovariantReturnMixin;

#[mixin_impl]
impl CovariantReturnMixin {
    #[modify_return_value(method = "get")]
    fn get(env: &mut Env, original: JString) -> Result<JString> {
        Ok(env.new_string(format!("patched {original}"))?)
    }
}

#[mixin(target = CovariantCount)]
struct CovariantCountMixin;

#[mixin_impl]
impl CovariantCountMixin {
    #[inject(method = "get", at = head)]
    fn get(env: &mut Env) -> Result<()> {
        let n = CovariantCount::calls(env)?;
        Ok(CovariantCount::set_calls(env, n + 1)?)
    }
}

#[mixin(target = BridgeOnly)]
struct BridgeOnlyMixin;

#[mixin_impl]
impl BridgeOnlyMixin {
    #[inject(method = "get()Ljava/lang/Object;", at = head)]
    fn get(env: &mut Env) -> Result<()> {
        let n = BridgeOnly::calls(env)?;
        Ok(BridgeOnly::set_calls(env, n + 1)?)
    }
}

/// A mixin written by a `macro_rules!`.
macro_rules! add_mixin {
    ($name:ident, $target:ty, $method:literal, $n:expr) => {
        #[mixin(target = $target)]
        struct $name;

        #[mixin_impl]
        impl $name {
            #[modify_return_value(method = $method)]
            fn add(&self, env: &mut Env, original: i32) -> Result<i32> {
                assert!(!env.exception_check());
                Ok(original + $n)
            }
        }
    };
}

add_mixin!(GeneratedMixin, Generated, "m", 7);

#[mixin(target = Arrays)]
struct ArraysMixin;

#[mixin_impl]
impl ArraysMixin {
    /// Array parameters are part of the inferred descriptor.
    #[inject(method = "sum", at = head, cancellable)]
    fn sum(
        env: &mut Env,
        a: JIntArray,
        names: JObjectArray<JString>,
        ci: &mut CallbackInfoReturnable<i32>,
    ) -> Result<()> {
        let mut buf = vec![0; a.len(env)?];
        a.get_region(env, 0, &mut buf)?;
        let mut sum: i32 = buf.iter().sum();
        for i in 0..names.len(env)? {
            sum += names.get_element(env, i)?.to_string().len() as i32 * 100;
        }
        Ok(ci.set_return_value(env, sum)?)
    }

    #[modify_return_value(method = "make")]
    fn make(env: &mut Env, original: JIntArray) -> Result<JIntArray> {
        original.set_region(env, 0, &[7, 8])?;
        Ok(original)
    }

    /// Arrays as operands of an `Operation`.
    #[wrap_operation(method = "callJoin", at = invoke("join"))]
    fn join(
        env: &mut Env,
        a: JObjectArray<JString>,
        original: Operation<JString>,
    ) -> Result<JString> {
        let z = env.new_string("z")?;
        a.set_element(env, 0, &z)?;
        Ok(original.call(env, (a,))?)
    }

    #[modify_return_value(method = "grid")]
    fn grid(env: &mut Env, original: JObjectArray<JIntArray>) -> Result<JObjectArray<JIntArray>> {
        original.get_element(env, 1)?.set_region(env, 0, &[9])?;
        Ok(original)
    }

    /// An array as the value of a `CallbackInfoReturnable`.
    #[inject(method = "early", at = return, cancellable)]
    fn early(env: &mut Env, ci: &mut CallbackInfoReturnable<JByteArray>) -> Result<()> {
        let old = ci.return_value(env)?;
        old.set_region(env, 0, &[4])?;
        Ok(ci.set_return_value(env, old)?)
    }
}

patchit::agent!();
