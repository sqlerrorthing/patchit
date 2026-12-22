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

patchit::java_class! { pub Vars => t.Vars }
patchit::java_class! { pub Args => t.Args }
patchit::java_class! { pub Locals => t.Locals, fields { f: jint, static log: JString } }
patchit::java_class! { pub LocalWrong => t.LocalWrong }
patchit::java_class! { pub Debug => t.Debug }

#[mixin(target = Vars)]
struct VarsMixin;

#[mixin_impl]
impl VarsMixin {
    /// A parameter, changed for the whole method.
    #[modify_variable(method = "head", at = head, ordinal = 1, args_only)]
    fn head(value: i32) -> i32 {
        value + 5
    }

    /// Both stores to `x`; `y` is a `long`. With the target's parameter.
    #[modify_variable(method = "store", at = store, index = 1)]
    fn store(value: i32, a: i32) -> i32 {
        value + a * 100
    }

    /// Only the second load of `x`.
    #[modify_variable(method = "load", at = load(ordinal = 1), index = 1)]
    fn load(value: i32) -> i32 {
        value + 7
    }

    /// The load of `t` before the return.
    #[modify_variable(method = "ref", at = load, index = 2)]
    fn reference(env: &mut Env, value: JString) -> Result<JString> {
        Ok(env.new_string(format!("<{value}>"))?)
    }
}

/// Slot 1 of `wrong` holds a `long`: refused rather than a broken class.
#[mixin(target = Vars)]
struct VarsWrongMixin;

#[mixin_impl]
impl VarsWrongMixin {
    #[modify_variable(method = "wrong", at = return, index = 1)]
    fn wrong(value: i32) -> i32 {
        value
    }
}

#[mixin(target = Args)]
struct ArgsMixin;

#[mixin_impl]
impl ArgsMixin {
    /// The call's arguments, then the target method's parameter.
    #[modify_args(method = "call", at = invoke("add"))]
    fn call(&self, env: &mut Env, a: i32, b: i64, c: i8, k: i32) -> Result<(i32, i64, i8)> {
        assert!(!self.is_null() && !env.exception_check());
        Ok((a + k, b + 1, c + 1))
    }

    /// The arguments of a constructor call.
    #[modify_args(method = "make", at = invoke("Lt/Args;<init>(ILjava/lang/String;D)V"))]
    fn make(env: &mut Env, a: i32, b: JString, c: f64) -> Result<(i32, JString, f64)> {
        let b = env.new_string(format!("{b}y"))?;
        Ok((a * 2, b, c * 2.0))
    }

    #[modify_args(method = "callOne", at = invoke("one"))]
    fn one(env: &mut Env, _a: JIntArray) -> Result<(JIntArray,)> {
        Ok((env.new_int_array(4)?,))
    }
}

/// Returns one argument of two.
#[mixin(target = Args)]
struct ArgsWrongMixin;

#[mixin_impl]
impl ArgsWrongMixin {
    #[modify_args(method = "callTwo", at = invoke("two"))]
    fn two(a: i32, _b: i32) -> (i32,) {
        (a,)
    }
}

#[mixin(target = Locals)]
struct LocalsMixin;

impl LocalsMixin<'_> {
    fn log(env: &mut Env, text: String) -> Result<()> {
        let old = Locals::log(env)?;
        let s = env.new_string(format!("{old}[{text}]"))?;
        Ok(Locals::set_log(env, &s)?)
    }
}

#[mixin_impl]
impl LocalsMixin {
    /// Locals of an `#[inject]`, next to `&self`, arguments and the
    /// callback; the order of the parameters is free.
    #[inject(method = "m", at = invoke("g"), cancellable)]
    fn at_call(
        &self,
        env: &mut Env,
        #[local] d: f64,
        a: i32,
        s: JString,
        #[local(index = 6)] o: JObject,
        #[local(ordinal = 1)] i: i32,
        ci: &mut CallbackInfoReturnable<i32>,
    ) -> Result<()> {
        assert!(!ci.is_cancelled(env)?);
        assert!(env.is_same_object(&o, &s)?);
        let f = self.f(env)?;
        Self::log(env, format!("{a} {s} {d} {i} {f}"))
    }

    /// Locals work with other injectors too.
    #[wrap_operation(method = "m", at = invoke("g"))]
    fn wrap(
        env: &mut Env,
        x: i32,
        original: Operation<i32>,
        #[local(ordinal = 0)] a: i32,
    ) -> Result<i32> {
        Ok(original.call(env, (x,))? + a * 100)
    }

    /// The only `String` at each call, in different slots.
    #[modify_arg(method = "slots", at = invoke("g"), index = 0)]
    fn slots(env: &mut Env, x: i32, #[local] v: JString) -> Result<i32> {
        Self::log(env, v.to_string())?;
        Ok(x + 1)
    }
}

/// There is no `String` in `LocalWrong.m`.
#[mixin(target = LocalWrong)]
struct LocalWrongMixin;

#[mixin_impl]
impl LocalWrongMixin {
    #[inject(method = "m", at = return)]
    fn m(#[local] _s: JString) {}
}

/// Variables by name, in a class that has them.
#[mixin(target = Debug)]
struct DebugMixin;

#[mixin_impl]
impl DebugMixin {
    #[modify_variable(method = "m", at = store, name = "second")]
    fn second(value: i32, #[local(name = "first")] first: i32) -> i32 {
        value * 10 + first
    }

    #[modify_return_value(method = "m")]
    fn ret(
        env: &mut Env,
        original: i32,
        #[local(name = "items")] items: JObjectArray,
        #[local(name = "items")] same: JObject,
    ) -> Result<i32> {
        assert!(env.is_same_object(&items, &same)?);
        Ok(original + items.len(env)? as i32 * 1000)
    }
}

patchit::java_class! {
    pub Made => t.Made,
    constructors { fn new(s: JString) },
    fields { s: JString },
}
patchit::java_class! { pub Creates => t.Creates }
patchit::java_class! { pub Dynamic => t.Dynamic }
patchit::java_class! { pub Runnable => java.lang.Runnable, methods { fn run() } }
patchit::java_class! { pub Supplier => java.util.function.Supplier }

#[mixin(target = Creates)]
struct CreatesMixin;

#[mixin_impl]
impl CreatesMixin {
    /// Another constructor instead of the original one.
    #[redirect(method = "redirected", at = new("t/Made"))]
    fn redirected(env: &mut Env, a: i32, b: JString) -> Result<Made> {
        let s = env.new_string(format!("{b}-{a}"))?;
        Ok(Made::new(env, &s)?)
    }

    /// Both objects; the outer one gets what the inner one became.
    #[wrap_operation(method = "nested", at = new("t/Made"))]
    fn nested(
        &self,
        env: &mut Env,
        a: i32,
        b: JString,
        original: Operation<Made>,
        #[local] x: i32,
    ) -> Result<Made> {
        assert!(!self.is_null());
        let b = env.new_string(format!("[{b}]"))?;
        Ok(original.call(env, (a + x * 10, b))?)
    }

    /// By the constructor call, one of the two.
    #[wrap_operation(method = "byCall", at = invoke("Lt/Made;<init>(Ljava/lang/String;)V"))]
    fn by_call(env: &mut Env, s: JString, original: Operation<Made>) -> Result<Made> {
        let made = original.call(env, (s,))?;
        let s = made.s(env)?;
        let s = env.new_string(format!("({s})"))?;
        Ok(original.call(env, (s,))?)
    }

    /// `null` instead of an object.
    #[redirect(method = "replaced", at = new("Lt/Made;<init>(Ljava/lang/String;)V"))]
    fn replaced(_s: JString) -> Made {
        Made::null()
    }

    /// Next to other injectors of the same creation.
    #[modify_expression_value(method = "both", at = new("t/Made"))]
    fn both_value(env: &mut Env, original: Made) -> Result<Made> {
        let s = original.s(env)?;
        let s = env.new_string(format!("{s}v"))?;
        Ok(Made::new(env, &s)?)
    }

    #[modify_arg(method = "both", at = invoke("Lt/Made;<init>"), index = 0)]
    fn both_arg(a: i32) -> i32 {
        a * 5
    }

    #[wrap_operation(method = "both", at = new("t/Made"))]
    fn both_wrap(env: &mut Env, a: i32, b: JString, original: Operation<Made>) -> Result<Made> {
        Ok(original.call(env, (a + 1, b))?)
    }

    /// An exception of the constructor passes through.
    #[wrap_operation(method = "thrown", at = new("java/lang/String"))]
    fn thrown(
        env: &mut Env,
        chars: JCharArray,
        offset: i32,
        count: i32,
        original: Operation<JString>,
    ) -> Result<JString> {
        Ok(original.call(env, (chars, offset, count))?)
    }
}

#[mixin(target = "t/CtorCall")]
struct CtorCallMixin;

#[mixin_impl]
impl CtorCallMixin {
    #[redirect(method = "<init>", at = invoke("Lt/Made;<init>"))]
    fn init(s: JString) -> JString {
        s
    }
}

#[mixin(target = Dynamic)]
struct DynamicMixin;

#[mixin_impl]
impl DynamicMixin {
    /// The operands are the parts that are not constants.
    #[wrap_operation(method = "concat", at = concat)]
    fn concat(env: &mut Env, hp: i32, max: i64, original: Operation<JString>) -> Result<JString> {
        Ok(original.call(env, (hp + 1, max * 10))?)
    }

    #[modify_arg(method = "arg", at = concat, index = 0)]
    fn arg(a: i32) -> i32 {
        a + 6
    }

    #[modify_args(method = "args", at = concat)]
    fn args(env: &mut Env, a: i32, b: JString) -> Result<(i32, JString)> {
        Ok((a + 7, env.new_string(format!("{b}{b}"))?))
    }

    #[redirect(method = "redirected", at = invokedynamic("makeConcatWithConstants(C)"))]
    fn redirected(env: &mut Env, c: u16) -> Result<JString> {
        Ok(env.new_string(format!("{}?", char::from(c as u8)))?)
    }

    #[modify_expression_value(method = "second", at = concat(ordinal = 1))]
    fn second(env: &mut Env, original: JString) -> Result<JString> {
        Ok(env.new_string(format!("{original}."))?)
    }

    /// The values the lambda captures, then the lambda itself.
    #[wrap_operation(method = "lambda", at = lambda("java/lang/Runnable"))]
    fn lambda(
        env: &mut Env,
        owner: Dynamic,
        k: i32,
        original: Operation<Runnable>,
    ) -> Result<Runnable> {
        original.call(env, (&owner, k + 10))?.run(env)?;
        Ok(original.call(env, (&owner, k + 20))?)
    }

    /// Only the reference to `trim`.
    #[modify_arg(
        method = "ref",
        at = lambda("java/util/function/Supplier", method = "Ljava/lang/String;trim"),
        index = 0
    )]
    fn trim(env: &mut Env, s: JString) -> Result<JString> {
        Ok(env.new_string(format!("{s}t "))?)
    }
}

patchit::java_class! {
    pub Twice => t.Twice,
    constructors { fn new(hp: jint) },
    methods { fn twice() -> jint },
    fields { static id: jint, static last: t.Twice, hp: jint },
}

/// The bindings must use the copy of the class the handler runs for.
#[mixin(target = Twice)]
struct TwiceMixin;

#[mixin_impl]
impl TwiceMixin {
    #[modify_return_value(method = "m")]
    fn m(&self, env: &mut Env, _original: i32) -> Result<i32> {
        let new = Twice::new(env, self.hp(env)? + 1)?;
        Twice::set_last(env, &new)?;
        Ok(Twice::id(env)? * 1000 + self.twice(env)?)
    }

    /// A binding in and out, with no lifetimes written.
    #[modify_return_value(method = "made")]
    fn made(env: &mut Env, original: Twice) -> Result<Twice> {
        if original.hp(env)? == 3 {
            return Ok(original);
        }
        Ok(Twice::new(env, 5)?)
    }

    #[modify_return_value(method = "made")]
    fn made_again(&self, original: Twice) -> Twice {
        original
    }

    #[inject(method = "self", at = return, cancellable)]
    fn this(&self, env: &mut Env, ci: &mut CallbackInfoReturnable<Twice>) -> Result<()> {
        let t = ci.return_value(env)?;
        assert!(env.is_same_object(&t, self)?);
        let new = Twice::new(env, 7)?;
        ci.set_return_value(env, new)?;
        Ok(())
    }
}

#[mixin(targets = ["t/NeverLoaded", "t/Mispelled"])]
struct UnloadedMixin;

#[mixin_impl]
impl UnloadedMixin {
    #[inject(method = "<init>", at = return)]
    fn init() {}
}

/// What the agent tells about patches that are not applied.
#[mixin(target = "t/Report")]
struct ReportMixin;

#[mixin_impl]
impl ReportMixin {
    #[modify_return_value(method = "report")]
    fn report(env: &mut Env, _original: JString) -> Result<JString> {
        let failures = patchit::agent::failures();
        let typo = failures
            .iter()
            .find(|f| {
                f.patch
                    .as_deref()
                    .is_some_and(|p| p.ends_with("::SharedTypo"))
            })
            .map_or("none", |f| &f.class);
        let unloaded = patchit::agent::unloaded_targets().join(",");
        Ok(env.new_string(format!("{} {typo} {unloaded}", failures.len()))?)
    }
}

patchit::agent!();
