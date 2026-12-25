//! The library mode with a native host: the test creates a JVM through the
//! invocation API, loads the library with `dlopen`/`LoadLibrary` and calls
//! `patchit_init(vm, options, &HostConfig)`, then `patchit_init_env`.

use std::ffi::{c_char, c_void};

use jni::objects::{JString, JValue};
use jni::sys::{JNIEnv, JavaVM as RawVm, jint};
use jni::{Env, InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str};
use patchit_agent_example::HostConfig;

mod common;

use common::*;

type InitVm = unsafe extern "system" fn(*mut RawVm, *const c_char, *mut c_void) -> jint;
type InitEnv = unsafe extern "system" fn(*mut JNIEnv, *const c_char, *mut c_void) -> jint;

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
fn native_host() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "native-host");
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

    // Safety: the library is this crate's cdylib.
    let lib = unsafe { libloading::Library::new(agent_lib()) }.unwrap();
    let init_vm: libloading::Symbol<InitVm> = unsafe { lib.get(b"patchit_init\0") }.unwrap();
    let init_env: libloading::Symbol<InitEnv> = unsafe { lib.get(b"patchit_init_env\0") }.unwrap();

    // The host's instance: no Shop transform.
    let cfg = HostConfig { editor: false };
    let r = unsafe {
        init_vm(
            vm.get_raw(),
            c"verbose".as_ptr(),
            (&cfg as *const HostConfig).cast_mut().cast(),
        )
    };
    assert_eq!(r, 0);
    let after_patch = PATCHED.replace("price=20", "price=10");
    let after = vm
        .attach_current_thread(|env| describe(env, "after", true))
        .unwrap();
    assert_eq!(after, format!("after {after_patch}"));

    // Again, with the thread's JNIEnv: the setup does not run again (the
    // `editor` choice stays), the targets are retransformed with new
    // bridges and keep working.
    let (r, again) = vm
        .attach_current_thread(|env| -> jni::errors::Result<_> {
            let r = unsafe { init_env(env.get_raw(), std::ptr::null(), std::ptr::null_mut()) };
            Ok((r, describe(env, "again", true)?))
        })
        .unwrap();
    assert_eq!(r, 0);
    assert_eq!(again, format!("again {after_patch}"));

    // A null JavaVM is refused, not dereferenced.
    let r = unsafe { init_vm(std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut()) };
    assert_ne!(r, 0);

    // The JVM keeps natives of the library: not unloaded without `unhook`.
    std::mem::forget(lib);
}
