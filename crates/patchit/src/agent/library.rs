//! Library mode: host code loads the `cdylib` itself and hands it the JVM.
//!
//! See [`init`] and [`library!`](macro@crate::library).

use std::ffi::{c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

use jni::Env;
use jni::sys::jint;

use super::{
    Agent, AgentBuilder, LoadMode, LogLevel, c_options, error, running, start, start_with, with_env,
};
use crate::error::Error;
use crate::error::Result;

/// Serializes starting the agent, so that two hosts (or a host and
/// `Agent_OnAttach`) racing to start it run one setup.
pub(super) static START: Mutex<()> = Mutex::new(());

/// What [`init`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Init {
    /// `true` if this call started the agent (ran the setup); `false` if
    /// it already ran (an earlier `init`, `-agentpath` or attach) and this
    /// call only retransformed the targets again.
    pub started: bool,
    /// Loaded classes retransformed by this call. Classes loaded later
    /// are patched as they load.
    pub retransformed: usize,
}

/// Starts the agent from host code, with the JVM of `env`: the library
/// mode. Use it when the `cdylib` is not loaded by the JVM as an agent
/// (`-agentpath`, `jcmd`) but by a host that already has the JVM, e.g. a
/// Java class calling a `native` method after `System.load`, or a launcher
/// that created the JVM through the invocation API.
///
/// `setup` is called once, as for [`agent!`](macro@crate::agent), and can
/// use whatever the host passed (a Java object, a loader, settings):
///
/// ```ignore
/// // Java: static native void init(String options, Config cfg);
/// #[unsafe(no_mangle)]
/// pub extern "system" fn Java_demo_Host_init<'local>(
///     mut env: EnvUnowned<'local>,
///     _class: JClass<'local>,
///     options: JString<'local>,
///     cfg: JObject<'local>,
/// ) {
///     env.with_env(|env| -> patchit::Result<()> {
///         let options = options.to_string();
///         patchit::agent::init(env, &options, |agent| {
///             agent.add_all()?;
///             let editor = env.get_field(&cfg, jni_str!("editor"), jni_sig!("Z"))?.z()?;
///             // ...
///             Ok(())
///         })?;
///         Ok(())
///     })
///     .resolve::<ThrowRuntimeExAndDefault>()
/// }
/// ```
///
/// After the agent is running, later calls do not run `setup` again
/// (there is one agent per process) and only retransform the targets, as
/// attaching a second time does.
///
/// Call it on a thread attached to the JVM, once the JVM runs (not from
/// `JNI_OnLoad` of a library loaded while the JVM starts, and on Windows
/// never from `DllMain`: start a thread for it).
pub fn init<F>(env: &mut Env<'_>, options: &str, setup: F) -> Result<Init>
where
    F: FnOnce(&mut AgentBuilder) -> Result<()>,
{
    init_with(env, options.to_owned(), std::ptr::null_mut(), setup)
}

fn init_with<F>(env: &mut Env<'_>, options: String, context: *mut c_void, setup: F) -> Result<Init>
where
    F: FnOnce(&mut AgentBuilder) -> Result<()>,
{
    let (agent, started) = {
        let _g = START.lock().unwrap_or_else(|e| e.into_inner());
        match running() {
            Some(a) => (a.usable()?, false),
            None => {
                let vm = env.get_java_vm()?;
                (
                    start(vm.get_raw(), options, LoadMode::Library, context, setup)?,
                    true,
                )
            }
        }
    };
    finish(&agent, env, started)
}

fn finish(agent: &Agent, env: &mut Env<'_>, started: bool) -> Result<Init> {
    let retransformed = agent.retransform_loaded(env)?;
    if agent.log >= LogLevel::Verbose {
        eprintln!("[patchit] retransformed {retransformed} loaded class(es)");
    }
    Ok(Init {
        started,
        retransformed,
    })
}

// Safety: the only field that is not `Send` is `context`, an opaque
// pointer of the host's that patchit never dereferences (only hands back
// to the setup, see `AgentBuilder::context`).
unsafe impl Send for AgentBuilder {}

impl AgentBuilder {
    /// Starts patching with these mixins and transforms in the JVM `vm`:
    /// the library mode, for a mod that filled the builder itself (see
    /// [`AgentBuilder::new`]) and now has the JVM. Attaches the calling
    /// thread if needed.
    ///
    /// Classes already loaded are retransformed, classes loaded later are
    /// patched as they load, as with an attached agent.
    ///
    /// There is one agent per process: if one already runs (an earlier
    /// `install`, [`init`], `-agentpath`, attach), this is an error and
    /// nothing changes. Call it on a thread that may run Java code, once
    /// the JVM runs: on Windows never inside `DllMain`; start a thread
    /// there and install from it.
    pub fn install(self, vm: &jni::JavaVM) -> Result<Init> {
        vm.attach_current_thread_for_scope(|env| self.install_env(env))
    }

    /// [`install`](Self::install) with a raw `JavaVM*`, e.g. from a host
    /// written in C or another `jni` version.
    ///
    /// # Safety
    ///
    /// `vm` is a live JVM.
    pub unsafe fn install_raw(self, vm: *mut jni::sys::JavaVM) -> Result<Init> {
        if vm.is_null() {
            return Err(Error::msg("the JavaVM is null"));
        }
        // Safety: see above.
        let vm = unsafe { jni::JavaVM::from_raw(vm) };
        self.install(&vm)
    }

    /// [`install`](Self::install) with the calling thread's [`Env`], e.g.
    /// inside a native method.
    pub fn install_env(mut self, env: &mut Env<'_>) -> Result<Init> {
        let agent = {
            let _g = START.lock().unwrap_or_else(|e| e.into_inner());
            if running().is_some() {
                return Err(Error::msg("patchit is already running in this process"));
            }
            let vm = env.get_java_vm()?;
            self.mode = LoadMode::Library;
            // Safety: the JVM of a live `Env`.
            unsafe { start_with(vm.get_raw(), self)? }
        };
        finish(&agent, env, true)
    }
}

/// `patchit_init`. Called by [`library!`](macro@crate::library).
///
/// # Safety
///
/// `vm` is a live JVM, `options` null or a NUL terminated string.
#[doc(hidden)]
pub unsafe fn init_vm(
    vm: *mut jni::sys::JavaVM,
    options: *const c_char,
    context: *mut c_void,
    setup: fn(&mut AgentBuilder) -> Result<()>,
) -> jint {
    if vm.is_null() {
        error("patchit_init: the JavaVM is null");
        return -1;
    }
    // Safety: see above.
    let options = unsafe { c_options(options) };
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<Init> {
        // Safety: the host passed a live JVM.
        let jvm = unsafe { jni::JavaVM::from_raw(vm) };
        jvm.attach_current_thread_for_scope(|env| init_with(env, options, context, setup))
    }));
    match r {
        Ok(Ok(_)) => 0,
        Ok(Err(e)) => {
            error(format!("cannot initialize: {e}"));
            1
        }
        Err(_) => {
            error("cannot initialize: panicked");
            1
        }
    }
}

/// `patchit_init_env`. Called by [`library!`](macro@crate::library).
///
/// # Safety
///
/// `env` is the JNI environment of the current thread, `options` null or
/// a NUL terminated string.
#[doc(hidden)]
pub unsafe fn init_env(
    env: *mut jni::sys::JNIEnv,
    options: *const c_char,
    context: *mut c_void,
    setup: fn(&mut AgentBuilder) -> Result<()>,
) -> jint {
    if env.is_null() {
        error("patchit_init_env: the JNIEnv is null");
        return -1;
    }
    // Safety: see above.
    let options = unsafe { c_options(options) };
    // Safety: the host's JNIEnv of this thread. `with_env` catches panics
    // and prints errors.
    let r = unsafe {
        with_env(env, "cannot initialize", |env| {
            init_with(env, options, context, setup)
        })
    };
    match r {
        Some(_) => 0,
        None => 1,
    }
}

/// Declares C entry points that host code calls after loading the
/// `cdylib` (`dlopen`/`LoadLibrary`, `System.load`, an injector...), to
/// start the agent with a JVM it already has: the library mode. Same
/// forms as [`agent!`](macro@crate::agent), and both can be in one library.
///
/// ```ignore
/// patchit::library!();                       // every #[mixin] of the binary
/// patchit::library!(GameMixin, HudMixin);    // these mixins
/// patchit::library!(setup = my_setup);       // fn my_setup(&mut AgentBuilder) -> patchit::Result<()>
/// ```
///
/// The exports, in C:
///
/// ```c
/// /* With the JavaVM: attaches the calling thread if needed. */
/// jint patchit_init(JavaVM *vm, const char *options, void *context);
/// /* With the JNIEnv of the calling thread (e.g. inside a native method). */
/// jint patchit_init_env(JNIEnv *env, const char *options, void *context);
/// /* Removes the patches; after 0 the library can be unloaded. */
/// jint patchit_unhook(jint timeout_ms);
/// ```
///
/// `patchit_unhook` is [`unhook_timeout`](super::unhook_timeout) (negative:
/// the default time). All return `0` on success, non-zero on failure (the error is printed
/// to stderr). `options` (may be null) is read like an agent's options
/// ([`AgentBuilder::option`]); `context` (may be null) is passed to the
/// setup as [`AgentBuilder::context`]. Calling again once the agent runs
/// retransforms the targets without running the setup again.
///
/// For other signatures (a Java `native` method that passes objects, ...)
/// write the export by hand and call [`init`].
#[macro_export]
macro_rules! library {
    () => {
        $crate::library!(@entry |agent: &mut $crate::agent::AgentBuilder| -> $crate::Result<()> {
            agent.add_all()?;
            ::core::result::Result::Ok(())
        });
    };
    (setup = $setup:path $(,)?) => {
        $crate::library!(@entry $setup);
    };
    ($($mixin:ty),+ $(,)?) => {
        $crate::library!(@entry |agent: &mut $crate::agent::AgentBuilder| -> $crate::Result<()> {
            $(agent.add::<$mixin>()?;)+
            ::core::result::Result::Ok(())
        });
    };
    (@entry $setup:expr) => {
        /// Starts the patches with a JVM the host already has. Returns 0 on
        /// success.
        ///
        /// # Safety
        ///
        /// `vm` is a live JVM; `options` is null or a NUL terminated
        /// string.
        #[unsafe(no_mangle)]
        #[allow(unsafe_code)]
        pub unsafe extern "system" fn patchit_init(
            vm: *mut $crate::jni::sys::JavaVM,
            options: *const ::core::ffi::c_char,
            context: *mut ::core::ffi::c_void,
        ) -> $crate::jni::sys::jint {
            unsafe { $crate::agent::__library::init_vm(vm, options, context, $setup) }
        }

        /// Starts the patches with the calling thread's JNIEnv. Returns 0
        /// on success.
        ///
        /// # Safety
        ///
        /// `env` is the JNI environment of the calling thread; `options`
        /// is null or a NUL terminated string.
        #[unsafe(no_mangle)]
        #[allow(unsafe_code)]
        pub unsafe extern "system" fn patchit_init_env(
            env: *mut $crate::jni::sys::JNIEnv,
            options: *const ::core::ffi::c_char,
            context: *mut ::core::ffi::c_void,
        ) -> $crate::jni::sys::jint {
            unsafe { $crate::agent::__library::init_env(env, options, context, $setup) }
        }

        /// Removes the patches, waiting up to `timeout_ms` for running
        /// code (negative: the default). After 0 the library can be
        /// unloaded, otherwise it must stay.
        #[unsafe(no_mangle)]
        #[allow(unsafe_code)]
        pub extern "system" fn patchit_unhook(
            timeout_ms: $crate::jni::sys::jint,
        ) -> $crate::jni::sys::jint {
            $crate::agent::__library::unhook_c(timeout_ms)
        }
    };
}
