//! Mixins built into a JVMTI agent.
//!
//! ```text
//! cargo build -p patchit-agent-example
//! javac -d /tmp/demo crates/patchit-agent-example/java/demo/*.java
//!
//! # at startup
//! java -agentpath:target/debug/libpatchit_agent_example.so=verbose -cp /tmp/demo demo.Main
//!
//! # into a running JVM
//! java -cp /tmp/demo demo.Main wait          # prints "READY <pid>"
//! jcmd <pid> JVMTI.agent_load $PWD/target/debug/libpatchit_agent_example.so verbose
//! ```
//!
//! The whole agent is the [`patchit::agent!`] line at the end: it exports
//! `Agent_OnLoad`/`Agent_OnAttach`, which build the patches with [`setup`]
//! and install them.

use patchit::Result;
use patchit::agent::AgentBuilder;
use patchit::inject::{At, ClassEditor};
use patchit::prelude::*;

patchit::java_class! {
    pub Game => demo.Game,
    fields { hp: jint },
}

patchit::java_class! {
    pub Late => demo.Late,
}

#[mixin(target = Game)]
struct GameMixin;

#[mixin_impl]
impl GameMixin {
    /// Damage that would take more than the remaining hp is ignored.
    #[inject(method = "damage", at = head, cancellable)]
    fn on_damage(&self, env: &mut Env, amount: i32, ci: &mut CallbackInfo) -> Result<()> {
        if amount > self.hp(env)? {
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
    fn shout(env: &mut Env, s: JString, original: Operation<JString>) -> Result<JString> {
        let r = original.call(env, (s,))?;
        Ok(env.new_string(r.to_string().to_uppercase())?)
    }

    #[modify_constant(method = "maxHp", constant = int(100))]
    fn max_hp(original: i32) -> i32 {
        original * 3
    }
}

#[mixin(target = Late)]
struct LateMixin;

#[mixin_impl]
impl LateMixin {
    #[modify_return_value(method = "value")]
    fn value(original: i32) -> i32 {
        original + 41
    }
}

/// Every mixin of this library, plus a hand-written transform (skipped with
/// the `no-editor` option).
fn setup(agent: &mut AgentBuilder) -> Result<()> {
    agent.add_all()?;
    if !agent.flag("no-editor") {
        // Shop.price() returns twice as much.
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
    Ok(())
}

patchit::agent!(setup = setup);
