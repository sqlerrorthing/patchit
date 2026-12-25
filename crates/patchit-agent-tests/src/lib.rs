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

    /// Next to other injectors of the same creation, in any order.
    #[wrap_operation(method = "both", at = new("t/Made"))]
    fn both_wrap(env: &mut Env, a: i32, b: JString, original: Operation<Made>) -> Result<Made> {
        Ok(original.call(env, (a + 1, b))?)
    }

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

patchit::java_class! { pub Old => t.Old }

#[mixin(target = Old)]
struct OldMixin;

#[mixin_impl]
impl OldMixin {
    /// The same as for a newer class.
    #[wrap_operation(method = "concat", at = concat)]
    fn concat(env: &mut Env, hp: i32, max: i64, original: Operation<JString>) -> Result<JString> {
        Ok(original.call(env, (hp + 1, max * 10))?)
    }

    #[modify_args(method = "types", at = concat)]
    #[allow(clippy::too_many_arguments)]
    fn types(
        env: &mut Env,
        b: i32,
        c: u16,
        z: bool,
        f: f32,
        d: f64,
        o: JObject,
        s: JString,
    ) -> Result<(i32, u16, bool, f32, f64, JObject, JString)> {
        let s = env.new_string(format!("{s}!"))?;
        Ok((b + 100, c, !z, f, d, o, s))
    }

    /// Parts with jumps in them.
    #[modify_arg(method = "branch", at = concat, index = 0)]
    fn branch(env: &mut Env, s: JString) -> Result<JString> {
        Ok(env.new_string(format!("{}!", s.to_string().to_uppercase()))?)
    }

    /// The inner one, then the outer one.
    #[modify_arg(method = "nested", at = concat(ordinal = 0), index = 0)]
    fn inner(a: i32) -> i32 {
        a + 1
    }

    #[modify_arg(method = "nested", at = concat(ordinal = 1), index = 0)]
    fn outer(a: i32) -> i32 {
        a + 10
    }

    #[redirect(method = "redirected", at = concat)]
    fn redirected(env: &mut Env, a: i32) -> Result<JString> {
        Ok(env.new_string(format!("{a}?"))?)
    }

    /// The builder itself can still be looked for.
    #[modify_expression_value(method = "second", at = concat(ordinal = 1))]
    fn second(env: &mut Env, original: JString) -> Result<JString> {
        Ok(env.new_string(format!("{original}."))?)
    }

    #[inject(method = "second", at = invoke("Ljava/lang/StringBuilder;append"), require = 6)]
    fn appends() {}

    /// Several injectors, the wrap first.
    #[wrap_operation(method = "all", at = concat)]
    fn all_wrap(env: &mut Env, a: i32, original: Operation<JString>) -> Result<JString> {
        Ok(original.call(env, (a * 10 + 1,))?)
    }

    #[modify_expression_value(method = "all", at = concat)]
    fn all_value(env: &mut Env, original: JString) -> Result<JString> {
        Ok(env.new_string(format!("{original}v"))?)
    }

    #[modify_arg(method = "all", at = concat, index = 0)]
    fn all_arg(a: i32) -> i32 {
        a + 6
    }

    #[modify_args(method = "all", at = concat, require = 1)]
    fn all_args(a: i32) -> (i32,) {
        (a,)
    }

    #[inject(method = "all", at = invoke("Ljava/lang/StringBuilder;append", ordinal = 1))]
    fn all_append() {}

    #[modify_arg(method = "twice", at = concat, index = 0)]
    fn twice(a: i32) -> i32 {
        a + 10
    }

    #[wrap_operation(method = "shared", at = concat)]
    fn shared(env: &mut Env, a: i32, b: i32, original: Operation<JString>) -> Result<JString> {
        Ok(original.call(env, (a + 4, b + 9))?)
    }

    /// Only the one that ends the method.
    #[modify_arg(method = "byHand", at = concat, index = 1, allow = 1)]
    fn by_hand(a: i32) -> i32 {
        a + 1
    }
}

/// The same concatenation again.
#[mixin(target = Old, priority = 1100)]
struct OldAgainMixin;

#[mixin_impl]
impl OldAgainMixin {
    #[modify_arg(method = "twice", at = concat, index = 0)]
    fn twice(a: i32) -> i32 {
        a * 3
    }
}

#[mixin(target = "t/OldInterface")]
struct OldInterfaceMixin;

#[mixin_impl]
impl OldInterfaceMixin {
    #[modify_arg(method = "concat", at = concat, index = 0)]
    fn concat(a: i32) -> i32 {
        a + 10
    }
}

patchit::java_class! { pub Builder => java.lang.StringBuilder }
patchit::java_class! {
    pub Wraps => t.Wraps,
    fields { base: jint }
}

#[mixin(target = Wraps)]
struct WrapsInner;

#[mixin_impl]
impl WrapsInner {
    #[wrap_operation(method = "call", at = invoke("twice"))]
    fn call(env: &mut Env, a: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a + 10,))? + 1)
    }

    /// Private method, `this` and a parameter of the target.
    #[wrap_operation(method = "instance", at = invoke("half"))]
    fn instance(
        &self,
        env: &mut Env,
        owner: Wraps,
        a: i64,
        b: i32,
        original: Operation<i64>,
        #[local(args_only)] arg: i64,
    ) -> Result<i64> {
        let base = self.base(env)?;
        Ok(original.call(env, (&owner, a, b))? + base as i64 + arg * 100)
    }

    #[wrap_operation(method = "field", at = field("name", get))]
    fn field(env: &mut Env, owner: Wraps, original: Operation<JString>) -> Result<JString> {
        let s = original.call(env, (&owner,))?;
        Ok(env.new_string(format!("[{s}]"))?)
    }

    #[wrap_operation(method = "create", at = new("java/lang/StringBuilder"))]
    fn create(
        env: &mut Env<'local>,
        s: JString<'local>,
        original: Operation<'local, Builder<'local>>,
    ) -> Result<Builder<'local>> {
        let s = env.new_string(format!("[{s}]"))?;
        Ok(original.call(env, (&s,))?)
    }

    #[wrap_operation(method = "concat", at = concat)]
    fn concat(env: &mut Env, a: i32, original: Operation<JString>) -> Result<JString> {
        Ok(original.call(env, (a + 1,))?)
    }

    #[wrap_operation(method = "redirected", at = invoke("twice"))]
    fn redirected(env: &mut Env, a: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a + 2,))? + 1000)
    }

    /// Both wraps may change the same local.
    #[wrap_operation(method = "locals", at = invoke("twice"))]
    fn locals(
        env: &mut Env,
        a: i32,
        original: Operation<i32>,
        #[local(ordinal = 1)] b: &mut i32,
        #[local] s: JString,
    ) -> Result<i32> {
        *b = *b * 10 + s.to_string().len() as i32;
        Ok(original.call(env, (a,))? + 1)
    }

    #[wrap_operation(method = "varargs", at = invoke("format"))]
    fn varargs(
        env: &mut Env,
        f: JString,
        args: JObjectArray,
        original: Operation<JString>,
    ) -> Result<JString> {
        let s = original.call(env, (&f, &args))?;
        Ok(env.new_string(format!("{s}!"))?)
    }

    #[wrap_operation(method = "array", at = array_get)]
    fn array(env: &mut Env, a: JIntArray, i: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (&a, i - 1))? + 10)
    }

    /// The receiver is an array. Here the handler returns it, not a copy.
    #[wrap_operation(method = "cloned", at = invoke("clone"))]
    fn cloned(env: &mut Env, a: JIntArray, original: Operation<JObject>) -> Result<JObject> {
        original.call(env, (&a,))?;
        Ok(env.new_local_ref(&a)?.into())
    }

    #[wrap_operation(method = "around", at = invoke("twice"))]
    fn around(env: &mut Env, a: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a,))? + 1)
    }

    #[wrap_operation(method = "none", at = invoke("nothing"))]
    fn none(env: &mut Env, a: i32, original: Operation<()>) -> Result<()> {
        original.call(env, (a + 10,))?;
        Ok(())
    }
}

#[mixin(target = Wraps, priority = 1100)]
struct WrapsOuter;

#[mixin_impl]
impl WrapsOuter {
    #[wrap_operation(method = "call", at = invoke("twice"))]
    fn call(env: &mut Env, a: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a,))? + 1000)
    }

    #[wrap_operation(method = "instance", at = invoke("half"))]
    fn instance(
        &self,
        env: &mut Env,
        owner: Wraps,
        a: i64,
        b: i32,
        original: Operation<i64>,
    ) -> Result<i64> {
        let base = self.base(env)?;
        Ok(original.call(env, (&owner, a, b + 7))? + base as i64 * 1000)
    }

    #[wrap_operation(method = "field", at = field("name", get))]
    fn field(env: &mut Env, owner: Wraps, original: Operation<JString>) -> Result<JString> {
        let s = original.call(env, (&owner,))?;
        Ok(env.new_string(format!("<{s}>"))?)
    }

    /// The same creation, found by its constructor.
    #[wrap_operation(
        method = "create",
        at = invoke("Ljava/lang/StringBuilder;<init>(Ljava/lang/String;)V")
    )]
    fn create(
        env: &mut Env<'local>,
        s: JString<'local>,
        original: Operation<'local, Builder<'local>>,
    ) -> Result<Builder<'local>> {
        let s = env.new_string(format!("({s})"))?;
        Ok(original.call(env, (&s,))?)
    }

    #[wrap_operation(method = "concat", at = concat)]
    fn concat(env: &mut Env, a: i32, original: Operation<JString>) -> Result<JString> {
        let s = original.call(env, (a,))?;
        Ok(env.new_string(format!("({s})"))?)
    }

    /// Takes the place of what the other mixin wraps.
    #[redirect(method = "redirected", at = invoke("twice"))]
    fn redirected(a: i32) -> i32 {
        a * 10
    }

    #[wrap_operation(method = "redirected", at = invoke("twice"))]
    fn redirected_wrap(env: &mut Env, a: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a,))? + 2000)
    }

    #[wrap_operation(method = "locals", at = invoke("twice"))]
    fn locals(
        env: &mut Env,
        a: i32,
        original: Operation<i32>,
        #[local(ordinal = 1)] b: &mut i32,
    ) -> Result<i32> {
        if a > 5 {
            *b += 8;
        }
        Ok(original.call(env, (a,))? + *b)
    }

    #[wrap_operation(method = "varargs", at = invoke("format"))]
    fn varargs(
        env: &mut Env,
        f: JString,
        args: JObjectArray,
        original: Operation<JString>,
    ) -> Result<JString> {
        let s = original.call(env, (&f, &args))?;
        Ok(env.new_string(format!("[{s}]"))?)
    }

    #[wrap_operation(method = "array", at = array_get)]
    fn array(env: &mut Env, a: JIntArray, i: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (&a, i))? + 1000)
    }

    /// Not wraps, but around them.
    #[modify_arg(method = "around", at = invoke("twice"), index = 0)]
    fn around_arg(a: i32) -> i32 {
        a + 9
    }

    #[modify_expression_value(method = "around", at = invoke("twice"))]
    fn around_value(value: i32) -> i32 {
        value + 100
    }

    #[wrap_with_condition(method = "none", at = invoke("nothing"))]
    fn none(a: i32) -> bool {
        a == 1
    }
}

patchit::java_class! { pub Names => t.Names }

#[mixin(target = Names)]
struct NamesMixin {
    #[unique(default = 0)]
    n: i32,
}

#[mixin_impl]
impl NamesMixin {
    #[modify_return_value(method = "count")]
    fn count(&self, env: &mut Env, original: i32) -> Result<i32> {
        let n = self.n(env)? + 100;
        self.set_n(env, n)?;
        Ok(original + n)
    }
}

patchit::java_class! { pub Early => t.Early }
patchit::java_class! { pub EarlyIn => "t.Early$In" }

/// The object cannot be passed to a handler yet.
#[mixin(target = EarlyIn)]
struct EarlyMixin;

#[mixin_impl]
impl EarlyMixin {
    #[wrap_operation(method = "<init>", at = field("this$0", put))]
    fn outer(env: &mut Env, owner: EarlyIn, outer: Early, original: Operation<()>) -> Result<()> {
        Ok(original.call(env, (&owner, &outer))?)
    }
}

patchit::java_class! { pub Overloads => t.Overloads }
#[mixin(target = Overloads)]
struct OverloadsMixin;
#[mixin_impl]
impl OverloadsMixin {
    #[modify_return_value(method = "take")]
    fn take(original: JString, _a: JObject) -> JString {
        original
    }
}

patchit::java_class! { pub Loose => t.Loose }
patchit::java_class! {
    pub Item => "t.Loose$Item",
    constructors { fn new(name: JString) },
    methods { fn size() -> jint },
    fields { name: JString },
}
patchit::java_class! {
    pub Big => "t.Loose$Big",
    type_map = { Item => "t.Loose$Item" },
    extends = { Item },
    methods { fn number() -> jint },
}

/// `JObject` for a type without a binding, here `Item`.
#[mixin(target = Loose)]
struct LooseMixin;

#[mixin_impl]
impl LooseMixin {
    /// Selects the method and casts what the handler returns.
    #[modify_return_value(method = "pick")]
    fn pick(env: &mut Env, original: JObject, _a: JObject, all: JObjectArray) -> Result<JObject> {
        if all.is_null() {
            return Ok(original);
        }
        Ok(all.get_element(env, 0)?)
    }

    /// The exact type goes first.
    #[modify_return_value(method = "pick")]
    fn pick_int(env: &mut Env, original: Item, a: i32) -> Result<Item> {
        let name = format!("{}{a}!", original.name(env)?);
        let name = env.new_string(name)?;
        Ok(Item::new(env, &name)?)
    }

    #[inject(method = "get", at = head, cancellable)]
    fn get(env: &mut Env, ci: &mut CallbackInfoReturnable<JObject>) -> Result<()> {
        let name = env.new_string("a")?;
        let item = Item::new(env, &name)?;
        ci.set_return_value(env, item.into())?;
        Ok(())
    }

    #[wrap_operation(method = "wrapped", at = invoke("pick"))]
    fn wrapped(
        env: &mut Env,
        a: JObject,
        all: JObjectArray,
        original: Operation<JObject>,
    ) -> Result<JObject> {
        Ok(original.call(env, (&a, &all))?)
    }

    #[modify_return_value(method = "names")]
    fn names(env: &mut Env, original: JObjectArray) -> Result<JObjectArray> {
        let last = original.get_element(env, 1)?;
        original.set_element(env, 0, &last)?;
        Ok(original)
    }

    /// Not an `Item`: an exception, not a wrong type in the JVM.
    #[redirect(method = "wrong", at = invoke("pick"))]
    fn wrong(env: &mut Env, _a: JObject, _all: JObject) -> Result<JObject> {
        Ok(env.new_string("no item")?.into())
    }

    #[redirect(method = "wrongInner", at = invoke("pick"))]
    fn wrong_inner(env: &mut Env, _a: JObject, _all: JObject) -> Result<JObject> {
        Ok(env.new_string("no item")?.into())
    }

    #[wrap_operation(method = "wrongInner", at = invoke("pick"))]
    fn wrong_outer(
        env: &mut Env,
        a: Item,
        all: JObject,
        original: Operation<Item>,
    ) -> Result<Item> {
        Ok(original.call(env, (&a, &all))?)
    }

    /// The method, not the bridge `compareTo(Object)`.
    #[modify_return_value(method = "compareTo")]
    fn compare_to(original: i32, _other: JObject) -> i32 {
        original + 1
    }

    /// Members of the super class, called on the binding of a subclass.
    #[modify_return_value(method = "parent")]
    fn parent(env: &mut Env, _original: JString, b: Big) -> Result<JString> {
        let s = format!("{} {} {}", b.size(env)?, b.name(env)?, b.number(env)?);
        Ok(env.new_string(s)?)
    }
}

patchit::java_class! {
    pub Mutable => t.Mutable,
    methods { static fn fail() },
    fields { static log: JString },
}
patchit::java_class! { pub Elements => t.Elements }
patchit::java_class! { pub Statics => t.Statics, fields { static base: jint } }

#[mixin(target = Mutable)]
struct MutableMixin;

#[mixin_impl]
impl MutableMixin {
    /// One of each type, next to a plain local.
    #[inject(method = "all", at = invoke("log"))]
    #[allow(clippy::too_many_arguments)]
    fn all(
        env: &mut Env,
        #[local(ordinal = 0)] a: &mut i32,
        #[local] s: &mut JString,
        #[local] l: &mut i64,
        #[local(index = 4)] z: &mut bool,
        #[local(index = 5)] b: &mut i8,
        #[local(index = 6)] c: &mut u16,
        #[local(index = 7)] h: &mut i16,
        #[local] f: &mut f32,
        #[local] d: &mut f64,
        #[local] arr: &mut JIntArray,
        #[local(ordinal = 0)] old: i32,
    ) -> Result<()> {
        assert_eq!(
            (*a, *l, *z, *b, *c, *h, *f, *d),
            (1, 5, false, 1, 97, 2, 1.5, 2.5)
        );
        (*a, *l, *z, *b, *c, *h) = (old + 1, 1 << 40, true, -1, 98, -2);
        (*f, *d) = (-0.5, 1e10);
        *arr = env.new_int_array(3)?;
        *s = env.new_string(format!("{s}!"))?;
        Ok(())
    }

    /// Together with a callback that may cancel.
    #[inject(method = "cancel", at = return, cancellable)]
    fn cancel(
        env: &mut Env,
        ci: &mut CallbackInfoReturnable<i32>,
        #[local] a: &mut i32,
    ) -> Result<()> {
        *a += 10;
        Ok(ci.set_return_value(env, *a)?)
    }

    /// With an injector that returns a value; ends the loop early.
    #[wrap_operation(method = "loop", at = invoke("twice"))]
    fn in_loop(
        env: &mut Env,
        x: i32,
        original: Operation<i32>,
        #[local(ordinal = 2)] i: &mut i32,
    ) -> Result<i32> {
        if *i == 2 {
            *i = 8;
        }
        Ok(original.call(env, (x,))?)
    }

    /// Nothing is stored when the handler throws.
    #[inject(method = "thrown", at = invoke("twice"))]
    fn thrown(env: &mut Env, #[local] a: &mut i32) -> Result<()> {
        *a = 100;
        Ok(Mutable::fail(env)?)
    }
}

#[mixin(target = Elements)]
struct ElementsMixin;

#[mixin_impl]
impl ElementsMixin {
    /// Not the element of `other`.
    #[redirect(method = "get", at = array_get("Lt/Elements;slots"))]
    fn get(env: &mut Env, a: JIntArray, i: i32) -> Result<i32> {
        let mut v = [0];
        a.get_region(env, i, &mut v)?;
        Ok(v[0] + 40)
    }

    #[modify_expression_value(method = "viaLocal", at = array_get("slots"))]
    fn via_local(original: i32) -> i32 {
        original * 1000
    }

    #[wrap_with_condition(method = "set", at = array_set("slots"))]
    fn set(_a: JIntArray, _i: i32, v: i32) -> bool {
        v > 0
    }

    /// Both accesses of `slots[i] += v`.
    #[wrap_operation(method = "add", at = array_get("slots"))]
    fn add_get(env: &mut Env, a: JIntArray, i: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a, i))? * 10)
    }

    #[wrap_operation(method = "add", at = array_set("slots"))]
    fn add_set(env: &mut Env, a: JIntArray, i: i32, v: i32, original: Operation<()>) -> Result<()> {
        Ok(original.call(env, (a, i, v + i))?)
    }

    #[wrap_operation(method = "name", at = array_get(type = "[Ljava/lang/String;"))]
    fn name(
        env: &mut Env,
        a: JObjectArray<JString>,
        i: i32,
        original: Operation<JString>,
    ) -> Result<JString> {
        let s = original.call(env, (a, i))?;
        Ok(env.new_string(format!("<{s}>"))?)
    }

    /// The inner array of an array of arrays.
    #[modify_expression_value(method = "cell", at = array_get("grid", type = "[J"))]
    fn cell(original: i64) -> i64 {
        -original
    }

    #[redirect(method = "setCell", at = array_set("grid"))]
    fn set_cell(env: &mut Env, a: JLongArray, i: i32, v: i64) -> Result<()> {
        Ok(a.set_region(env, i, &[v * 2])?)
    }

    #[modify_expression_value(method = "flag", at = array_get)]
    fn flag(original: bool) -> bool {
        !original
    }

    #[wrap_operation(method = "byteAt", at = array_get)]
    fn byte_at(env: &mut Env, a: JByteArray, i: i32, original: Operation<i8>) -> Result<i8> {
        Ok(original.call(env, (a, i))? + 1)
    }

    #[wrap_operation(method = "len", at = array_length("slots"))]
    fn len(env: &mut Env, a: JIntArray, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (a,))? * 10)
    }

    /// An exception of the access passes through.
    #[wrap_operation(method = "bounds", at = array_get("names"))]
    fn bounds(
        env: &mut Env,
        a: JObjectArray<JString>,
        i: i32,
        original: Operation<JString>,
    ) -> Result<JString> {
        Ok(original.call(env, (a, i))?)
    }
}

/// Fields of the class, with each kind of default.
#[mixin(target = Statics)]
struct StaticsMixin {
    #[unique(static, default = 10)]
    total: i32,
    #[unique(static, default = "s")]
    text: JString,
    #[unique(static, default = |env| env.new_string("made"))]
    made: JString,
    #[unique(static, default = null, public)]
    last: JObject,
    #[unique(default = 3)]
    own: i32,
}

#[mixin_impl]
impl StaticsMixin {
    #[modify_return_value(method = "next")]
    fn next(env: &mut Env, original: i32) -> Result<i32> {
        let n = Self::total(env)? + original;
        Self::set_total(env, n)?;
        let (text, made) = (Self::text(env)?, Self::made(env)?);
        let first = Self::last(env)?.is_null();
        assert_eq!(first, text.to_string() == "s");
        assert!(made.to_string().starts_with("made"));
        let text = env.new_string(format!("{text}+"))?;
        Self::set_text(env, text)?;
        Self::set_last(env, made.into())?;
        Ok(n)
    }

    #[modify_return_value(method = "inst")]
    fn inst(&self, env: &mut Env, original: i32) -> Result<i32> {
        assert_eq!(Self::text(env)?.to_string(), "s++");
        Ok(original + self.own(env)? + Self::total(env)? * 100)
    }
}

#[mixin(target = "t/StaticsNoInit")]
struct StaticsNoInitMixin {
    #[unique(static, default = 1i64 + 1)]
    n: i64,
}

#[mixin_impl]
impl StaticsNoInitMixin {
    #[modify_return_value(method = "next")]
    fn next(env: &mut Env, _original: i32) -> Result<i32> {
        let n = Self::n(env)?;
        Self::set_n(env, n * 2)?;
        Ok(n as i32)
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
struct TwiceMixin {
    #[unique(static, default = 0)]
    count: i32,
}

#[mixin_impl]
impl TwiceMixin {
    #[modify_return_value(method = "m")]
    fn m(&self, env: &mut Env, _original: i32) -> Result<i32> {
        let new = Twice::new(env, self.hp(env)? + 1)?;
        Twice::set_last(env, &new)?;
        Ok(Twice::id(env)? * 1000 + self.twice(env)?)
    }

    /// Each copy of the class has a field of its own.
    #[modify_return_value(method = "count")]
    fn count_calls(env: &mut Env, _original: i32) -> Result<i32> {
        let n = Self::count(env)? + Twice::id(env)?;
        Self::set_count(env, n)?;
        Ok(n)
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

#[mixin(target = "t/MixedGame")]
struct MixedMixin;

#[mixin_impl]
impl MixedMixin {
    /// Another tool redirected this call: its handler gets wrapped.
    #[wrap_operation(method = "total", at = invoke("price", ordinal = 0))]
    fn first(env: &mut Env, x: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (x,))? * 10)
    }

    #[modify_expression_value(method = "total", at = invoke("price", ordinal = 1))]
    fn second(original: i32) -> i32 {
        original + 1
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

fn setup(agent: &mut patchit::agent::AgentBuilder) -> Result<()> {
    // The tests read stderr. No subscriber was installed before.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    agent.on_class_dump(|c| {
        let result = if c.patched.is_some() {
            "patched"
        } else {
            "not patched"
        };
        eprintln!("dump {} {result}, {} failure(s)", c.name, c.failures.len());
    });
    agent.add_all()?;
    Ok(())
}

patchit::agent!(setup = setup);
