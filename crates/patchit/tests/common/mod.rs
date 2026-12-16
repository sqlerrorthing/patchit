//! Shared by the e2e tests: mixins written with the macros, applied to a
//! javac-compiled class and run in a real JVM started through JNI
//! (`-Xverify:all -Xcheck:jni`).
//!
//! Each test binary starts one JVM, and bindings cache their class once
//! per process, so each placement of natives gets its own binary.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

use jni::objects::{JClassLoader, JObject, JString, JValue};
use jni::strings::JNIString;
use jni::{InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str};
use patchit::classfile::Hierarchy;
use patchit::inject::{NativePlacement, TransformEnv};
use patchit::prelude::*;
use patchit::{Mixins, Result};

patchit::java_class! {
    pub Game => e2e.Game,
    methods {
        fn helper(x: jint) -> jint,
        fn tick(n: jint),
    },
    fields {
        hp: jint,
        ticks: jint,
        log: JString,
    },
}

patchit::java_class! {
    pub JStringBuilder => java.lang.StringBuilder,
}

#[mixin(target = Game)]
struct GameMixin;

#[mixin_impl]
impl GameMixin {
    /// `tick(n)` with a negative `n` is cancelled; others also heal by 1.
    #[inject(method = "tick", at = head, cancellable)]
    fn on_tick(&self, env: &mut Env, n: i32, ci: &mut CallbackInfo) -> Result<()> {
        if n < 0 {
            ci.cancel(env)?;
            return Ok(());
        }
        // `self` derefs to the target binding.
        let hp = self.hp(env)?;
        self.set_hp(env, hp + 1)?;
        Ok(())
    }

    /// `damage(amount)` returns twice the remaining hp plus the ticks.
    /// `env` comes first here: the order of parameters in Rust is free.
    /// `this: Game` works too (checked against the target at compile
    /// time).
    #[modify_return_value(method = "damage")]
    fn double_hp(env: &mut Env, this: Game, original: i32, amount: i32) -> Result<i32> {
        assert_eq!(amount, 1);
        Ok(original * 2 + this.ticks(env)?)
    }

    /// `helper(3)` inside `compute` becomes `recv.helper(x) + 5`.
    #[redirect(method = "compute", at = invoke("Le2e/Game;helper(I)I"))]
    fn redirect_helper(env: &mut Env, recv: Game, x: i32) -> Result<i32> {
        Ok(recv.helper(env, x)? + 5)
    }

    #[modify_constant(method = "maxHp", constant = int(100))]
    fn max_hp(original: i32) -> i32 {
        original * 3
    }

    /// Replaces the body of `title()`; the method is inferred from the name.
    #[overwrite]
    fn title(&self, env: &mut Env) -> Result<JString> {
        Ok(env.new_string("Patched")?)
    }

    /// `scaled(v)` inside `scaledPlusOne` gets `v * 10`.
    #[modify_arg(method = "scaledPlusOne", at = invoke("Le2e/Game;scaled(J)J"), index = 0)]
    fn scale_arg(v: i64) -> i64 {
        v * 10
    }

    /// `greet(name)` returns the value a CallbackInfoReturnable sets.
    #[inject(method = "greet", at = head, cancellable)]
    fn greet(
        env: &mut Env,
        name: JString,
        cir: &mut CallbackInfoReturnable<JString>,
    ) -> Result<()> {
        let name = name.to_string();
        if name == "rust" {
            let s = env.new_string(format!("hi {name} from rust"))?;
            cir.set_return_value(env, s)?;
        }
        Ok(())
    }

    /// `power(b)` inside `attack` runs with `b * 10`, plus 1000.
    #[wrap_operation(method = "attack", at = invoke("Le2e/Game;power(I)I"))]
    fn wrap_power(
        &self,
        env: &mut Env,
        recv: Game,
        b: i32,
        original: Operation<i32>,
    ) -> Result<i32> {
        assert!(env.is_same_object(self, &recv)?);
        Ok(original.call(env, (recv, b * 10))? + 1000)
    }

    /// `addHp(n)` inside `heal` is doubled, and skipped above 100 hp.
    #[wrap_operation(method = "heal", at = invoke("addHp"))]
    fn wrap_add_hp(env: &mut Env, recv: Game, n: i32, original: &Operation<()>) -> Result<()> {
        if recv.hp(env)? <= 100 {
            original.call(env, (recv, n * 2))?;
        }
        Ok(())
    }

    /// `helper(2)` inside `bonus` gets +7; the new `StringBuilder` gets
    /// another char.
    #[modify_expression_value(method = "bonus", at = invoke("Le2e/Game;helper(I)I"))]
    fn bonus_helper(original: i32) -> i32 {
        original + 7
    }

    #[modify_expression_value(
        method = "bonus",
        at = new("Ljava/lang/StringBuilder;<init>(Ljava/lang/String;)V")
    )]
    fn bonus_builder(env: &mut Env, sb: JStringBuilder<'_>) -> Result<JStringBuilder<'_>> {
        let c = jni::objects::JValue::Char('c' as u16);
        env.call_method(
            &sb,
            jni_str!("append"),
            jni_sig!("(C)Ljava/lang/StringBuilder;"),
            &[c],
        )?;
        Ok(sb)
    }

    /// `addHp(-n)` inside `spend(n)` runs only for `n <= 10`; the handler
    /// sees the call's operands and then `spend`'s parameter.
    #[wrap_with_condition(method = "spend", at = invoke("addHp"))]
    fn allow_spend(&self, env: &mut Env, recv: Game, delta: i32, n: i32) -> Result<bool> {
        assert!(env.is_same_object(self, &recv)?);
        assert_eq!(delta, -n);
        Ok(n <= 10)
    }

    /// `other.helper(1)` inside `otherHelper` is called on `this` instead.
    #[modify_receiver(method = "otherHelper", at = invoke("helper"))]
    fn helper_receiver(this: Game<'_>, recv: Game<'_>, x: i32) -> Game<'_> {
        assert_eq!(x, 1);
        let _ = recv;
        this
    }

    /// Runs after `int v = helper(4)` is stored.
    #[inject(method = "stored", at = invoke_assign("Le2e/Game;helper(I)I"))]
    fn after_store(&self, env: &mut Env) -> Result<()> {
        let t = self.ticks(env)?;
        self.set_ticks(env, t + 100)?;
        Ok(())
    }

    /// Errors become Java exceptions.
    #[inject(method = "fail", at = head)]
    fn fail(&self) -> Result<()> {
        Err(patchit::Error::msg("handler failed"))
    }
}

fn java_home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("JAVA_HOME").map(PathBuf::from) {
        if h.join("bin/javac").exists() {
            return Some(h);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let javac = dir.join("javac");
        if javac.exists() {
            let real = std::fs::canonicalize(javac).ok()?;
            return real.parent()?.parent().map(Path::to_path_buf);
        }
    }
    None
}

fn compile(home: &Path) -> PathBuf {
    let out = std::env::temp_dir().join(format!("patchit-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/e2e/Game.java");
    let st = Command::new(home.join("bin/javac"))
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .args(["--release", "17", "-d"])
        .arg(&out)
        .arg(src)
        .status()
        .unwrap();
    assert!(st.success());
    out
}

fn call_int(env: &mut Env, obj: &JObject, name: &str, sig: &str, args: &[JValue]) -> i32 {
    let sig = jni::signature::RuntimeMethodSignature::from_str(sig).unwrap();
    env.call_method(obj, JNIString::from(name), sig.method_signature(), args)
        .unwrap()
        .i()
        .unwrap()
}

/// Calls every patched method of a `Game` instance.
pub fn exercise(env: &mut Env, class: &jni::objects::JClass) -> Result<()> {
    let game = env.new_object(class, jni_sig!("()V"), &[])?;
    let game = env.cast_local::<Game>(game)?;

    // inject + cancellable
    game.tick(env, 2)?;
    assert_eq!(game.ticks(env)?, 2);
    assert_eq!(game.hp(env)?, 21);
    game.tick(env, -1)?;
    assert_eq!(game.ticks(env)?, 2, "cancelled");
    assert_eq!(game.hp(env)?, 21);

    // modify_return_value
    assert_eq!(
        call_int(env, &game, "damage", "(I)I", &[JValue::Int(1)]),
        42
    );
    // redirect
    assert_eq!(call_int(env, &game, "compute", "()I", &[]), 36);
    // modify_constant
    assert_eq!(call_int(env, &game, "maxHp", "()I", &[]), 300);
    // modify_arg
    let r = env
        .call_method(
            &game,
            jni_str!("scaledPlusOne"),
            jni_sig!("(J)J"),
            &[JValue::Long(4)],
        )?
        .j()?;
    assert_eq!(r, 41);
    // overwrite
    let t = env
        .call_method(
            &game,
            jni_str!("title"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    let t = env.cast_local::<JString>(t)?;
    assert_eq!(t.to_string(), "Patched");

    // inject + CallbackInfoReturnable
    for (name, expect) in [("rust", "hi rust from rust"), ("java", "hello java")] {
        let n = env.new_string(name)?;
        let r = env
            .call_method(
                &game,
                jni_str!("greet"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&n)],
            )?
            .l()?;
        let r = env.cast_local::<JString>(r)?;
        assert_eq!(r.to_string(), expect);
    }

    // wrap_operation
    assert_eq!(
        call_int(env, &game, "attack", "(I)I", &[JValue::Int(2)]),
        2042
    );
    let hp = game.hp(env)?;
    env.call_method(&game, jni_str!("heal"), jni_sig!("()V"), &[])?;
    assert_eq!(game.hp(env)?, hp + 10);
    game.set_hp(env, 101)?;
    env.call_method(&game, jni_str!("heal"), jni_sig!("()V"), &[])?;
    assert_eq!(game.hp(env)?, 101, "skipped");

    // modify_expression_value: (20 + 7) + "abc".length()
    assert_eq!(call_int(env, &game, "bonus", "()I", &[]), 30);
    // wrap_with_condition
    game.set_hp(env, 50)?;
    env.call_method(
        &game,
        jni_str!("spend"),
        jni_sig!("(I)V"),
        &[JValue::Int(5)],
    )?;
    assert_eq!(game.hp(env)?, 45);
    env.call_method(
        &game,
        jni_str!("spend"),
        jni_sig!("(I)V"),
        &[JValue::Int(20)],
    )?;
    assert_eq!(game.hp(env)?, 45, "skipped");
    // modify_receiver: helper on `game` (10), hp of `other` (20)
    let other = env.new_object(class, jni_sig!("()V"), &[])?;
    let r = env
        .call_method(
            &game,
            jni_str!("otherHelper"),
            jni_sig!("(Le2e/Game;)I"),
            &[JValue::Object(&other)],
        )?
        .i()?;
    assert_eq!(r, 10 + 20);
    // invoke_assign
    let ticks = game.ticks(env)?;
    assert_eq!(call_int(env, &game, "stored", "()I", &[]), 40 + ticks + 100);

    // The mixin struct is a jni reference type: cast, global refs, deref
    // to the target binding.
    let local = env.new_local_ref(&game)?;
    let m = env.cast_local::<GameMixin>(local)?;
    let global: patchit::Global<GameMixin<'static>> = env.new_global_ref(&m)?;
    assert_eq!(global.hp(env)?, m.target().hp(env)?);
    assert!(env.is_same_object(&*global, &game)?);

    // Err -> RuntimeException
    let r = env.call_method(&game, jni_str!("fail"), jni_sig!("()I"), &[]);
    assert!(r.is_err());
    let ex = env.exception_occurred().expect("pending exception");
    env.exception_clear();
    let msg = env
        .call_method(
            &ex,
            jni_str!("getMessage"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    let msg = env.cast_local::<JString>(msg)?.to_string();
    assert!(msg.contains("handler failed"), "{msg}");
    Ok(())
}

/// Transforms `Game`, starts a JVM, defines the result in the bootstrap
/// class loader (bridge first), binds the natives and runs [`exercise`].
pub fn run(placement: NativePlacement) {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    // java-locator finds libjvm through JAVA_HOME. Nothing else runs yet.
    unsafe { std::env::set_var("JAVA_HOME", &home) };
    let dir = compile(&home);
    let bytes = std::fs::read(dir.join("e2e/Game.class")).unwrap();

    let mut mixins = Mixins::new();
    mixins.add::<GameMixin>().unwrap();

    let mut h = Hierarchy::new();
    h.add_bytes(&bytes).unwrap();
    h.insert("java/lang/String", Some("java/lang/Object"), false);
    let out = mixins
        .transformer()
        .transform(&bytes, &TransformEnv::define(&h).with_natives(placement))
        .unwrap()
        .expect("Game is a target");
    mixins.check(&out.natives).unwrap();
    assert_eq!(out.natives.len(), 15, "{:#?}", out.natives);
    match placement {
        NativePlacement::Bridge => {
            assert_eq!(out.extra_classes[0].name, "e2e/Game$patchit$Bridge")
        }
        _ => assert!(out.extra_classes.is_empty()),
    }

    let args = InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option("-Xverify:all")
        .option("-Xcheck:jni")
        .build()
        .unwrap();
    let vm = JavaVM::new(args).unwrap();
    vm.attach_current_thread(|env| -> Result<()> {
        Mixins::define_runtime_classes(env, &out.runtime_classes)?;
        for extra in &out.extra_classes {
            let c = env.define_class(
                Some(JNIString::from(extra.name.as_str())),
                JClassLoader::null(),
                &extra.bytes,
            )?;
            mixins.register_natives(env, &extra.name, &c, &out.natives)?;
        }
        let class =
            env.define_class(Some(jni_str!("e2e/Game")), JClassLoader::null(), &out.class)?;
        mixins.register_natives(env, "e2e/Game", &class, &out.natives)?;
        exercise(env, &class)
    })
    .unwrap();
}
