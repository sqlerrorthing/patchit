//! Patches a javac-compiled class with every built-in injector plus a
//! custom one, and runs it on a real JVM with `-Xverify:all`.

mod common;

use std::path::Path;

use common::*;
use patchit_classfile::{Hierarchy, Opcode};
use patchit_inject::injectors::{Inject, ModifyReturnValue, Redirect};
use patchit_inject::point::{ConstValue, ConstantPoint, FieldAccess};
use patchit_inject::*;

/// A custom injector: multiplies an `int` constant by `factor`, in pure
/// bytecode (no handler).
#[derive(Debug)]
struct MultiplyConstant(i32);

impl Injector for MultiplyConstant {
    fn name(&self) -> &str {
        "multiply_constant"
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()> {
        for &h in targets {
            let is_int = cx
                .insn(h)
                .and_then(point::ConstValue::of)
                .is_some_and(|c| matches!(c, ConstValue::Int(_)));
            if !is_int {
                return Err(Error::custom("not an int constant"));
            }
            cx.after(h).iconst(self.0).imul();
        }
        Ok(())
    }
}

fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

fn hook(name: &str, desc: &str) -> Handler {
    Handler::static_method("fx/Hooks", name, desc)
}

fn patches() -> Vec<Patch> {
    vec![
        Patch::new("CombatMixin")
            .target("fx/Target")
            .inject(
                Injection::new("hp_redirect", Redirect::new(hook("hp", "(Lfx/Target;)I")))
                    .method(m("readHp"))
                    .at(At::new(
                        FieldAccess::new(m("Lfx/Target;hp:I")).with_opcode(Opcode::Getfield),
                    )),
            )
            .inject(
                Injection::new("double_hp", MultiplyConstant(2))
                    .method(m("<init>()V"))
                    .at(At::new(ConstantPoint(ConstValue::Int(20))))
                    .allow(1),
            )
            .inject(
                Injection::new(
                    "on_damage",
                    ModifyReturnValue::new(hook("onDamage", "(ILfx/Target;I)I"))
                        .with_this(true)
                        .with_args(true),
                )
                .method(m("damage(I)I"))
                .at(At::return_()),
            ),
        Patch::new("TickMixin").target("fx/Target").inject(
            Injection::new(
                "on_tick",
                Inject::new(hook("onTick", "(Lfx/Target;Ljava/lang/String;)Z")).cancellable(),
            )
            .method(m("tick"))
            .at(At::head()),
        ),
        Patch::new("MathMixin")
            .target("fx/Target")
            .inject(
                Injection::new("abs", Redirect::new(hook("abs", "(J)J")))
                    .method(m("compute(J)J"))
                    .at(At::invoke("Ljava/lang/Math;abs(J)J").unwrap()),
            )
            .inject(
                Injection::new(
                    "max",
                    Redirect::new(hook("max", "(JJLfx/Target;)J")).with_this(true),
                )
                .method(m("compute(J)J"))
                .at(At::invoke("java/lang/Math.max(JJ)J").unwrap()),
            )
            .inject(
                Injection::new(
                    "greet",
                    ModifyReturnValue::new(hook("greet", "(Ljava/lang/String;)Ljava/lang/String;")),
                )
                .method(m("greet"))
                .at(At::tail()),
            )
            .inject(
                Injection::new("sign", ModifyReturnValue::new(hook("sign", "(I)I")))
                    .method(m("sign(I)I"))
                    .at(At::return_().with_ordinal(1))
                    .allow(1),
            )
            .inject(
                Injection::new("loop_end", Inject::new(hook("loopEnd", "(Lfx/Target;I)V")))
                    .method(m("loop"))
                    .at(At::tail()),
            ),
    ]
}

fn hierarchy(dir: &Path) -> Hierarchy {
    let mut h = Hierarchy::new();
    for f in ["Target", "Hooks", "Main"] {
        h.add_bytes(&std::fs::read(dir.join(format!("fx/{f}.class"))).unwrap())
            .unwrap();
    }
    h.insert("java/lang/String", Some("java/lang/Object"), false);
    h
}

fn java(home: &Path, dir: &Path) -> (bool, String, String) {
    let mut c = tool(home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(dir).arg("fx.Main");
    output(c)
}

#[test]
fn built_in_and_custom_injectors_run() {
    let Some(home) = require_jdk("built_in_and_custom_injectors_run") else {
        return;
    };
    let dir = compile_package(&home, "fx", "inject-run");
    let h = hierarchy(&dir);

    let mut t = Transformer::new();
    for p in patches() {
        t.add(p);
    }
    let path = dir.join("fx/Target.class");
    let bytes = std::fs::read(&path).unwrap();
    let out = t
        .transform(&bytes, &TransformEnv::define(&h))
        .unwrap()
        .expect("Target is targeted");
    assert!(out.natives.is_empty());
    assert!(out.extra_classes.is_empty());
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    std::fs::write(&path, &out.class).unwrap();

    // Untargeted classes are skipped without parsing.
    let hooks = std::fs::read(dir.join("fx/Hooks.class")).unwrap();
    assert!(
        t.transform(&hooks, &TransformEnv::define(&h))
            .unwrap()
            .is_none()
    );

    let (ok, stdout, stderr) = java(&home, &dir);
    assert!(ok, "java failed:\n{stdout}\n{stderr}");
    let expected = "\
hp 99
raw 40
damage 3505
hook tick a
tick a 1
hook tick skip
hook tick b
tick b 2
compute -993
greet hello w!
sign 1 -10 0
loop end n=4
loop 6
";
    assert_eq!(stdout, expected);
}

/// Rust handlers: the call sites are linked to generated natives — in the
/// class itself at definition time, in a bridge class on retransformation.
/// No library is bound, so the first call fails with UnsatisfiedLinkError
/// naming the native, after the class passed verification.
#[test]
fn native_handlers_link_to_target_or_bridge() {
    let Some(home) = require_jdk("native_handlers_link_to_target_or_bridge") else {
        return;
    };
    let dir = compile_package(&home, "fx", "inject-native");
    let h = hierarchy(&dir);
    let mut t = Transformer::new();
    t.add(
        Patch::new("NativeMixin").target("fx/Target").inject(
            Injection::new(
                "on_tick",
                Inject::new(Handler::native("mymod::on_tick")).cancellable(),
            )
            .method(m("tick"))
            .at(At::head()),
        ),
    );
    let bytes = std::fs::read(dir.join("fx/Target.class")).unwrap();

    for (case, env) in [
        ("define", TransformEnv::define(&h)),
        ("retransform", TransformEnv::retransform(&h)),
    ] {
        let run_dir = scratch_dir(&format!("inject-native-{case}"));
        copy_dir(&dir, &run_dir);
        let out = t.transform(&bytes, &env).unwrap().unwrap();
        assert_eq!(out.natives.len(), 1);
        let native = &out.natives[0];
        assert_eq!(native.name, "patchit$mymod__on_tick");
        assert_eq!(native.desc, "(Lfx/Target;Ljava/lang/String;)Z");
        assert_eq!(native.handler.as_str(), "mymod::on_tick");
        std::fs::write(run_dir.join("fx/Target.class"), &out.class).unwrap();
        let owner = if case == "define" {
            assert!(out.extra_classes.is_empty());
            "fx.Target"
        } else {
            assert_eq!(out.extra_classes.len(), 1);
            let bridge = &out.extra_classes[0];
            assert_eq!(bridge.name, "fx/Target$patchit$Bridge");
            std::fs::write(
                run_dir.join("fx/Target$patchit$Bridge.class"),
                &bridge.bytes,
            )
            .unwrap();
            "fx.Target$patchit$Bridge"
        };
        assert_eq!(native.class, owner.replace('.', "/"));

        let (ok, stdout, stderr) = java(&home, &run_dir);
        assert!(!ok, "{case}: expected a link error\n{stdout}");
        assert!(stdout.contains("raw 20"), "{case}: {stdout}");
        let expected = format!("{owner}.patchit$mymod__on_tick(");
        assert!(
            stderr.contains("UnsatisfiedLinkError") && stderr.contains(&expected),
            "{case}: {stderr}"
        );
    }
}
