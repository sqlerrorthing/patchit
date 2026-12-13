//! A mixin written with the macros, end to end: transform a class, start a
//! JVM through JNI, define the patched class, bind the Rust handlers and
//! call into it.
//!
//! ```text
//! cargo run -p patchit --example mixin
//! ```
//!
//! Needs a JDK (`JAVA_HOME`, or `java` on `PATH`). In a real mod the JVM
//! is the game's, and an agent does the transform/define/bind steps on
//! class load; see `main` for what they are.
//!
//! The target, as Java (built here with `ClassBuilder` so the example needs
//! no `javac`):
//!
//! ```java
//! public class Player {
//!     public float health = 20;
//!     public void damage(float amount) { health -= amount; }
//!     public boolean isAlive() { return health > 0; }
//!     public String name() { return format("steve"); }
//!     static String format(String s) { return "<" + s + ">"; }
//! }
//! ```
//!
//! The classes are also written to `target/patchit-examples/mixin` (or the
//! directory given as the first argument), each with an instruction tree
//! (`.txt`) and, with a JDK, `javap -c -p -v` output (`.javap.txt`):
//!
//! - `original/`: `demo/Player` as built;
//! - `patched/`: the patched `demo/Player` and every class defined with it
//!   (the runtime classes `patchit/runtime/*` it uses, bridge classes).

// The helpers shared with the `patchit-inject` examples.
#[path = "../../patchit-inject/examples/common/mod.rs"]
mod common;

use std::path::PathBuf;

use jni::objects::{JClassLoader, JString};
use jni::{InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str};
use patchit::classfile::{AccessFlags as A, ClassBuilder, Hierarchy};
use patchit::inject::TransformEnv;
use patchit::prelude::*;
use patchit::{Mixins, Result};

// A binding. Bindings generated from a jar in build.rs expand to the same.
patchit::java_class! {
    pub Player => demo.Player,
    methods {
        fn damage(amount: jfloat),
        fn is_alive() -> jboolean,
        fn name() -> JString,
    },
    fields {
        health: jfloat,
    },
}

#[mixin(target = Player)]
struct PlayerMixin;

#[mixin_impl]
impl PlayerMixin {
    /// Halves all damage; cancels damage that would kill.
    /// `method = "damage"` + `amount: f32` selects `damage(F)V`.
    #[inject(method = "damage", at = head, cancellable)]
    /// `self` is the player: `PlayerMixin` wraps (and derefs to) `Player`.
    fn on_damage(&self, env: &mut Env, amount: f32, ci: &mut CallbackInfo) -> Result<()> {
        let health = self.health(env)?;
        if health - amount / 2.0 <= 0.0 {
            println!("  [rust] damage {amount} would kill: cancelled");
            ci.cancel(env)?;
        } else {
            println!("  [rust] damage {amount}: halved");
            self.set_health(env, health + amount / 2.0)?;
        }
        Ok(())
    }

    /// Players are never reported dead.
    #[modify_return_value(method = "isAlive")]
    fn always_alive(_original: bool) -> bool {
        true
    }

    /// Wraps the `format(..)` call in `name()`: formats twice and
    /// uppercases. The original stays callable, unlike `#[redirect]`.
    #[wrap_operation(method = "name", at = invoke("Ldemo/Player;format(Ljava/lang/String;)Ljava/lang/String;"))]
    fn shout(env: &mut Env, s: JString, original: Operation<JString>) -> Result<JString> {
        let once = original.call(env, (s,))?;
        let twice = original.call(env, (once,))?;
        let text = twice.to_string().to_uppercase();
        Ok(env.new_string(text)?)
    }
}

fn player_class() -> Vec<u8> {
    let c = "demo/Player";
    ClassBuilder::new(c)
        .field(A::PUBLIC, "health", "F")
        .method(A::PUBLIC, "<init>", "()V", |b| {
            b.aload(0)
                .invokespecial("java/lang/Object", "<init>", "()V")
                .aload(0)
                .ldc(20.0f32)
                .putfield(c, "health", "F")
                .return_();
        })
        .method(A::PUBLIC, "damage", "(F)V", |b| {
            b.aload(0)
                .aload(0)
                .getfield(c, "health", "F")
                .fload(1)
                .fsub()
                .putfield(c, "health", "F")
                .return_();
        })
        .method(A::PUBLIC, "isAlive", "()Z", |b| {
            let dead = b.new_label();
            b.aload(0)
                .getfield(c, "health", "F")
                .fconst(0.0)
                .fcmpl()
                .ifle(dead)
                .iconst(1)
                .ireturn();
            b.place(dead).iconst(0).ireturn();
        })
        .method(A::PUBLIC, "name", "()Ljava/lang/String;", |b| {
            b.ldc("steve")
                .invokestatic(c, "format", "(Ljava/lang/String;)Ljava/lang/String;")
                .areturn();
        })
        .method(
            A::STATIC,
            "format",
            "(Ljava/lang/String;)Ljava/lang/String;",
            |b| {
                b.ldc("<")
                    .aload(0)
                    .invokevirtual(
                        "java/lang/String",
                        "concat",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                    )
                    .ldc(">")
                    .invokevirtual(
                        "java/lang/String",
                        "concat",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                    )
                    .areturn();
            },
        )
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

/// `JAVA_HOME`, or the JDK that `java` on `PATH` belongs to.
fn java_home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("JAVA_HOME") {
        return Some(h.into());
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("java"))
        .find(|j| j.exists())
        .and_then(|j| std::fs::canonicalize(j).ok())
        .and_then(|j| Some(j.parent()?.parent()?.to_path_buf()))
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    // 1. Collect the mixins (once, at startup).
    let mut mixins = Mixins::new();
    mixins.add::<PlayerMixin>()?;

    // 2. On class load: transform. `define` because the class is being
    //    loaded; `TransformEnv::retransform` for an already loaded one
    //    (natives then go to a bridge class in `out.extra_classes`).
    let original = player_class();
    let mut h = Hierarchy::new();
    h.add_bytes(&original)?;
    let out = mixins
        .transformer()
        .transform(&original, &TransformEnv::define(&h))?
        .expect("demo/Player is a target");
    common::report(&out);
    // Every native has a handler with the same descriptor.
    mixins.check(&out.natives)?;

    // The original class, then everything the transformation produced.
    let demo = common::Demo::new("mixin");
    demo.stage("original").listed(&original);
    let written = demo.stage("patched").output(&out);
    println!(
        "classes written to {}: original demo/Player, patched {}",
        demo.dir.display(),
        written.join(", ")
    );
    println!();

    let Some(home) = java_home() else {
        println!("no JDK found (set JAVA_HOME); stopping before the JVM part");
        return Ok(());
    };
    // Nothing else runs yet; java-locator reads JAVA_HOME.
    unsafe { std::env::set_var("JAVA_HOME", home) };
    let vm = JavaVM::new(InitArgsBuilder::new().version(JNIVersion::V1_8).build()?)?;

    vm.attach_current_thread(|env| -> Result<()> {
        // 3. Define the runtime classes (CallbackInfo, Operation, ...) in
        //    the bootstrap loader, then the patched class, then bind the
        //    natives to the Rust trampolines.
        Mixins::define_runtime_classes(env, &out.runtime_classes)?;
        let class = env.define_class(
            Some(jni_str!("demo/Player")),
            JClassLoader::null(),
            &out.class,
        )?;
        mixins.register_natives(env, &out.name, &class, &out.natives)?;

        // 4. Java code now runs the handlers.
        let player = env.new_object(&class, jni_sig!("()V"), &[])?;
        let player = env.cast_local::<Player>(player)?;
        for amount in [8.0, 30.0, 10.0] {
            player.damage(env, amount)?;
            println!("damage({amount}) -> health {}", player.health(env)?);
        }
        player.set_health(env, -5.0)?;
        println!("health -5, isAlive() = {}", player.is_alive(env)?);
        println!("name() = {}", player.name(env)?);
        Ok(())
    })?;
    Ok(())
}
