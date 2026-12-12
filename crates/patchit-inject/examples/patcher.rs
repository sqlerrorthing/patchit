//! The patcher on its own: Java handlers, no Rust natives.
//!
//! Builds three small classes with `ClassBuilder` (they could just as well
//! come from a jar or a `ClassFileLoadHook`), patches `demo/Counter` with
//! several injectors whose handlers are static methods of `demo/Hooks`,
//! writes everything to a directory and, if `java` is on `PATH`, runs
//! `demo.Main` before and after patching.
//!
//! ```text
//! cargo run -p patchit-inject --example patcher [-- out-dir]
//! ```
//!
//! `Counter`, as Java:
//!
//! ```java
//! public class Counter {
//!     public int count;
//!     public void add(int n) { count += n; }
//!     public int get() { return count; }
//!     public int doubled() { return twice(count); }
//!     static int twice(int v) { return v * 2; }
//! }
//! ```

use std::path::{Path, PathBuf};
use std::process::Command;

use patchit_classfile::{AccessFlags as A, ClassBuilder, Hierarchy};
use patchit_inject::injectors::{Inject, ModifyArg, ModifyReturnValue, WrapOperation};
use patchit_inject::*;

const OUT: &str = "Ljava/io/PrintStream;";
const OP: &str = "Lpatchit/runtime/Operation;";
const CI: &str = "Lpatchit/runtime/CallbackInfo;";

fn counter() -> Vec<u8> {
    let c = "demo/Counter";
    ClassBuilder::new(c)
        .field(A::PUBLIC, "count", "I")
        .default_constructor()
        .method(A::PUBLIC, "add", "(I)V", |b| {
            b.aload(0)
                .aload(0)
                .getfield(c, "count", "I")
                .iload(1)
                .iadd()
                .putfield(c, "count", "I")
                .return_();
        })
        .method(A::PUBLIC, "get", "()I", |b| {
            b.aload(0).getfield(c, "count", "I").ireturn();
        })
        .method(A::PUBLIC, "doubled", "()I", |b| {
            b.aload(0)
                .getfield(c, "count", "I")
                .invokestatic(c, "twice", "(I)I")
                .ireturn();
        })
        .method(A::STATIC, "twice", "(I)I", |b| {
            b.iload(0).iconst(2).imul().ireturn();
        })
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

/// The handlers. Java code here; with `patchit` they are Rust functions.
fn hooks() -> Vec<u8> {
    ClassBuilder::new("demo/Hooks")
        .default_constructor()
        // @Inject at HEAD of add(I)V, cancellable: refuse negative amounts.
        .method(
            A::PUBLIC | A::STATIC,
            "onAdd",
            format!("(Ldemo/Counter;I{CI})V"),
            |b| {
                let ok = b.new_label();
                b.iload(1).ifge(ok);
                b.aload(2)
                    .invokevirtual("patchit/runtime/CallbackInfo", "cancel", "()V");
                b.place(ok).return_();
            },
        )
        // @ModifyArg on twice(I)I in doubled(): +1 before doubling.
        .method(A::PUBLIC | A::STATIC, "plusOne", "(I)I", |b| {
            b.iload(0).iconst(1).iadd().ireturn();
        })
        // @WrapOperation on the same call: run it twice and add up.
        .method(
            A::PUBLIC | A::STATIC,
            "twiceTwice",
            format!("(I{OP})I"),
            |b| {
                for _ in 0..2 {
                    b.aload(1)
                        .iconst(1)
                        .anewarray("java/lang/Object")
                        .dup()
                        .iconst(0)
                        .iload(0)
                        .invokestatic("java/lang/Integer", "valueOf", "(I)Ljava/lang/Integer;")
                        .aastore()
                        .invokevirtual(OP_CLASS, "call", "([Ljava/lang/Object;)Ljava/lang/Object;")
                        .checkcast("java/lang/Integer")
                        .invokevirtual("java/lang/Integer", "intValue", "()I");
                }
                b.iadd().ireturn();
            },
        )
        // @ModifyReturnValue on get(): show 100 more.
        .method(A::PUBLIC | A::STATIC, "plus100", "(I)I", |b| {
            b.iload(0).iconst(100).iadd().ireturn();
        })
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

const OP_CLASS: &str = "patchit/runtime/Operation";

fn main_class() -> Vec<u8> {
    let c = "demo/Counter";
    let println = |b: &mut patchit_classfile::CodeBuilder<'_, '_>| {
        b.invokevirtual("java/io/PrintStream", "println", "(I)V");
    };
    ClassBuilder::new("demo/Main")
        .default_constructor()
        .method(
            A::PUBLIC | A::STATIC,
            "main",
            "([Ljava/lang/String;)V",
            |b| {
                let counter = b.new_local("Ldemo/Counter;");
                b.new_object(c, "()V", |_| {}).astore(counter);
                for n in [5, -3] {
                    b.aload(counter).iconst(n).invokevirtual(c, "add", "(I)V");
                }
                b.getstatic("java/lang/System", "out", OUT)
                    .aload(counter)
                    .invokevirtual(c, "get", "()I");
                println(b);
                b.getstatic("java/lang/System", "out", OUT)
                    .aload(counter)
                    .invokevirtual(c, "doubled", "()I");
                println(b);
                b.return_();
            },
        )
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

fn hook(name: &str, desc: &str) -> Handler {
    Handler::static_method("demo/Hooks", name, desc)
}

fn patch() -> Result<Patch> {
    let twice = "Ldemo/Counter;twice(I)I";
    Ok(Patch::new("demo::CounterMixin")
        .target("demo/Counter")
        .inject(
            Injection::new(
                "on_add",
                Inject::new(hook("onAdd", &format!("(Ldemo/Counter;I{CI})V")))
                    .cancellable()
                    .callback_info(),
            )
            .method(MemberRef::parse("add(I)V")?)
            .at(At::head()),
        )
        .inject(
            Injection::new("plus_one", ModifyArg::new(hook("plusOne", "(I)I"), 0))
                .method(MemberRef::parse("doubled")?)
                .at(At::invoke(twice)?),
        )
        .inject(
            Injection::new(
                "twice_twice",
                WrapOperation::new(hook("twiceTwice", &format!("(I{OP})I"))),
            )
            .method(MemberRef::parse("doubled")?)
            .at(At::invoke(twice)?),
        )
        .inject(
            Injection::new("plus_100", ModifyReturnValue::new(hook("plus100", "(I)I")))
                .method(MemberRef::parse("get()I")?)
                .at(At::return_()),
        ))
}

fn write(dir: &Path, name: &str, bytes: &[u8]) {
    let p = dir.join(format!("{name}.class"));
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn run_java(dir: &Path, boot: &Path) -> Option<String> {
    let out = Command::new("java")
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .arg("-Xverify:all")
        .arg(format!("-Xbootclasspath/a:{}", boot.display()))
        .arg("-cp")
        .arg(dir)
        .arg("demo.Main")
        .output()
        .ok()?;
    Some(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("patchit-patcher-example"));
    let classes = dir.join("classes");
    let boot = dir.join("boot");
    let original = counter();
    write(&classes, "demo/Counter", &original);
    write(&classes, "demo/Hooks", &hooks());
    write(&classes, "demo/Main", &main_class());

    if let Some(out) = run_java(&classes, &boot) {
        println!("before:\n{out}");
    }

    // The class hierarchy is needed to recompute stack map frames.
    let mut h = Hierarchy::new();
    h.add_bytes(&original)?;

    let mut transformer = Transformer::new();
    transformer.add(patch()?);
    // `define`: the class is being loaded (or patched on disk), so members
    // may be added. Use `TransformEnv::retransform` for loaded classes.
    let out = transformer
        .transform(&original, &TransformEnv::define(&h))?
        .expect("demo/Counter is a target");

    for a in &out.applied {
        println!(
            "{} / {}: {} point(s) in {}",
            a.patch, a.injection, a.points, a.method
        );
    }
    for w in &out.warnings {
        println!("warning: {w}");
    }
    write(&classes, "demo/Counter", &out.class);
    // Runtime classes go to the bootstrap class path (an agent defines
    // them with a null class loader instead).
    for name in &out.runtime_classes {
        let class = runtime::class(name).unwrap();
        write(&boot, name, &class.bytes);
    }
    // `out.natives` is empty: every handler here is a Java method.
    assert!(out.natives.is_empty());

    match run_java(&classes, &boot) {
        Some(out) => println!("after:\n{out}"),
        None => println!(
            "no `java` on PATH; patched classes are in {}",
            classes.display()
        ),
    }
    Ok(())
}
