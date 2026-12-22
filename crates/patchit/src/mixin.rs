//! Collecting mixins into a transformer and binding their natives.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt;

use jni::Env;
use jni::objects::{JClass, JClassLoader};
use jni::strings::JNIString;
use patchit_inject::injectors::{LocalAccess, LocalSelector};
use patchit_inject::point::VarOp;
use patchit_inject::{
    At, AtSpec, Handler, HandlerId, Injection, NativeMethod, Patch, PointRegistry, Transformer,
    UniqueField,
};

use crate::error::{Error, Result};
use crate::types::JavaType;

/// What [`#[mixin]`](crate::mixin) generates: the mixin's name, targets and
/// priority.
pub trait MixinHeader {
    /// For diagnostics, e.g. `mymod::GameMixin`.
    const NAME: &'static str;
    const PRIORITY: i32;
    /// The binding the mixin wraps: the target class (or `view = ..`,
    /// or `JObject`). A handler's `this` must have this type.
    type View<'local>: JavaType;
    /// Internal names of the target classes.
    fn targets() -> Vec<&'static str>;
    /// Adds the mixin's `#[unique]` fields (and the natives of their
    /// default values) to the patch.
    fn unique_fields(b: &mut MixinBuilder<'_>) -> Result<()> {
        let _ = b;
        Ok(())
    }
}

/// What [`#[mixin_impl]`](crate::mixin_impl) generates: the injections and
/// the trampolines of the handlers.
pub trait Mixin: MixinHeader {
    fn build(b: &mut MixinBuilder<'_>) -> Result<()>;
}

/// A mixin registered for [`Mixins::add_all`]; `#[mixin_impl]` submits
/// one per mixin.
#[doc(hidden)]
#[derive(Debug)]
pub struct MixinEntry {
    pub name: fn() -> &'static str,
    pub priority: fn() -> i32,
    pub add: fn(&mut Mixins) -> Result<()>,
}

inventory::collect!(MixinEntry);

/// A trampoline: the JNI function behind a handler, with the descriptor
/// of the native method it implements.
#[derive(Clone)]
pub struct NativeFn {
    pub id: HandlerId,
    pub desc: String,
    ptr: *mut c_void,
}

// The pointer is a plain function pointer.
unsafe impl Send for NativeFn {}
unsafe impl Sync for NativeFn {}

impl NativeFn {
    /// # Safety
    ///
    /// `ptr` must be an `extern "system"` function implementing a **static**
    /// native method with descriptor `desc`.
    pub unsafe fn new(id: HandlerId, desc: String, ptr: *mut c_void) -> Self {
        NativeFn { id, desc, ptr }
    }

    pub fn ptr(&self) -> *mut c_void {
        self.ptr
    }
}

impl fmt::Debug for NativeFn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeFn")
            .field("id", &self.id)
            .field("desc", &self.desc)
            .finish_non_exhaustive()
    }
}

/// Passed to [`Mixin::build`]: collects one mixin's injections and
/// trampolines.
#[derive(Debug)]
pub struct MixinBuilder<'a> {
    patch: Patch,
    natives: Vec<NativeFn>,
    points: &'a PointRegistry,
}

impl MixinBuilder<'_> {
    /// Registers a trampoline and returns the handler to give its injector.
    ///
    /// # Safety
    ///
    /// As [`NativeFn::new`].
    pub unsafe fn native(&mut self, id: &str, desc: String, ptr: *mut c_void) -> Handler {
        let id = HandlerId::new(id);
        self.natives
            .push(unsafe { NativeFn::new(id.clone(), desc, ptr) });
        Handler::Native(id)
    }

    /// Resolves an injection point through the [`PointRegistry`] of the
    /// [`Mixins`].
    pub fn at(&self, spec: &AtSpec) -> Result<At> {
        Ok(self.points.resolve(spec)?)
    }

    /// Like [`at`](Self::at), for `#[modify_variable]`: a plain `load` or
    /// `store` (without an `index` or `type` of its own) means the accesses
    /// of the selected variable.
    pub fn at_variable(&self, spec: &AtSpec, local: &LocalSelector) -> Result<At> {
        let mut at = self.at(spec)?;
        let op = match spec.value.to_ascii_uppercase().as_str() {
            "LOAD" => VarOp::Load,
            "STORE" => VarOp::Store,
            _ => return Ok(at),
        };
        if spec.args.is_empty() {
            at.point = std::sync::Arc::new(LocalAccess {
                op,
                local: local.clone(),
            });
        }
        Ok(at)
    }

    pub fn inject(&mut self, injection: Injection) -> &mut Self {
        self.patch.injections.push(injection);
        self
    }

    /// Drops `final` from a field of the targets (runtime name), see
    /// [`Patch::mutable`].
    pub fn mutable(&mut self, field: &str) -> &mut Self {
        self.patch.mutable.push(field.to_owned());
        self
    }

    /// Adds a field to the targets (see [`patchit_inject::unique`]).
    pub fn unique(&mut self, field: UniqueField) -> &mut Self {
        self.patch.fields.push(field);
        self
    }

    /// The patch being built, e.g. to add injections by hand.
    pub fn patch_mut(&mut self) -> &mut Patch {
        &mut self.patch
    }
}

/// A set of mixins: a [`Transformer`] plus the trampolines of their
/// handlers.
///
/// ```ignore
/// let mut mixins = Mixins::new();
/// mixins.add::<GameMixin>()?.add::<HudMixin>()?;
/// // on class load:
/// if let Some(out) = mixins.transformer().transform(&bytes, &env)? { ... }
/// // after defining `out.class`:
/// mixins.register_natives(jni_env, &class, &out.natives)?;
/// ```
pub struct Mixins {
    transformer: Transformer,
    added: std::collections::HashSet<&'static str>,
    natives: HashMap<HandlerId, NativeFn>,
    points: PointRegistry,
}

impl fmt::Debug for Mixins {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mixins")
            .field("transformer", &self.transformer)
            .field("natives", &self.natives.len())
            .finish_non_exhaustive()
    }
}

impl Default for Mixins {
    fn default() -> Self {
        Self::new()
    }
}

impl Mixins {
    /// No mixins; the built-in injection points.
    pub fn new() -> Self {
        Self::with_points(PointRegistry::with_builtins())
    }

    /// No mixins; injection points (`at = ...`) are looked up in `points`.
    pub fn with_points(points: PointRegistry) -> Self {
        Mixins {
            transformer: Transformer::new(),
            added: Default::default(),
            natives: HashMap::new(),
            points,
        }
    }

    /// Adds a mixin. Adding the same mixin again does nothing.
    pub fn add<M: Mixin>(&mut self) -> Result<&mut Self> {
        if self.added.contains(M::NAME) {
            return Ok(self);
        }
        let mut patch = Patch::new(M::NAME).priority(M::PRIORITY);
        for t in M::targets() {
            patch = patch.target(t);
        }
        let mut b = MixinBuilder {
            patch,
            natives: Vec::new(),
            points: &self.points,
        };
        M::unique_fields(&mut b)?;
        M::build(&mut b)?;
        let MixinBuilder {
            mut patch, natives, ..
        } = b;
        // Handlers take the instance as the view: with several targets it
        // is a super type of them, not the target itself.
        patch.this_type = <M::View<'static> as JavaType>::DESC
            .strip_prefix('L')
            .and_then(|d| d.strip_suffix(';'))
            .map(str::to_owned);
        for n in &natives {
            patch.natives.insert(n.id.clone(), n.desc.clone());
        }
        for n in natives {
            if let Some(old) = self.natives.get(&n.id) {
                if old.desc != n.desc || old.ptr != n.ptr {
                    return Err(Error::msg(format!(
                        "two different handlers have the id {}",
                        n.id
                    )));
                }
            }
            self.natives.insert(n.id.clone(), n);
        }
        self.transformer.add(patch);
        self.added.insert(M::NAME);
        Ok(self)
    }

    /// Adds every mixin of the binary: each `#[mixin_impl]` registers its
    /// mixin when the program (or the agent library) is loaded. They are
    /// added by priority, then by name, so the order does not depend on
    /// the linker.
    ///
    /// Only mixins whose code is linked in are found: in a `cdylib` that is
    /// every mixin of the crate; mixins of a dependency are linked in only
    /// if the crate uses something from the module that declares them.
    pub fn add_all(&mut self) -> Result<&mut Self> {
        let mut all: Vec<&MixinEntry> = inventory::iter::<MixinEntry>().collect();
        all.sort_by_key(|e| ((e.priority)(), (e.name)()));
        for e in all {
            (e.add)(self)?;
        }
        Ok(self)
    }

    /// Names of the mixins [`add_all`](Self::add_all) would add.
    pub fn registered() -> Vec<&'static str> {
        let mut v: Vec<&'static str> = inventory::iter::<MixinEntry>()
            .map(|e| (e.name)())
            .collect();
        v.sort_unstable();
        v
    }

    pub fn transformer(&self) -> &Transformer {
        &self.transformer
    }

    pub fn handler(&self, id: &HandlerId) -> Option<&NativeFn> {
        self.natives.get(id)
    }

    /// Checks that each native has a handler with the same descriptor.
    pub fn check(&self, natives: &[NativeMethod]) -> Result<()> {
        for n in natives {
            self.lookup(n)?;
        }
        Ok(())
    }

    fn lookup(&self, n: &NativeMethod) -> Result<&NativeFn> {
        let f = self
            .natives
            .get(&n.handler)
            .ok_or_else(|| Error::UnknownHandler(n.handler.to_string()))?;
        if f.desc != n.desc {
            return Err(Error::DescriptorMismatch {
                handler: n.handler.to_string(),
                handler_desc: f.desc.clone(),
                class: n.class.clone(),
                method: n.name.clone(),
                method_desc: n.desc.clone(),
            });
        }
        Ok(f)
    }

    /// Binds the natives declared in class `class_name` (a transformed
    /// class or its bridge, already defined as `class`) to their
    /// trampolines. Natives of other classes are skipped. Nothing is bound
    /// if any descriptor does not match.
    pub fn register_natives(
        &self,
        env: &mut Env<'_>,
        class_name: &str,
        class: &JClass<'_>,
        natives: &[NativeMethod],
    ) -> Result<()> {
        let mine: Vec<_> = natives.iter().filter(|n| n.class == class_name).collect();
        let mut strings = Vec::with_capacity(mine.len());
        let mut ptrs = Vec::with_capacity(mine.len());
        for n in &mine {
            let f = self.lookup(n)?;
            strings.push((
                JNIString::from(n.name.as_str()),
                JNIString::from(n.desc.as_str()),
            ));
            ptrs.push(f.ptr);
        }
        if mine.is_empty() {
            return Ok(());
        }
        let methods: Vec<_> = strings
            .iter()
            .zip(&ptrs)
            // Safety: the descriptor was checked against the trampoline's.
            .map(|((name, sig), &ptr)| unsafe { jni::NativeMethod::from_raw_parts(name, sig, ptr) })
            .collect();
        // Safety: as above.
        unsafe { env.register_native_methods(class, &methods)? };
        Ok(())
    }

    /// Defines [runtime classes](patchit_inject::runtime) in the bootstrap
    /// class loader, skipping ones already defined.
    pub fn define_runtime_classes(env: &mut Env<'_>, names: &[String]) -> Result<()> {
        for name in names {
            if patchit_inject::runtime::class(name).is_none() {
                return Err(Error::msg(format!("{name} is not a runtime class")));
            }
        }
        // Super classes first.
        for class in patchit_inject::runtime::all() {
            if !names.contains(&class.name) {
                continue;
            }
            let jname = JNIString::from(class.name.as_str());
            // Already there (defined for an earlier class)?
            if env.find_class(&jname).is_ok() {
                continue;
            }
            env.exception_clear();
            env.define_class(Some(&jname), JClassLoader::null(), &class.bytes)?;
        }
        Ok(())
    }
}
