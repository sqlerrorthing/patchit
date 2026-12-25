//! Patching a running JVM: the library as a JVMTI agent.
//!
//! Build your mixins into a `cdylib` and declare the agent once:
//!
//! ```ignore
//! // Cargo.toml: [lib] crate-type = ["cdylib"]
//! use patchit::prelude::*;
//!
//! #[mixin(target = Game)]
//! struct GameMixin;
//! #[mixin_impl]
//! impl GameMixin { /* handlers */ }
//!
//! // Every #[mixin] of the library:
//! patchit::agent!();
//! ```
//!
//! Then load it at startup, or into a JVM that is already running:
//!
//! ```text
//! java -agentpath:/path/to/libmymod.so=verbose -jar game.jar
//! jcmd <pid> JVMTI.agent_load /path/to/libmymod.so verbose
//! ```
//!
//! (`jcmd` cuts an option at `=` unless it is in double quotes of its own.)
//!
//! Other forms of the macro list the mixins (`patchit::agent!(GameMixin,
//! HudMixin);`) or name a setup function that gets an [`AgentBuilder`]
//! (`patchit::agent!(setup = my_setup);`) to choose mixins from the agent's
//! options, add hand-written [`ClassEditor`](patchit_inject::edit::ClassEditor)
//! transforms, and so on.
//!
//! # Library mode
//!
//! A mod can fill an [`AgentBuilder::new`] from its own module
//! initialization, before any JVM is known, and hand the JVM over later
//! with [`AgentBuilder::install`] (or `install_raw(JavaVM*)`,
//! `install_env(&mut Env)`).
//!
//! For ready-made exports instead: host code can load the library
//! (`dlopen`/`LoadLibrary`, `System.load`, an injector) and start it
//! with a JVM it already has: [`library!`](macro@crate::library) exports
//! `patchit_init(JavaVM*, options, context)` and
//! `patchit_init_env(JNIEnv*, options, context)`, where `context` is any
//! instance of the host's, read in the setup with
//! [`AgentBuilder::context`]. A hand-written export (e.g. a Java `native`
//! method that passes objects) calls [`init`] with a closure instead. The
//! agent then works as if attached.
//!
//! # Taking it out again
//!
//! [`unhook`] gives every class its own code back, waits until no thread
//! needs the library, and lets go of the JVM. Then the library can be
//! unloaded, and a new build of it loaded into the same JVM.
//!
//! # What the agent does
//!
//! * **Classes loaded after the agent** are patched in `ClassFileLoadHook`
//!   as they are defined. Handlers become `static native` methods of the
//!   class itself; they are bound with `RegisterNatives` when the class is
//!   prepared (JVMTI `ClassPrepare`), before any of its code runs.
//! * **Classes already loaded** (attach; or loaded before `VMInit` with
//!   `-agentpath`) are retransformed (`RetransformClasses`). A loaded class
//!   cannot get new members, so handlers go to a bridge class
//!   `<Class>$patchit$Bridge` defined in the class's loader, and natives
//!   are bound right after it is defined.
//! * `#[unique]` fields become real fields of classes patched as they
//!   load. A class that is already loaded cannot get fields: their values
//!   are kept in a side table instead (see [`crate::unique`]); the
//!   accessors work the same either way.
//! * [Runtime classes](patchit_inject::runtime) (`CallbackInfo`, ...) are
//!   defined once, in the bootstrap class loader.
//! * Stack map frames are computed with super classes read from the
//!   defining loader's resources (`getResourceAsStream`), so patching never
//!   loads classes.
//! * A mixin that fails to apply to a class is left out as a whole, and the
//!   other mixins of the class still apply; the error is logged.
//!
//! # Logging
//!
//! The agent writes to [`tracing`] and never to stderr itself: failures are
//! `ERROR`, suspicious things `WARN`, a summary at startup `INFO`, every
//! patched class `DEBUG`, every injection `TRACE`. The targets start with
//! `patchit::agent`. Without a subscriber **nothing is shown**, errors
//! included, and a `cdylib` has its own copy of `tracing`: a subscriber of
//! the process that loads it does not count. Install one first thing in the
//! setup function:
//!
//! ```ignore
//! fn setup(agent: &mut AgentBuilder) -> patchit::Result<()> {
//!     let _ = tracing_subscriber::fmt()
//!         .with_writer(std::io::stderr)
//!         .with_max_level(tracing::Level::DEBUG)
//!         .try_init();
//!     agent.add_all()?;
//!     Ok(())
//! }
//! patchit::agent!(setup = setup);
//! ```
//!
//! Events are emitted while classes load, so a subscriber must not call
//! into Java.
//!
//! # Dumping classes
//!
//! For every target class the agent can hand out a [`ClassDump`]: the class
//! file it got from the JVM, the one in the jar, the patched one, the
//! classes generated for it, and what was injected or failed.
//!
//! * [`AgentBuilder::on_class_dump`] passes each to a callback;
//! * [`AgentBuilder::keep_class_dumps`] keeps them, and [`class_dumps`]
//!   returns them whenever the caller asks.
//!
//! Where they go (files, an archive, the network) is up to the caller.
//!
//! # What was not applied
//!
//! [`failures`] lists the patches that could not be applied, with the
//! reasons, and [`unloaded_targets`] the target classes the JVM has not
//! loaded so far. When the JVM exits, the agent warns about targets that
//! were never loaded and that no class loader it knows can find: usually a
//! misspelled name or missing mappings.
//!
//! When a class patched at definition is retransformed again (by another
//! agent, or by attaching twice), it is transformed the same way as at
//! definition, so the methods added then stay and keep their bindings.
//!
//! # Options
//!
//! The text after `=` in `-agentpath:lib=...` (or after the path in
//! `JVMTI.agent_load`) is a comma separated list, see
//! [`AgentBuilder::option`]. They are for the setup function: the agent
//! itself reads none.

mod dump;
mod hierarchy;
mod leftover;
mod library;
pub(crate) mod sys;
mod unhook;

pub use dump::{ClassDump, DumpKind};
pub use library::{Init, init};
#[cfg(windows)]
pub use unhook::unload;
pub use unhook::{UNHOOK_TIMEOUT, Unhooked, unhook, unhook_timeout};

#[doc(hidden)]
pub mod __library {
    pub use super::library::{init_env, init_vm};
    pub use super::unhook::unhook_c;
}

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_uchar, c_void};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use jni::objects::{Global, JClass, JClassLoader, JObject, JString, JThrowable, JValue, Weak};
use jni::refs::Reference;
use jni::strings::JNIString;
use jni::sys::{jclass, jint, jobject};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use patchit_classfile::ClassFile;
use patchit_inject::{DEFAULT_BRIDGE_SUFFIX, NativeMethod, TransformEnv};

use crate::error::{Error, Result};
use crate::mixin::{Mixin, Mixins};
use dump::Dumps;
use hierarchy::JvmHierarchy;
use sys::{Capabilities, EventCallbacks, Jvmti, jvmtiEnv};

/// A hand-written transform: the class bytes (already patched by the
/// mixins, if any target the class) in, new bytes out.
type RawTransform = Box<dyn Fn(&[u8], &TransformEnv<'_>) -> Result<Vec<u8>> + Send + Sync>;

/// How the agent was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadMode {
    /// `-agentpath` at JVM startup (`Agent_OnLoad`).
    Startup,
    /// Attached to a running JVM by `jcmd`/the Attach API (`Agent_OnAttach`).
    Attach,
    /// Loaded as a plain library by host code that passed the JVM in:
    /// [`init`], or `patchit_init`/`patchit_init_env` of
    /// [`library!`](macro@crate::library).
    Library,
}

/// Configures the agent: which mixins and transforms it applies. Passed to
/// the setup function of [`agent!`](macro@crate::agent).
pub struct AgentBuilder {
    mixins: Mixins,
    transforms: HashMap<String, Vec<RawTransform>>,
    options: String,
    dumps: Dumps,
    mode: LoadMode,
    context: *mut c_void,
}

impl fmt::Debug for AgentBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentBuilder")
            .field("mixins", &self.mixins)
            .field("transforms", &self.transforms.keys().collect::<Vec<_>>())
            .field("options", &self.options)
            .field("dumps", &self.dumps)
            .field("mode", &self.mode)
            .field("context", &self.context)
            .finish()
    }
}

impl Default for AgentBuilder {
    fn default() -> Self {
        AgentBuilder::new()
    }
}

impl AgentBuilder {
    /// An empty builder for the library mode, to fill from the mod's own
    /// code (each module adding its mixins) before the JVM is known, then
    /// [`install`](Self::install) once the JVM is handed over:
    ///
    /// ```ignore
    /// // When the mod loads: its modules register their mixins.
    /// let mut patches = AgentBuilder::new();
    /// combat::register(&mut patches)?;   // patches.add::<DamageMixin>()?; ...
    /// hud::register(&mut patches)?;
    ///
    /// // Later, when the mod gets the JVM:
    /// patches.install(&jvm)?;
    /// ```
    ///
    /// Needs no JVM: nothing touches the JVM before `install`. No options
    /// (see [`set_options`](Self::set_options)).
    pub fn new() -> Self {
        AgentBuilder::with(String::new(), LoadMode::Library, std::ptr::null_mut())
    }

    fn with(options: String, mode: LoadMode, context: *mut c_void) -> Self {
        AgentBuilder {
            mixins: Mixins::new(),
            transforms: HashMap::new(),
            options,
            dumps: Dumps::default(),
            mode,
            context,
        }
    }

    /// Sets the option string (as an agent's `key=value,flag` options).
    pub fn set_options(&mut self, options: &str) -> &mut Self {
        self.options = options.to_owned();
        self
    }

    /// The agent's option string, as given on the command line.
    pub fn options(&self) -> &str {
        &self.options
    }

    /// The value of `key` in options written as `key=value,flag,...`:
    /// `Some("value")`, `Some("")` for a bare flag, `None` if absent.
    pub fn option(&self, key: &str) -> Option<&str> {
        self.options
            .split(',')
            .map(str::trim)
            .find_map(|kv| match kv.split_once('=') {
                Some((k, v)) if k.trim() == key => Some(v.trim()),
                None if kv == key => Some(""),
                _ => None,
            })
    }

    /// Whether `key` is among the options (with or without a value).
    pub fn flag(&self, key: &str) -> bool {
        self.option(key).is_some()
    }

    /// Whether the agent starts in a JVM that is already running
    /// (attached, or initialized by host code as a library) rather than
    /// loaded at startup.
    pub fn is_attach(&self) -> bool {
        self.mode != LoadMode::Startup
    }

    /// How the agent was started.
    pub fn load_mode(&self) -> LoadMode {
        self.mode
    }

    /// The `context` pointer the host passed to `patchit_init` /
    /// `patchit_init_env` (see [`library!`](macro@crate::library)); null in
    /// the other modes. What it points to is up to the host and the library
    /// to agree on, e.g. a struct with the host's settings:
    ///
    /// ```ignore
    /// #[repr(C)]
    /// struct HostConfig { editor: bool }
    ///
    /// let cfg = agent.context().cast::<HostConfig>();
    /// // Safety: the host passes a `HostConfig` (or null).
    /// if let Some(cfg) = unsafe { cfg.as_ref() } { /* ... */ }
    /// ```
    ///
    /// The pointer is only used during setup: keep a copy of what it points
    /// to, not the pointer, if the host may free it after `patchit_init`.
    pub fn context(&self) -> *mut c_void {
        self.context
    }

    /// Calls `f` with a [`ClassDump`] of every target class the agent
    /// processes: each load and each retransformation, also when some or all
    /// of the patches failed. Several callbacks can be added; they run in
    /// that order.
    ///
    /// ```ignore
    /// agent.on_class_dump(|c| {
    ///     if let Some(bytes) = &c.patched {
    ///         my_store(&c.name, bytes);
    ///     }
    /// });
    /// ```
    ///
    /// `f` runs on the thread that loads the class, before the JVM gets the
    /// new bytes, so the class waits for it; it must not use the class. If
    /// it panics, the panic is logged and the class is patched all the same.
    /// [`unhook`] waits for it, so it must not call that; it is dropped
    /// before `unhook` returns.
    pub fn on_class_dump<F>(&mut self, f: F) -> &mut Self
    where
        F: Fn(&ClassDump) + Send + Sync + 'static,
    {
        self.dumps.add(Box::new(f));
        self
    }

    /// Keeps the last [`ClassDump`] of every class in memory, for
    /// [`class_dumps`]. Off by default: it holds several copies of each
    /// target class.
    pub fn keep_class_dumps(&mut self) -> &mut Self {
        self.dumps.keep();
        self
    }

    /// Adds one mixin.
    pub fn add<M: Mixin>(&mut self) -> Result<&mut Self> {
        self.mixins.add::<M>()?;
        Ok(self)
    }

    /// Adds every mixin of the binary (see [`Mixins::add_all`]).
    pub fn add_all(&mut self) -> Result<&mut Self> {
        self.mixins.add_all()?;
        Ok(self)
    }

    /// The mixins, e.g. to add patches built by hand.
    pub fn mixins_mut(&mut self) -> &mut Mixins {
        &mut self.mixins
    }

    /// Adds a hand-written transform of the class `class` (internal name),
    /// run after the mixins. For a class already loaded, `env` forbids new
    /// members (use [`ClassEditor::retransform`](patchit_inject::edit::ClassEditor::retransform)
    /// when `!env.can_add_members`).
    ///
    /// ```ignore
    /// agent.transform("com/example/Game", |bytes, env| {
    ///     let mut e = ClassEditor::parse(bytes)?;
    ///     if !env.can_add_members { e = e.retransform(); }
    ///     e.method("maxHp()I")?.before(At::return_(), |c| { c.iconst(2).imul(); })?;
    ///     Ok(e.finish(env.hierarchy)?)
    /// });
    /// ```
    pub fn transform<F>(&mut self, class: &str, f: F) -> &mut Self
    where
        F: Fn(&[u8], &TransformEnv<'_>) -> Result<Vec<u8>> + Send + Sync + 'static,
    {
        self.transforms
            .entry(class.to_owned())
            .or_default()
            .push(Box::new(f));
        self
    }
}

/// Natives of a class defined in `ClassFileLoadHook`, bound on
/// `ClassPrepare`.
struct Pending {
    class: String,
    loader: Option<Global<JObject<'static>>>,
    natives: Vec<NativeMethod>,
}

/// A class patched when it was defined.
struct Defined {
    name: String,
    loader: Option<Weak<JObject<'static>>>,
    /// The patched class file: it has members that the class keeps for good.
    patched: Vec<u8>,
    /// Set by [`unhook`]: the class has its own code again.
    restored: bool,
    extras: Vec<leftover::Extra>,
}

impl Defined {
    fn is(&self, env: &Env<'_>, name: &str, loader: &JObject<'_>) -> bool {
        self.name == name
            && match &self.loader {
                None => loader.is_null(),
                Some(w) => !loader.is_null() && env.is_same_object(w, loader).unwrap_or(false),
            }
    }
}

/// Natives bound to the library's functions.
struct Bound {
    class: Weak<JClass<'static>>,
    natives: Vec<NativeMethod>,
}

struct Agent {
    vm: jni::JavaVM,
    #[cfg_attr(not(windows), allow(dead_code))]
    mode: LoadMode,
    jvmti: Jvmti,
    mixins: Mixins,
    transforms: HashMap<String, Vec<RawTransform>>,
    dumps: Dumps,
    defined: Mutex<Vec<Defined>>,
    /// Classes patched when they were already loaded.
    changed: Mutex<Vec<Weak<JClass<'static>>>>,
    pending: Mutex<Vec<Pending>>,
    bound: Mutex<Vec<Bound>>,
    /// Set once [`unhook`] starts: classes get their own code from then on.
    removing: AtomicBool,
    /// Set when the JVMTI events are turned off.
    detached: AtomicBool,
    /// Number of classes [`unhook`] restored.
    restored: AtomicUsize,
    /// Threads patching a class right now.
    patching: AtomicUsize,
    /// Runtime classes already defined in the bootstrap loader.
    runtime: Mutex<HashSet<String>>,
    /// Retransformations per class, for bridge names.
    bridges: Mutex<HashMap<String, usize>>,
    /// See [`leftover::bridges`].
    bridges_before: OnceLock<usize>,
    patched: AtomicUsize,
    /// Targets the JVM has loaded.
    seen: Mutex<HashSet<String>>,
    failures: Mutex<Vec<Failure>>,
}

/// A patch that was not applied to a class; see [`failures`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Failure {
    /// Internal name of the class.
    pub class: String,
    /// The mixin's [`NAME`](crate::MixinHeader::NAME) (or the name of a
    /// patch built by hand); `None` if the class got no patches at all.
    pub patch: Option<String>,
    pub reason: String,
}

impl Failure {
    fn new(class: &str, patch: Option<&str>, reason: impl fmt::Display) -> Self {
        Failure {
            class: class.to_owned(),
            patch: patch.map(str::to_owned),
            reason: reason.to_string(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.patch {
            Some(p) => write!(
                f,
                "patching {}: mixin {p} is not applied: {}",
                self.class, self.reason
            ),
            None => write!(f, "patching {}: {}", self.class, self.reason),
        }
    }
}

static AGENT: RwLock<Option<Arc<Agent>>> = RwLock::new(None);

/// The running agent.
fn running() -> Option<Arc<Agent>> {
    AGENT.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_running(agent: Option<Arc<Agent>>) {
    let old = std::mem::replace(
        &mut *AGENT.write().unwrap_or_else(|e| e.into_inner()),
        agent,
    );
    // Outside the lock: this can delete JNI references.
    drop(old);
}

/// Counts something while it is alive.
pub(crate) struct Counted(&'static AtomicUsize);

/// JVMTI callbacks running in this library.
static CALLBACKS: AtomicUsize = AtomicUsize::new(0);

/// First thing in every JVMTI callback, so that [`unhook`] can wait for it.
pub(crate) fn callback() -> Counted {
    CALLBACKS.fetch_add(1, Ordering::SeqCst);
    Counted(&CALLBACKS)
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Agent {
    /// An error once [`unhook`] has started.
    fn usable(self: Arc<Self>) -> Result<Arc<Self>> {
        if self.removing.load(Ordering::SeqCst) {
            return Err(Error::msg("the patches are being removed (unhook)"));
        }
        Ok(self)
    }

    fn is_target(&self, name: &str) -> bool {
        self.mixins.transformer().is_target(name) || self.transforms.contains_key(name)
    }

    /// Logs a failure and keeps it for [`failures`], once.
    fn failed(&self, class: &str, patch: Option<&str>, reason: impl fmt::Display) -> Failure {
        let failure = Failure::new(class, patch, reason);
        tracing::error!("{failure}");
        let mut all = self.failures.lock().unwrap();
        if !all.contains(&failure) {
            all.push(failure.clone());
        }
        failure
    }

    fn unloaded(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        let mut v: Vec<String> = self
            .mixins
            .transformer()
            .targets()
            .chain(self.transforms.keys().map(String::as_str))
            .filter(|t| !seen.contains(*t))
            .map(str::to_owned)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Warns about targets that do not seem to exist.
    fn on_death<'local>(&self, env: &mut Env<'local>) -> Result<()> {
        let unloaded = self.unloaded();
        if unloaded.is_empty() {
            return Ok(());
        }
        // The system class loader, and those of the patched classes.
        let mut loaders = vec![JObject::null()];
        for d in self.defined.lock().unwrap().iter() {
            let Some(l) = &d.loader else { continue };
            let l = env.new_local_ref(l)?;
            let mut known = l.is_null();
            for k in &loaders {
                known = known || env.is_same_object(k, &l)?;
            }
            if !known {
                loaders.push(l);
            }
        }
        for name in unloaded {
            let found = loaders
                .iter()
                .any(|l| JvmHierarchy::new(env, l).exists(&name));
            if found {
                tracing::debug!("{name} was never loaded, nothing to patch");
            } else {
                tracing::warn!(
                    "target class {name} was never loaded and cannot be found; \
                     is the name right?"
                );
            }
        }
        Ok(())
    }

    fn was_defined(&self, env: &Env<'_>, name: &str, loader: &JObject<'_>) -> bool {
        let defined = self.defined.lock().unwrap();
        defined.iter().any(|d| d.is(env, name, loader))
    }

    /// The new bytes of a class in `ClassFileLoadHook`, if any.
    /// `redefining` is null for a class being defined.
    fn on_class<'local>(
        &self,
        env: &mut Env<'local>,
        redefining: jclass,
        loader: &JObject<'local>,
        name: &str,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        self.patching.fetch_add(1, Ordering::SeqCst);
        let removing = self.removing.load(Ordering::SeqCst);
        let r = if removing {
            Ok(None)
        } else {
            self.patch_class(env, redefining, loader, name, bytes, true)
        };
        self.patching.fetch_sub(1, Ordering::SeqCst);
        let out = r?;
        if redefining.is_null() {
            return Ok(out);
        }
        // Members that earlier patches added to the loaded class stay.
        let mut extras = leftover::read(env, &self.jvmti, redefining, loader, name)?;
        let mut patched = None;
        if removing {
            let mut defined = self.defined.lock().unwrap();
            if let Some(d) = defined.iter_mut().find(|d| d.is(env, name, loader)) {
                d.extras = leftover::diff(bytes, &d.patched)?;
                extras.retain(|e| !d.extras.iter().any(|x| x.same(e)));
                extras.extend(d.extras.iter().cloned());
                patched = Some(d.patched.clone());
            }
        }
        if extras.is_empty() {
            return Ok(out);
        }
        let order = self
            .jvmti
            .class_fields(redefining)
            .map_err(|e| Error::msg(format!("GetClassFields: {e}")))?;
        let bytes = out.as_deref().unwrap_or(bytes);
        leftover::keep(bytes, &extras, patched.as_deref(), &order).map(Some)
    }

    /// Applies the patches to one class. `report`: tell about patches that
    /// fail.
    fn patch_class<'local>(
        &self,
        env: &mut Env<'local>,
        redefining: jclass,
        loader: &JObject<'local>,
        name: &str,
        bytes: &[u8],
        report: bool,
    ) -> Result<Option<Vec<u8>>> {
        let redefined = !redefining.is_null();
        // A class we patched at definition keeps that shape.
        let again = redefined && self.was_defined(env, name, loader);
        let define = !redefined || again;
        // Each retransformation of a class gets a fresh bridge:
        // `$patchit$Bridge`, `$patchit$Bridge2`, ...
        let suffix = if define {
            String::new()
        } else {
            // Numbers used before stay taken.
            let used = match self.bridges_before.get() {
                Some(n) => *n,
                None => {
                    let n = leftover::bridges(env)?;
                    *self.bridges_before.get_or_init(|| n)
                }
            };
            let mut b = self.bridges.lock().unwrap();
            let n = b.entry(name.to_owned()).or_insert(used);
            *n += 1;
            match *n {
                1 => DEFAULT_BRIDGE_SUFFIX.to_owned(),
                n => format!("{DEFAULT_BRIDGE_SUFFIX}{n}"),
            }
        };

        let kind = match (redefined, again) {
            (false, _) => DumpKind::Load,
            (true, false) => DumpKind::Retransform,
            (true, true) => DumpKind::RetransformAsLoaded,
        };

        let (out, class, original, failures) = {
            let h = JvmHierarchy::new(env, loader);
            h.add(bytes);
            // A mod loader gives the JVM what the original Mixin made of the
            // class in the jar, which is still there as a resource. Not for
            // the JDK's classes: nobody does that to them, and reading a
            // resource may need the very class being loaded.
            let original = match loader.is_null() {
                true => None,
                false => h.read(name),
            };
            let tenv = if define {
                TransformEnv::define(&h)
            } else {
                TransformEnv::retransform(&h).with_bridge_suffix(&suffix)
            }
            .with_original(original.as_deref());
            let r = self.mixins.transformer().transform_isolated(bytes, &tenv)?;
            let failures: Vec<Failure> = r
                .failed
                .iter()
                .map(|f| match report {
                    true => self.failed(name, Some(&f.patch), &f.error),
                    false => Failure::new(name, Some(&f.patch), &f.error),
                })
                .collect();
            let out = r.output;
            let mut class = Ok(out.as_ref().map(|o| o.class.clone()));
            for f in self.transforms.get(name).into_iter().flatten() {
                class = class.and_then(|c| f(c.as_deref().unwrap_or(bytes), &tenv).map(Some));
            }
            (out, class, original, failures)
        };
        if self.dumps.enabled() {
            let mut failures = failures;
            if let Err(e) = &class {
                failures.push(Failure::new(name, None, e));
            }
            let loader = describe_loader(env, loader);
            self.dumps.emit(ClassDump::new(
                (name, loader, kind),
                bytes,
                original,
                class.as_ref().ok().and_then(Clone::clone),
                out.as_ref(),
                failures,
            ));
        }
        let class = class?;
        let Some(class) = class else {
            return Ok(None);
        };

        if let Some(out) = &out {
            self.mixins.check(&out.natives)?;
            for w in &out.warnings {
                tracing::warn!("{w}");
            }
            // Runtime classes, once per JVM.
            let new: Vec<String> = {
                let rt = self.runtime.lock().unwrap();
                out.runtime_classes
                    .iter()
                    .filter(|c| !rt.contains(*c))
                    .cloned()
                    .collect()
            };
            if !new.is_empty() {
                Mixins::define_runtime_classes(env, &new)?;
                self.runtime.lock().unwrap().extend(new);
            }
            // Bridge and generated classes, in the class's loader. When the
            // class is transformed again as at definition they exist.
            if !again {
                // Safety: `loader` is a class loader (or null).
                let jl = unsafe { JClassLoader::from_raw(env, loader.as_raw()) };
                for extra in &out.extra_classes {
                    let extra_name = JNIString::from(extra.name.as_str());
                    let c = match env.define_class(Some(&extra_name), &jl, &extra.bytes) {
                        Ok(c) => c,
                        // A bridge of another library: take the next name.
                        Err(_) if !define && self.is_loaded(&extra.name, env, loader) => {
                            return self.patch_class(env, redefining, loader, name, bytes, false);
                        }
                        Err(e) => return Err(e.into()),
                    };
                    self.bind(env, &extra.name, &c, &out.natives)?;
                }
                let _ = jl.into_raw();
            }
            let mine: Vec<NativeMethod> = out
                .natives
                .iter()
                .filter(|n| n.class == name)
                .cloned()
                .collect();
            if !redefined && !mine.is_empty() {
                let loader = if loader.is_null() {
                    None
                } else {
                    Some(env.new_global_ref(loader)?)
                };
                self.pending.lock().unwrap().push(Pending {
                    class: name.to_owned(),
                    loader,
                    natives: mine,
                });
            }
            let applied: usize = out.applied.iter().map(|a| a.points).sum();
            tracing::debug!(
                "patched {name} ({}, {} injection point(s), {} native(s){})",
                kind,
                applied,
                out.natives.len(),
                if out.extra_classes.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", defined {}",
                        out.extra_classes
                            .iter()
                            .map(|c| c.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
            );
            for a in &out.applied {
                tracing::trace!(
                    "{name}.{}: {} of {} at {} point(s)",
                    a.method,
                    a.injection,
                    a.patch,
                    a.points
                );
            }
            if !out.added_fields.is_empty() {
                tracing::debug!(
                    "{name}: added unique field(s) {}",
                    out.added_fields.join(", ")
                );
            }
            if !out.skipped_fields.is_empty() {
                // A field with the name of a unique one, left by an agent
                // that was unhooked: nothing sets it to the default.
                let left = leftover::read(env, &self.jvmti, redefining, loader, name)?;
                for e in left.iter().filter(|e| e.field) {
                    if out
                        .skipped_fields
                        .contains(&format!("{}:{}", e.name, e.desc))
                    {
                        // Safety: a class reference from the JVM.
                        let class = unsafe { JClass::from_raw(env, redefining) };
                        crate::unique::ignore_field(env, &class, &e.name, &e.desc)?;
                        let _ = class.into_raw();
                    }
                }
                tracing::debug!(
                    "{name}: unique field(s) {} kept in a side table (the class was already loaded)",
                    out.skipped_fields.join(", ")
                );
            }
            if !out.still_final.is_empty() {
                tracing::debug!(
                    "{name}: field(s) {} stay final (the class was already loaded)",
                    out.still_final.join(", ")
                );
            }
        } else {
            tracing::debug!("patched {name} (hand-written transforms)");
        }
        if !redefined {
            let loader = if loader.is_null() {
                None
            } else {
                Some(env.new_weak_ref(loader)?)
            };
            self.defined.lock().unwrap().push(Defined {
                name: name.to_owned(),
                loader,
                patched: class.clone(),
                restored: false,
                extras: Vec::new(),
            });
        } else if !again {
            // Safety: a class reference from the JVM.
            let class = unsafe { JClass::from_raw(env, redefining) };
            self.changed.lock().unwrap().push(env.new_weak_ref(&class)?);
            let _ = class.into_raw();
        }
        self.patched.fetch_add(1, Ordering::Relaxed);
        Ok(Some(class))
    }

    fn is_loaded(&self, name: &str, env: &mut Env<'_>, loader: &JObject<'_>) -> bool {
        let sig = format!("L{name};");
        env.with_local_frame(16, |env| -> Result<bool> {
            let all = self.jvmti.loaded_classes().unwrap_or_default();
            for c in all {
                if self.jvmti.class_signature(c).is_ok_and(|s| s == sig) {
                    let l = self
                        .jvmti
                        .class_loader(c)
                        .map_err(|e| Error::msg(format!("GetClassLoader: {e}")))?;
                    // Safety: a local reference from JVMTI.
                    let l = unsafe { JObject::from_raw(env, l) };
                    if env.is_same_object(&l, loader)? {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
        .unwrap_or(false)
    }

    /// Binds the natives of `class` to their handlers and remembers it.
    fn bind(
        &self,
        env: &mut Env<'_>,
        name: &str,
        class: &JClass<'_>,
        natives: &[NativeMethod],
    ) -> Result<()> {
        let natives: Vec<_> = natives
            .iter()
            .filter(|n| n.class == name)
            .cloned()
            .collect();
        if natives.is_empty() {
            return Ok(());
        }
        // First, so that natives bound in part are known too.
        self.bound.lock().unwrap().push(Bound {
            class: env.new_weak_ref(class)?,
            natives: natives.clone(),
        });
        self.mixins.register_natives(env, name, class, &natives)
    }

    /// Binds the natives of a class patched on load.
    fn on_prepare(&self, env: &mut Env<'_>, klass: jclass) -> Result<()> {
        if self.pending.lock().unwrap().is_empty() {
            return Ok(());
        }
        let sig = self
            .jvmti
            .class_signature(klass)
            .map_err(|e| Error::msg(format!("GetClassSignature: {e}")))?;
        let Some(name) = sig.strip_prefix('L').and_then(|s| s.strip_suffix(';')) else {
            return Ok(());
        };
        let mut candidates: Vec<Pending> = {
            let mut pending = self.pending.lock().unwrap();
            let (mine, rest) = std::mem::take(&mut *pending)
                .into_iter()
                .partition(|p| p.class == name);
            *pending = rest;
            mine
        };
        if candidates.is_empty() {
            return Ok(());
        }
        let loader = self
            .jvmti
            .class_loader(klass)
            .map_err(|e| Error::msg(format!("GetClassLoader: {e}")))?;
        // Safety: a local reference from JVMTI.
        let loader = unsafe { JObject::from_raw(env, loader) };
        let pos = candidates.iter().position(|p| match &p.loader {
            None => loader.is_null(),
            Some(l) => env.is_same_object(l, &loader).unwrap_or(false),
        });
        let result = match pos {
            Some(i) => {
                let p = candidates.remove(i);
                // Safety: a class reference from JVMTI.
                let class = unsafe { JClass::from_raw(env, klass) };
                let r = self.bind(env, &p.class, &class, &p.natives);
                let _ = class.into_raw();
                match r {
                    Ok(()) => tracing::debug!("bound {} native(s) of {name}", p.natives.len()),
                    Err(e) => {
                        self.failed(name, None, format!("binding natives: {e}"));
                    }
                }
                Ok(())
            }
            None => Ok(()),
        };
        // Same name, other loaders: keep waiting.
        self.pending.lock().unwrap().extend(candidates);
        result
    }

    /// Retransforms every loaded class that a patch targets.
    fn retransform_loaded(&self, env: &mut Env<'_>) -> Result<usize> {
        env.with_local_frame(16, |_env| -> Result<usize> {
            let all = self
                .jvmti
                .loaded_classes()
                .map_err(|e| Error::msg(format!("GetLoadedClasses: {e}")))?;
            let mut targets = Vec::new();
            for c in all {
                let Ok(sig) = self.jvmti.class_signature(c) else {
                    continue;
                };
                let Some(name) = sig.strip_prefix('L').and_then(|s| s.strip_suffix(';')) else {
                    continue;
                };
                if !self.is_target(name) {
                    continue;
                }
                self.seen.lock().unwrap().insert(name.to_owned());
                if self.jvmti.is_modifiable_class(c).unwrap_or(false) {
                    targets.push((name.to_owned(), c));
                } else {
                    self.failed(name, None, "the JVM cannot retransform it");
                }
            }
            if targets.is_empty() {
                return Ok(0);
            }
            let classes: Vec<jclass> = targets.iter().map(|(_, c)| *c).collect();
            match self.jvmti.retransform_classes(&classes) {
                Ok(()) => Ok(targets.len()),
                // One at a time, to tell which one failed.
                Err(_) => {
                    let mut ok = 0;
                    for (name, c) in &targets {
                        match self.jvmti.retransform_classes(&[*c]) {
                            Ok(()) => ok += 1,
                            Err(e) => {
                                self.failed(name, None, format!("retransforming: {e}"));
                            }
                        }
                    }
                    Ok(ok)
                }
            }
        })
    }
}

/// [`try_env`], logging the error.
unsafe fn with_env<T>(
    jni: *mut jni::sys::JNIEnv,
    what: &str,
    f: impl FnOnce(&mut Env<'_>) -> Result<T>,
) -> Option<T> {
    // Safety: the caller's.
    unsafe { try_env(jni, f) }
        .map_err(|e| tracing::error!("{what}: {e}"))
        .ok()
}

/// Runs `f` with an [`Env`] for a raw JNI pointer of the current thread,
/// catching panics and clearing exceptions it leaves.
unsafe fn try_env<T>(
    jni: *mut jni::sys::JNIEnv,
    f: impl FnOnce(&mut Env<'_>) -> Result<T>,
) -> std::result::Result<T, String> {
    // Safety: the JVM passed this pointer for the current thread.
    let mut unowned = unsafe { EnvUnowned::from_raw(jni) };
    let outcome = unowned
        .with_env(|env| -> Result<Result<T>> {
            let r = env.with_local_frame(32, |env| -> Result<Result<T>> { Ok(f(env)) })?;
            if r.is_err() {
                if let Some(trace) = take_exception(env) {
                    tracing::error!("Java exception: {trace}");
                }
            }
            Ok(r)
        })
        .into_outcome();
    match outcome {
        jni::Outcome::Ok(Ok(v)) => Ok(v),
        jni::Outcome::Ok(Err(e)) | jni::Outcome::Err(e) => Err(e.to_string()),
        jni::Outcome::Panic(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            Err(format!("panicked: {msg}"))
        }
    }
}

/// Clears the pending Java exception, if any, and returns its stack trace.
fn take_exception(env: &mut Env<'_>) -> Option<String> {
    let e = env.exception_occurred()?;
    env.exception_clear();
    let trace = stack_trace(env, &e);
    if trace.is_err() {
        env.exception_clear();
    }
    Some(trace.unwrap_or_else(|_| "(its stack trace cannot be read)".to_owned()))
}

/// What `e.printStackTrace()` prints.
fn stack_trace(env: &mut Env<'_>, e: &JThrowable<'_>) -> jni::errors::Result<String> {
    let text = env.new_object(jni_str!("java/io/StringWriter"), jni_sig!("()V"), &[])?;
    let out = env.new_object(
        jni_str!("java/io/PrintWriter"),
        jni_sig!("(Ljava/io/Writer;)V"),
        &[JValue::Object(&text)],
    )?;
    env.call_method(
        e,
        jni_str!("printStackTrace"),
        jni_sig!("(Ljava/io/PrintWriter;)V"),
        &[JValue::Object(&out)],
    )?;
    let s = to_java_string(env, &text)?;
    Ok(s.trim_end().to_owned())
}

/// `obj.toString()`.
fn to_java_string(env: &mut Env<'_>, obj: &JObject<'_>) -> jni::errors::Result<String> {
    let s = env
        .call_method(
            obj,
            jni_str!("toString"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    // Safety: `toString` returns a String.
    let s = unsafe { JString::from_raw(env, s.into_raw()) };
    if s.is_null() {
        return Ok("null".to_owned());
    }
    Ok(s.mutf8_chars(env)?.to_string())
}

/// `<class>@<identity hash>` of a class loader, `None` for the bootstrap
/// loader. Not its `toString`, which can be anything.
fn describe_loader(env: &mut Env<'_>, loader: &JObject<'_>) -> Option<String> {
    if loader.is_null() {
        return None;
    }
    let r = env.with_local_frame(8, |env| -> jni::errors::Result<String> {
        let class = env.get_object_class(loader)?;
        let name = env
            .call_method(
                &class,
                jni_str!("getName"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        let name = to_java_string(env, &name)?;
        let hash = env
            .call_static_method(
                jni_str!("java/lang/System"),
                jni_str!("identityHashCode"),
                jni_sig!("(Ljava/lang/Object;)I"),
                &[JValue::Object(loader)],
            )?
            .i()?;
        Ok(format!("{name}@{hash:x}"))
    });
    Some(r.unwrap_or_else(|_| {
        env.exception_clear();
        "?".to_owned()
    }))
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn class_file_load_hook(
    _jvmti: *mut jvmtiEnv,
    jni: *mut jni::sys::JNIEnv,
    class_being_redefined: jclass,
    loader: jobject,
    name: *const c_char,
    _protection_domain: jobject,
    class_data_len: jint,
    class_data: *const c_uchar,
    new_class_data_len: *mut jint,
    new_class_data: *mut *mut c_uchar,
) {
    let _running = callback();
    let Some(agent) = running() else { return };
    if class_data.is_null() || class_data_len <= 0 {
        return;
    }
    // Safety: the JVM's class bytes.
    let bytes = unsafe { std::slice::from_raw_parts(class_data, class_data_len as usize) };
    let name = if name.is_null() {
        // defineClass(null, ...) and hidden classes: read the name.
        match ClassFile::parse(bytes)
            .ok()
            .and_then(|c| c.name().ok().map(|n| n.to_string()))
        {
            Some(n) => n,
            None => return,
        }
    } else {
        // Safety: a NUL terminated (modified UTF-8) name.
        unsafe { CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    };
    if !agent.is_target(&name) {
        return;
    }
    agent.seen.lock().unwrap().insert(name.clone());
    if agent.jvmti.phase().ok() != Some(sys::JVMTI_PHASE_LIVE) {
        // Before VMInit JNI cannot define classes yet; VMInit retransforms.
        tracing::debug!("{name} loaded before VMInit, patched later");
        return;
    }
    let out = unsafe {
        try_env(jni, |env| {
            // Safety: a local reference (or null) from the JVM.
            let loader = JObject::from_raw(env, loader);
            agent.on_class(env, class_being_redefined, &loader, &name, bytes)
        })
    };
    let out = match out {
        Ok(Some(out)) => out,
        Ok(None) => return,
        Err(e) => {
            agent.failed(&name, None, e);
            return;
        }
    };
    match agent.jvmti.allocate(out.len()) {
        Ok(p) => unsafe {
            std::ptr::copy_nonoverlapping(out.as_ptr(), p, out.len());
            *new_class_data = p;
            *new_class_data_len = out.len() as jint;
        },
        Err(e) => {
            agent.failed(&name, None, format!("Allocate: {e}"));
        }
    }
}

unsafe extern "system" fn class_prepare(
    _jvmti: *mut jvmtiEnv,
    jni: *mut jni::sys::JNIEnv,
    _thread: jobject,
    klass: jclass,
) {
    let _running = callback();
    let Some(agent) = running() else { return };
    if agent.pending.lock().map(|p| p.is_empty()).unwrap_or(true) {
        return;
    }
    unsafe { with_env(jni, "binding natives", |env| agent.on_prepare(env, klass)) };
}

unsafe extern "system" fn vm_init(
    _jvmti: *mut jvmtiEnv,
    jni: *mut jni::sys::JNIEnv,
    _thread: jobject,
) {
    let _running = callback();
    let Some(agent) = running() else { return };
    let n = unsafe {
        with_env(jni, "retransforming loaded classes", |env| {
            agent.retransform_loaded(env)
        })
    };
    if let Some(n) = n.filter(|&n| n > 0) {
        tracing::debug!("retransformed {n} class(es) loaded before VMInit");
    }
}

unsafe extern "system" fn vm_death(_jvmti: *mut jvmtiEnv, jni: *mut jni::sys::JNIEnv) {
    let _running = callback();
    let Some(agent) = running() else { return };
    unsafe { with_env(jni, "checking the targets", |env| agent.on_death(env)) };
}

/// The option string of a C caller (null = none).
///
/// # Safety
///
/// `options` is null or a NUL terminated string.
unsafe fn c_options(options: *const c_char) -> String {
    if options.is_null() {
        String::new()
    } else {
        // Safety: see above.
        unsafe { CStr::from_ptr(options) }
            .to_string_lossy()
            .into_owned()
    }
}

fn start(
    vm: *mut jni::sys::JavaVM,
    options: String,
    mode: LoadMode,
    context: *mut c_void,
    setup: impl FnOnce(&mut AgentBuilder) -> Result<()>,
) -> Result<Arc<Agent>> {
    let mut b = AgentBuilder::with(options, mode, context);
    setup(&mut b)?;
    // Safety: the caller's `vm`.
    unsafe { start_with(vm, b) }
}

/// Starts the agent configured by `b`, in the mode `b.mode`.
///
/// # Safety
///
/// `vm` is a live JVM.
unsafe fn start_with(vm: *mut jni::sys::JavaVM, b: AgentBuilder) -> Result<Arc<Agent>> {
    let mode = b.mode;
    // Safety: the JVM passed `vm`.
    let jvmti = unsafe { Jvmti::from_vm(vm) }
        .map_err(|e| Error::msg(format!("no JVMTI 1.2 environment (GetEnv: {e})")))?;
    let jvmti_err =
        |what: &'static str| move |e: sys::JvmtiError| Error::msg(format!("{what}: {e}"));
    if mode == LoadMode::Library {
        // Classes defined before the live phase are retransformed on
        // VMInit, which only an `-agentpath` agent sees.
        let phase = jvmti.phase().map_err(jvmti_err("GetPhase"))?;
        if phase != sys::JVMTI_PHASE_LIVE {
            return Err(Error::msg(
                "the JVM is still starting; initialize the library once it runs",
            ));
        }
    }

    let mut caps = Capabilities::default();
    caps.set(Capabilities::CAN_RETRANSFORM_CLASSES);
    let potential = jvmti
        .potential_capabilities()
        .map_err(jvmti_err("GetPotentialCapabilities"))?;
    if !potential.has(Capabilities::CAN_RETRANSFORM_CLASSES) {
        return Err(Error::msg("the JVM cannot retransform classes"));
    }
    jvmti
        .add_capabilities(&caps)
        .map_err(jvmti_err("AddCapabilities"))?;

    let AgentBuilder {
        mixins,
        transforms,
        dumps,
        ..
    } = b;
    let agent = Arc::new(Agent {
        // Safety: the caller's `vm`.
        vm: unsafe { jni::JavaVM::from_raw(vm) },
        mode,
        jvmti,
        mixins,
        transforms,
        dumps,
        defined: Mutex::new(Vec::new()),
        changed: Mutex::new(Vec::new()),
        pending: Mutex::new(Vec::new()),
        bound: Mutex::new(Vec::new()),
        removing: AtomicBool::new(false),
        detached: AtomicBool::new(false),
        restored: AtomicUsize::new(0),
        patching: AtomicUsize::new(0),
        runtime: Mutex::new(HashSet::new()),
        bridges: Mutex::new(HashMap::new()),
        bridges_before: OnceLock::new(),
        patched: AtomicUsize::new(0),
        seen: Mutex::new(HashSet::new()),
        failures: Mutex::new(Vec::new()),
    });
    {
        let mut current = AGENT.write().unwrap_or_else(|e| e.into_inner());
        if current.is_some() {
            return Err(Error::msg("the agent is already running"));
        }
        *current = Some(agent.clone());
    }
    crate::unique::set_attached(true);

    let mut cb = EventCallbacks::default();
    cb.class_file_load_hook(class_file_load_hook)
        .class_prepare(class_prepare)
        .vm_init(vm_init)
        .vm_death(vm_death);
    jvmti
        .set_event_callbacks(&cb)
        .map_err(jvmti_err("SetEventCallbacks"))?;
    for ev in [
        sys::JVMTI_EVENT_CLASS_FILE_LOAD_HOOK,
        sys::JVMTI_EVENT_CLASS_PREPARE,
        sys::JVMTI_EVENT_VM_DEATH,
    ] {
        jvmti
            .set_event_mode(true, ev)
            .map_err(jvmti_err("SetEventNotificationMode"))?;
    }
    if mode == LoadMode::Startup {
        jvmti
            .set_event_mode(true, sys::JVMTI_EVENT_VM_INIT)
            .map_err(jvmti_err("SetEventNotificationMode"))?;
    }
    let mut targets: Vec<&str> = agent
        .mixins
        .transformer()
        .targets()
        .chain(agent.transforms.keys().map(String::as_str))
        .collect();
    targets.sort_unstable();
    targets.dedup();
    tracing::info!(
        "agent {}: {} patch(es) for {} class(es)",
        match mode {
            LoadMode::Startup => "loaded",
            LoadMode::Attach => "attached",
            LoadMode::Library => "initialized by the host",
        },
        agent.mixins.transformer().patches().len()
            + agent.transforms.values().map(Vec::len).sum::<usize>(),
        targets.len(),
    );
    tracing::debug!("target classes: {}", targets.join(", "));
    Ok(agent)
}

/// `Agent_OnLoad`. Called by [`agent!`](macro@crate::agent).
///
/// # Safety
///
/// Only as the JVM calls `Agent_OnLoad`.
#[doc(hidden)]
pub unsafe fn on_load(
    vm: *mut jni::sys::JavaVM,
    options: *const c_char,
    setup: fn(&mut AgentBuilder) -> Result<()>,
) -> jint {
    // Safety: the JVM's option string.
    let options = unsafe { c_options(options) };
    match catch_unwind(AssertUnwindSafe(|| {
        start(vm, options, LoadMode::Startup, std::ptr::null_mut(), setup)
    })) {
        Ok(Ok(_)) => 0,
        Ok(Err(e)) => {
            tracing::error!("cannot start the agent: {e}");
            1
        }
        Err(_) => {
            tracing::error!("cannot start the agent: setup panicked");
            1
        }
    }
}

/// `Agent_OnAttach`. Called by [`agent!`](macro@crate::agent).
///
/// Attaching a second time retransforms the targets again.
///
/// # Safety
///
/// Only as the JVM calls `Agent_OnAttach`.
#[doc(hidden)]
pub unsafe fn on_attach(
    vm: *mut jni::sys::JavaVM,
    options: *const c_char,
    setup: fn(&mut AgentBuilder) -> Result<()>,
) -> jint {
    // Safety: the JVM's option string.
    let options = unsafe { c_options(options) };
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
        let agent = {
            let _g = library::START.lock().unwrap_or_else(|e| e.into_inner());
            match running() {
                Some(a) => a.usable()?,
                None => start(vm, options, LoadMode::Attach, std::ptr::null_mut(), setup)?,
            }
        };
        // Safety: `vm` is the JVM's.
        let jvm = unsafe { jni::JavaVM::from_raw(vm.cast()) };
        let n = jvm.attach_current_thread_for_scope(|env| agent.retransform_loaded(env))?;
        tracing::debug!("retransformed {n} loaded class(es)");
        Ok(())
    }));
    match r {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            tracing::error!("cannot attach the agent: {e}");
            1
        }
        Err(_) => {
            tracing::error!("cannot attach the agent: panicked");
            1
        }
    }
}

/// Number of classes the agent has patched (each load or retransformation
/// counts), or `None` if no agent runs in this process.
pub fn patched_count() -> Option<usize> {
    running().map(|a| a.patched.load(Ordering::Relaxed))
}

/// The patches that could not be applied so far, each with its class and
/// the reason (also logged as an error). Empty if no agent runs.
///
/// Classes are patched as they load, so the list can grow later.
///
/// ```ignore
/// for f in patchit::agent::failures() {
///     my_log(&format!("{}: {}", f.class, f.reason));
/// }
/// ```
pub fn failures() -> Vec<Failure> {
    running()
        .map(|a| a.failures.lock().unwrap().clone())
        .unwrap_or_default()
}

/// The last [`ClassDump`] of every target class processed so far, in the
/// order the classes were first seen: all patched classes at once, at any
/// time.
///
/// ```ignore
/// for c in patchit::agent::class_dumps() {
///     my_store(&c.name, c.patched.as_deref());
/// }
/// ```
///
/// Empty if no agent runs (also after [`unhook`]: ask before it), or if
/// [`AgentBuilder::keep_class_dumps`] was not called when it was set up.
pub fn class_dumps() -> Vec<Arc<ClassDump>> {
    running().map(|a| a.dumps.kept()).unwrap_or_default()
}

/// Internal names of target classes that the JVM has not loaded so far,
/// sorted. They are patched when they load; one that should be there by
/// now is probably misspelled. Empty if no agent runs.
pub fn unloaded_targets() -> Vec<String> {
    running().map(|a| a.unloaded()).unwrap_or_default()
}

/// Declares the JVMTI entry points (`Agent_OnLoad`, `Agent_OnAttach`) of
/// a `cdylib`, see the [`agent`](mod@crate::agent) module.
///
/// ```ignore
/// patchit::agent!();                         // every #[mixin] of the binary
/// patchit::agent!(GameMixin, HudMixin);      // these mixins
/// patchit::agent!(setup = my_setup);         // fn my_setup(&mut AgentBuilder) -> patchit::Result<()>
/// ```
#[macro_export]
macro_rules! agent {
    () => {
        $crate::agent!(@entry |agent: &mut $crate::agent::AgentBuilder| -> $crate::Result<()> {
            agent.add_all()?;
            ::core::result::Result::Ok(())
        });
    };
    (setup = $setup:path $(,)?) => {
        $crate::agent!(@entry $setup);
    };
    ($($mixin:ty),+ $(,)?) => {
        $crate::agent!(@entry |agent: &mut $crate::agent::AgentBuilder| -> $crate::Result<()> {
            $(agent.add::<$mixin>()?;)+
            ::core::result::Result::Ok(())
        });
    };
    (@entry $setup:expr) => {
        /// JVMTI entry point for `-agentpath`.
        ///
        /// # Safety
        ///
        /// Called by the JVM.
        #[unsafe(no_mangle)]
        #[allow(unsafe_code)]
        pub unsafe extern "system" fn Agent_OnLoad(
            vm: *mut $crate::jni::sys::JavaVM,
            options: *mut ::core::ffi::c_char,
            _reserved: *mut ::core::ffi::c_void,
        ) -> $crate::jni::sys::jint {
            unsafe { $crate::agent::on_load(vm, options, $setup) }
        }

        /// JVMTI entry point for attaching to a running JVM.
        ///
        /// # Safety
        ///
        /// Called by the JVM.
        #[unsafe(no_mangle)]
        #[allow(unsafe_code)]
        pub unsafe extern "system" fn Agent_OnAttach(
            vm: *mut $crate::jni::sys::JavaVM,
            options: *mut ::core::ffi::c_char,
            _reserved: *mut ::core::ffi::c_void,
        ) -> $crate::jni::sys::jint {
            unsafe { $crate::agent::on_attach(vm, options, $setup) }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The only test of this binary that starts a JVM: a process gets one.
    #[test]
    fn exceptions_and_loaders_as_text() {
        let args = jni::InitArgsBuilder::new().build().unwrap();
        let vm = match jni::JavaVM::new(args) {
            Ok(vm) => vm,
            Err(e) => {
                eprintln!("skipping: no JVM ({e})");
                return;
            }
        };
        vm.attach_current_thread(|env| -> Result<()> {
            assert_eq!(take_exception(env), None);
            let class = jni_str!("java/lang/IllegalStateException");
            let _ = env.throw_new(class, jni_str!("told by the test"));
            let trace = take_exception(env).unwrap();
            assert_eq!(trace, "java.lang.IllegalStateException: told by the test");
            assert!(!env.exception_check());
            // With the frames of the Java code that threw.
            let _ = env.call_static_method(
                jni_str!("java/lang/Integer"),
                jni_str!("parseInt"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[JValue::Object(&JObject::null())],
            );
            let trace = take_exception(env).unwrap();
            assert!(trace.contains("java.lang.Integer.parseInt("), "{trace}");

            assert_eq!(describe_loader(env, &JObject::null()), None);
            let loader = env
                .call_static_method(
                    jni_str!("java/lang/ClassLoader"),
                    jni_str!("getSystemClassLoader"),
                    jni_sig!("()Ljava/lang/ClassLoader;"),
                    &[],
                )?
                .l()?;
            let loader = describe_loader(env, &loader).unwrap();
            assert!(loader.contains("AppClassLoader@"), "{loader}");
            Ok(())
        })
        .unwrap();
    }
}
