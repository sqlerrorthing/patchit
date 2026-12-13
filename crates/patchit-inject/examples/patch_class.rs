//! A small end-to-end example: build a class, patch it with three
//! injectors, and run it on a JVM before and after the patch.
//!
//! ```text
//! cargo run -p patchit-inject --example patch_class [-- <out-dir>]
//! ```
//!
//! Everything is generated with `ClassBuilder`, so no `javac` is needed.
//! The classes are, in Java terms:
//!
//! ```java
//! package demo;
//!
//! public class Calculator {
//!     public static int add(int a, int b) { return a + b; }
//!     public static int distance(int x) { return Math.abs(x); }
//!     public static void greet(String name) {
//!         System.out.println("Hello,");
//!         System.out.println(name);
//!     }
//! }
//!
//! public class Hooks {
//!     // ModifyReturnValue: gets the return value (and the arguments).
//!     public static int onAdd(int ret, int a, int b) { return ret * 10; }
//!     // Redirect: replaces the `Math.abs(I)I` call.
//!     public static int fakeAbs(int x) { return -42; }
//!     // Inject at HEAD, cancellable: `true` returns from greet right away.
//!     public static boolean onGreet(String name) {
//!         System.out.println("[hook] greet called");
//!         return name.equals("nobody");
//!     }
//! }
//!
//! public class Main {
//!     public static void main(String[] args) {
//!         System.out.println(Calculator.add(2, 3));
//!         System.out.println(Calculator.distance(-7));
//!         Calculator.greet("world");
//!         Calculator.greet("nobody");
//!     }
//! }
//! ```
//!
//! Only `Calculator` is patched. The example writes the original classes to
//! `<out-dir>/before` and the patched ones to `<out-dir>/after` (by default
//! `<out-dir>` is `target/patchit-examples/patch_class`). Next to each
//! `demo/Calculator.class` it writes `Calculator.txt`, the instruction tree,
//! and, if a JDK is found, `Calculator.javap.txt`, the output of
//! `javap -c -p -v`. Then it runs `demo.Main` from both directories with
//! `-Xverify:all` (`$JAVA_HOME/bin/java` or `java` on `PATH`).
//!
//! The helpers live in `examples/common`, shared with other examples.

mod common;

use common::{Demo, PrintExt, STRING, build, hierarchy, m, print_dump, report};
use patchit_classfile::{AccessFlags as A, ClassBuilder};
use patchit_inject::injectors::{Inject, ModifyReturnValue, Redirect};
use patchit_inject::{At, Handler, Injection, Patch, TransformEnv, Transformer};

fn calculator() -> ClassBuilder<'static> {
    ClassBuilder::new("demo/Calculator")
        .default_constructor()
        .method(A::PUBLIC | A::STATIC, "add", "(II)I", |c| {
            c.iload(0).iload(1).iadd().ireturn();
        })
        .method(A::PUBLIC | A::STATIC, "distance", "(I)I", |c| {
            c.iload(0)
                .invokestatic("java/lang/Math", "abs", "(I)I")
                .ireturn();
        })
        .method(
            A::PUBLIC | A::STATIC,
            "greet",
            "(Ljava/lang/String;)V",
            |c| {
                c.print_str("Hello,")
                    .print_value("Ljava/lang/String;", |c| {
                        c.aload(0);
                    })
                    .return_();
            },
        )
}

fn hooks() -> ClassBuilder<'static> {
    ClassBuilder::new("demo/Hooks")
        .default_constructor()
        .method(A::PUBLIC | A::STATIC, "onAdd", "(III)I", |c| {
            c.iload(0).iconst(10).imul().ireturn();
        })
        .method(A::PUBLIC | A::STATIC, "fakeAbs", "(I)I", |c| {
            c.iconst(-42).ireturn();
        })
        .method(
            A::PUBLIC | A::STATIC,
            "onGreet",
            "(Ljava/lang/String;)Z",
            |c| {
                c.print_str("[hook] greet called")
                    .aload(0)
                    .ldc("nobody")
                    .invokevirtual(STRING, "equals", "(Ljava/lang/Object;)Z")
                    .ireturn();
            },
        )
}

fn main_class() -> ClassBuilder<'static> {
    ClassBuilder::new("demo/Main").default_constructor().method(
        A::PUBLIC | A::STATIC,
        "main",
        "([Ljava/lang/String;)V",
        |c| {
            c.print_value("I", |c| {
                c.iconst(2)
                    .iconst(3)
                    .invokestatic("demo/Calculator", "add", "(II)I");
            })
            .print_value("I", |c| {
                c.iconst(-7)
                    .invokestatic("demo/Calculator", "distance", "(I)I");
            })
            .ldc("world")
            .invokestatic("demo/Calculator", "greet", "(Ljava/lang/String;)V")
            .ldc("nobody")
            .invokestatic("demo/Calculator", "greet", "(Ljava/lang/String;)V")
            .return_();
        },
    )
}

/// The patch: what a Mixin class with three handlers would be.
fn patch() -> Patch {
    Patch::new("CalculatorMixin")
        .target("demo/Calculator")
        // add(): multiply the result by 10.
        .inject(
            Injection::new(
                "on_add",
                ModifyReturnValue::new(Handler::static_method("demo/Hooks", "onAdd", "(III)I"))
                    .with_args(true),
            )
            .method(m("add(II)I"))
            .at(At::return_()),
        )
        // distance(): call Hooks.fakeAbs instead of Math.abs.
        .inject(
            Injection::new(
                "fake_abs",
                Redirect::new(Handler::static_method("demo/Hooks", "fakeAbs", "(I)I")),
            )
            .method(m("distance"))
            .at(At::invoke("java/lang/Math.abs(I)I").unwrap()),
        )
        // greet(): run a hook first; it may cancel the call.
        .inject(
            Injection::new(
                "on_greet",
                Inject::new(Handler::static_method(
                    "demo/Hooks",
                    "onGreet",
                    "(Ljava/lang/String;)Z",
                ))
                .cancellable(),
            )
            .method(m("greet"))
            .at(At::head()),
        )
}

fn main() {
    let demo = Demo::new("patch_class").with_main("demo.Main");

    // 1. The "original" classes.
    let calculator = build(calculator());
    let hooks = build(hooks());
    let main = build(main_class());

    // 2. Patch Calculator. Frames of the patched code need the hierarchy.
    let hierarchy = hierarchy(&[&calculator, &hooks, &main]);
    let env = TransformEnv::define(&hierarchy);
    let mut transformer = Transformer::new();
    transformer.add(patch());
    let output = transformer
        .transform(&calculator, &env)
        .unwrap()
        .expect("demo/Calculator is a target");
    // Classes nobody targets are returned as `None`, untouched.
    assert!(transformer.transform(&hooks, &env).unwrap().is_none());

    report(&output);
    println!();
    print_dump("Calculator before", &calculator);
    print_dump("Calculator after", &output.class);

    // 3. Write both versions and run them.
    let before = demo.stage("before");
    before.listed(&calculator).classes(&[&hooks, &main]);
    let after = demo.stage("after");
    after.listed(&output.class).classes(&[&hooks, &main]);
    println!("classes written to {}", demo.dir.display());

    demo.run_all(&[&before, &after]);
}
