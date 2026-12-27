//! The mixins of the example, applied to the obfuscated classes and run in
//! a JVM started through JNI. Calls go through the generated named
//! bindings (`game.tick(..)` calls `a(I)V`).

use std::path::{Path, PathBuf};

use jni::objects::{JClassLoader, JString};
use jni::strings::JNIString;
use jni::{InitArgsBuilder, JNIVersion, JavaVM};
use patchit::JavaClass;
use patchit::classfile::Hierarchy;
use patchit::inject::TransformEnv;
use patchit_mapped_example::bindings::net::demo::{Game, Player};
use patchit_mapped_example::{GameMixin, Methods, PlayerMixin, mixins};

#[test]
fn names_are_runtime_names() {
    // The bindings are written as `Game`/`Player`, but say `a`/`b`.
    assert_eq!(<Game as JavaClass>::INTERNAL_NAME, "a");
    assert_eq!(<Game as JavaClass>::NAMED_NAME, "net/demo/Game");
    assert_eq!(<Player as JavaClass>::INTERNAL_NAME, "b");
    assert_eq!(<GameMixin as patchit::MixinHeader>::targets(), ["a"]);
    assert_eq!(<PlayerMixin as patchit::MixinHeader>::targets(), ["b"]);

    // The injections only know runtime names.
    let m = mixins().unwrap();
    let text = format!("{:?}", m.transformer());
    assert!(!text.contains("net/demo"), "{text}");
    for named in ["tick", "score", "attack", "getHealth", "getName"] {
        let n = format!("Some({named:?})");
        assert!(!text.contains(&n), "`{named}` left in {text}");
    }
    assert!(text.contains("Lb;"), "{text}");
}

#[test]
fn build_script_generates_code_from_the_classes() {
    let game = [
        ("tick", "a"),
        ("score", "a"),
        ("attack", "a"),
        ("create", "b"),
    ];
    assert_eq!(Game::METHODS, game);
    assert_eq!(Player::METHODS, [("getHealth", "a"), ("getName", "b")]);
}

fn java_home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("JAVA_HOME").map(PathBuf::from) {
        if h.join("bin/java").exists() {
            return Some(h);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let java = dir.join("java");
        if java.exists() {
            let real = std::fs::canonicalize(java).ok()?;
            return real.parent()?.parent().map(Path::to_path_buf);
        }
    }
    None
}

#[test]
fn patched_obfuscated_classes_run() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    // java-locator finds libjvm through JAVA_HOME. Nothing else runs yet.
    unsafe { std::env::set_var("JAVA_HOME", &home) };
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("classes");
    let a = std::fs::read(dir.join("a.class")).unwrap();
    let b = std::fs::read(dir.join("b.class")).unwrap();

    let mixins = mixins().unwrap();
    let mut h = Hierarchy::new();
    h.add_bytes(&a).unwrap();
    h.add_bytes(&b).unwrap();
    h.insert("java/lang/String", Some("java/lang/Object"), false);
    let env = TransformEnv::define(&h);
    let out_a = mixins
        .transformer()
        .transform(&a, &env)
        .unwrap()
        .expect("a is a target");
    let out_b = mixins
        .transformer()
        .transform(&b, &env)
        .unwrap()
        .expect("b is a target");
    mixins.check(&out_a.natives).unwrap();
    mixins.check(&out_b.natives).unwrap();

    let args = InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option("-Xverify:all")
        .option("-Xcheck:jni")
        .build()
        .unwrap();
    let vm = JavaVM::new(args).unwrap();
    vm.attach_current_thread(|env| -> patchit::Result<()> {
        let mut runtime = out_a.runtime_classes.clone();
        runtime.extend(out_b.runtime_classes.iter().cloned());
        patchit::Mixins::define_runtime_classes(env, &runtime)?;
        let cb = env.define_class(
            Some(JNIString::from("b")),
            JClassLoader::null(),
            &out_b.class,
        )?;
        mixins.register_natives(env, "b", &cb, &out_b.natives)?;
        let ca = env.define_class(
            Some(JNIString::from("a")),
            JClassLoader::null(),
            &out_a.class,
        )?;
        mixins.register_natives(env, "a", &ca, &out_a.natives)?;

        // Named bindings, runtime names underneath.
        let game = Game::create(env)?;
        game.tick(env, 2)?;
        game.tick(env, -1)?; // cancelled
        let log: JString = game.log(env)?;
        assert_eq!(log.to_string(), "tick2;");
        assert_eq!(game.score(env)?, 121);

        let player = Player::new(env)?;
        assert_eq!(player.get_health(env)?, 10);
        // getHealth() * 10 inside attack, + (1 + 1).
        assert_eq!(game.attack(env, &player)?, 102);
        assert_eq!(player.get_name(env)?.to_string(), "alex");
        game.set_hp(env, 5)?;
        assert_eq!(game.hp(env)?, 5);
        Ok(())
    })
    .unwrap();
}
