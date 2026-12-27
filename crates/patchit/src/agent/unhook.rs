//! Taking the patches out of a running JVM: [`unhook`].

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use jni::objects::{JClass, JObject, JString};
use jni::strings::JNIString;
use jni::sys::{jclass, jint, jmethodID};
use jni::{Env, jni_sig, jni_str};

use super::sys::{self, EventCallbacks, JvmtiError};
use super::{Agent, CALLBACKS, leftover, library, running, set_running};
use crate::binding;
use crate::error::{Error, Result};

/// How long [`unhook`] waits for code that still needs the library.
pub const UNHOOK_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a class that was being loaded when [`unhook`] started may take
/// to show up.
const LOADING: Duration = Duration::from_secs(1);

/// For the few instructions of a callback or handler before it is counted,
/// and after.
const GRACE: Duration = Duration::from_millis(50);

/// What [`unhook`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unhooked {
    /// Loaded classes that got their own code back.
    pub restored: usize,
}

/// Removes every patch from the running JVM and lets go of it, so that the
/// library can be unloaded.
///
/// ```ignore
/// // On a thread of the mod (not in a handler):
/// patchit::agent::unhook()?;
/// // Now FreeLibrary/dlclose is safe, once the mod's own threads ended.
/// ```
///
/// 1. All target classes get their original code back. Classes loaded from
///    now on are not patched.
/// 2. It waits until no thread is in a handler, or in a patched method that
///    was called before (it goes on running the patched code until it
///    returns).
/// 3. The natives are unbound, the JVMTI events are turned off, and the
///    values of `#[unique]` fields in the side table are dropped.
///
/// It waits up to [`UNHOOK_TIMEOUT`], see [`unhook_timeout`]. Returns
/// `restored: 0` if no agent runs.
///
/// **After an error the library must stay loaded.** The error names what
/// still needs it. The classes that could be restored are, and nothing is
/// patched any more, so `unhook` can be called again later to finish.
///
/// What it cannot do:
///
/// * Undo what handlers did to the state of the program.
/// * Take members away from a class that was patched while it was loaded:
///   natives of the handlers and unique fields stay, unused. The JVM does
///   not allow it. Another JVMTI agent that retransforms such a class later
///   gets an error from the JVM, unless patchit runs again.
/// * Stop threads the mod started. End them before the library is unloaded.
///   Those that used [`JavaVM::attach_current_thread`](jni::JavaVM::attach_current_thread)
///   and still run must end too, even if they belong to the host: they call
///   the library when they end (`attach_current_thread_for_scope` does
///   not).
/// * Stop the `tracing` subscriber. End its threads too. On Linux,
///   thread-locals with destructors, which `tracing_subscriber::fmt` leaves
///   in every thread that logged, keep the library mapped after `dlclose`
///   until those threads end.
/// * See virtual threads that wait inside a patched method. When such a
///   method goes on and calls a handler, it gets an `UnsatisfiedLinkError`.
///
/// Afterwards patchit can be started again, by this library or by a new
/// build of it.
///
/// Call it on a thread that may run Java code, on Windows never in
/// `DllMain`. In a handler it is an error: the handler would wait for
/// itself. Start a thread there (or use `unload` on Windows).
pub fn unhook() -> Result<Unhooked> {
    unhook_timeout(UNHOOK_TIMEOUT)
}

/// [`unhook`], waiting up to `timeout` for running code.
pub fn unhook_timeout(timeout: Duration) -> Result<Unhooked> {
    if binding::in_handler() {
        return Err(Error::msg(
            "unhook was called in a handler, which has to return first; \
             call it on another thread",
        ));
    }
    let _g = library::START.lock().unwrap_or_else(|e| e.into_inner());
    let Some(agent) = running() else {
        return Ok(Unhooked { restored: 0 });
    };
    let deadline = Instant::now() + timeout;
    let vm = agent.vm.clone();
    // Not attached for good: this thread may outlive the library. The agent
    // moves in, so that its JNI references are deleted while attached.
    let restored = vm.attach_current_thread_for_scope(move |env| agent.remove(env, deadline))?;
    Ok(Unhooked { restored })
}

fn jvmti_err(what: &'static str) -> impl Fn(JvmtiError) -> Error {
    move |e| Error::msg(format!("{what}: {e}"))
}

/// Waits a little longer each time.
struct Backoff(Duration);

impl Backoff {
    fn new() -> Self {
        Backoff(Duration::from_millis(1))
    }

    fn wait(&mut self) {
        std::thread::sleep(self.0);
        self.0 = (self.0 * 2).min(Duration::from_millis(50));
    }
}

fn wait_until(deadline: Instant, what: &str, done: impl Fn() -> bool) -> Result<()> {
    let mut backoff = Backoff::new();
    while !done() {
        if Instant::now() >= deadline {
            return Err(Error::msg(format!("{what}; the library must stay loaded")));
        }
        backoff.wait();
    }
    Ok(())
}

impl Agent {
    fn remove(&self, env: &mut Env<'_>, deadline: Instant) -> Result<usize> {
        // Otherwise only the wait below is left from last time: without our
        // hook, classes cannot be restored again.
        if !self.detached.load(Ordering::SeqCst) {
            self.removing.store(true, Ordering::SeqCst);
            // Those that started before still patch.
            wait_until(deadline, "a class is still being patched", || {
                self.patching.load(Ordering::SeqCst) == 0
            })?;
            let restored = self.restore(env)?;
            self.restored.store(restored, Ordering::SeqCst);
            // From here on only calls that began earlier run patched code.
            self.wait_for_code(env, deadline)?;
            self.unbind(env)?;
            // Virtual threads do not show up among the stacks.
            wait_until(deadline, "a handler is still running", || {
                !binding::any_active()
            })?;
            self.keep_leftovers(env)?;

            self.detached.store(true, Ordering::SeqCst);
            for ev in [
                sys::JVMTI_EVENT_CLASS_FILE_LOAD_HOOK,
                sys::JVMTI_EVENT_CLASS_PREPARE,
                sys::JVMTI_EVENT_VM_DEATH,
                sys::JVMTI_EVENT_VM_INIT,
            ] {
                self.jvmti
                    .set_event_mode(false, ev)
                    .map_err(jvmti_err("SetEventNotificationMode"))?;
            }
            self.jvmti
                .set_event_callbacks(&EventCallbacks::none())
                .map_err(jvmti_err("SetEventCallbacks"))?;
            crate::unique::detach();
        }
        std::thread::sleep(GRACE);
        wait_until(deadline, "a JVMTI callback is still running", || {
            CALLBACKS.load(Ordering::SeqCst) == 0 && !binding::any_active()
        })?;
        std::thread::sleep(GRACE);
        // The environment stays, without events: HotSpot (seen with JDK 21)
        // corrupts its memory when two environments are disposed of while
        // other threads load classes, and `unique` has the second one.
        let restored = self.restored.load(Ordering::SeqCst);
        tracing::info!("unhooked: {restored} class(es) restored");
        set_running(None);
        Ok(restored)
    }

    /// Gives the loaded targets their own code back.
    fn restore(&self, env: &mut Env<'_>) -> Result<usize> {
        let started = Instant::now();
        let mut backoff = Backoff::new();
        let mut restored = 0;
        let mut first = true;
        for d in self.defined.lock().unwrap().iter_mut() {
            // Again after an error: all of them.
            d.restored = false;
        }
        loop {
            restored += env.with_local_frame(16, |env| self.restore_loaded(env, first))?;
            first = false;
            // A class can be between our hook and the list of loaded ones.
            let missing: Vec<String> = {
                let mut defined = self.defined.lock().unwrap();
                defined.retain(|d| match &d.loader {
                    Some(l) => !l.is_garbage_collected(env).unwrap_or(true),
                    None => true,
                });
                let missing = defined.iter().filter(|d| !d.restored);
                missing.map(|d| d.name.clone()).collect()
            };
            if missing.is_empty() {
                return Ok(restored);
            }
            if started.elapsed() > LOADING {
                // The JVM refused the class after we patched it.
                tracing::debug!("never defined: {}", missing.join(", "));
                return Ok(restored);
            }
            backoff.wait();
        }
    }

    /// Restores the classes that are loaded now; not the `first` time, only
    /// those that were missing.
    fn restore_loaded(&self, env: &mut Env<'_>, first: bool) -> Result<usize> {
        let mut targets: Vec<(String, jclass)> = Vec::new();
        for c in self
            .jvmti
            .loaded_classes()
            .map_err(jvmti_err("GetLoadedClasses"))?
        {
            let Ok(sig) = self.jvmti.class_signature(c) else {
                continue;
            };
            let Some(name) = sig.strip_prefix('L').and_then(|s| s.strip_suffix(';')) else {
                continue;
            };
            if !self.is_target(name) || !self.jvmti.is_modifiable_class(c).unwrap_or(false) {
                continue;
            }
            let loader = self
                .jvmti
                .class_loader(c)
                .map_err(jvmti_err("GetClassLoader"))?;
            // Safety: a local reference from JVMTI.
            let loader = unsafe { JObject::from_raw(env, loader) };
            let missing = {
                let defined = self.defined.lock().unwrap();
                defined
                    .iter()
                    .any(|d| !d.restored && d.is(env, name, &loader))
            };
            // Only what we patched. Classes loaded since `removing` was set
            // are as they should be.
            let changed = first && {
                let changed = self.changed.lock().unwrap();
                // Safety: a local reference from JVMTI.
                let class = unsafe { JClass::from_raw(env, c) };
                let found = changed
                    .iter()
                    .any(|w| env.is_same_object(w, &class).unwrap_or(false));
                let _ = class.into_raw();
                found
            };
            if changed || missing {
                targets.push((name.to_owned(), c));
            }
        }
        if targets.is_empty() {
            return Ok(0);
        }
        let classes: Vec<jclass> = targets.iter().map(|(_, c)| *c).collect();
        let mut failed = Vec::new();
        if self.jvmti.retransform_classes(&classes).is_err() {
            // One at a time, to tell which one failed.
            for (name, c) in &targets {
                if let Err(e) = self.jvmti.retransform_classes(&[*c]) {
                    failed.push(format!("{name}: {e}"));
                }
            }
        }
        if !failed.is_empty() {
            return Err(Error::msg(format!(
                "cannot restore {}; the library must stay loaded",
                failed.join(", ")
            )));
        }
        for (name, c) in &targets {
            let loader = self
                .jvmti
                .class_loader(*c)
                .map_err(jvmti_err("GetClassLoader"))?;
            // Safety: a local reference from JVMTI.
            let loader = unsafe { JObject::from_raw(env, loader) };
            for d in self.defined.lock().unwrap().iter_mut() {
                if !d.restored && d.is(env, name, &loader) {
                    d.restored = true;
                }
            }
        }
        Ok(targets.len())
    }

    /// Waits until no thread runs code that can call the library.
    fn wait_for_code(&self, env: &mut Env<'_>, deadline: Instant) -> Result<()> {
        let mut backoff = Backoff::new();
        loop {
            let late = Instant::now() >= deadline;
            let running = env.with_local_frame(16, |env| self.running_code(env, late))?;
            match running {
                None if !binding::any_active() => return Ok(()),
                None if late => {
                    return Err(Error::msg(
                        "a handler is still running; the library must stay loaded",
                    ));
                }
                Some(what) if late => {
                    return Err(Error::msg(format!(
                        "still running: {what}; the library must stay loaded"
                    )));
                }
                _ => backoff.wait(),
            }
        }
    }

    /// The threads in a patched method or a handler, if any; `names`: which
    /// ones.
    ///
    /// The JVM takes the stacks at a safepoint, and a native method is on
    /// the stack until its code has returned to the JVM. So a thread that is
    /// not listed is not in a handler, not even in its last instruction.
    fn running_code(&self, env: &mut Env<'_>, names: bool) -> Result<Option<String>> {
        let natives: HashSet<(String, String)> = {
            let bound = self.bound.lock().unwrap();
            let all = bound.iter().flat_map(|b| &b.natives);
            all.map(|n| (n.class.clone(), n.name.clone())).collect()
        };
        let mut known: HashMap<jmethodID, Option<String>> = HashMap::new();
        let mut found = Vec::new();
        for (thread, frames) in self
            .jvmti
            .all_stacks()
            .map_err(jvmti_err("GetAllStackTraces"))?
        {
            let hit = frames.into_iter().find_map(|m| {
                known
                    .entry(m)
                    .or_insert_with(|| self.ours(m, &natives))
                    .clone()
            });
            let Some(method) = hit else { continue };
            if !names {
                return Ok(Some(method));
            }
            // Safety: a local reference from JVMTI.
            let thread = unsafe { JObject::from_raw(env, thread) };
            found.push(format!("{method} in {}", thread_name(env, &thread)));
        }
        Ok((!found.is_empty()).then(|| found.join(", ")))
    }

    /// `Class.method` if this is a replaced version of a method of a target,
    /// or a handler.
    fn ours(&self, method: jmethodID, natives: &HashSet<(String, String)>) -> Option<String> {
        // Errors: the class is gone.
        let class = self.jvmti.method_class(method).ok()?;
        let sig = self.jvmti.class_signature(class).ok()?;
        let class = sig.strip_prefix('L')?.strip_suffix(';')?.to_owned();
        let target = self.is_target(&class);
        if !target && !natives.iter().any(|(c, _)| *c == class) {
            return None;
        }
        let (name, desc) = self.jvmti.method_name(method).ok()?;
        let text = format!("{class}.{name}{desc}");
        if target && self.jvmti.is_method_obsolete(method).unwrap_or(true) {
            return Some(text);
        }
        natives.contains(&(class, name)).then_some(text)
    }

    /// Takes the handlers' addresses out of the JVM.
    fn unbind(&self, env: &mut Env<'_>) -> Result<()> {
        let bound = std::mem::take(&mut *self.bound.lock().unwrap());
        for b in &bound {
            env.with_local_frame(4, |env| -> Result<()> {
                let class = env.new_local_ref(&b.class)?;
                if class.is_null() {
                    return Ok(());
                }
                // Only ours: `UnregisterNatives` would also unbind natives
                // the class has itself.
                for n in &b.natives {
                    let (name, desc) = (
                        JNIString::from(n.name.as_str()),
                        JNIString::from(n.desc.as_str()),
                    );
                    // Safety: null unbinds the method, whose next call throws
                    // `UnsatisfiedLinkError`.
                    unsafe {
                        let m =
                            jni::NativeMethod::from_raw_parts(&name, &desc, std::ptr::null_mut());
                        env.register_native_methods(&class as &JClass<'_>, &[m])?;
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Records what the classes keep, for whoever patches them next.
    fn keep_leftovers(&self, env: &mut Env<'_>) -> Result<()> {
        let bridges = self.bridges.lock().unwrap().values().copied().max();
        if let Some(n) = bridges {
            leftover::set_bridges(env, n)?;
        }
        for d in self.defined.lock().unwrap().iter() {
            env.with_local_frame(4, |env| -> Result<()> {
                let loader = match &d.loader {
                    None => JObject::null(),
                    Some(l) => match env.new_local_ref(l)? {
                        l if l.is_null() => return Ok(()),
                        l => l,
                    },
                };
                leftover::write(env, &loader, &d.name, &d.extras)
            })?;
        }
        Ok(())
    }
}

fn thread_name(env: &mut Env<'_>, thread: &JObject<'_>) -> String {
    let name = env
        .call_method(
            thread,
            jni_str!("getName"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )
        .and_then(|n| n.l())
        .and_then(|n| env.cast_local::<JString>(n));
    match name {
        Ok(n) => format!("thread \"{n}\""),
        Err(_) => {
            env.exception_clear();
            "a thread".to_owned()
        }
    }
}

/// `patchit_unhook`. Called by [`library!`](macro@crate::library).
#[doc(hidden)]
pub fn unhook_c(timeout_ms: jint) -> jint {
    let timeout = match u64::try_from(timeout_ms) {
        Ok(ms) => Duration::from_millis(ms),
        Err(_) => UNHOOK_TIMEOUT,
    };
    match catch_unwind(AssertUnwindSafe(|| unhook_timeout(timeout))) {
        Ok(Ok(_)) => 0,
        Ok(Err(e)) => {
            tracing::error!("cannot unhook: {e}");
            1
        }
        Err(_) => {
            tracing::error!("cannot unhook: panicked");
            1
        }
    }
}

/// [`unhook`], then unload this DLL (`FreeLibraryAndExitThread`), all on a
/// new thread. For a mod that was injected and has no host to unload it.
/// Can be called anywhere, also in a handler, and returns at once.
///
/// `before` runs first on the new thread: end the mod's own threads and
/// close its windows and hooks there. If `unhook` fails, the error is
/// logged and the DLL stays loaded; `unload` can be called again.
///
/// It takes back one `LoadLibrary`. The DLL stays loaded as long as others
/// hold it.
///
/// # Safety
///
/// Once `before` has returned, nothing but patchit may run code of this DLL
/// or keep pointers into it: no other threads, callbacks, or hooks. The DLL
/// must have been loaded with `LoadLibrary` or manually by an injector that
/// registered it with Windows, not by the JVM (`-agentpath`, attach,
/// `System.load`), which would go on using it.
#[cfg(windows)]
pub unsafe fn unload(timeout: Duration, before: impl FnOnce() + Send + 'static) -> Result<()> {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleExW(flags: u32, address: *const c_void, module: *mut *mut c_void) -> i32;
        fn FreeLibraryAndExitThread(module: *mut c_void, code: u32) -> !;
    }
    const FROM_ADDRESS: u32 = 4;
    const UNCHANGED_REFCOUNT: u32 = 2;

    if running().is_some_and(|a| a.mode != super::LoadMode::Library) {
        return Err(Error::msg(
            "the JVM loaded this library as an agent and keeps it; use unhook",
        ));
    }
    let mut module = std::ptr::null_mut();
    // Safety: an address in this DLL.
    let ok = unsafe {
        GetModuleHandleExW(
            FROM_ADDRESS | UNCHANGED_REFCOUNT,
            (&raw const CALLBACKS).cast(),
            &mut module,
        )
    };
    if ok == 0 {
        return Err(Error::msg("Windows does not know this DLL as a module"));
    }
    let module = module as usize;
    std::thread::Builder::new()
        .name("patchit-unload".into())
        .spawn(move || {
            let r = catch_unwind(AssertUnwindSafe(|| {
                before();
                unhook_timeout(timeout)
            }));
            match r {
                // Safety: nothing uses the DLL any more; this thread ends in
                // the system's code.
                Ok(Ok(_)) => unsafe { FreeLibraryAndExitThread(module as *mut c_void, 0) },
                Ok(Err(e)) => tracing::error!("cannot unload: {e}"),
                Err(_) => tracing::error!("cannot unload: panicked"),
            }
        })
        .map_err(|e| Error::msg(format!("cannot start a thread: {e}")))?;
    Ok(())
}
