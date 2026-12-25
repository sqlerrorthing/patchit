//! The library as a mod: its modules register their mixins when the
//! library is loaded, then the host passes the JVM with `mod_start(vm)`.
//! The test is the host: a JVM from the invocation API and `dlopen`.

use std::ffi::{CString, c_char, c_void};

use jni::objects::{JString, JValue};
use jni::sys::{JavaVM as RawVm, jint};
use jni::{Env, InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str};

mod common;

use common::*;

type ModStart = unsafe extern "system" fn(*mut RawVm, *mut c_void) -> jint;
type ModDump = unsafe extern "system" fn(*const c_char) -> jint;

/// `demo.Main.describe(tag, late)`.
fn describe(env: &mut Env<'_>, tag: &str, late: bool) -> jni::errors::Result<String> {
    let class = env.find_class(jni_str!("demo/Main"))?;
    let tag = env.new_string(tag)?;
    let r = env
        .call_static_method(
            &class,
            jni_str!("describe"),
            jni_sig!("(Ljava/lang/String;Z)Ljava/lang/String;"),
            &[JValue::Object(&tag), JValue::Bool(late)],
        )?
        .l()?;
    // Safety: describe returns a String.
    let s = unsafe { JString::from_raw(env, r.into_raw()) };
    Ok(s.mutf8_chars(env)?.to_string())
}

#[test]
fn mod_registers_on_load_and_installs_with_the_jvm() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "mod-host");
    let args = InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option("-Xverify:all")
        .option("-Xcheck:jni")
        .option(format!("-Djava.class.path={}", classes.display()))
        .build()
        .unwrap();
    let vm = JavaVM::new(args).unwrap();
    let before = vm
        .attach_current_thread(|env| describe(env, "before", false))
        .unwrap();
    assert_eq!(before, format!("before {UNPATCHED}"));

    // Loading the library runs the modules' registration.
    // Safety: the library is this crate's cdylib.
    let lib = unsafe { libloading::Library::new(agent_lib()) }.unwrap();
    let start: libloading::Symbol<ModStart> = unsafe { lib.get(b"mod_start\0") }.unwrap();

    // Not on a JVM thread: `install_raw` attaches this one.
    let raw = vm.get_raw() as usize;
    let f: ModStart = *start;
    let r = std::thread::spawn(move || unsafe { f(raw as *mut RawVm, std::ptr::null_mut()) })
        .join()
        .unwrap();
    assert_eq!(r, 0);
    let after = vm
        .attach_current_thread(|env| describe(env, "after", true))
        .unwrap();
    assert_eq!(after, format!("after {PATCHED}"));

    // Every class patched so far, when the host asks for it.
    let dump: libloading::Symbol<ModDump> = unsafe { lib.get(b"mod_dump\0") }.unwrap();
    let dir = classes.join("dump");
    let path = CString::new(dir.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { dump(path.as_ptr()) }, 3);
    for class in ["demo/Game", "demo/Late", "demo/Shop"] {
        let patched = class_file(&dir.join("patched"), class);
        assert_ne!(patched, class_file(&classes, class));
    }

    // The patches are installed once.
    let r = unsafe { start(vm.get_raw(), std::ptr::null_mut()) };
    assert_ne!(r, 0);

    // The JVM keeps natives of the library: not unloaded without `unhook`.
    std::mem::forget(lib);
}
