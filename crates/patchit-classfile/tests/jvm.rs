//! End-to-end tests that run rewritten classes on a real JVM.
//! Skipped when no JDK is available.

mod common;

use common::*;
use patchit_classfile::*;

fn java_with_verify(home: &std::path::Path, cp: &std::path::Path, main: &str) -> String {
    let mut c = tool(home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(cp).arg(main);
    run(c)
}

#[test]
fn rewritten_fixture_runs_identically() {
    let Some(home) = require_jdk("rewritten_fixture_runs_identically") else {
        return;
    };
    let original = compile_fixture(&home, "Fixture.java", "fixture-orig");
    let expected = java_with_verify(&home, &original, "Fixture");

    for compute_maxs in [false, true] {
        let rewritten = scratch_dir(&format!("fixture-rewritten-{compute_maxs}"));
        for path in class_files(&original) {
            let bytes = std::fs::read(&path).unwrap();
            let node = ClassNode::parse(&bytes).unwrap();
            let out = node
                .to_bytes_with(WriteOptions {
                    compute_maxs,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(ClassNode::parse(&out).unwrap(), node, "{}", path.display());
            if compute_maxs {
                for m in &node.methods {
                    if let Some(code) = &m.code {
                        let (s, l) = compute_maxs_of(code, m);
                        assert!(
                            s <= code.max_stack && l <= code.max_locals,
                            "{}.{}: computed ({s},{l}) > javac ({},{})",
                            node.name,
                            m.name,
                            code.max_stack,
                            code.max_locals
                        );
                    }
                }
            }
            std::fs::write(rewritten.join(path.strip_prefix(&original).unwrap()), out).unwrap();
        }
        assert_eq!(java_with_verify(&home, &rewritten, "Fixture"), expected);
    }
}

fn compute_maxs_of(code: &Code<'_>, m: &MethodNode<'_>) -> (u16, u16) {
    patchit_classfile::compute_maxs(code, m.access, m.desc.as_bytes()).unwrap()
}

fn println<'a>(text: &'a str) -> [Insn<'a>; 3] {
    [
        Insn::Field {
            op: Opcode::Getstatic,
            owner: "java/lang/System".into(),
            name: "out".into(),
            desc: "Ljava/io/PrintStream;".into(),
        },
        Insn::Ldc(Constant::String(text.into())),
        Insn::Method {
            op: Opcode::Invokevirtual,
            owner: "java/io/PrintStream".into(),
            name: "println".into(),
            desc: "(Ljava/lang/String;)V".into(),
            interface: false,
        },
    ]
}

#[test]
fn injected_code_runs() {
    let Some(home) = require_jdk("injected_code_runs") else {
        return;
    };
    let dir = compile_fixture(&home, "Fixture.java", "fixture-inject");
    let path = dir.join("Fixture.class");
    let bytes = std::fs::read(&path).unwrap();
    let mut class = ClassNode::parse(&bytes).unwrap();

    // Print a line at the head of `compute` and before every `ireturn` in `table`.
    let m = class.method_mut("compute", "(I)I").unwrap();
    m.code
        .as_mut()
        .unwrap()
        .insns
        .splice(0..0, println("[head of compute]"));
    m.compute_maxs().unwrap();

    let m = class.method_mut("table", "(I)Ljava/lang/String;").unwrap();
    let code = m.code.as_mut().unwrap();
    let returns: Vec<usize> = code
        .insns
        .iter()
        .enumerate()
        .filter(|(_, i)| matches!(i, Insn::Simple(Opcode::Areturn)))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(returns.len(), 5);
    for &i in returns.iter().rev() {
        code.insns.splice(i..i, println("[return from table]"));
    }
    m.compute_maxs().unwrap();

    std::fs::write(&path, class.to_bytes().unwrap()).unwrap();
    let out = java_with_verify(&home, &dir, "Fixture");
    assert_eq!(out.lines().next(), Some("[head of compute]"));
    assert_eq!(out.matches("[return from table]").count(), 6);
}

/// Builds a class from scratch (no original pool) with a conditional jump
/// that must be widened to `goto_w`.
#[test]
fn generated_class_with_wide_jump_runs() {
    let Some(home) = require_jdk("generated_class_with_wide_jump_runs") else {
        return;
    };
    let mut class = ClassNode::new("Gen", Some("java/lang/Object".into()));
    class.major_version = 49; // no stack map frames needed

    let mut f = Code::new();
    let end = f.new_label();
    f.insns.push(Insn::Var(Opcode::Iload, 0));
    f.insns.push(Insn::Jump(Opcode::Ifeq, end));
    for _ in 0..20_000 {
        f.insns.push(Insn::Iinc { var: 0, incr: 1 });
    }
    f.insns.push(Insn::Label(end));
    f.insns.push(Insn::Var(Opcode::Iload, 0));
    f.insns.push(Insn::Simple(Opcode::Ireturn));
    class.methods.push(MethodNode {
        access: AccessFlags::PUBLIC | AccessFlags::STATIC,
        name: "f".into(),
        desc: "(I)I".into(),
        signature: None,
        exceptions: vec![],
        code: Some(f),
        attributes: vec![],
    });

    let mut main = Code::new();
    for arg in [Opcode::Iconst0, Opcode::Iconst1] {
        main.insns.push(Insn::Field {
            op: Opcode::Getstatic,
            owner: "java/lang/System".into(),
            name: "out".into(),
            desc: "Ljava/io/PrintStream;".into(),
        });
        main.insns.push(Insn::Simple(arg));
        main.insns.push(Insn::Method {
            op: Opcode::Invokestatic,
            owner: "Gen".into(),
            name: "f".into(),
            desc: "(I)I".into(),
            interface: false,
        });
        main.insns.push(Insn::Method {
            op: Opcode::Invokevirtual,
            owner: "java/io/PrintStream".into(),
            name: "println".into(),
            desc: "(I)V".into(),
            interface: false,
        });
    }
    main.insns.push(Insn::Simple(Opcode::Return));
    class.methods.push(MethodNode {
        access: AccessFlags::PUBLIC | AccessFlags::STATIC,
        name: "main".into(),
        desc: "([Ljava/lang/String;)V".into(),
        signature: None,
        exceptions: vec![],
        code: Some(main),
        attributes: vec![],
    });

    let bytes = class.to_bytes_with(WriteOptions::maxs()).unwrap();
    // The conditional jump became `ifne +8; goto_w`.
    let reparsed = ClassNode::parse(&bytes).unwrap();
    let insns = &reparsed
        .method("f", "(I)I")
        .unwrap()
        .code
        .as_ref()
        .unwrap()
        .insns;
    assert!(matches!(insns[1], Insn::Jump(Opcode::Ifne, _)));
    assert!(matches!(insns[2], Insn::Jump(Opcode::Goto, _)));

    let dir = scratch_dir("generated");
    std::fs::write(dir.join("Gen.class"), bytes).unwrap();
    assert_eq!(java_with_verify(&home, &dir, "Gen"), "0\n20001\n");
}

/// Every fixture class with frames and maxs recomputed from scratch runs
/// identically under `-Xverify:all`.
#[test]
fn fixture_with_recomputed_frames_runs_identically() {
    let Some(home) = require_jdk("fixture_with_recomputed_frames_runs_identically") else {
        return;
    };
    let Some(mut hierarchy) = java_base_hierarchy(&home) else {
        return;
    };
    let original = compile_fixture(&home, "Fixture.java", "fixture-frames-orig");
    let expected = java_with_verify(&home, &original, "Fixture");
    let files = class_files(&original);
    for path in &files {
        hierarchy.add_bytes(&std::fs::read(path).unwrap()).unwrap();
    }
    let rewritten = scratch_dir("fixture-frames");
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        let mut node = ClassNode::parse(&bytes).unwrap();
        for m in &mut node.methods {
            if let Some(code) = &mut m.code {
                code.insns.retain(|i| !matches!(i, Insn::Frame(_)));
                code.max_stack = 0;
                code.max_locals = 0;
            }
        }
        let out = node
            .to_bytes_with(WriteOptions::frames(&hierarchy))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        std::fs::write(rewritten.join(path.strip_prefix(&original).unwrap()), out).unwrap();
    }
    assert_eq!(java_with_verify(&home, &rewritten, "Fixture"), expected);
}
