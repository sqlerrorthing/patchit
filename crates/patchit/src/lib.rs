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
//! # Java types
//!
//! Handler parameters and return values are Java types: primitives
//! (`i32` = `int`, `bool` = `boolean`, `u16` = `char`, ...), the reference
//! types of the [`jni`] crate (`JObject`, `JString`, ...) and bindings
//! declared with [`java_class!`] (a thin layer over
//! [`jni::bind_java_type!`]). A type can be used in a handler if it
//! implements [`JavaType`], [`FromJni`] (parameters) or [`IntoJni`] (return
//! values).
//!
//! Descriptors are computed from these types, so `method = "tick"` needs no
//! descriptor: the macros build `tick(I)V`-style selectors from the
//! handler's signature.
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
//! | `#[redirect(method, at)]` | the call's receiver (instance calls) and args, or the field access's operands | what the operation returns | — |
//! | `#[modify_arg(method, at, index)]` | the argument, or all args of the call | the new argument | — |
//! | `#[modify_constant(method, constant = int(20))]` | the constant, then the target's args | the new constant | `name(args)` when args are taken |
//! | `#[overwrite]` / `#[overwrite(method)]` | the target's args (`this` required for instance methods) | the method's value | `name(args)ret`; name defaults to the handler's in lowerCamelCase |
//! | `#[wrap_operation(method, at)]` | the operation's receiver and args (as for `#[redirect]`), then `Operation<R>` (or `&Operation<R>`) | `R`, what the operation returns | — |
//!
//! Common keys: `require`, `expect`, `allow`, `order`, `slice(from = .., to =
//! ..)`, several `method = [..]`/`at = ..`. `at` values: `head`, `ctor_head`,
//! `tail`, `return`, `invoke("Lowner;name(desc)")`, `field("Lowner;name:T",
//! get)`, `new("owner")`, `constant(int = 1)`, `load(index = 3)`, `store(..)`,
//! `jump(opcode = ifeq)`, `opcode(opcode = athrow)`, `point("mymod:X", ..)`;
//! each takes `ordinal = N`, `shift = before | after | by(N)`.
//!
//! **Lifetimes.** Handlers share `'local` (the frame of the native call)
//! with the mixin type: `&mut Env`, `CallbackInfo`, `Operation`, the `jni`
//! reference types and every `'_` use it. So `fn f(&self, env: &mut Env) ->
//! Result<JString>` works as written; another binding that must share the
//! frame lifetime is written `Game<'_>`.
//!
//! **Limitation.** Bindings cache their class and member ids once per
//! process (as `jni::bind_java_type!` does), so a target class loaded by two
//! class loaders is not supported yet.

mod callback;
mod error;
mod mixin;
mod operation;
mod types;

#[doc(hidden)]
pub mod __private;

pub use callback::{Boxable, CallbackInfo, CallbackInfoReturnable};
pub use error::{Error, Result};
pub use mixin::{Mixin, MixinBuilder, MixinHeader, Mixins, NativeFn};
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
    pub use jni::objects::{JClass, JObject, JString, JThrowable};
    pub use jni::sys::{jboolean, jbyte, jchar, jdouble, jfloat, jint, jlong, jshort};
}

/// Declares a binding to a Java class: [`jni::bind_java_type!`] plus the
/// traits handlers need ([`JavaType`], [`JavaClass`], [`FromJni`],
/// [`IntoJni`]).
///
/// Everything after the class name is passed to `bind_java_type!`:
///
/// ```ignore
/// patchit::java_class! {
///     pub Player => com.example.Player,
///     methods { fn heal(amount: jfloat) },
///     fields { health: jfloat },
/// }
/// ```
///
/// Bindings generated from a jar by `build.rs` expand to the same thing.
#[macro_export]
macro_rules! java_class {
    ($vis:vis $name:ident => $first:ident $(. $rest:ident)* $(, $($body:tt)*)?) => {
        $crate::jni::bind_java_type! {
            jni = ::patchit::jni,
            $vis $name => $first $(. $rest)*
            $(, $($body)*)?
        }
        $crate::__java_ref_impls!(
            $name,
            concat!(stringify!($first) $(, "/", stringify!($rest))*)
        );
    };
}

/// Implements the handler traits for a `#[repr(transparent)]` wrapper of
/// `JObject` with a `from_raw(env, jobject)` constructor.
#[doc(hidden)]
#[macro_export]
macro_rules! __java_ref_impls {
    ($name:ident, $internal:expr) => {
        unsafe impl $crate::JavaType for $name<'_> {
            const DESC: &'static str = concat!("L", $internal, ";");
            type Abi = $crate::RawRef;
        }
        unsafe impl $crate::JavaClass for $name<'_> {
            const INTERNAL_NAME: &'static str = $internal;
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
