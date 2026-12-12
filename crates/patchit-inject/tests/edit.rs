//! `ClassEditor`: hand-written patches of a javac-compiled class, run on a
//! real JVM with `-Xverify:all`.

mod common;

use common::*;
use patchit_classfile::{AccessFlags, ClassNode, Hierarchy, Insn, Opcode};
use patchit_inject::*;

fn patch(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut e = ClassEditor::parse(bytes)?.retransform();
    e.method("score(I)I")?
        // double every result
        .before(At::return_(), |c| {
            c.iconst(2).imul();
        })?
        // if (x == 42) return -1;  (added after, so it is not doubled)
        .before(At::head(), |c| {
            let go_on = c.new_label();
            c.iload(1)
                .iconst(42)
                .if_icmpne(go_on)
                .iconst(-1)
                .ireturn()
                .place(go_on);
        })?
        // Math.abs(x) -> Math.max(x, 0)
        .replace(At::invoke("Ljava/lang/Math;abs(I)I")?, |c, _| {
            c.iconst(0).invokestatic("java/lang/Math", "max", "(II)I");
        })?;
    e.method("greet")?.before(At::return_(), |c| {
        c.invokevirtual("java/lang/String", "toUpperCase", "()Ljava/lang/String;");
    })?;
    e.method("names")?
        // new ArrayList<>() -> new LinkedList<>()
        .replace(At::new_instance("java/util/ArrayList"), |c, _| {
            c.new_("java/util/LinkedList");
        })?
        .replace(At::invoke("Ljava/util/ArrayList;<init>()V")?, |c, _| {
            c.invokespecial("java/util/LinkedList", "<init>", "()V");
        })?
        // l.add("z") before returning
        .before(At::return_(), |c| {
            c.dup()
                .ldc("z")
                .invokeinterface("java/util/List", "add", "(Ljava/lang/Object;)Z")
                .pop();
        })?;
    e.finish(&Hierarchy::new())
}

#[test]
fn edited_class_runs() {
    let Some(home) = require_jdk("edited_class_runs") else {
        return;
    };
    let dir = compile_package(&home, "ed", "edit-run");
    let path = dir.join("ed/Calc.class");
    let bytes = std::fs::read(&path).unwrap();
    let mut c = tool(&home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(&dir).arg("ed.Calc");
    assert_eq!(run(c), "6\n43\n100\nHello, world\n[a, b]\n");

    let out = patch(&bytes).unwrap();
    let node = ClassNode::parse(&out).unwrap();
    let names = node.method("names", "()Ljava/util/List;").unwrap();
    assert!(!names.code.as_ref().unwrap().insns.iter().any(|i| matches!(
        i,
        Insn::Type(Opcode::New, t) if *t == "java/util/ArrayList"
    )));
    // Untouched methods keep their original frames and maxs.
    let orig = ClassNode::parse(&bytes).unwrap();
    assert_eq!(
        node.method("main", "([Ljava/lang/String;)V"),
        orig.method("main", "([Ljava/lang/String;)V")
    );

    std::fs::write(&path, out).unwrap();
    let mut c = tool(&home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(&dir).arg("ed.Calc");
    assert_eq!(run(c), "2\n-1\n200\nHELLO, WORLD\n[a, b, z]\n");
}

#[test]
fn edit_errors() {
    let Some(home) = require_jdk("edit_errors") else {
        return;
    };
    let dir = compile_package(&home, "ed", "edit-errors");
    let bytes = std::fs::read(dir.join("ed/Calc.class")).unwrap();

    let mut e = ClassEditor::parse(&bytes).unwrap();
    let err = e.method("missing").unwrap_err();
    assert!(
        matches!(err.kind, ErrorKind::NotEnoughTargets { .. }),
        "{err}"
    );
    let err = e
        .method("score")
        .unwrap()
        .before(At::invoke("Lnope;x()V").unwrap(), |_| {})
        .unwrap_err();
    assert!(
        matches!(err.kind, ErrorKind::NotEnoughTargets { .. }),
        "{err}"
    );
    assert_eq!(err.location.method.as_deref(), Some("score(I)I"));
    assert!(
        e.method("score")
            .unwrap()
            .find(&At::constant(100))
            .unwrap()
            .len()
            == 2
    );

    // A loaded class may not get new members.
    let mut e = ClassEditor::parse(&bytes).unwrap().retransform();
    e.add_method(
        AccessFlags::PUBLIC | AccessFlags::STATIC,
        "extra",
        "()V",
        |c| {
            c.return_();
        },
    );
    let err = e.finish(&Hierarchy::new()).unwrap_err();
    assert!(matches!(err.kind, ErrorKind::SchemaChange(_)), "{err}");
}
