//! CallbackInfo(Returnable), CTOR_HEAD, ModifyVariable, ModifyConstant,
//! ModifyArg and Overwrite on a javac-compiled class, run on a real JVM with
//! `-Xverify:all`. The runtime classes go on the boot class path, as the
//! agent will define them.

mod common;

use std::path::Path;

use common::*;
use patchit_classfile::Hierarchy;
use patchit_inject::injectors::*;
use patchit_inject::point::{ConstValue, ConstantPoint};
use patchit_inject::*;

fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

fn hook(name: &str, desc: &str) -> Handler {
    Handler::static_method("ex/Hooks", name, desc)
}

const CI: &str = "Lpatchit/runtime/CallbackInfo;";
const CIR: &str = "Lpatchit/runtime/CallbackInfoReturnable;";

fn patch() -> Patch {
    Patch::new("SubjectMixin")
        .target("ex/Subject")
        .inject(
            Injection::new(
                "ctor_head",
                Inject::new(hook("ctorHead", "(Lex/Subject;I)V")),
            )
            .method(m("<init>(I)V"))
            .at(At::ctor_head()),
        )
        .inject(
            Injection::new(
                "score_head",
                Inject::new(hook("scoreHead", &format!("(Lex/Subject;I{CIR})V")))
                    .cancellable()
                    .callback_info(),
            )
            .method(m("score"))
            .at(At::head()),
        )
        .inject({
            let mv = ModifyVariable::new(
                hook("bonus", "(I)I"),
                LocalSelector::of_type("I").name("bonus"),
            );
            let at = mv.at_store();
            Injection::new("bonus", mv)
                .method(m("score"))
                .at(at)
                .allow(1)
        })
        .inject(
            Injection::new(
                "title_const",
                ModifyConstant::new(hook("titleConst", "(Ljava/lang/String;)Ljava/lang/String;")),
            )
            .method(m("title"))
            .at(At::new(ConstantPoint(ConstValue::String("Title".into())))),
        )
        .inject(
            Injection::new(
                "title_return",
                Inject::new(hook("titleReturn", &format!("(Lex/Subject;{CIR})V")))
                    .cancellable()
                    .callback_info(),
            )
            .method(m("title"))
            .at(At::return_()),
        )
        .inject(
            Injection::new("pi", ModifyConstant::new(hook("pi", "(D)D")))
                .method(m("area"))
                .at(At::new(ConstantPoint(ConstValue::Double(3.0)))),
        )
        .inject(
            Injection::new("join_n", ModifyArg::new(hook("times10", "(I)I"), 1))
                .method(m("callJoin"))
                .at(At::invoke(
                    "Lex/Subject;join(Ljava/lang/String;ILjava/lang/String;)Ljava/lang/String;",
                )
                .unwrap()),
        )
        .inject(
            Injection::new(
                "join_b",
                ModifyArg::new(
                    hook(
                        "lastArg",
                        "(Ljava/lang/String;ILjava/lang/String;)Ljava/lang/String;",
                    ),
                    2,
                )
                .all_args(),
            )
            .method(m("callJoin"))
            .at(At::invoke("join").unwrap()),
        )
        .inject(
            Injection::new("legacy", Overwrite::new(hook("legacy", "(Lex/Subject;J)J")))
                .method(m("legacy(J)J"))
                .at(At::head()),
        )
        .inject(
            Injection::new(
                "hello",
                Inject::new(hook("hello", &format!("(Lex/Subject;{CI})V")))
                    .cancellable()
                    .callback_info(),
            )
            .method(m("hello"))
            .at(At::head()),
        )
        .inject(
            Injection::new(
                "param",
                ModifyVariable::new(
                    hook("param", "(I)I"),
                    LocalSelector::of_type("I").args_only(),
                ),
            )
            .method(m("param"))
            .at(At::head()),
        )
}

fn write_runtime(dir: &Path) {
    for c in runtime::all() {
        let p = dir.join(format!("{}.class", c.name));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, &c.bytes).unwrap();
    }
}

#[test]
fn callback_info_ctor_head_and_modifiers_run() {
    let Some(home) = require_jdk("callback_info_ctor_head_and_modifiers_run") else {
        return;
    };
    let rt = scratch_dir("inject-runtime");
    write_runtime(&rt);
    let dir = compile_package_with(&home, "ex", "inject-ex", Some(&rt));

    let mut h = Hierarchy::new();
    for f in ["Subject", "Base", "Hooks", "Main"] {
        h.add_bytes(&std::fs::read(dir.join(format!("ex/{f}.class"))).unwrap())
            .unwrap();
    }
    h.insert("java/lang/String", Some("java/lang/Object"), false);

    let mut t = Transformer::new();
    t.add(patch());
    let path = dir.join("ex/Subject.class");
    let out = t
        .transform(&std::fs::read(&path).unwrap(), &TransformEnv::define(&h))
        .unwrap()
        .unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(
        out.runtime_classes,
        [runtime::CALLBACK_INFO, runtime::CALLBACK_INFO_RETURNABLE]
    );
    std::fs::write(&path, &out.class).unwrap();

    let mut c = tool(&home, "java");
    c.arg("-Xverify:all")
        .arg(format!("-Xbootclasspath/a:{}", rt.display()))
        .arg("-cp")
        .arg(&dir)
        .arg("ex.Main");
    let stdout = run(c);
    let expected = "\
ctor_head base=b4 x=4
score 1007 777
title Title!?
area 16.0
join x50y|50
legacy 200
hook hello hello
param 6
log ctor;
";
    assert_eq!(stdout, expected);
}

#[test]
fn runtime_classes_are_valid() {
    let Some(home) = require_jdk("runtime_classes_are_valid") else {
        return;
    };
    let rt = scratch_dir("inject-runtime-javap");
    write_runtime(&rt);
    let mut c = tool(&home, "javap");
    c.arg("-cp")
        .arg(&rt)
        .arg("patchit.runtime.CallbackInfo")
        .arg("patchit.runtime.CallbackInfoReturnable");
    let out = run(c);
    assert!(out.contains("public void cancel();"), "{out}");
    assert!(
        out.contains("public class patchit.runtime.CallbackInfoReturnable extends patchit.runtime.CallbackInfo"),
        "{out}"
    );
    assert!(
        out.contains("public void setReturnValue(java.lang.Object);"),
        "{out}"
    );
}

#[test]
fn unique_fields_are_added_and_initialized() {
    let Some(home) = require_jdk("unique_fields_are_added_and_initialized") else {
        return;
    };
    let dir = compile_package(&home, "uq", "inject-uq");
    let mut h = Hierarchy::new();
    for f in ["Counter", "Base", "Hooks", "Main"] {
        h.add_bytes(&std::fs::read(dir.join(format!("uq/{f}.class"))).unwrap())
            .unwrap();
    }
    let mut t = Transformer::new();
    t.add(
        Patch::new("CounterMixin")
            .target("uq/Counter")
            .unique(UniqueField::new("kills", "I", FieldInit::constant(3)))
            .unique(UniqueField::new(
                "big",
                "J",
                FieldInit::constant(1i64 << 40),
            ))
            .unique(UniqueField::new("ratio", "D", FieldInit::constant(0.5f64)))
            .unique(UniqueField::new("flag", "Z", FieldInit::constant(1)))
            .unique(
                UniqueField::new("label", "Ljava/lang/String;", FieldInit::constant("hi"))
                    .access(patchit_classfile::AccessFlags::PUBLIC),
            )
            .unique(UniqueField::new(
                "name",
                "Ljava/lang/String;",
                FieldInit::Handler(Handler::static_method(
                    "uq/Hooks",
                    "initName",
                    "(Ljava/lang/Object;)Ljava/lang/String;",
                )),
            ))
            .unique(UniqueField::new(
                "empty",
                "Ljava/lang/Object;",
                FieldInit::JvmDefault,
            ))
            .mutable("limit")
            .mutable("TOKEN")
            .mutable("missing"),
    );
    let path = dir.join("uq/Counter.class");
    let bytes = std::fs::read(&path).unwrap();
    let out = t
        .transform(&bytes, &TransformEnv::define(&h))
        .unwrap()
        .unwrap();
    assert_eq!(out.added_fields.len(), 7);
    assert!(out.skipped_fields.is_empty());
    assert!(out.still_final.is_empty());
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    assert!(out.warnings[0].contains("no field missing"));
    std::fs::write(&path, &out.class).unwrap();

    let mut c = tool(&home, "java");
    c.arg("-Xverify:all")
        .arg("-cp")
        .arg(&dir)
        .arg("uq.Main")
        .arg("final");
    let line = "kills=3(p) big=1099511627776(p) ratio=0.5(p) flag=true(p) label=hi \
                name=named:t7(p) empty=null(p)";
    assert_eq!(
        run(c),
        format!(
            "{line}\n{}\nfinal false false limit=99 token=tok\n",
            line.replace("t7", "t3")
        )
    );

    // Retransforming: nothing is added, the rest of the patch still applies.
    let out = t
        .transform(&bytes, &TransformEnv::retransform(&h))
        .unwrap()
        .unwrap();
    assert!(out.added_fields.is_empty());
    assert_eq!(out.skipped_fields.len(), 7);
    assert_eq!(out.skipped_fields[0], "kills:I");
    assert_eq!(out.still_final, ["limit:I", "TOKEN:Ljava/lang/Object;"]);
}

#[test]
fn unique_field_errors() {
    let Some(home) = require_jdk("unique_field_errors") else {
        return;
    };
    let dir = compile_package(&home, "uq", "inject-uq-errors");
    let bytes = std::fs::read(dir.join("uq/Counter.class")).unwrap();
    let h = Hierarchy::new();
    let err = |f: UniqueField| {
        let mut t = Transformer::new();
        t.add(Patch::new("M").target("uq/Counter").unique(f));
        t.transform(&bytes, &TransformEnv::define(&h))
            .unwrap_err()
            .to_string()
    };
    let e = err(UniqueField::new("x", "I", FieldInit::constant(1)));
    assert!(e.contains("already has a field"), "{e}");
    let e = err(UniqueField::new("y", "J", FieldInit::constant(1)));
    assert!(e.contains("does not fit"), "{e}");
}
