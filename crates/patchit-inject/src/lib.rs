//! The core of patchit's Mixin-style injector.
//!
//! Input: the bytes of one class. Output: the bytes of the patched class,
//! plus classes that must be defined with it and native methods to bind.
//! Nothing here knows whether the class comes from a JVMTI
//! `ClassFileLoadHook`, a `RetransformClasses` call or a jar on disk; that
//! difference is captured by a small [`TransformEnv`].
//!
//! # Model
//!
//! The pieces mirror SpongePowered Mixin:
//!
//! | patchit | Mixin | Role |
//! |---------|-------|------|
//! | [`Patch`] | a mixin class | target classes, priority, a list of injections |
//! | [`Injection`] | an annotated handler (`@Inject(...)`) | target methods, points, injector, `require`/`expect`/`allow` |
//! | [`At`] + [`InjectionPoint`] | `@At` + `InjectionPoint` | *where*: finds instructions; `At` adds slice, ordinal and shift |
//! | [`Injector`] | `Injector` (`CallbackInjector`, `RedirectInjector`, ...) | *what*: rewrites code at the found points |
//! | [`Handler`] | the handler method | the code the injected bytecode calls |
//! | [`Transformer`] | the mixin transformer | applies all patches to a class |
//!
//! Both points and injectors are open traits: new kinds are added by
//! implementing them, without touching this crate. Points can also be
//! registered by name in a [`PointRegistry`] so that specs written as data
//! ([`AtSpec`], e.g. produced by attribute macros) can refer to them.
//!
//! # Applying a class
//!
//! [`Transformer::transform`]:
//!
//! 1. reads the class name from the zero-copy view and returns `None` right
//!    away if no patch targets it;
//! 2. parses the class into a [`ClassNode`](patchit_classfile::ClassNode);
//! 3. for each patch, in priority order: finds the points of all its
//!    injections first, marking each found instruction with an *anchor*
//!    label ([`InsnHandle`]), checks `require`/`allow`/`expect`, then runs
//!    the injectors. Anchors keep points stable while other injections
//!    insert code;
//! 4. checks that no member was added when the class is retransformed;
//! 5. recomputes frames and maxs of the changed methods only;
//! 6. writes the class and collects native methods and the bridge class.
//!
//! # Patching by hand
//!
//! For changes written directly in Rust rather than as patches,
//! [`ClassEditor`] combines the same [`At`] points with
//! [`CodeBuilder`](patchit_classfile::CodeBuilder): `before`, `after`,
//! `replace`, `remove` and `overwrite`, then frames are recomputed for the
//! edited methods only. See [`edit`].
//!
//! # Handlers and natives
//!
//! Handlers written in Rust are called through JNI `native` methods that
//! the transformer declares — in the target class when it may still get
//! new members, otherwise in a generated bridge class. See [`handler`].
//!
//! # Unique fields
//!
//! A patch can add fields to its targets ([`Patch::unique`]), each with a
//! mandatory initial value set in the constructors. A class that is
//! already loaded cannot get fields; see [`unique`].
//!
//! # Runtime classes
//!
//! Some injectors need Java classes at run time, e.g. Mixin-style
//! `CallbackInfo`. [`runtime`] generates them; a transformation lists the
//! ones it needs in [`TransformOutput::runtime_classes`].
//!
//! # Example
//!
//! ```
//! use patchit_classfile::{AccessFlags as A, ClassBuilder, Hierarchy};
//! use patchit_inject::{At, Handler, Injection, MemberRef, Patch, TransformEnv, Transformer};
//! use patchit_inject::injectors::Inject;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let original = ClassBuilder::new("demo/Game")
//!     .default_constructor()
//!     .method(A::PUBLIC, "tick", "(I)V", |c| { c.return_(); })
//!     .to_bytes(&Hierarchy::new())?;
//!
//! let mut transformer = Transformer::new();
//! transformer.add(
//!     Patch::new("mymod::GameMixin").target("demo/Game").inject(
//!         Injection::new("on_tick", Inject::new(Handler::native("mymod::on_tick")).cancellable())
//!             .method(MemberRef::parse("tick(I)V")?)
//!             .at(At::head()),
//!     ),
//! );
//!
//! let out = transformer.transform(&original, &TransformEnv::define(&Hierarchy::new()))?.unwrap();
//! // `tick` now starts with `if (patchit$mymod__on_tick(this, arg)) return;`
//! assert_eq!(out.natives.len(), 1);
//! assert_eq!(out.natives[0].class, "demo/Game");
//! assert_eq!(out.natives[0].desc, "(Ldemo/Game;I)Z");
//! assert!(out.extra_classes.is_empty());
//!
//! // The same class, already loaded: the native goes to a bridge class.
//! let out = transformer.transform(&original, &TransformEnv::retransform(&Hierarchy::new()))?.unwrap();
//! assert_eq!(out.natives[0].class, "demo/Game$patchit$Bridge");
//! assert_eq!(out.extra_classes[0].name, "demo/Game$patchit$Bridge");
//! # Ok(()) }
//! ```

mod concat;
pub mod edit;
mod error;
mod foreign;
pub mod handler;
pub mod injector;
pub mod injectors;
mod local;
mod member;
mod patch;
pub mod point;
mod registry;
pub mod runtime;
mod transformer;
pub mod unique;

pub use edit::{ClassEditor, MethodEditor};
pub use error::{Error, ErrorKind, Location, Result};
pub use handler::{Callee, Handler, HandlerId, NativeMethod, NativePlacement};
pub use injector::{InjectContext, Injector, InsnHandle, Loads};
pub use member::MemberRef;
pub use patch::{DEFAULT_PRIORITY, Injection, Patch};
pub use point::{At, InjectionPoint, PointContext, Shift, Slice};
pub use registry::{AtSpec, PointFactory, PointRegistry};
pub use transformer::{
    Applied, DEFAULT_BRIDGE_SUFFIX, FailedPatch, GeneratedClass, IsolatedOutput, TransformEnv,
    TransformOutput, Transformer, apply,
};
pub use unique::{FieldInit, UniqueField};
