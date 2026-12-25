//! The library as a **mod**: its modules register their mixins when the
//! library loads (before any JVM is known), and the host later hands the
//! JVM over with `mod_start(JavaVM*)`, which installs them.
//!
//! ```text
//! dlopen("libpatchit_agent_example.so")   -> on_load(): modules register
//! mod_start(vm)                            -> AgentBuilder::install_raw(vm)
//! mod_dump("dir")                          -> every patched class, as files
//! ```

use std::ffi::{CStr, c_char, c_void};
use std::sync::Mutex;

use patchit::Result;
use patchit::agent::{AgentBuilder, Init};
use patchit::jni::sys::{JavaVM, jint};

use crate::{GameMixin, LateMixin, init_logs, shop_transform, write_classes};

/// The mod's modules. Each registers what it patches.
pub mod modules {
    use super::*;

    /// Gameplay: the `Game` mixin and the hand-written `Shop` transform.
    pub mod game {
        use super::*;

        pub fn register(patches: &mut AgentBuilder) -> Result<()> {
            patches.add::<GameMixin>()?;
            shop_transform(patches);
            Ok(())
        }
    }

    /// Content loaded later: the `Late` mixin.
    pub mod late {
        use super::*;

        pub fn register(patches: &mut AgentBuilder) -> Result<()> {
            patches.add::<LateMixin>()?;
            Ok(())
        }
    }

    /// Every module, in order.
    pub fn register_all(patches: &mut AgentBuilder) -> Result<()> {
        game::register(patches)?;
        late::register(patches)?;
        Ok(())
    }
}

/// The patches the modules registered, waiting for the JVM (or the
/// registration error).
static PATCHES: Mutex<Option<std::result::Result<AgentBuilder, String>>> = Mutex::new(None);

/// Runs when the library is loaded: module initialization. Touches no JVM.
///
/// (Mixins are added by type here: `add_all()` would read a registry that
/// is itself filled by load-time constructors, in no set order.)
#[ctor::ctor(unsafe)]
fn on_load() {
    let mut patches = AgentBuilder::new();
    patches.keep_class_dumps();
    let r = modules::register_all(&mut patches).map(|()| patches);
    *PATCHES.lock().unwrap() = Some(r.map_err(|e| e.to_string()));
}

/// Takes the registered patches (once) and installs them in `vm`.
///
/// # Safety
///
/// `vm` is a live JVM.
pub unsafe fn start(vm: *mut JavaVM) -> Result<Init> {
    init_logs(true);
    let patches = PATCHES
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| patchit::Error::msg("the mod is already started"))?
        .map_err(|e| patchit::Error::msg(format!("module initialization failed: {e}")))?;
    // Safety: see above.
    unsafe { patches.install_raw(vm) }
}

/// `jint mod_start(JavaVM *vm, void *reserved)`: the host passes the JVM.
/// 0 on success.
///
/// # Safety
///
/// `vm` is a live JVM.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn mod_start(vm: *mut JavaVM, _reserved: *mut c_void) -> jint {
    // Safety: see above.
    match unsafe { start(vm) } {
        Ok(_) => 0,
        Err(e) => {
            tracing::error!("cannot start: {e}");
            1
        }
    }
}

/// `jint mod_dump(const char *dir)`: writes every class patched so far
/// under `dir`. Returns how many, -1 on failure.
///
/// # Safety
///
/// `dir` is a NUL terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn mod_dump(dir: *const c_char) -> jint {
    // Safety: see above.
    let dir = unsafe { CStr::from_ptr(dir) }.to_string_lossy();
    let classes = patchit::agent::class_dumps();
    for c in &classes {
        if let Err(e) = write_classes(c, dir.as_ref().as_ref()) {
            tracing::error!("cannot dump {}: {e}", c.name);
            return -1;
        }
    }
    classes.len() as jint
}
