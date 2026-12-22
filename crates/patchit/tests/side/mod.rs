//! Side-table storage of unique fields, exercised directly on instances
//! of a class without the fields (`java.lang.Object`), in a JVM started
//! through JNI with `-Xcheck:jni`.

use std::cell::Cell;

use jni::objects::{JObject, JString};
use jni::{Env, InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str};
use patchit::Result;
use patchit::unique::{self, Storage, UniqueSpec};

const HITS: UniqueSpec = UniqueSpec {
    name: "patchitHits",
    desc: "I",
    is_static: false,
};
const NAME: UniqueSpec = UniqueSpec {
    name: "patchitName",
    desc: "Ljava/lang/String;",
    is_static: false,
};

fn new_object<'local>(env: &mut Env<'local>) -> Result<JObject<'local>> {
    Ok(env.new_object(jni_str!("java/lang/Object"), jni_sig!("()V"), &[])?)
}

fn hits(env: &mut Env<'_>, o: &JObject<'_>, defaults: &Cell<u32>) -> Result<i32> {
    unique::get(env, o, &HITS, |_| {
        defaults.set(defaults.get() + 1);
        Ok(7)
    })
}

pub fn run(expect_tags: bool) {
    let args = InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option("-Xcheck:jni")
        .build()
        .unwrap();
    let vm = JavaVM::new(args).unwrap();
    vm.attach_current_thread(|env| -> Result<()> {
        assert_eq!(unique::uses_object_tags(env), expect_tags);
        let defaults = Cell::new(0);
        let a = new_object(env)?;
        let b = new_object(env)?;
        assert_eq!(unique::storage(env, &a, &HITS)?, Storage::SideTable);

        // The default is computed once per instance, on first access.
        assert_eq!(hits(env, &a, &defaults)?, 7);
        assert_eq!(hits(env, &a, &defaults)?, 7);
        assert_eq!(defaults.get(), 1);
        unique::set(env, &a, &HITS, 8)?;
        assert_eq!(hits(env, &a, &defaults)?, 8);
        assert_eq!(hits(env, &b, &defaults)?, 7);
        assert_eq!(defaults.get(), 2);
        // Setting first: no default.
        let c = new_object(env)?;
        unique::set(env, &c, &HITS, 1)?;
        assert_eq!(hits(env, &c, &defaults)?, 1);
        assert_eq!(defaults.get(), 2);

        // References, kept by a global reference.
        let s = env.new_string("first")?;
        unique::set(env, &a, &NAME, s)?;
        let n: JString = unique::get(env, &a, &NAME, |env| Ok(env.new_string("x")?))?;
        assert_eq!(n.to_string(), "first");
        let n: JString = unique::get(env, &b, &NAME, |env| Ok(env.new_string("dflt")?))?;
        assert_eq!(n.to_string(), "dflt");
        unique::set(env, &b, &NAME, JString::null())?;
        let n: JString = unique::get(env, &b, &NAME, |env| Ok(env.new_string("x")?))?;
        assert!(n.is_null());

        // A wrong type is an error, not undefined behavior.
        assert!(unique::get(env, &a, &NAME, |_| Ok(0i32)).is_err());
        assert!(unique::set(env, &JObject::null(), &HITS, 1).is_err());

        // Values of collected instances go away.
        let before = unique::side_table_len(env);
        env.with_local_frame(1100, |env| -> Result<()> {
            for i in 0..1000 {
                let o = new_object(env)?;
                unique::set(env, &o, &HITS, i)?;
                let s = env.new_string(format!("v{i}"))?;
                unique::set(env, &o, &NAME, s)?;
            }
            Ok(())
        })?;
        assert_eq!(unique::side_table_len(env), before + 2000);
        let mut len = usize::MAX;
        for _ in 0..100 {
            env.call_static_method(
                jni_str!("java/lang/System"),
                jni_str!("gc"),
                jni_sig!("()V"),
                &[],
            )?;
            len = unique::side_table_len(env);
            if len < before + 20 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(len < before + 20, "{len} entries left, {before} before");
        // The live ones are still there.
        assert_eq!(hits(env, &a, &defaults)?, 8);
        assert_eq!(hits(env, &c, &defaults)?, 1);
        Ok(())
    })
    .unwrap();
}
