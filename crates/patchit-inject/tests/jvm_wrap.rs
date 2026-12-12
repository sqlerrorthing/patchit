//! WrapOperation on a javac-compiled class, run on a real JVM with
//! `-Xverify:all`: private, static, interface and void calls, and field
//! reads and writes.

mod common;

use std::path::Path;

use common::*;
use patchit_classfile::{Hierarchy, Opcode};
use patchit_inject::injectors::WrapOperation;
use patchit_inject::point::FieldAccess;
use patchit_inject::*;

const OP: &str = "Lpatchit/runtime/Operation;";

fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

fn wrap(name: &str, desc: &str) -> WrapOperation {
    WrapOperation::new(Handler::static_method("wo/Hooks", name, desc))
}

fn field(target: &str, op: Opcode) -> At {
    At::new(FieldAccess::new(m(target)).with_opcode(op))
}

fn patch() -> Patch {
    Patch::new("ShopMixin")
        .target("wo/Shop")
        .inject(
            Injection::new(
                "price",
                wrap("price", &format!("(Lwo/Shop;I{OP}Lwo/Shop;)I")).with_this(true),
            )
            .method(m("total"))
            .at(At::invoke("Lwo/Shop;price(I)I").unwrap()),
        )
        .inject(
            Injection::new(
                "tag",
                wrap(
                    "tag",
                    &format!("(Ljava/lang/String;{OP})Ljava/lang/String;"),
                ),
            )
            .method(m("label"))
            .at(At::invoke("tag").unwrap()),
        )
        .inject(
            Injection::new("size", wrap("size", &format!("(Ljava/util/List;{OP})I")))
                .method(m("size"))
                .at(At::invoke("Ljava/util/List;size()I").unwrap()),
        )
        .inject(
            Injection::new(
                "read_stock",
                wrap("readStock", &format!("(Lwo/Shop;{OP})I")),
            )
            .method(m("sell"))
            .at(field("Lwo/Shop;stock:I", Opcode::Getfield)),
        )
        .inject(
            Injection::new(
                "write_stock",
                wrap("writeStock", &format!("(Lwo/Shop;I{OP})V")),
            )
            .method(m("sell"))
            .at(field("Lwo/Shop;stock:I", Opcode::Putfield)),
        )
        .inject(
            Injection::new("write_sold", wrap("writeSold", &format!("(I{OP})V")))
                .method(m("sell"))
                .at(field("Lwo/Shop;sold:I", Opcode::Putstatic)),
        )
        .inject(
            Injection::new(
                "log",
                wrap(
                    "note",
                    &format!("(Lwo/Shop;Ljava/lang/StringBuilder;{OP})V"),
                ),
            )
            .method(m("log"))
            .at(At::invoke("note").unwrap()),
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
fn wrap_operation_runs() {
    let Some(home) = require_jdk("wrap_operation_runs") else {
        return;
    };
    let rt = scratch_dir("wrap-runtime");
    write_runtime(&rt);
    let dir = compile_package_with(&home, "wo", "wrap-wo", Some(&rt));

    let mut h = Hierarchy::new();
    for f in ["Shop", "Hooks", "Main"] {
        h.add_bytes(&std::fs::read(dir.join(format!("wo/{f}.class"))).unwrap())
            .unwrap();
    }
    h.insert("java/lang/String", Some("java/lang/Object"), false);

    let mut t = Transformer::new();
    t.add(patch());
    let path = dir.join("wo/Shop.class");
    let bytes = std::fs::read(&path).unwrap();
    for env in [TransformEnv::define(&h), TransformEnv::retransform(&h)] {
        let out = t.transform(&bytes, &env).unwrap().unwrap();
        assert_eq!(out.runtime_classes, [runtime::OPERATION]);
        assert!(out.extra_classes.is_empty(), "no member is added");
    }
    let out = t
        .transform(&bytes, &TransformEnv::retransform(&h))
        .unwrap()
        .unwrap();
    std::fs::write(&path, &out.class).unwrap();

    let mut c = tool(&home, "java");
    c.arg("-Xverify:all")
        .arg(format!("-Xbootclasspath/a:{}", rt.display()))
        .arg("-cp")
        .arg(&dir)
        .arg("wo.Main");
    let stdout = run(c);
    let expected = "\
total 1031
label [[a]]
size -1 2
sell 30000 sold 11
log xnull
";
    assert_eq!(stdout, expected);
}

#[test]
fn constructors_cannot_be_wrapped() {
    let h = Hierarchy::new();
    let class = patchit_classfile::ClassBuilder::new("demo/A")
        .default_constructor()
        .to_bytes(&h)
        .unwrap();
    let mut t = Transformer::new();
    t.add(
        Patch::new("P").target("demo/A").inject(
            Injection::new("ctor", wrap("x", "()V"))
                .method(m("<init>"))
                .at(At::invoke("<init>").unwrap()),
        ),
    );
    let err = t.transform(&class, &TransformEnv::define(&h)).unwrap_err();
    assert!(err.to_string().contains("wrap_operation"), "{err}");
}
