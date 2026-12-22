//! Mixin-style patching of JVM classes, with handlers written in Rust.
//!
//! A mixin is a struct with [`#[mixin]`](mixin) plus an impl block with
//! [`#[mixin_impl]`](mixin_impl) whose methods are handlers:
//!
//! ```ignore
//! use patchit::prelude::*;
//!
//! patchit::java_class! { pub Game => com.example.Game, fields { hp: jint } }
//!
//! #[mixin(target = Game)]
//! struct GameMixin;
//!
//! #[mixin_impl]
//! impl GameMixin {
//!     #[inject(method = "tick", at = head, cancellable)]
//!     fn on_tick(&self, env: &mut Env, ci: &mut CallbackInfo) -> patchit::Result<()> {
//!         if self.hp(env)? <= 0 {
//!             ci.cancel(env)?;
//!         }
//!         Ok(())
//!     }
//! }
//! ```
//!
//! # The mixin type
//!
//! `#[mixin(target = Game)] struct GameMixin;` becomes
//! `struct GameMixin<'local>(Game<'local>)`: a typed view of the target
//! instance. It is a `jni` reference type ([`jni::refs::Reference`]), so
//! everything in `jni` works with it (`env.cast_local::<GameMixin>(obj)`,
//! `env.new_global_ref(&mixin)` -> `Global<GameMixin<'static>>`, `AsRef<JObject>`),
//! and it derefs to the target binding, so `self.hp(env)` calls the
//! binding. `#[mixin_impl] impl GameMixin` is `impl<'local> GameMixin<'local>`:
//! handlers take the instance as `&self` and share the frame lifetime
//! `'local` with `Env`, `CallbackInfo` and the `jni` types.
//! [`MixinHeader::View`] names the wrapped binding; a handler may also take
//! `this: Game`, which is checked against it at compile time.
//!
//! # Unique fields
//!
//! Named fields of a mixin struct marked `#[unique(default = ..)]` are added
//! to the target class (Mixin's `@Unique`), each with a mandatory default:
//!
//! ```ignore
//! #[mixin(target = Game)]
//! struct GameMixin {
//!     #[unique(default = 0)]
//!     hits: i32,
//!     #[unique(default = |env| env.new_string("none"))]
//!     last: JString,
//! }
//! // in a handler: let n = self.hits(env)?; self.set_hits(env, n + 1)?;
//! // #[unique(static, default = 0)] total: i32 is a field of the class:
//! // Self::total(env)?
//! ```
//!
//! In Java the field is called `GameMixin$hits`, so it does not clash with
//! what the class or a subclass has; `name = ".."` sets another name.
//!
//! A class patched while loading gets real fields, set in its constructors
//! right after `super(...)`. A class that is already loaded cannot get
//! fields; the values then live in a side table. See [`unique`].
//!
//! # How it fits together
//!
//! The macros turn every handler into two things:
//!
//! * an [`Injection`](patchit_inject::Injection) for [`patchit_inject`],
//!   whose [`Handler::Native`](patchit_inject::Handler) names the handler;
//! * an `extern "system"` *trampoline*: the JNI function bound to the
//!   `static native` method the transformer declares. It converts the raw
//!   JNI arguments to the handler's Rust types, calls the handler, catches
//!   panics and turns `Err` into a Java exception.
//!
//! [`Mixins`] collects mixins into a [`Transformer`](patchit_inject::Transformer)
//! plus a table of trampolines. After a class is transformed,
//! [`Mixins::register_natives`] binds its native methods — after checking
//! that the descriptor the injector chose equals the trampoline's, so a
//! handler whose signature does not fit the target is an error, not
//! undefined behavior.
//!
//! # Running it: the agent
//!
//! [`agent!`] turns a `cdylib` into a JVMTI agent that applies the mixins
//! to classes as they load and retransforms classes that are already
//! loaded: `java -agentpath:libmymod.so`, or `jcmd <pid> JVMTI.agent_load
//! libmymod.so` for a running JVM. In the library mode a mod registers
//! its mixins from its own initialization into an
//! [`agent::AgentBuilder::new`] and passes the JVM to
//! [`install`](agent::AgentBuilder::install) once it has it; [`library!`]
//! and [`agent::init`] are ready-made entry points for hosts. See the
//! [`agent`](mod@agent) module.
//!
//! # Java types
//!
//! Handler parameters and return values are Java types: primitives
//! (`i32` = `int`, `bool` = `boolean`, `u16` = `char`, ...), the reference
//! types of the [`jni`] crate (`JObject`, `JString`, ...), arrays
//! (`JIntArray` = `int[]`, `JObjectArray<JString>` = `String[]`,
//! `JObjectArray<JIntArray>` = `int[][]`) and bindings
//! declared with [`java_class!`] (with the syntax of
//! [`jni::bind_java_type!`]). A type can be used in a handler if it
//! implements [`JavaType`], [`FromJni`] (parameters) or [`IntoJni`] (return
//! values).
//!
//! A class without a binding is `JObject`, and an array of such objects
//! `JObjectArray`: `fn tick(env: &mut Env, should_keep_ticking: JObject)`
//! fits `tick(BooleanSupplier)`. A method that has exactly the handler's
//! types goes first; several overloads that fit only this way are an error.
//! A `JObject` the handler returns is cast to the type Java needs, so a
//! wrong object is a `ClassCastException`.
//!
//! Descriptors are computed from these types, so `method = "tick"` needs no
//! descriptor: the macros build `tick(I)V`-style selectors from the
//! handler's signature.
//!
//! # Mappings
//!
//! Bindings generated by `patchit-bindgen` with mappings are written in
//! named identifiers but use runtime names (obfuscated, intermediary) for
//! everything they pass to JNI, and carry a member table
//! ([`JavaClass::NAMED_NAME`], [`JavaClass::MEMBERS`]). `method = "tick"` is
//! looked up in the tables of the mixin's targets in a `const` block: an
//! unknown or ambiguous method is a compile error, and the injection gets
//! the runtime name and descriptor. Class and member names in other
//! attribute strings (`invoke(..)`, `target = "net/x/Foo"`, ...) are
//! replaced by the macros using the mappings file `PATCHIT_MAPPINGS` points
//! to (set by `patchit-bindgen` in `build.rs`). See the
//! `patchit-mapped-example` crate.
//!
//! # Handler signatures
//!
//! Parameters are recognized by name and type, so their order in Rust is
//! free: `&self` or `this` (the target instance), `&mut Env`, `&mut CallbackInfo` or
//! `&mut CallbackInfoReturnable<T>`; all other parameters are *values*, in
//! order. A handler may return `T` or `Result<T, E>` with
//! `E: Into<patchit::Error>`.
//!
//! | Attribute | Values | Returns | `method` inferred as |
//! |-----------|--------|---------|----------------------|
//! | `#[inject(method, at = head, cancellable)]` | the target's args (all or none) | `()`, `bool` if cancellable without `CallbackInfo` | `name(args)` / `name(args)ret` with a `CallbackInfo*` |
//! | `#[modify_return_value(method, at = return)]` | original value, then the target's args | the new value | `name(args)ret` when args are taken |
//! | `#[redirect(method, at)]` | the call's receiver (instance calls) and args, the operands of a field or array access, or the constructor's args (`at = new(..)`) | what the operation returns | — |
//! | `#[modify_arg(method, at, index)]` | the argument, or all args of the call | the new argument | — |
//! | `#[modify_args(method, at)]` | all args of the call, then optionally the target's args | a tuple with the call's new args: `(i32, JString)`, `(i32,)` for one | — |
//! | `#[modify_variable(method, at, ordinal = 1)]` | the variable, then the target's args | its new value | `name(args)` when args are taken |
//! | `#[modify_constant(method, constant = int(20))]` | the constant, then the target's args | the new constant | `name(args)` when args are taken |
//! | `#[overwrite]` / `#[overwrite(method)]` | the target's args (`this` required for instance methods) | the method's value | `name(args)ret`; name defaults to the handler's in lowerCamelCase |
//! | `#[wrap_operation(method, at)]` | the operation's receiver and args (as for `#[redirect]`), then `Operation<R>` (or `&Operation<R>`) | `R`, what the operation returns | — |
//! | `#[modify_expression_value(method, at)]` | the value (of a call, field read, constant, `new`, `instanceof`, ...), then the target's args | the new value | `name(args)` when args are taken |
//! | `#[wrap_with_condition(method, at)]` | the operands of a `void` call or a field write (as for `#[redirect]`), then optionally the target's args | `bool`: run the operation? | — |
//! | `#[modify_receiver(method, at)]` | the receiver and the other operands of an instance call or field access, then optionally the target's args | the receiver to use | — |
//!
//! **Local variables.** A handler of any injector can take locals of the
//! target method: `#[local] x: i32` (the only `int` there), `#[local(ordinal
//! = 1)]` (the second one), `#[local(index = 4)]` (a slot) or `#[local(name =
//! "hp")]` (if the class was compiled with `-g`); `args_only` looks at the
//! parameters only. `#[modify_variable]` picks its variable with the same
//! keys, and with `at = load` / `at = store` acts on the loads or stores of
//! that variable; at other points it changes the variable itself. A handler
//! of any injector can change a local it takes by `&mut`: `#[local] hp: &mut
//! i32`. The new value is stored when the handler returns (a wrap it calls
//! until then still sees the old one), and not if it throws.
//!
//! The MixinExtras injectors (`wrap_operation`, `modify_expression_value`,
//! `wrap_with_condition`, `modify_receiver`) chain: several handlers on the
//! same instruction all apply, also those of different mixins. Wraps nest:
//! the `Operation` of one calls the wrap applied before it, so the mixin
//! with the highest `priority` is the outermost, and the first one calls
//! the original or the `redirect` (at most one). The other injectors work
//! around the wraps, wherever they are declared: `modify_arg` changes what
//! the outermost gets, and `modify_expression_value` what it returned.
//!
//! **Lambdas and string concatenation** (`lambda`, `concat`) are operations
//! without a receiver, for the injectors that take calls. The operands of
//! `concat` are the parts that are not constants. In classes compiled for
//! Java 8 or older, where it is a chain of `StringBuilder.append`, objects
//! other than strings are `JObject`, and `byte` and `short` are `i32`; in
//! newer ones they have their own types. The operands of `lambda` are the
//! captured values (`this` first, if the lambda uses it). They are ordinary
//! values of a handler: name that one e.g. `owner: Game`, since `this` and
//! `&self` are the instance the target method runs on. The body of a lambda is a
//! method such as `lambda$tick$0`.
//!
//! Common keys: `require`, `expect`, `allow`, `order`, `slice(from = .., to =
//! ..)`, several `method = [..]`/`at = ..`. `at` values: `head`, `ctor_head`,
//! `tail`, `return`, `invoke("Lowner;name(desc)")`,
//! `invoke_assign("Lowner;name(desc)")` (after the call and the store of
//! its result), `field("Lowner;name:T", get)`, `new("owner")` or
//! `new("Lowner;<init>(desc)")`, `array_get("Lowner;field")`, `array_set(..)`
//! and `array_length(..)` (accesses of the arrays in that field, or of all
//! arrays; `type = "[I"` for those of a type), `concat` (`"a" + b`),
//! `lambda("java/lang/Runnable", method = "Lowner;name")`,
//! `invokedynamic("name(desc)")`, `constant(int = 1)`, `load(index = 3)`,
//! `store(..)`, `jump(opcode = ifeq)`, `opcode(opcode = athrow)`,
//! `point("mymod:X", ..)`; each takes `ordinal = N`, `shift = before |
//! after | by(N)`.
//!
//! **Lifetimes.** Handlers share `'local` (the frame of the native call)
//! with the mixin type: `&mut Env`, `CallbackInfo`, `Operation`, the `jni`
//! reference types and every `'_` use it. So `fn f(&self, env: &mut Env) ->
//! Result<JString>` works as written, and so do bindings: `fn f(&self, env:
//! &mut Env, old: Game) -> Result<Game>`. The macro takes any type written as
//! a bare CamelCase name for a binding; a handler that declares lifetimes of
//! its own is left as it is.
//!
//! **Class loaders.** Several classes of the same name, each from its own
//! class loader, can be patched and used at once: `self.hp(env)` uses the
//! class of the instance, `Game::new(env, ..)` and static members use the
//! class that the patched class sees, i.e. the one its loader finds. In code
//! that no handler runs (a thread of its own), it is the class used first.
//! Bindings hold the classes they have used, so their loaders are never
//! collected.

pub mod agent;
mod binding;
mod callback;
mod cell;
mod error;
mod mapped;
mod mixin;
mod operation;
mod types;
pub mod unique;

#[doc(hidden)]
pub mod __private;

pub use callback::{Boxable, CallbackInfo, CallbackInfoReturnable};
pub use error::{Error, Result};
pub use mapped::{MemberName, Resolve, TargetNames};
pub use mixin::{Mixin, MixinBuilder, MixinEntry, MixinHeader, Mixins, NativeFn};
pub use operation::{IntoObject, Operands, Operation};
pub use types::{FromJni, IntoJni, JavaClass, JavaType, RawRef};

pub use patchit_macros::{mixin, mixin_impl};

pub use jni;
pub use jni::Env;
pub use jni::objects::Global;
pub use patchit_classfile as classfile;
pub use patchit_inject as inject;

/// Everything a mixin usually needs.
pub mod prelude {
    pub use crate::{
        CallbackInfo, CallbackInfoReturnable, Global, Operation, java_class, mixin, mixin_impl,
    };
    pub use jni::Env;
    pub use jni::objects::{
        JBooleanArray, JByteArray, JCharArray, JDoubleArray, JFloatArray, JIntArray, JLongArray,
        JShortArray,
    };
    pub use jni::objects::{JClass, JObject, JObjectArray, JString, JThrowable};
    pub use jni::sys::{jboolean, jbyte, jchar, jdouble, jfloat, jint, jlong, jshort};
}

/// Declares a binding to a Java class, like [`jni::bind_java_type!`], with
/// the traits handlers need ([`JavaType`], [`JavaClass`], [`FromJni`],
/// [`IntoJni`]).
///
/// The syntax after the class name is that of `bind_java_type!`:
///
/// ```ignore
/// patchit::java_class! {
///     pub Player => com.example.Player,
///     methods { fn heal(amount: jfloat) },
///     fields { health: jfloat },
/// }
/// ```
///
/// `extends = { Entity }` names the binding of the super class (or of one
/// further up). The binding then derefs to it instead of to `JObject`, so
/// its methods and fields can be used directly: `player.get_id(env)` for
/// `Entity.getId()`. `patchit-bindgen` writes it for the nearest super class
/// it generates. Interfaces and other super types go to `is_instance_of`,
/// and are reached with `as_ref()`:
///
/// ```ignore
/// patchit::java_class! {
///     pub Player => com.example.Player,
///     type_map = { Entity => com.example.Entity },
///     extends = { Entity },
/// }
/// ```
///
/// The Java class can also be a string (`"com.example.Outer$Inner"`,
/// `".a"` for the default package).
///
/// Unlike with `bind_java_type!`, there is no `PlayerAPI` type, member ids
/// are looked up when first used, and classes of the same name from
/// different class loaders work side by side. A binding with
/// `native_methods`, `hooks` or `unsafe` entries in its `type_map` is left to
/// `bind_java_type!` and knows one class per process.
///
/// Bindings generated from a jar by `patchit-bindgen` expand to the same
/// thing, with a leading `@mapped(runtime, named, [(named, desc,
/// runtime), ..])` that records the names the mappings gave the class and
/// its members ([`JavaClass::NAMED_NAME`], [`JavaClass::MEMBERS`]).
#[macro_export]
macro_rules! java_class {
    (
        @mapped($internal:literal, $named:literal, [$(($n:literal, $d:literal, $r:literal)),* $(,)?])
        $vis:vis $name:ident => $java:literal $(, $($body:tt)*)?
    ) => {
        $crate::__private::__bind_class! {
            $vis $name => $java
            $(, $($body)*)?
        }
        $crate::__java_ref_impls!(
            $name,
            $internal,
            const NAMED_NAME: &'static str = $named;
            const MEMBERS: &'static [$crate::MemberName] = &[
                $($crate::MemberName { named: $n, desc: $d, runtime: $r }),*
            ];
        );
    };
    ($vis:vis $name:ident => $java:literal $(, $($body:tt)*)?) => {
        $crate::__private::__bind_class! {
            $vis $name => $java
            $(, $($body)*)?
        }
        $crate::__java_ref_impls!($name, $crate::__internal_name!($java));
    };
    ($vis:vis $name:ident => $first:ident $(. $rest:ident)* $(, $($body:tt)*)?) => {
        $crate::__private::__bind_class! {
            $vis $name => $first $(. $rest)*
            $(, $($body)*)?
        }
        $crate::__java_ref_impls!(
            $name,
            concat!(stringify!($first) $(, "/", stringify!($rest))*)
        );
    };
}

/// `"com.x.Outer$Inner"` -> `"com/x/Outer$Inner"`, `".a"` -> `"a"`, as a
/// constant.
#[doc(hidden)]
#[macro_export]
macro_rules! __internal_name {
    ($java:expr) => {{
        const J: &str = $java;
        const N: usize = $crate::__private::internal_name_len(J);
        const B: [u8; N] = $crate::__private::internal_name_bytes::<N>(J);
        match ::core::str::from_utf8(&B) {
            ::core::result::Result::Ok(s) => s,
            ::core::result::Result::Err(_) => panic!("bad class name"),
        }
    }};
}

/// `"com/x/Foo"` -> `"Lcom/x/Foo;"`, as a constant.
#[doc(hidden)]
#[macro_export]
macro_rules! __class_desc {
    ($internal:expr) => {{
        const I: &str = $internal;
        const N: usize = I.len() + 2;
        const B: [u8; N] = $crate::__private::class_desc_bytes::<N>(I);
        match ::core::str::from_utf8(&B) {
            ::core::result::Result::Ok(s) => s,
            ::core::result::Result::Err(_) => panic!("bad class name"),
        }
    }};
}

/// Implements the handler traits for a `#[repr(transparent)]` wrapper of
/// `JObject` with a `from_raw(env, jobject)` constructor.
#[doc(hidden)]
#[macro_export]
macro_rules! __java_ref_impls {
    ($name:ident, $internal:expr $(, $($extra:tt)*)?) => {
        unsafe impl $crate::JavaType for $name<'_> {
            const DESC: &'static str = $crate::__class_desc!($internal);
            type Abi = $crate::RawRef;
        }
        unsafe impl $crate::JavaClass for $name<'_> {
            const INTERNAL_NAME: &'static str = $internal;
            $($($extra)*)?
        }
        unsafe impl<'local> $crate::FromJni<'local> for $name<'local> {
            #[inline]
            unsafe fn from_abi(env: &$crate::Env<'local>, raw: $crate::RawRef) -> Self {
                unsafe { $name::from_raw(env, raw.as_raw() as _) }
            }
        }
        impl $crate::IntoJni for $name<'_> {
            #[inline]
            fn into_abi(self) -> Self::Abi {
                $crate::RawRef::new($crate::jni::refs::Reference::as_raw(&self))
            }
        }
        $crate::__boxable_ref!($name);
        $crate::__into_object_ref!($name);
    };
}
