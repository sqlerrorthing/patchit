# patchit

A Rust take on [SpongePowered Mixin](https://github.com/SpongePowered/Mixin):
patch JVM classes at load time, with the patches written in Rust.

The repository is a Cargo workspace; crates live in `crates/`.

| Crate | What it does |
|---|---|
| [`patchit-classfile`](crates/patchit-classfile) | Zero-copy Java class file reader, ASM-style bytecode tree and writer |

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
* optionally recomputes `max_stack`/`max_locals` (`WriteOptions::compute_maxs`
  or `MethodNode::compute_maxs`).

Not done yet: computing stack map frames from scratch (ASM's
`COMPUTE_FRAMES`, needs a class hierarchy), a structured model for
annotations, and remapping bytecode offsets inside raw `Code` attributes such
as type annotations.

### Tests

`cargo test` round-trips every class of the JDK's `java.base` and runs
rewritten and patched classes on a real JVM with `-Xverify:all`. Tests that
need a JDK are skipped when neither `JAVA_HOME` nor `javac` on `PATH` is found.

```text
cargo run --release --example roundtrip -- <dir with .class files> [<out dir>] [--compute-maxs]
cargo run --example dump -- Foo.class [method]
```
