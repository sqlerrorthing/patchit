//! MixinExtras-style injectors (ModifyExpressionValue, WrapWithCondition,
//! ModifyReceiver) and the INVOKE_ASSIGN / NEW(desc) points on a
//! javac-compiled class, run on a real JVM with `-Xverify:all`.

mod common;

use common::*;
use patchit_classfile::{ClassNode, Hierarchy, Insn, Opcode};
use patchit_inject::injectors::*;
use patchit_inject::point::FieldAccess;
use patchit_inject::*;

fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

fn hook(name: &str, desc: &str) -> Handler {
    Handler::static_method("mx/Hooks", name, desc)
}

const BASE: &str = "Lmx/Cart;base(I)I";

fn patch() -> Patch {
    Patch::new("CartMixin")
        .target("mx/Cart")
        // Two handlers on the same call: applied in order.
        .inject(
            Injection::new(
                "plus_one",
                ModifyExpressionValue::new(hook("plusOne", "(I)I")),
            )
            .method(m("price"))
            .at(At::invoke(BASE).unwrap()),
        )
        .inject(
            Injection::new(
                "twice",
                ModifyExpressionValue::new(hook("twice", "(ILmx/Cart;)I")).with_this(true),
            )
            .method(m("price"))
            .at(At::invoke(BASE).unwrap()),
        )
        .inject(
            Injection::new(
                "count",
                ModifyExpressionValue::new(hook("countRead", "(I)I")),
            )
            .method(m("price"))
            .at(At::new(
                FieldAccess::new(m("Lmx/Cart;count:I")).with_opcode(Opcode::Getfield),
            )),
        )
        .inject(
            Injection::new("seven", ModifyExpressionValue::new(hook("seven", "(I)I")))
                .method(m("price"))
                .at(At::constant(7)),
        )
        .inject(
            Injection::new(
                "box",
                ModifyExpressionValue::new(hook("box", "(Lmx/Box;)Lmx/Box;")),
            )
            .method(m("boxes"))
            .at(At::new_with("mx/Box", "(I)V")),
        )
        .inject(
            Injection::new(
                "allow_note",
                WrapWithCondition::new(hook("allowNote", "(Lmx/Cart;Ljava/lang/String;)Z")),
            )
            .method(m("record"))
            .at(At::invoke("Lmx/Cart;note(Ljava/lang/String;)V").unwrap()),
        )
        .inject(
            Injection::new(
                "allow_note2",
                WrapWithCondition::new(hook(
                    "allowNote2",
                    "(Lmx/Cart;Ljava/lang/String;Ljava/lang/String;Lmx/Cart;)Z",
                ))
                .with_this(true)
                // 2 operands + 1 parameter of `record`.
                .values(3),
            )
            .method(m("record"))
            .at(At::invoke("note").unwrap()),
        )
        .inject(
            Injection::new(
                "allow_count",
                WrapWithCondition::new(hook("allowCount", "(Lmx/Cart;I)Z")),
            )
            .method(m("record"))
            .at(At::new(
                FieldAccess::new(m("Lmx/Cart;count:I")).with_opcode(Opcode::Putfield),
            )),
        )
        .inject(
            Injection::new(
                "recv_label",
                ModifyReceiver::new(hook("recvLabel", "(Lmx/Cart;Ljava/lang/String;)Lmx/Cart;")),
            )
            .method(m("describe"))
            .at(At::invoke("label").unwrap()),
        )
        .inject(
            Injection::new(
                "recv_name",
                ModifyReceiver::new(hook("recvName", "(Lmx/Cart;Lmx/Cart;)Lmx/Cart;"))
                    .with_this(true),
            )
            .method(m("describe"))
            .at(At::new(
                FieldAccess::new(m("Lmx/Cart;name:Ljava/lang/String;"))
                    .with_opcode(Opcode::Getfield),
            )),
        )
        .inject(
            Injection::new(
                "assigned",
                Inject::new(hook("assigned", "(Lmx/Cart;)V")).with_this(true),
            )
            .method(m("assign"))
            .at(At::invoke_assign(BASE).unwrap()),
        )
        .inject(
            Injection::new("sliced", ModifyExpressionValue::new(hook("sliced", "(I)I")))
                .method(m("sliced"))
                .at(At::invoke(BASE)
                    .unwrap()
                    .with_ordinal(1)
                    .with_slice(Some(At::invoke(BASE).unwrap().with_ordinal(1)), None)),
        )
}

#[test]
fn extras_run() {
    let Some(home) = require_jdk("extras_run") else {
        return;
    };
    let dir = compile_package(&home, "mx", "extras-mx");
    let mut h = Hierarchy::new();
    for f in ["Cart", "Box", "Hooks", "Main"] {
        h.add_bytes(&std::fs::read(dir.join(format!("mx/{f}.class"))).unwrap())
            .unwrap();
    }
    h.insert("java/lang/String", Some("java/lang/Object"), false);

    let mut t = Transformer::new();
    t.add(patch());
    let path = dir.join("mx/Cart.class");
    let bytes = std::fs::read(&path).unwrap();
    for env in [TransformEnv::define(&h), TransformEnv::retransform(&h)] {
        let out = t.transform(&bytes, &env).unwrap().unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        assert!(out.runtime_classes.is_empty());
    }
    let out = t
        .transform(&bytes, &TransformEnv::define(&h))
        .unwrap()
        .unwrap();
    std::fs::write(&path, &out.class).unwrap();

    let mut c = tool(&home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(&dir).arg("mx.Main");
    let stdout = run(c);
    let expected = "\
price 234
boxes i1!,ss
record a; 4
describe alt!main
assign 20 hook;w=20;
sliced 1060
";
    assert_eq!(stdout, expected);
}

/// INVOKE_ASSIGN lands after the store of the result; NEW with a
/// constructor descriptor picks one of two `new`s.
#[test]
fn invoke_assign_and_new_desc_points() {
    let Some(home) = require_jdk("invoke_assign_and_new_desc_points") else {
        return;
    };
    let dir = compile_package(&home, "mx", "extras-points");
    let bytes = std::fs::read(dir.join("mx/Cart.class")).unwrap();
    let class = ClassNode::parse(&bytes).unwrap();
    let find = |method: &str, at: &At| {
        let mm = class.methods.iter().find(|x| x.name == method).unwrap();
        let code = mm.code.as_ref().unwrap();
        let cx = PointContext {
            class: &class,
            method: mm,
            code,
        };
        (at.resolve(&cx).unwrap(), code.insns.clone())
    };

    let (found, insns) = find("assign", &At::invoke_assign(BASE).unwrap());
    assert_eq!(found.len(), 1);
    let prev = insns[..found[0]]
        .iter()
        .rev()
        .find(|i| !i.is_pseudo())
        .unwrap();
    assert!(matches!(prev, Insn::Var(Opcode::Istore, _)), "{prev:?}");

    // Through the registry, as macros and data specs do.
    let reg = PointRegistry::with_builtins();
    for (target, n) in [
        ("Lmx/Box;<init>(I)V", 1),
        ("Lmx/Box;(Ljava/lang/String;)", 1),
        ("mx/Box", 2),
        ("Lmx/Box;<init>(J)V", 0),
    ] {
        let at = reg.resolve(&AtSpec::new("NEW").target(target)).unwrap();
        let (found, insns) = find("boxes", &at);
        assert_eq!(found.len(), n, "{target}");
        for i in found {
            assert!(matches!(insns[i], Insn::Type(Opcode::New, _)));
        }
    }
    let at = reg
        .resolve(&AtSpec::new("invoke_assign").target(BASE))
        .unwrap();
    assert_eq!(find("sliced", &at).0.len(), 3);
}

#[test]
fn unsupported_targets_are_errors() {
    let Some(home) = require_jdk("unsupported_targets_are_errors") else {
        return;
    };
    let dir = compile_package(&home, "mx", "extras-errors");
    let bytes = std::fs::read(dir.join("mx/Cart.class")).unwrap();
    let h = Hierarchy::new();
    let err = |inj: Injection| {
        let mut t = Transformer::new();
        t.add(Patch::new("M").target("mx/Cart").inject(inj));
        t.transform(&bytes, &TransformEnv::define(&h))
            .unwrap_err()
            .to_string()
    };
    // A condition on a call that returns a value.
    let e = err(
        Injection::new("c", WrapWithCondition::new(hook("x", "(Lmx/Cart;I)Z")))
            .method(m("price"))
            .at(At::invoke(BASE).unwrap()),
    );
    assert!(e.contains("wrap_with_condition"), "{e}");
    // The value of a void call.
    let e = err(
        Injection::new("v", ModifyExpressionValue::new(hook("x", "()V")))
            .method(m("record"))
            .at(At::invoke("note").unwrap()),
    );
    assert!(e.contains("modify_expression_value"), "{e}");
    // A constructor call cannot change its receiver.
    let e = err(Injection::new("r", ModifyReceiver::new(hook("x", "()V")))
        .method(m("<init>"))
        .at(At::invoke("Ljava/lang/Object;<init>()V").unwrap()));
    assert!(e.contains("modify_receiver"), "{e}");
}
