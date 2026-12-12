//! Tree API tests that need no JDK.

use patchit_classfile::*;

fn simple_class() -> ClassNode<'static> {
    let mut class = ClassNode::new("demo/Demo", Some("java/lang/Object".into()));
    class.major_version = 61;
    class.fields.push(FieldNode {
        access: AccessFlags::PRIVATE | AccessFlags::STATIC | AccessFlags::FINAL,
        name: "LIMIT".into(),
        desc: "J".into(),
        signature: None,
        constant_value: Some(Constant::Long(1 << 40)),
        attributes: vec![],
    });
    let mut code = Code::new();
    let (start, end, handler, loop_head) = (
        code.new_label(),
        code.new_label(),
        code.new_label(),
        code.new_label(),
    );
    code.insns.extend([
        Insn::Label(start),
        Insn::LineNumber { line: 10, start },
        Insn::Simple(Opcode::Iconst0),
        Insn::Var(Opcode::Istore, 1),
        Insn::Label(loop_head),
        Insn::Frame(Frame {
            locals: vec![VType::Integer, VType::Integer],
            stack: vec![],
        }),
        Insn::Iinc { var: 1, incr: 300 },
        Insn::Var(Opcode::Iload, 1),
        Insn::Var(Opcode::Iload, 0),
        Insn::Jump(Opcode::IfIcmplt, loop_head),
        Insn::Var(Opcode::Iload, 1),
        Insn::LookupSwitch {
            default: end,
            pairs: vec![(5, end), (-1, handler)],
        },
        Insn::Label(handler),
        Insn::Frame(Frame {
            locals: vec![VType::Integer, VType::Integer],
            stack: vec![],
        }),
        Insn::Ldc(Constant::String("a\0b".into())),
        Insn::Simple(Opcode::Pop),
        Insn::Label(end),
        Insn::Frame(Frame {
            locals: vec![VType::Integer, VType::Integer],
            stack: vec![],
        }),
        Insn::Var(Opcode::Iload, 1),
        Insn::Simple(Opcode::Ireturn),
    ]);
    code.try_catch_blocks.push(TryCatchBlock {
        start,
        end: loop_head,
        handler,
        catch_type: Some("java/lang/Throwable".into()),
    });
    code.local_variables.push(LocalVariable {
        name: "n".into(),
        desc: "I".into(),
        signature: None,
        start,
        end,
        index: 0,
    });
    class.methods.push(MethodNode {
        access: AccessFlags::PUBLIC | AccessFlags::STATIC,
        name: "run".into(),
        desc: "(I)I".into(),
        signature: None,
        exceptions: vec!["java/io/IOException".into()],
        code: Some(code),
        attributes: vec![],
    });
    class
}

#[test]
fn built_class_round_trips() {
    let mut class = simple_class();
    class.methods[0].compute_maxs().unwrap();
    let code = class.methods[0].code.as_ref().unwrap();
    assert_eq!((code.max_stack, code.max_locals), (2, 2));

    let bytes = class.to_bytes().unwrap();
    let back = ClassNode::parse(&bytes).unwrap();
    assert_eq!(back.fields, class.fields);
    let (a, b) = (&back.methods[0], &class.methods[0]);
    assert_eq!(a.exceptions, b.exceptions);
    let (ca, cb) = (a.code.as_ref().unwrap(), b.code.as_ref().unwrap());
    // The reader numbers labels in offset order, so compare shapes.
    assert_eq!(ca.insns.len(), cb.insns.len());
    assert_eq!(ca.try_catch_blocks.len(), 1);
    assert_eq!(ca.local_variables[0].name, "n");
    assert!(
        ca.insns
            .iter()
            .any(|i| matches!(i, Insn::Iinc { var: 1, incr: 300 }))
    );
    // Writing the reparsed tree again is a fixed point.
    assert_eq!(back.to_bytes().unwrap(), bytes);
}

#[test]
fn strings_borrow_the_input() {
    let bytes = simple_class().to_bytes().unwrap();
    let class = ClassNode::parse(&bytes).unwrap();
    assert!(class.name.is_borrowed());
    assert!(
        class
            .methods
            .iter()
            .all(|m| m.name.is_borrowed() && m.desc.is_borrowed())
    );
    let code = class.methods[0].code.as_ref().unwrap();
    let s = code.insns.iter().find_map(|i| match i {
        Insn::Ldc(Constant::String(s)) => Some(s),
        _ => None,
    });
    assert_eq!(s.unwrap(), "a\0b");
}

#[test]
fn raw_view_reads_header_only() {
    let bytes = simple_class().to_bytes().unwrap();
    let cf = ClassFile::parse(&bytes).unwrap();
    assert_eq!(cf.name().unwrap(), "demo/Demo");
    assert_eq!(cf.super_name().unwrap().unwrap(), "java/lang/Object");
    assert_eq!(cf.methods.len(), 1);
    assert_eq!(cf.pool.utf8(cf.methods[0].name_index).unwrap(), "run");
}

#[test]
fn far_conditional_jump_with_frames_is_an_error() {
    let mut class = simple_class();
    let code = class.methods[0].code.as_mut().unwrap();
    let at = code.label_position(Label::from_id(3)).unwrap() + 2; // after loop head + frame
    code.insns.splice(
        at..at,
        std::iter::repeat_n(Insn::Simple(Opcode::Nop), 40_000),
    );
    assert_eq!(class.to_bytes(), Err(Error::JumpTooFar));
}

#[test]
fn insert_relabeled_avoids_clashes() {
    let mut class = simple_class();
    let code = class.methods[0].code.as_mut().unwrap();
    let foreign = vec![
        Insn::Label(Label::from_id(0)),
        Insn::Jump(Opcode::Goto, Label::from_id(0)),
    ];
    let before = code.insns.len();
    code.insert_relabeled(0, foreign);
    assert_eq!(code.insns.len(), before + 2);
    let Insn::Label(l) = code.insns[0] else {
        panic!()
    };
    assert!(l.id() >= 4);
    assert_eq!(code.insns[1], Insn::Jump(Opcode::Goto, l));
}

#[test]
fn garbage_is_rejected() {
    assert_eq!(
        ClassFile::parse(b"\xCA\xFE").unwrap_err(),
        Error::UnexpectedEof { offset: 0 }
    );
    assert_eq!(
        ClassFile::parse(&[0, 0, 0, 0, 0, 0]).unwrap_err(),
        Error::BadMagic(0)
    );
    let mut bytes = simple_class().to_bytes().unwrap();
    bytes.truncate(bytes.len() - 3);
    assert!(ClassNode::parse(&bytes).is_err());
}
