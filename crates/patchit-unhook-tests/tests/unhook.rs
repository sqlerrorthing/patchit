//! Puts the patches into a JVM, takes them out, unloads the library and
//! uses the classes again; several times over in one JVM. Runs with
//! `-Xverify:all -Xcheck:jni`.

#[path = "../../patchit-agent-example/tests/common/mod.rs"]
mod common;

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jni::objects::{JObject, JString, JValue};
use jni::strings::JNIString;
use jni::sys::{JavaVM as RawVm, jint};
use jni::{Env, InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str};

use common::{command, java_home, lib_named};

type Init = unsafe extern "system" fn(*mut RawVm, *const c_char, *mut c_void) -> jint;
type Unhook = unsafe extern "system" fn(jint) -> jint;

fn javac(home: &Path, release: &str, out: &Path, src: &Path) {
    std::fs::create_dir_all(out).unwrap();
    let mut c = command(home, "javac");
    c.args(["--release", release, "-nowarn", "-d"]).arg(out);
    for f in std::fs::read_dir(src).unwrap() {
        c.arg(f.unwrap().path());
    }
    assert!(c.status().unwrap().success(), "javac failed");
}

struct Host {
    vm: JavaVM,
    late: String,
    lib_path: PathBuf,
}

extern "system" fn own(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass) -> jint {
    77
}

impl Host {
    fn new(home: &Path) -> Host {
        let dir = std::env::temp_dir().join(format!("patchit-unhook-{}", std::process::id()));
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("java");
        let (early, late) = (dir.join("early"), dir.join("late"));
        javac(home, "11", &early, &src.join("early"));
        javac(home, "8", &late, &src.join("late/late"));
        let args = InitArgsBuilder::new()
            .version(JNIVersion::V1_8)
            .option("-Xverify:all")
            .option("-Xcheck:jni")
            .option(format!("-Djava.class.path={}", early.display()))
            .build()
            .unwrap();
        let vm = JavaVM::new(args).unwrap();
        vm.attach_current_thread(|env| -> jni::errors::Result<()> {
            let class = env.find_class(jni_str!("early/Early"))?;
            // Safety: `own` has this signature.
            unsafe {
                let m = jni::NativeMethod::from_raw_parts(
                    jni_str!("own"),
                    jni_str!("()I"),
                    own as *mut c_void,
                );
                env.register_native_methods(&class, &[m])
            }
        })
        .unwrap();
        Host {
            vm,
            late: late.to_str().unwrap().to_owned(),
            lib_path: lib_named("patchit_unhook_tests"),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<T>) -> T {
        self.vm.attach_current_thread(f).unwrap()
    }

    /// A static method of `early.Main` that returns a string.
    fn string(&self, method: &str) -> String {
        self.with(|env| {
            let r = env
                .call_static_method(
                    jni_str!("early/Main"),
                    JNIString::from(method),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            Ok(env.cast_local::<JString>(r)?.to_string())
        })
    }

    fn run(&self, method: &str) {
        self.with(|env| {
            env.call_static_method(
                jni_str!("early/Main"),
                JNIString::from(method),
                jni_sig!("()V"),
                &[],
            )?
            .v()
        });
    }

    fn run_dir(&self, method: &str) {
        self.with(|env| {
            let dir: JObject = env.new_string(&self.late)?.into();
            env.call_static_method(
                jni_str!("early/Main"),
                JNIString::from(method),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&dir)],
            )?
            .v()
        });
    }

    fn load(&self) -> Mod {
        // Safety: the library is this crate's cdylib.
        let lib = unsafe { libloading::Library::new(&self.lib_path) }.unwrap();
        let m = Mod { lib };
        m.init(self);
        m
    }

    /// Whether the library is in the process (`None`: not known).
    #[cfg(not(windows))]
    fn mapped(&self) -> Option<bool> {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        Some(maps.contains("patchit_unhook_tests."))
    }

    #[cfg(windows)]
    fn mapped(&self) -> Option<bool> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleA(name: *const c_char) -> *mut c_void;
        }
        let m = unsafe { GetModuleHandleA(c"patchit_unhook_tests.dll".as_ptr()) };
        Some(!m.is_null())
    }

    fn unload(&self, m: Mod) {
        assert_ne!(self.mapped(), Some(false));
        m.lib.close().unwrap();
        assert_ne!(self.mapped(), Some(true), "the library is still mapped");
    }
}

struct Mod {
    lib: libloading::Library,
}

impl Mod {
    fn init(&self, host: &Host) {
        let f: libloading::Symbol<Init> = unsafe { self.lib.get(b"patchit_init\0") }.unwrap();
        let r = unsafe { f(host.vm.get_raw(), c"".as_ptr(), std::ptr::null_mut()) };
        assert_eq!(r, 0);
    }

    fn dumps(&self) -> jint {
        let f: libloading::Symbol<extern "system" fn() -> jint> =
            unsafe { self.lib.get(b"mod_dumps\0") }.unwrap();
        f()
    }

    /// `patchit_unhook` on a thread the JVM does not know.
    fn unhook(&self, timeout: Duration) -> jint {
        let f: libloading::Symbol<Unhook> = unsafe { self.lib.get(b"patchit_unhook\0") }.unwrap();
        let f: Unhook = *f;
        std::thread::spawn(move || unsafe { f(timeout.as_millis() as jint) })
            .join()
            .unwrap()
    }
}

const LONG: Duration = Duration::from_secs(20);

const EARLY: &str = "2 3 early. 77";
const EARLY_PATCHED: &str = "102 103 EARLY. 77";
const LATE: &str = "10,10,n=1;7,10,hi";
// 7 + 3 + 40 + 600 + 1000; then armor and reads went up by one.
const LATE_PATCHED: &str = "1650,1751,n=2;8,11,hi!";

fn expected(early: &str, late: &str, rounds: usize) -> String {
    let mut s = early.to_owned();
    for _ in 0..rounds {
        s.push_str(" | ");
        s.push_str(late);
    }
    s
}

// One JVM per process: one test.
#[test]
fn unhook_and_unload() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let host = Host::new(&home);
    assert_eq!(host.string("describe"), EARLY);
    // Loaded before the patches, so not patched on load.
    host.run_dir("load");
    assert_eq!(host.string("describe"), expected(EARLY, LATE, 1));

    // Each round loads the library anew. Classes that an earlier round
    // patched while they loaded still have the members it added.
    for round in 1..=3 {
        let m = host.load();
        host.run_dir("load");
        let patched = expected(EARLY_PATCHED, LATE_PATCHED, round + 1);
        assert_eq!(host.string("describe"), patched, "round {round}");
        // Another retransformation while patched.
        m.init(&host);
        assert_eq!(host.string("describe"), patched, "round {round}, again");

        assert!(m.dumps() > 1, "round {round}");
        assert_eq!(m.unhook(LONG), 0);
        assert_eq!(m.dumps(), 0, "round {round}");
        let original = expected(EARLY, LATE, round + 1);
        assert_eq!(host.string("describe"), original, "round {round}");
        host.unload(m);
        assert_eq!(host.string("describe"), original, "round {round}");
        host.run("gc");
    }

    // Starting again without unloading; then nothing is left to unhook.
    let m = host.load();
    assert_eq!(m.unhook(LONG), 0);
    assert_eq!(m.unhook(LONG), 0);
    m.init(&host);
    assert_eq!(
        host.string("describe"),
        expected(EARLY_PATCHED, LATE_PATCHED, 4)
    );

    // Not from a handler, which changes nothing.
    let r = host.string("tryUnhook");
    assert!(r.contains("called in a handler"), "{r}");
    assert_eq!(
        host.string("describe"),
        expected(EARLY_PATCHED, LATE_PATCHED, 4)
    );

    // A handler that is running is waited for, also in a virtual thread.
    for start in ["startSlow", "startSlowVirtual"] {
        host.run(start);
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        assert_eq!(m.unhook(LONG), 0);
        assert!(t.elapsed() > Duration::from_millis(200), "{start}");
        m.init(&host);
    }
    assert_eq!(m.unhook(LONG), 0);
    host.unload(m);

    // A patched method that does not return: an error, and its handlers
    // keep working. Everything else is restored.
    let m = host.load();
    host.run("startLoop");
    assert_ne!(m.unhook(Duration::from_millis(300)), 0);
    assert_eq!(host.string("describe"), expected(EARLY, LATE, 4));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(host.string("stopLoop"), "42 null");
    assert_eq!(m.unhook(LONG), 0);
    host.unload(m);

    // Threads that call patched methods and load patched classes all the
    // while.
    for round in 0..8 {
        let m = host.load();
        host.run_dir("startBusy");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(m.unhook(LONG), 0, "busy round {round}");
        host.unload(m);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(host.string("stopBusy"), "null", "busy round {round}");
        host.run("gc");
    }
    assert_eq!(host.string("describe"), expected(EARLY, LATE, 4));

    // The library unloads itself while it is in use.
    #[cfg(windows)]
    {
        let m = host.load();
        host.run_dir("startBusy");
        let f: libloading::Symbol<extern "system" fn() -> jint> =
            unsafe { m.lib.get(b"mod_unload\0") }.unwrap();
        assert_eq!(f(), 0);
        // It gives back the reference that `load` took.
        std::mem::forget(m.lib);
        let t = Instant::now();
        while host.mapped() == Some(true) {
            assert!(t.elapsed() < LONG, "still loaded");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(host.string("stopBusy"), "null");
        assert_eq!(host.string("describe"), expected(EARLY, LATE, 4));
    }
}
