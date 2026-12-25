//! Mixins built into a JVMTI agent.
//!
//! ```text
//! cargo build -p patchit-agent-example
//! javac -d /tmp/demo crates/patchit-agent-example/java/demo/*.java
//!
//! # at startup
//! java -agentpath:target/debug/libpatchit_agent_example.so=verbose -cp /tmp/demo demo.Main
//!
//! # also write the class files, before and after
//! java -agentpath:target/debug/libpatchit_agent_example.so=dump=/tmp/classes -cp /tmp/demo demo.Main
//!
//! # into a running JVM
//! java -cp /tmp/demo demo.Main wait          # prints "READY <pid>"
//! jcmd <pid> JVMTI.agent_load $PWD/target/debug/libpatchit_agent_example.so verbose
//! ```
//!
//! The whole agent is the [`patchit::agent!`] line at the end: it exports
//! `Agent_OnLoad`/`Agent_OnAttach`, which build the patches with [`setup`]
//! and install them.
//!
//! The same library also works in the **library mode**: a host loads it
//! itself and hands it the JVM.
//!
//! * [`patchit::library!`] exports `patchit_init(JavaVM*, options,
//!   context)` and `patchit_init_env(JNIEnv*, options, context)` for native
//!   hosts (a launcher, an injector); `context` points to a [`HostConfig`].
//! * [`Java_demo_Host_init`] is `demo.Host.init(String, Config)` for a Java
//!   host that did `System.load`: it passes a `Config` object.
//!
//! * [`modded`]: the library as a mod. Its modules register their mixins
//!   when the library loads, into an [`AgentBuilder::new`]; the host later
//!   calls `mod_start(JavaVM*)`, which hands the JVM to
//!   [`AgentBuilder::install_raw`]. `mod_dump(dir)` writes out every class
//!   patched so far.
//!
//! ```text
//! java -cp /tmp/demo demo.Main host $PWD/target/debug/libpatchit_agent_example.so
//! ```

pub mod modded;

use std::path::{Path, PathBuf};

use patchit::Result;
use patchit::agent::{AgentBuilder, ClassDump};
use patchit::inject::{At, ClassEditor};
use patchit::jni::errors::ThrowRuntimeExAndDefault;
use patchit::jni::{EnvUnowned, jni_sig, jni_str};
use patchit::prelude::*;

patchit::java_class! {
    pub Game => demo.Game,
    fields { hp: jint, armor: jint },
}

patchit::java_class! {
    pub Late => demo.Late,
}

/// Unique fields: added to `Game` when it is patched on load, kept in a
/// side table when it was already loaded (attach). The accessors
/// (`self.hits(env)`, `self.set_hits(env, ..)`) work the same either way.
///
/// `mutable` drops `final` from `Game.armor` when `Game` is patched on
/// load (Mixin's `@Mutable`); the binding's setter writes it in both cases.
#[mixin(target = Game, mutable = ["armor"])]
struct GameMixin {
    /// Calls of `damage`, blocked or not.
    #[unique(default = 0)]
    hits: i32,
    /// What was blocked last.
    #[unique(default = "none")]
    last_blocked: JString,
}

#[mixin_impl]
impl GameMixin {
    /// Damage that would take more than the remaining hp is ignored.
    #[inject(method = "damage", at = head, cancellable)]
    fn on_damage(&self, env: &mut Env, amount: i32, ci: &mut CallbackInfo) -> Result<()> {
        let hits = self.hits(env)?;
        self.set_hits(env, hits + 1)?;
        // `armor` is final in Java.
        let armor = self.armor(env)?;
        self.set_armor(env, armor + 1)?;
        if amount > self.hp(env)? {
            let s = env.new_string(format!("{amount}"))?;
            self.set_last_blocked(env, s)?;
            ci.cancel(env)?;
        }
        Ok(())
    }

    #[modify_return_value(method = "isAlive")]
    fn always_alive(_original: bool) -> bool {
        true
    }

    /// `format(..)` in `title()`, uppercased.
    #[wrap_operation(
        method = "title",
        at = invoke("Ldemo/Game;format(Ljava/lang/String;)Ljava/lang/String;")
    )]
    /// Also appends the unique fields: `#hits/last_blocked`.
    fn shout(&self, env: &mut Env, s: JString, original: Operation<JString>) -> Result<JString> {
        let r = original.call(env, (s,))?;
        let hits = self.hits(env)?;
        let last = self.last_blocked(env)?.to_string();
        Ok(env.new_string(format!("{}#{hits}/{last}", r.to_string().to_uppercase()))?)
    }

    #[modify_constant(method = "maxHp", constant = int(100))]
    fn max_hp(original: i32) -> i32 {
        original * 3
    }
}

/// A unique field whose default is computed in Rust (an expression, or a
/// closure `|env| ..` / `|env, this| ..` returning a `Result`): on load it
/// is set by every constructor of `Late` through a native call.
#[mixin(target = Late)]
struct LateMixin {
    #[unique(default = |_env, _this| Ok::<_, patchit::Error>(40 + 1))]
    bonus: i32,
}

#[mixin_impl]
impl LateMixin {
    #[modify_return_value(method = "value")]
    fn value(&self, env: &mut Env, original: i32) -> Result<i32> {
        Ok(original + self.bonus(env)?)
    }
}

/// What a native host passes as `context` to `patchit_init`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct HostConfig {
    /// Whether to apply the hand-written `Shop` transform.
    pub editor: bool,
}

/// Every mixin of this library, plus a hand-written transform (skipped with
/// the `no-editor` option, or a [`HostConfig`] with `editor: false`).
fn setup(agent: &mut AgentBuilder) -> Result<()> {
    // Safety: native hosts pass a `HostConfig` (or null) as the context;
    // the other modes have none.
    let cfg = unsafe { agent.context().cast::<HostConfig>().as_ref() }.copied();
    let editor = cfg.is_none_or(|c| c.editor);
    patches(agent, editor)
}

fn patches(agent: &mut AgentBuilder, editor: bool) -> Result<()> {
    init_logs(agent.flag("verbose"));
    if let Some(dir) = agent.option("dump").map(PathBuf::from) {
        agent.on_class_dump(move |c| {
            if let Err(e) = write_classes(c, &dir) {
                tracing::error!("cannot dump {}: {e}", c.name);
            }
        });
    }
    agent.add_all()?;
    if editor && !agent.flag("no-editor") {
        shop_transform(agent);
    }
    Ok(())
}

/// What this library does with the classes patchit hands over: `.class`
/// files under `input/`, `original/` and `patched/` of `dir`. `patched/` also
/// gets the classes made for the patched one, so `javap` finds them.
fn write_classes(c: &ClassDump, dir: &Path) -> std::io::Result<()> {
    let extra = c.generated.iter().chain(&c.runtime);
    let files = [
        ("input", &c.name, Some(&c.input)),
        ("original", &c.name, c.original.as_ref()),
        ("patched", &c.name, c.patched.as_ref()),
    ]
    .into_iter()
    .chain(extra.map(|g| ("patched", &g.name, Some(&g.bytes))));
    for (kind, name, bytes) in files {
        let Some(bytes) = bytes else { continue };
        let path = dir.join(kind).join(format!("{name}.class"));
        std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
        std::fs::write(path, bytes)?;
    }
    Ok(())
}

/// Shows what patchit logs. This library has its own copy of `tracing`, so
/// it installs its own subscriber; without one nothing is shown.
fn init_logs(verbose: bool) {
    let level = if verbose {
        tracing::Level::DEBUG
    } else {
        tracing::Level::INFO
    };
    // An error means that a subscriber is already there.
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_max_level(level)
        .try_init();
}

/// Hand-written transform: `Shop.price()` returns twice as much.
fn shop_transform(agent: &mut AgentBuilder) {
    agent.transform("demo/Shop", |bytes, env| {
        let mut e = ClassEditor::parse(bytes)?;
        if !env.can_add_members {
            e = e.retransform();
        }
        e.method("price()I")?.before(At::return_(), |c| {
            c.iconst(2).imul();
        })?;
        Ok(e.finish(env.hierarchy)?)
    });
}

patchit::agent!(setup = setup);

patchit::library!(setup = setup);

/// `static native void demo.Host.init(String options, Host.Config config)`:
/// a Java host starts the patches and passes its settings as an object.
#[unsafe(no_mangle)]
pub extern "system" fn Java_demo_Host_init<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    options: JString<'local>,
    config: JObject<'local>,
) {
    env.with_env(|env| -> Result<()> {
        let options = options.mutf8_chars(env)?.to_string();
        let editor = if config.is_null() {
            true
        } else {
            env.get_field(
                &config,
                jni_str!(jni = patchit::jni, "editor"),
                jni_sig!(jni = patchit::jni, "Z"),
            )?
            .z()?
        };
        patchit::agent::init(env, &options, |agent| patches(agent, editor))?;
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
