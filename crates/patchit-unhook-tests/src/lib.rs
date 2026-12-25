//! Mixins that the tests in `tests/` put into a JVM and take out again,
//! after which they unload this library.

use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use patchit::Result;
use patchit::agent::AgentBuilder;
use patchit::prelude::*;

mod logs;

patchit::java_class! {
    pub Early => early.Early,
    fields { hp: jint },
}

patchit::java_class! {
    pub Loop => early.Loop,
}

patchit::java_class! {
    pub Late => late.Late,
    fields { armor: jint },
}

patchit::java_class! {
    pub Greeter => late.Greeter,
}

#[mixin(target = Early)]
struct EarlyMixin {
    #[unique(default = 0)]
    calls: i32,
}

#[mixin_impl]
impl EarlyMixin {
    #[modify_return_value(method = "value")]
    fn value(&self, env: &mut Env, original: i32) -> Result<i32> {
        let n = self.calls(env)?;
        self.set_calls(env, n + 1)?;
        Ok(original + 100)
    }

    #[wrap_operation(
        method = "name",
        at = invoke("Learly/Early;part(Ljava/lang/String;)Ljava/lang/String;")
    )]
    fn part(env: &mut Env, s: JString, original: Operation<JString>) -> Result<JString> {
        let r = original.call(env, (s,))?;
        Ok(env.new_string(r.to_string().to_uppercase())?)
    }

    #[modify_return_value(method = "unhook")]
    fn unhook(env: &mut Env, _original: JString) -> Result<JString> {
        let r = match patchit::agent::unhook() {
            Ok(_) => "unhooked".to_owned(),
            Err(e) => e.to_string(),
        };
        Ok(env.new_string(r)?)
    }

    #[inject(method = "slow", at = head)]
    fn slow() {
        std::thread::sleep(Duration::from_millis(400));
    }
}

#[mixin(target = Loop)]
struct LoopMixin;

#[mixin_impl]
impl LoopMixin {
    #[modify_expression_value(method = "run", at = invoke("Learly/Loop;step(I)I"))]
    fn step(original: i32) -> i32 {
        original + 41
    }
}

#[mixin(target = Late, mutable = ["armor"])]
struct LateMixin {
    /// Set by a native call in every constructor.
    #[unique(default = |_env, _this| Ok::<_, patchit::Error>(40))]
    bonus: i32,
    #[unique(default = 5)]
    reads: i32,
    /// Makes a `<clinit>`.
    #[unique(static, default = 1000)]
    total: i32,
}

#[mixin_impl]
impl LateMixin {
    #[modify_return_value(method = "value")]
    fn value(&self, env: &mut Env, original: i32) -> Result<i32> {
        let n = self.reads(env)? + 1;
        self.set_reads(env, n)?;
        let armor = self.armor(env)?;
        self.set_armor(env, armor + 1)?;
        let total = Self::total(env)?;
        Ok(original + self.bonus(env)? + n * 100 + total)
    }

    /// Needs a generated method besides the native.
    #[wrap_operation(method = "text", at = concat)]
    fn text(env: &mut Env, n: i32, own: i32, original: Operation<JString>) -> Result<JString> {
        Ok(original.call(env, (n + 1, own + 1))?)
    }

    #[wrap_operation(method = "nested", at = invoke("Llate/Late;twice(I)I"))]
    fn twice(env: &mut Env, x: i32, original: Operation<i32>) -> Result<i32> {
        Ok(original.call(env, (x,))? + 1)
    }
}

#[mixin(target = Greeter)]
struct GreeterMixin;

#[mixin_impl]
impl GreeterMixin {
    #[modify_return_value(method = "greet")]
    fn greet(env: &mut Env, original: JString) -> Result<JString> {
        Ok(env.new_string(format!("{original}!"))?)
    }
}

/// Class dump callbacks that exist.
static CALLBACKS: AtomicI32 = AtomicI32::new(0);

struct Alive;

impl Drop for Alive {
    fn drop(&mut self) {
        CALLBACKS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn setup(agent: &mut AgentBuilder) -> Result<()> {
    logs::init();
    CALLBACKS.fetch_add(1, Ordering::SeqCst);
    let alive = Alive;
    agent.on_class_dump(move |_| {
        let _ = &alive;
    });
    agent.keep_class_dumps();
    agent.add_all()?;
    Ok(())
}

patchit::library!(setup = setup);

/// How much there is of class dumps: callbacks and kept dumps.
#[unsafe(no_mangle)]
pub extern "system" fn mod_dumps() -> jint {
    CALLBACKS.load(Ordering::SeqCst) + patchit::agent::class_dumps().len() as jint
}

/// The mod unloads itself, as an injected one does.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn mod_unload() -> jint {
    // Safety: this library starts no threads and has no other callbacks.
    match unsafe { patchit::agent::unload(Duration::from_secs(20), || {}) } {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
