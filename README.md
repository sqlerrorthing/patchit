# patchit

A Rust take on [SpongePowered Mixin](https://github.com/SpongePowered/Mixin):
patch JVM classes at load time, with the patches written in Rust.

The repository is a Cargo workspace; crates live in `crates/`.

| Crate | What it does |
|---|---|
| [`patchit-classfile`](crates/patchit-classfile) | Zero-copy Java class file reader, ASM-style bytecode tree and writer |
| [`patchit-inject`](crates/patchit-inject) | Injector core: injection points, injectors, the class transformer |
| [`patchit`](crates/patchit) | The user API: `#[mixin]`/`#[mixin_impl]` macros, JNI trampolines, bindings (on top of the `jni` crate) |
| [`patchit-macros`](crates/patchit-macros) | The proc macros behind `patchit` |

## `patchit-classfile`

Two layers:

* **`ClassFile`** — a structural, zero-copy view. Parsing only records where
  each constant pool entry, member and attribute is; nothing is decoded or
  copied. Good for a cheap first look in a class-load hook ("is this a class I
  need to patch?").
* **`ClassNode`** — a tree modelled after ObjectWeb ASM's `tree` API. Method
  bodies are `Vec<Insn>` where jumps, switch targets, exception ranges, line
  numbers, local variable ranges and stack map frames point at `Label`s rather
  than byte offsets, so instructions can be inserted and removed freely.
  Every name, descriptor and string constant is a `JStr` that borrows the input
  buffer (modified UTF-8 kept as is, so even odd obfuscated names round-trip
  byte for byte).

```rust
use patchit_classfile::{ClassNode, Constant, Insn, Opcode};

let bytes = std::fs::read("Foo.class")?;
let mut class = ClassNode::parse(&bytes)?;

let method = class.method_mut("run", "()V").unwrap();
let code = method.code.as_mut().unwrap();
code.insns.splice(0..0, [
    Insn::Field { op: Opcode::Getstatic, owner: "java/lang/System".into(),
                  name: "out".into(), desc: "Ljava/io/PrintStream;".into() },
    Insn::Ldc(Constant::String("hello from Rust".into())),
    Insn::Method { op: Opcode::Invokevirtual, owner: "java/io/PrintStream".into(),
                   name: "println".into(), desc: "(Ljava/lang/String;)V".into(),
                   interface: false },
]);
method.compute_maxs()?;
let patched: Vec<u8> = class.to_bytes()?;
```

What the writer does:

* keeps the original constant pool and `BootstrapMethods` and only appends
  to them, so attributes the tree keeps raw (annotations, `Record`, `Module`,
  ...) stay valid;
* picks the shortest encoding (`iload_0`, `ldc` vs `ldc_w`, `wide`) and
  widens jumps that no longer fit (`goto` → `goto_w`, `if<cond>` →
  `if<!cond> +8; goto_w`);
* re-encodes stack map frames from their expanded form into the compact
  `StackMapTable` encoding;
* optionally recomputes `max_stack`/`max_locals` (`WriteOptions::maxs()`
  or `MethodNode::compute_maxs`);
* optionally computes stack map frames, `max_stack` and `max_locals` from
  scratch, like ASM's `COMPUTE_FRAMES` (`WriteOptions::frames(&hierarchy)` or
  `ClassNode::compute_frames`). Unreachable code is dropped, and conditional
  jumps that might not fit 16 bits are rewritten through `goto_w` first.

### Generating code

`ClassBuilder` builds a class fluently, and `CodeBuilder` emits instructions
with one method per JVM mnemonic (`return_`/`new_` where they clash with Rust
keywords). Constants pick the shortest form (`iconst(7)` → `bipush 7`),
labels are created with `new_label()` and placed with `place()`, and there are
helpers for the usual shapes: `try_block`, `new_object`, `load_args`,
`return_value`, `new_local`. Frames and maxs are never written by hand.

```rust
use patchit_classfile::{AccessFlags as A, ClassBuilder, Hierarchy, java_version};

let bytes = ClassBuilder::new("demo/Counter")
    .version(java_version::V17)
    .default_constructor()
    // static long sum(int n) { long s = 0; for (int i = 1; i <= n; i++) s += i; return s; }
    .method(A::PUBLIC | A::STATIC, "sum", "(I)J", |c| {
        let (s, i) = (c.new_local("J"), c.new_local("I"));
        let (head, done) = (c.new_label(), c.new_label());
        c.lconst(0).lstore(s).iconst(1).istore(i);
        c.place(head).iload(i).iload(0).if_icmpgt(done);
        c.lload(s).iload(i).i2l().ladd().lstore(s).iinc(i, 1).goto(head);
        c.place(done).lload(s).lreturn();
    })
    .to_bytes(&Hierarchy::new())?;
```

The same `CodeBuilder` inserts into existing code, which is how injection
works:

```rust
let code = class.method_mut("compute", "(I)I").unwrap().code.as_mut().unwrap();
let mut b = code.builder_at(0);           // at the head of the method
let go_on = b.new_label();
b.iload(0).iconst(42).if_icmpne(go_on).iconst(-1).ireturn().place(go_on);
let bytes = class.to_bytes_with(WriteOptions::frames(&hierarchy))?;
```

### Class hierarchy

When two paths meet with different classes in one slot, the frame needs their
common super class, which the class file alone doesn't say. A
`ClassHierarchy` answers "what is the super class of X and is it an
interface". Provided: `Hierarchy` (a map; fill it by hand or from
`ClassNode`s / class file bytes), `hierarchy::from_fn` (a closure, e.g. one
that asks the running JVM through JNI), `NoHierarchy`, and `a.or(b)` to chain
them. The class being written is added automatically. An unknown class is an
error (`Error::UnknownClass`), never a silent guess.

Not done yet: a structured model for annotations, remapping bytecode offsets
inside raw `Code` attributes such as type annotations, and `jsr`/`ret` with
computed frames (they are forbidden in class files that have frames anyway).

### Tests

`cargo test` round-trips every class of the JDK's `java.base`, recomputes
the frames of all of them from scratch and checks them with the JDK's own
verifier (`jdk.internal.classfile`, JDK 21+), and runs generated, rewritten
and patched classes on a real JVM with `-Xverify:all`. Tests that
need a JDK are skipped when neither `JAVA_HOME` nor `javac` on `PATH` is found.

```text
cargo run --release --example roundtrip -- <dir with .class files> [<out dir>] [--compute-maxs]
cargo run --release --example recompute_frames -- <in dir> <out dir> [<classpath dir>...]
cargo run --example dump -- Foo.class [method]
```

## `patchit-inject`

The core of the injector, independent of how classes get patched (JVMTI
agent at load time, retransformation, or a jar on disk): class bytes in,
patched bytes out, plus extra classes to define and native methods to bind.

| patchit | Mixin |
|---|---|
| `Patch` (targets, priority, injections) | a mixin class |
| `Injection` (methods, `At`s, injector, `require`/`expect`/`allow`, `order`) | an `@Inject`/`@Redirect`/... handler |
| `At` = `InjectionPoint` + slice, ordinal, shift | `@At` / `@Slice` |
| `Injector` trait | `Injector` (`CallbackInjector`, ...) |
| `Transformer::transform(bytes, &env)` | the mixin transformer |

Injection points and injectors are open traits. Built in: points `HEAD`,
`CTOR_HEAD`, `RETURN`, `TAIL`, `INVOKE`, `FIELD`, `NEW`, `CONSTANT`, `LOAD`,
`STORE`, `JUMP`, `OPCODE`; injectors `Inject` (with Mixin-style
`CallbackInfo`/`CallbackInfoReturnable`), `ModifyReturnValue`, `Redirect`,
`ModifyVariable`, `ModifyConstant`, `ModifyArg`, `Overwrite`, `WrapOperation`
(MixinExtras-style: the handler gets an `Operation` backed by a
`MethodHandle` constant, so it also works on retransformation). Classes the
injected code needs at run time (`CallbackInfo`, ...) are generated by
`runtime::all()` and are meant to be defined once, in the bootstrap class
loader. Points can be registered by name in a `PointRegistry` so specs
that arrive as data (`AtSpec`) can use them.

Handlers are either existing static methods or Rust code
(`Handler::Native(id)`): the transformer declares a `static native` method
for it — in the target class when members may still be added, otherwise in a
generated bridge class `<target>$patchit$Bridge` — and reports it in
`TransformOutput::natives` for `RegisterNatives`.

```rust
let mut t = Transformer::new();
t.add(Patch::new("mymod::GameMixin").target("demo/Game").inject(
    Injection::new("on_tick", Inject::new(Handler::native("mymod::on_tick")).cancellable())
        .method(MemberRef::parse("tick(I)V")?)
        .at(At::head()),
));
// at load time: natives go into demo/Game itself
let out = t.transform(&bytes, &TransformEnv::define(&hierarchy))?.unwrap();
// already loaded: only bodies change, natives go into a bridge class
let out = t.transform(&bytes, &TransformEnv::retransform(&hierarchy))?.unwrap();
```

## `patchit`: mixins in Rust

Mixins are a struct with `#[mixin]` and an impl block with `#[mixin_impl]`.
Handlers are ordinary Rust functions; Java types are those of the
[`jni`](https://crates.io/crates/jni) crate (0.22) plus bindings declared
with `java_class!` (a thin layer over `jni::bind_java_type!`; bindings
generated from a jar will expand to the same).

```rust
use patchit::prelude::*;

patchit::java_class! {
    pub Game => com.example.Game,
    methods { fn helper(x: jint) -> jint },
    fields { hp: jint },
}

#[mixin(target = Game)]
struct GameMixin;

#[mixin_impl]
impl GameMixin {
    // descriptor inferred: tick(I)V
    #[inject(method = "tick", at = head, cancellable)]
    fn on_tick(&self, env: &mut Env, n: i32, ci: &mut CallbackInfo) -> patchit::Result<()> {
        if self.hp(env)? <= 0 { ci.cancel(env)?; }
        Ok(())
    }

    #[modify_return_value(method = "damage")]
    fn damage(original: i32) -> i32 { original / 2 }

    // the original call stays reachable, unlike #[redirect]
    #[wrap_operation(method = "compute", at = invoke("Lcom/example/Game;helper(I)I"))]
    fn helper(env: &mut Env, recv: Game, x: i32, original: Operation<i32>) -> patchit::Result<i32> {
        Ok(original.call(env, (recv, x))? + 5)
    }
}

let mut mixins = patchit::Mixins::new();
mixins.add::<GameMixin>()?;
// class load: mixins.transformer().transform(..), define the classes, then
mixins.register_natives(env, &out.name, &class, &out.natives)?;
```

`GameMixin` becomes `struct GameMixin<'local>(Game<'local>)`, a `jni`
reference type that derefs to the target binding: handlers take the
instance as `&self`, and `env.cast_local::<GameMixin>(..)`,
`env.new_global_ref(&mixin)` etc. work as for any `jni` type.

Each handler becomes an `Injection` plus an `extern "system"` trampoline
that converts JNI values to the handler's types, catches panics and turns
`Err` into a Java exception. Descriptors are computed from the Rust types,
and `register_natives` refuses a native whose descriptor differs from its
handler's, so a signature that does not fit the target is an error, not
undefined behavior. `tests/e2e_*.rs` run every injector in a real JVM
(`-Xverify:all -Xcheck:jni`), with natives in the target and in a bridge
class.

## Examples

* `cargo run -p patchit-inject --example patcher`: the patcher alone, with
  Java handlers (`Inject` + `CallbackInfo`, `ModifyArg`, `WrapOperation`,
  `ModifyReturnValue`); runs the class before and after if `java` is on
  `PATH`.
* `cargo run -p patchit --example mixin`: a mixin written with the macros,
  run in a JVM started through JNI (needs a JDK).
* `cargo run -p patchit-classfile --example dump -- Foo.class`: print a
  class as a tree.
