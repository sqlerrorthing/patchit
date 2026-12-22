//! Transformer behaviour checked on the instruction tree.

use patchit_classfile::{AccessFlags as A, ClassBuilder, ClassNode, Hierarchy, Insn, Opcode};
use patchit_inject::injectors::{Inject, Redirect};
use patchit_inject::point::{ConstValue, ConstantPoint};
use patchit_inject::*;

fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

/// `demo/T` with
/// `void run(int x) { a(); b(); a(); if (x > 0) return; b(); }`
fn class() -> Vec<u8> {
    ClassBuilder::new("demo/T")
        .default_constructor()
        .method(A::PUBLIC, "run", "(I)V", |c| {
            let skip = c.new_label();
            c.invokestatic("demo/T", "a", "()V")
                .invokestatic("demo/T", "b", "()V")
                .invokestatic("demo/T", "a", "()V")
                .iload(1)
                .ifle(skip)
                .return_()
                .place(skip)
                .invokestatic("demo/T", "b", "()V")
                .return_();
        })
        .method(A::STATIC, "a", "()V", |c| {
            c.return_();
        })
        .method(A::STATIC, "b", "()V", |c| {
            c.return_();
        })
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

/// Names of the static methods `run` calls, in order.
fn calls(bytes: &[u8]) -> Vec<String> {
    let c = ClassNode::parse(bytes).unwrap();
    c.method("run", "(I)V")
        .unwrap()
        .code
        .as_ref()
        .unwrap()
        .insns
        .iter()
        .filter_map(|i| match i {
            Insn::Method { name, .. } => Some(name.to_string()),
            Insn::Simple(Opcode::Return) => Some("ret".into()),
            _ => None,
        })
        .collect()
}

fn hook(name: &str) -> Handler {
    Handler::static_method("demo/H", name, "()V")
}

fn call(name: &str) -> Inject {
    Inject::new(hook(name)).with_this(false).with_args(false)
}

fn run(patches: Vec<Patch>) -> Result<TransformOutput> {
    let mut t = Transformer::new();
    for p in patches {
        t.add(p);
    }
    t.transform(&class(), &TransformEnv::define(&Hierarchy::new()))
        .map(Option::unwrap)
}

fn inj(name: &str, at: At) -> Injection {
    Injection::new(name, call(name)).method(m("run")).at(at)
}

#[test]
fn ordinal_shift_and_slice() {
    let out = run(vec![
        Patch::new("p")
            .target("demo/T")
            .inject(inj(
                "before_2nd_a",
                At::invoke("demo/T.a()V").unwrap().with_ordinal(1),
            ))
            .inject(inj(
                "after_1st_b",
                At::invoke("demo/T.b()V")
                    .unwrap()
                    .with_ordinal(0)
                    .with_shift(Shift::After),
            ))
            // `b` calls after the first `a`... up to the last return: only the 2nd `b`
            .inject(inj(
                "sliced_b",
                At::invoke("demo/T.b()V").unwrap().with_slice(
                    Some(At::invoke("demo/T.a()V").unwrap().with_ordinal(1)),
                    Some(At::tail()),
                ),
            ))
            .inject(inj("by_minus_one", At::tail().with_shift(Shift::By(-1)))),
    ])
    .unwrap();
    assert_eq!(
        calls(&out.class),
        [
            "a",
            "b",
            // both anchor at the 2nd `a`; same order, so declaration order
            "before_2nd_a",
            "after_1st_b",
            "a",
            "ret",
            "sliced_b",
            "by_minus_one",
            "b",
            "ret"
        ]
    );
    assert_eq!(out.applied.len(), 4);
    assert!(
        out.applied
            .iter()
            .all(|a| a.points == 1 && a.method == "run(I)V")
    );
}

#[test]
fn injections_at_same_point_keep_order_and_priority() {
    let out = run(vec![
        Patch::new("late")
            .target("demo/T")
            .priority(2000)
            .inject(inj("late", At::head())),
        Patch::new("early")
            .target("demo/T")
            .priority(10)
            .inject(inj("second", At::head()).order(2))
            .inject(inj("first", At::head()).order(1)),
    ])
    .unwrap();
    // Like in Mixin, a later patch sees the earlier patch's code: its HEAD
    // is now the first injected call, so it lands before it.
    assert_eq!(calls(&out.class)[..4], ["late", "first", "second", "a"]);
}

#[test]
fn require_allow_expect() {
    let err =
        run(vec![Patch::new("p").target("demo/T").inject(inj(
            "missing",
            At::invoke("demo/T.nope()V").unwrap(),
        ))])
        .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::NotEnoughTargets {
            required: 1,
            found: 0
        }
    );
    assert_eq!(err.location.patch.as_deref(), Some("p"));
    assert_eq!(err.location.injection.as_deref(), Some("missing"));
    assert!(
        err.to_string()
            .starts_with("demo/T (patch p, injection missing)"),
        "{err}"
    );

    let err =
        run(vec![Patch::new("p").target("demo/T").inject(
            inj("too_many", At::invoke("demo/T.a()V").unwrap()).allow(1),
        )])
        .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::TooManyTargets {
            allowed: 1,
            found: 2
        }
    );

    let out = run(vec![
        Patch::new("p").target("demo/T").inject(
            inj("optional", At::invoke("demo/T.nope()V").unwrap())
                .require(0)
                .expect(1),
        ),
    ])
    .unwrap();
    assert_eq!(out.warnings.len(), 1);
    assert!(out.warnings[0].contains("expected 1"), "{:?}", out.warnings);
}

#[test]
fn redirecting_the_same_call_twice_is_a_conflict() {
    let r = || Redirect::new(Handler::native("h"));
    let err = run(vec![
        Patch::new("p")
            .target("demo/T")
            .inject(
                Injection::new("one", r())
                    .method(m("run"))
                    .at(At::invoke("demo/T.b()V").unwrap()),
            )
            .inject(
                Injection::new("two", r())
                    .method(m("run"))
                    .at(At::invoke("demo/T.b()V").unwrap().with_ordinal(1)),
            ),
    ])
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Conflict);
    assert_eq!(err.location.method.as_deref(), Some("run(I)V"));
}

#[test]
fn natives_are_shared_per_handler_and_descriptor() {
    let native = |id: &str| {
        Inject::new(Handler::native(id))
            .with_this(false)
            .with_args(false)
    };
    let out = run(vec![
        Patch::new("p")
            .target("demo/T")
            .inject(
                Injection::new("x", native("mod::h"))
                    .method(m("run"))
                    .at(At::head()),
            )
            .inject(
                Injection::new("y", native("mod::h"))
                    .method(m("run"))
                    .at(At::tail()),
            )
            .inject(
                Injection::new("z", native("mod.h"))
                    .method(m("run"))
                    .at(At::tail()),
            ),
    ])
    .unwrap();
    let names: Vec<_> = out.natives.iter().map(|n| n.name.as_str()).collect();
    // `mod::h` and `mod.h` sanitize to the same name; the second gets a suffix.
    assert_eq!(names, ["patchit$mod__h", "patchit$mod_h"]);
    let class = ClassNode::parse(&out.class).unwrap();
    let native = class.method("patchit$mod__h", "()V").unwrap();
    assert!(native.access.contains(A::NATIVE | A::STATIC | A::PRIVATE));
}

/// A custom injector that adds a method: fine when defining the class, an
/// error when retransforming it.
#[derive(Debug)]
struct AddsMethod;

impl Injector for AddsMethod {
    fn name(&self) -> &str {
        "adds_method"
    }

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, _: &[InsnHandle]) -> Result<()> {
        cx.class_mut()
            .add_method(A::PRIVATE | A::STATIC, "extra", "()V", |c| {
                c.return_();
            });
        Ok(())
    }
}

#[test]
fn retransformation_cannot_add_members() {
    let mut t = Transformer::new();
    t.add(
        Patch::new("p").target("demo/T").inject(
            Injection::new("add", AddsMethod)
                .method(m("run"))
                .at(At::head()),
        ),
    );
    let h = Hierarchy::new();
    let ok = t
        .transform(&class(), &TransformEnv::define(&h))
        .unwrap()
        .unwrap();
    assert!(
        ClassNode::parse(&ok.class)
            .unwrap()
            .method("extra", "()V")
            .is_some()
    );
    let err = t
        .transform(&class(), &TransformEnv::retransform(&h))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::SchemaChange("extra ()V".into()));

    // Natives may not go into the class either; forcing it is an error too.
    let mut t = Transformer::new();
    t.add(
        Patch::new("p").target("demo/T").inject(
            Injection::new("n", call("x").with_this(false))
                .method(m("run"))
                .at(At::head()),
        ),
    );
    t.add(
        Patch::new("q").target("demo/T").inject(
            Injection::new("n", Inject::new(Handler::native("n")).with_args(false))
                .method(m("run"))
                .at(At::head()),
        ),
    );
    let env = TransformEnv::retransform(&h).with_natives(NativePlacement::Target);
    assert!(matches!(
        t.transform(&class(), &env).unwrap_err().kind,
        ErrorKind::SchemaChange(_)
    ));
    let out = t
        .transform(&class(), &TransformEnv::retransform(&h))
        .unwrap()
        .unwrap();
    assert_eq!(out.natives[0].class, "demo/T$patchit$Bridge");
    let bridge = ClassNode::parse(&out.extra_classes[0].bytes).unwrap();
    assert_eq!(bridge.name, "demo/T$patchit$Bridge");
    assert!(
        bridge
            .method("patchit$n", "(Ldemo/T;)V")
            .unwrap()
            .access
            .contains(A::PUBLIC | A::STATIC | A::NATIVE)
    );
}

#[test]
fn registry_resolves_builtin_and_custom_points() {
    let mut reg = PointRegistry::with_builtins();
    // A custom point: every `iload`.
    reg.register("test:ILOAD", |_| {
        Ok(std::sync::Arc::new(point::OpcodePoint(vec![Opcode::Iload])))
    });
    let spec = AtSpec::new("invoke")
        .target("Ldemo/T;b()V")
        .ordinal(1)
        .shift(Shift::Before);
    let out = run(vec![
        Patch::new("p")
            .target("demo/T")
            .inject(inj("reg_invoke", reg.resolve(&spec).unwrap()))
            .inject(inj(
                "reg_custom",
                reg.resolve(&AtSpec::new("TEST:iload")).unwrap(),
            )),
    ])
    .unwrap();
    // `Before` the second `b` = before the previous real insn (`return`).
    assert_eq!(
        calls(&out.class),
        ["a", "b", "a", "reg_custom", "reg_invoke", "ret", "b", "ret"]
    );

    assert_eq!(
        reg.resolve(&AtSpec::new("nope")).unwrap_err().kind,
        ErrorKind::UnknownPoint("nope".into())
    );
    assert!(matches!(
        reg.resolve(&AtSpec::new("INVOKE")).unwrap_err().kind,
        ErrorKind::BadPointArgs { .. }
    ));
    let c = reg
        .resolve(&AtSpec::new("CONSTANT").arg("intValue", "20"))
        .unwrap();
    assert_eq!(
        format!("{:?}", c.point),
        format!("{:?}", ConstantPoint(ConstValue::Int(20)))
    );
}

/// `demo/V` with `int f(int a, int b) { return a + b; }`.
fn two_ints() -> Vec<u8> {
    ClassBuilder::new("demo/V")
        .default_constructor()
        .method(A::PUBLIC, "f", "(II)I", |c| {
            c.iload(1).iload(2).iadd().ireturn();
        })
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

fn transform_v(inj: Injection) -> Result<TransformOutput> {
    let mut t = Transformer::new();
    t.add(Patch::new("p").target("demo/V").inject(inj.method(m("f"))));
    t.transform(&two_ints(), &TransformEnv::define(&Hierarchy::new()))
        .map(Option::unwrap)
}

#[test]
fn modify_variable_needs_an_unambiguous_local() {
    use patchit_inject::injectors::{LocalSelector, ModifyVariable};
    let h = || Handler::native("h");
    let err = transform_v(
        Injection::new("mv", ModifyVariable::new(h(), LocalSelector::of_type("I"))).at(At::head()),
    )
    .unwrap_err();
    assert!(err.to_string().contains("2 candidates"), "{err}");

    let out = transform_v(
        Injection::new(
            "mv",
            ModifyVariable::new(h(), LocalSelector::of_type("I").ordinal(1)),
        )
        .at(At::head()),
    )
    .unwrap();
    // `b` (slot 2) is read, passed through the handler and written back.
    let class = ClassNode::parse(&out.class).unwrap();
    let insns: Vec<_> = class
        .method("f", "(II)I")
        .unwrap()
        .code
        .as_ref()
        .unwrap()
        .real_insns()
        .map(|(_, i)| i.clone())
        .take(3)
        .collect();
    assert_eq!(insns[0], Insn::Var(Opcode::Iload, 2));
    assert!(matches!(&insns[1], Insn::Method { name, .. } if *name == "patchit$h"));
    assert_eq!(insns[2], Insn::Var(Opcode::Istore, 2));

    // `at_load` matches only loads of the selected variable.
    let mv = ModifyVariable::new(h(), LocalSelector::of_type("I").index(2));
    let at = mv.at_load();
    let out = transform_v(Injection::new("mv", mv).at(at).allow(1)).unwrap();
    let class = ClassNode::parse(&out.class).unwrap();
    let names: Vec<_> = class
        .method("f", "(II)I")
        .unwrap()
        .code
        .as_ref()
        .unwrap()
        .real_insns()
        .map(|(_, i)| format!("{i:?}"))
        .collect();
    assert!(names[2].contains("patchit$h"), "{names:?}");
}

#[test]
fn cancelling_a_value_method_needs_callback_info() {
    let err = transform_v(
        Injection::new("c", Inject::new(Handler::native("h")).cancellable()).at(At::head()),
    )
    .unwrap_err();
    assert!(err.to_string().contains("callback_info"), "{err}");

    let out = transform_v(
        Injection::new(
            "c",
            Inject::new(Handler::native("h"))
                .cancellable()
                .callback_info(),
        )
        .at(At::head()),
    )
    .unwrap();
    assert_eq!(
        out.natives[0].desc,
        "(Ldemo/V;IILpatchit/runtime/CallbackInfoReturnable;)V"
    );
    assert_eq!(
        out.runtime_classes,
        [runtime::CALLBACK_INFO, runtime::CALLBACK_INFO_RETURNABLE]
    );
}

#[test]
fn registry_knows_new_points() {
    let reg = PointRegistry::with_builtins();
    for name in ["CTOR_HEAD", "LOAD", "STORE", "INVOKEDYNAMIC", "CONCAT"] {
        assert!(reg.contains(name), "{name}");
    }
    let out = transform_v(
        Injection::new("ld", call("ld"))
            .at(reg
                .resolve(&AtSpec::new("LOAD").arg("index", "2").arg("type", "I"))
                .unwrap())
            .allow(1),
    )
    .unwrap();
    assert_eq!(out.applied[0].points, 1);
}

/// `invokedynamic` points tell bootstrap methods, interfaces and the
/// methods behind function objects apart.
#[test]
fn invokedynamic_points() {
    use patchit_classfile::{Constant, Handle, HandleKind};
    let handle = |owner: &'static str, name: &'static str, desc: &'static str| Handle {
        kind: HandleKind::InvokeStatic,
        owner: owner.into(),
        name: name.into(),
        desc: desc.into(),
        interface: false,
    };
    let h = Hierarchy::new();
    let class = ClassBuilder::new("demo/Dyn")
        .method(A::STATIC, "m", "()V", |c| {
            for (interface, method) in [("A", "one"), ("A", "two"), ("B", "one")] {
                let meta = handle("java/lang/invoke/LambdaMetafactory", "metafactory", "()V");
                let args = vec![
                    Constant::MethodType("()V".into()),
                    Constant::MethodHandle(handle("demo/Dyn", method, "()V")),
                    Constant::MethodType("()V".into()),
                ];
                c.invokedynamic("run", format!("()Lx/{interface};"), meta, args)
                    .pop();
            }
            let concat = handle("java/lang/invoke/StringConcatFactory", "makeConcat", "()V");
            c.iconst(1)
                .invokedynamic("makeConcat", "(I)Ljava/lang/String;", concat, vec![])
                .pop()
                .return_();
        })
        .to_bytes(&h)
        .unwrap();
    let node = patchit_classfile::ClassNode::parse(&class).unwrap();
    let method = node.methods.iter().find(|m| m.name == "m").unwrap();
    let cx = PointContext {
        class: &node,
        method,
        code: method.code.as_ref().unwrap(),
    };
    let reg = PointRegistry::with_builtins();
    let count = |spec: AtSpec| reg.resolve(&spec).unwrap().resolve(&cx).unwrap().len();
    let dynamic = || AtSpec::new("INVOKEDYNAMIC");
    let lambda = || AtSpec::new("LAMBDA");
    assert_eq!(count(dynamic()), 4);
    assert_eq!(count(dynamic().target("run")), 3);
    assert_eq!(count(dynamic().target("run()Lx/B;")), 1);
    let factory = "Ljava/lang/invoke/StringConcatFactory;*";
    assert_eq!(count(dynamic().target(factory)), 1);
    assert_eq!(count(lambda()), 3);
    assert_eq!(count(lambda().target("x.A")), 2);
    assert_eq!(count(lambda().arg("method", "Ldemo/Dyn;one")), 2);
    assert_eq!(count(lambda().target("Lx/A;").arg("method", "one")), 1);
    assert_eq!(count(AtSpec::new("CONCAT")), 1);
}

/// Array accesses are told apart by the field the array came from, also
/// through locals and `dup2` (`a[i] += v`), and by type.
#[test]
fn array_points() {
    let h = Hierarchy::new();
    let class = ClassBuilder::new("demo/Arr")
        .field(A::STATIC, "a", "[I")
        .field(A::STATIC, "b", "[I")
        .field(A::STATIC, "grid", "[[J")
        .method(A::STATIC, "m", "(I)V", |c| {
            let other = c.new_label();
            // int[] x = a; x[i ? 0 : 1] += 2;
            c.getstatic("demo/Arr", "a", "[I").astore(1).aload(1);
            let join = c.new_label();
            c.iload(0).ifeq(other).iconst(0).goto(join);
            c.place(other).iconst(1).place(join);
            c.dup2().iaload().iconst(2).iadd().iastore();
            // b[0]; grid[0][0]; b.length
            c.getstatic("demo/Arr", "b", "[I").iconst(0).iaload().pop();
            c.getstatic("demo/Arr", "grid", "[[J")
                .iconst(0)
                .aaload()
                .iconst(0)
                .laload()
                .pop2();
            c.getstatic("demo/Arr", "b", "[I").arraylength().pop();
            c.return_();
        })
        .to_bytes(&h)
        .unwrap();
    let node = patchit_classfile::ClassNode::parse(&class).unwrap();
    let method = node.methods.iter().find(|m| m.name == "m").unwrap();
    let cx = PointContext {
        class: &node,
        method,
        code: method.code.as_ref().unwrap(),
    };
    let reg = PointRegistry::with_builtins();
    let count = |spec: AtSpec| reg.resolve(&spec).unwrap().resolve(&cx).unwrap().len();
    let get = || AtSpec::new("ARRAY_GET");
    let set = || AtSpec::new("ARRAY_SET");
    let length = || AtSpec::new("ARRAY_LENGTH");
    assert_eq!(count(get()), 4);
    assert_eq!(count(get().target("a")), 1);
    assert_eq!(count(get().target("Ldemo/Arr;b:[I")), 1);
    assert_eq!(count(get().target("grid")), 2);
    assert_eq!(count(get().target("grid").arg("type", "[[J")), 1);
    assert_eq!(count(get().arg("type", "[I")), 2);
    assert_eq!(count(set()), 1);
    assert_eq!(count(set().target("a")), 1);
    assert_eq!(count(set().target("b")), 0);
    assert_eq!(count(length().target("b")), 1);
    assert_eq!(count(length().target("a")), 0);
}
