//! Classes generated with `ClassBuilder`, with frames computed from
//! scratch, run on a real JVM with `-Xverify:all`.

mod common;

use common::*;
use patchit_classfile::{AccessFlags as A, *};

const OUT: &str = "Ljava/io/PrintStream;";

fn print_int(c: &mut CodeBuilder<'_, '_>) {
    // stack: int -> (nothing)
    c.getstatic("java/lang/System", "out", OUT)
        .swap()
        .invokevirtual("java/io/PrintStream", "println", "(I)V");
}

fn jdk_hierarchy() -> Hierarchy {
    let mut h = Hierarchy::new();
    h.insert("java/lang/Number", Some("java/lang/Object"), false)
        .insert("java/lang/Integer", Some("java/lang/Number"), false)
        .insert("java/lang/Long", Some("java/lang/Number"), false)
        .insert("java/lang/String", Some("java/lang/Object"), false)
        .insert("java/lang/Throwable", Some("java/lang/Object"), false)
        .insert("java/lang/Exception", Some("java/lang/Throwable"), false)
        .insert(
            "java/lang/RuntimeException",
            Some("java/lang/Exception"),
            false,
        )
        .insert(
            "java/lang/ArithmeticException",
            Some("java/lang/RuntimeException"),
            false,
        );
    h
}

fn demo_class() -> ClassNode<'static> {
    ClassBuilder::new("gen/Demo")
        .version(java_version::V17)
        .field(A::PRIVATE, "value", "J")
        .field_with(A::PUBLIC | A::STATIC | A::FINAL, "ANSWER", "I", |f| {
            f.constant_value = Some(Constant::Int(42));
        })
        // Demo(long value) { this.value = value; }
        .method(A::PUBLIC, "<init>", "(J)V", |c| {
            c.aload(0)
                .invokespecial("java/lang/Object", "<init>", "()V")
                .aload(0)
                .lload(1)
                .putfield("gen/Demo", "value", "J")
                .return_();
        })
        // static long sum(int n) { long s = 0; for (int i = 1; i <= n; i++) s += i; return s; }
        .method(A::STATIC, "sum", "(I)J", |c| {
            let s = c.new_local("J");
            let i = c.new_local("I");
            let (head, done) = (c.new_label(), c.new_label());
            c.lconst(0).lstore(s).iconst(1).istore(i);
            c.place(head).iload(i).iload(0).if_icmpgt(done);
            c.lload(s)
                .iload(i)
                .i2l()
                .ladd()
                .lstore(s)
                .iinc(i, 1)
                .goto(head);
            c.place(done).lload(s).lreturn();
        })
        // static int safeDiv(int a, int b) { try { return a / b; } catch (ArithmeticException e) { return -1; } }
        .method(A::STATIC, "safeDiv", "(II)I", |c| {
            c.try_block(
                Some("java/lang/ArithmeticException"),
                |c| {
                    c.iload(0).iload(1).idiv().ireturn();
                },
                |c| {
                    c.pop().iconst(-1).ireturn();
                },
            );
        })
        // static String name(int k) { switch (k) { case 0: "zero"; case 1: "one"; case 2: "two"; default: "many" } }
        .method(A::STATIC, "name", "(I)Ljava/lang/String;", |c| {
            let cases: Vec<Label> = (0..3).map(|_| c.new_label()).collect();
            let (dflt, end) = (c.new_label(), c.new_label());
            c.iload(0).tableswitch(0, dflt, cases.clone());
            for (l, s) in cases.iter().zip(["zero", "one", "two"]) {
                c.place(*l).ldc(s).goto(end);
            }
            c.place(dflt).ldc("many");
            c.place(end).areturn();
        })
        // static Number box(boolean big) { return big ? Long.valueOf(1L << 40) : Integer.valueOf(7); }
        // The two branches merge `Long` and `Integer` into `Number`.
        .method(A::STATIC, "box", "(Z)Ljava/lang/Number;", |c| {
            let (small, end) = (c.new_label(), c.new_label());
            c.iload(0).ifeq(small);
            c.lconst(1 << 40)
                .invokestatic("java/lang/Long", "valueOf", "(J)Ljava/lang/Long;")
                .goto(end);
            c.place(small).iconst(7).invokestatic(
                "java/lang/Integer",
                "valueOf",
                "(I)Ljava/lang/Integer;",
            );
            c.place(end).areturn();
        })
        // long get() { return value; }
        .method(A::PUBLIC, "get", "()J", |c| {
            c.aload(0).getfield("gen/Demo", "value", "J").lreturn();
        })
        .method(
            A::PUBLIC | A::STATIC,
            "main",
            "([Ljava/lang/String;)V",
            |c| {
                c.iconst(10).invokestatic("gen/Demo", "sum", "(I)J").l2i();
                print_int(c);
                c.iconst(7)
                    .iconst(2)
                    .invokestatic("gen/Demo", "safeDiv", "(II)I");
                print_int(c);
                c.iconst(7)
                    .iconst(0)
                    .invokestatic("gen/Demo", "safeDiv", "(II)I");
                print_int(c);
                // String.join(",", name(0), name(1), name(5))
                c.getstatic("java/lang/System", "out", OUT)
                    .ldc(",")
                    .iconst(3)
                    .anewarray("java/lang/CharSequence");
                for (idx, k) in [0, 1, 5].into_iter().enumerate() {
                    c.dup()
                        .iconst(idx as i32)
                        .iconst(k)
                        .invokestatic("gen/Demo", "name", "(I)Ljava/lang/String;")
                        .aastore();
                }
                c.invokestatic(
                    "java/lang/String",
                    "join",
                    "(Ljava/lang/CharSequence;[Ljava/lang/CharSequence;)Ljava/lang/String;",
                )
                .invokevirtual(
                    "java/io/PrintStream",
                    "println",
                    "(Ljava/lang/String;)V",
                );
                // new Demo(123L).get(), with the object kept in a local across a branch
                let d = c.new_local("Lgen/Demo;");
                c.new_object("gen/Demo", "(J)V", |c| {
                    c.ldc(123i64);
                })
                .astore(d);
                let skip = c.new_label();
                c.aload(0).arraylength().ifne(skip);
                c.aload(d).invokevirtual("gen/Demo", "get", "()J").l2i();
                print_int(c);
                c.place(skip);
                c.getstatic("java/lang/System", "out", OUT)
                    .iconst(1)
                    .invokestatic("gen/Demo", "box", "(Z)Ljava/lang/Number;")
                    .invokevirtual("java/io/PrintStream", "println", "(Ljava/lang/Object;)V");
                c.getstatic("gen/Demo", "ANSWER", "I");
                print_int(c);
                c.return_();
            },
        )
        .build()
}

#[test]
fn builder_computes_frames_and_maxs() {
    let mut class = demo_class();
    class.compute_frames(&jdk_hierarchy()).unwrap();
    let sum = class.method("sum", "(I)J").unwrap().code.as_ref().unwrap();
    assert_eq!((sum.max_stack, sum.max_locals), (4, 4));
    // Frame at the loop head: [int, long, int].
    let frame = sum
        .insns
        .iter()
        .find_map(|i| match i {
            Insn::Frame(f) => Some(f),
            _ => None,
        })
        .unwrap();
    assert_eq!(frame.locals, [VType::Integer, VType::Long, VType::Integer]);

    let boxm = class.method("box", "(Z)Ljava/lang/Number;").unwrap();
    let merged = boxm
        .code
        .as_ref()
        .unwrap()
        .insns
        .iter()
        .rev()
        .find_map(|i| match i {
            Insn::Frame(f) => Some(f),
            _ => None,
        });
    assert_eq!(
        merged.unwrap().stack,
        [VType::Object("java/lang/Number".into())]
    );

    // Frames survive a write/parse/write round trip.
    let bytes = class.to_bytes().unwrap();
    assert_eq!(ClassNode::parse(&bytes).unwrap().to_bytes().unwrap(), bytes);
}

#[test]
fn unknown_class_is_reported() {
    let err = demo_class().compute_frames(&Hierarchy::new()).unwrap_err();
    assert!(matches!(err, Error::UnknownClass(_)), "{err}");
}

#[test]
fn generated_class_runs() {
    let Some(home) = require_jdk("generated_class_runs") else {
        return;
    };
    let bytes = ClassBuilder::from_node(demo_class())
        .to_bytes(&jdk_hierarchy())
        .unwrap();
    let dir = scratch_dir("builder-demo");
    std::fs::create_dir_all(dir.join("gen")).unwrap();
    std::fs::write(dir.join("gen/Demo.class"), bytes).unwrap();
    let mut c = tool(&home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(&dir).arg("gen.Demo");
    assert_eq!(run(c), "55\n3\n-1\nzero,one,many\n123\n1099511627776\n42\n");
}

/// Injects `if (x == 42) return -1;` at the head of a javac-compiled
/// method; the new branch target needs a frame that only frame
/// computation can provide.
#[test]
fn injected_branch_gets_frames() {
    let Some(home) = require_jdk("injected_branch_gets_frames") else {
        return;
    };
    let dir = compile_fixture(&home, "Fixture.java", "builder-inject");
    let path = dir.join("Fixture.class");
    let bytes = std::fs::read(&path).unwrap();
    let mut class = ClassNode::parse(&bytes).unwrap();
    let m = class.method_mut("compute", "(I)I").unwrap();
    let code = m.code.as_mut().unwrap();
    let mut b = code.builder_at(0);
    let go_on = b.new_label();
    b.iload(0)
        .iconst(42)
        .if_icmpne(go_on)
        .iconst(-1)
        .ireturn()
        .place(go_on);

    let Some(mut h) = java_base_hierarchy(&home) else {
        return;
    };
    for p in class_files(&dir) {
        h.add_bytes(&std::fs::read(p).unwrap()).unwrap();
    }
    let out = class.to_bytes_with(WriteOptions::frames(&h)).unwrap();
    std::fs::write(&path, out).unwrap();
    let mut c = tool(&home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(&dir).arg("Fixture");
    run(c);
}

/// A conditional jump over more than 32 KiB of code in a class that needs
/// frames is rewritten through `goto_w` before frames are computed.
#[test]
fn far_conditional_jump_with_computed_frames_runs() {
    let Some(home) = require_jdk("far_conditional_jump_with_computed_frames_runs") else {
        return;
    };
    let bytes = ClassBuilder::new("Far")
        .version(java_version::V17)
        .method(A::PUBLIC | A::STATIC, "f", "(I)I", |c| {
            let end = c.new_label();
            c.iload(0).ifeq(end);
            for _ in 0..12_000 {
                c.iinc(0, 1);
            }
            c.place(end).iload(0).ireturn();
        })
        .method(
            A::PUBLIC | A::STATIC,
            "main",
            "([Ljava/lang/String;)V",
            |c| {
                for arg in [0, 1] {
                    c.iconst(arg).invokestatic("Far", "f", "(I)I");
                    print_int(c);
                }
                c.return_();
            },
        )
        .to_bytes(&Hierarchy::new())
        .unwrap();
    let dir = scratch_dir("builder-far");
    std::fs::write(dir.join("Far.class"), bytes).unwrap();
    let mut c = tool(&home, "java");
    c.arg("-Xverify:all").arg("-cp").arg(&dir).arg("Far");
    assert_eq!(run(c), "0\n12001\n");
}
