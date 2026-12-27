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
| [`patchit-mappings`](crates/patchit-mappings) | Obfuscation mappings: Tiny v1/v2, ProGuard, SRG, TSRG v1/v2; merging, remapping names, descriptors and signatures |
| [`patchit-bindgen`](crates/patchit-bindgen) | `build.rs` generator of bindings from jars, with mappings applied |
| [`patchit-mapped-example`](crates/patchit-mapped-example) | Example: mixins in named identifiers against obfuscated classes, mappings picked by Cargo features |
| [`patchit-agent-example`](crates/patchit-agent-example) | Example: mixins built into a JVMTI agent, loaded with `-agentpath`, attached to a running JVM, or started by a host (library mode) |
| [`patchit-agent-tests`](crates/patchit-agent-tests) | Tests: mixins against many kinds of targets, on load and attached |
| [`patchit-unhook-tests`](crates/patchit-unhook-tests) | Tests: removing the patches from a running JVM and unloading the library |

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
`CTOR_HEAD`, `RETURN`, `TAIL`, `INVOKE`, `INVOKE_ASSIGN`, `FIELD`, `NEW`
(by class or by constructor, `Lcom/x/Foo;<init>(I)V`), `INVOKEDYNAMIC`,
`ARRAY_GET`, `ARRAY_SET`, `ARRAY_LENGTH` (by field or array type),
`LAMBDA` (creation of lambdas and method references), `CONCAT` (string
concatenation), `CONSTANT`, `LOAD`, `STORE`, `JUMP`, `OPCODE`, each with `@Slice`, `ordinal` and `shift`
(`BEFORE`/`AFTER`/`BY`); injectors `Inject` (with Mixin-style
`CallbackInfo`/`CallbackInfoReturnable`), `ModifyReturnValue`, `Redirect`,
`ModifyVariable`, `ModifyConstant`, `ModifyArg`, `ModifyArgs`, `Overwrite`, and the
MixinExtras ones: `WrapOperation` (the handler gets an `Operation` backed
by a `MethodHandle` constant, so it also works on retransformation),
`ModifyExpressionValue`, `WrapWithCondition` and `ModifyReceiver`. Unlike
`Redirect`, the MixinExtras injectors chain: several handlers on the same
instruction, from one patch or several, all apply. Classes the
injected code needs at run time (`CallbackInfo`, ...) are generated by
`runtime::all()` and are meant to be defined once, in the bootstrap class
loader. Points can be registered by name in a `PointRegistry` so specs
that arrive as data (`AtSpec`) can use them.

### On top of the original Mixin

When a class has already been through SpongePowered Mixin and MixinExtras,
its code is not what a patch was written for: a `@Redirect` replaced the
call you wrap, a cancellable `@Inject` added a `return` that shifts your
ordinals. `TransformEnv::with_original(Some(&bytes_from_the_jar))` gives the
transformer the class as it was; the agent does that by itself. Points are
looked up there and followed into the changed code:

| the other mixin has | here |
|---|---|
| `@Inject`, with its `CallbackInfo` and early return | not counted by ordinals, slices and shifts; a plain `return_` point still covers its early returns, `head` runs before its handler |
| `@Redirect`, `@WrapOperation` | the call of its handler stands for the original instruction: `wrap_operation` wraps it, `redirect` replaces it, `modify_arg` and the like change what goes in or comes out |
| `@ModifyArg`, `@ModifyConstant`, other `Modify*` | the original instruction is still there, both apply |
| `@WrapMethod` | the original body is patched where it was moved to |
| `@Overwrite` | points are looked up in the new body, with a warning |

If the instruction is gone and nothing stands for it, the error names it and
the mixin that removed it (`ErrorKind::Removed`). Limits: a redirected array
access is not recognized; `ClassEditor` works on the code as it is; without
the original (the loader has no such resource, or its names differ, as with
obfuscated classes that are renamed on load) only the code around a
`CallbackInfo` is told apart.

### Patching by hand: `ClassEditor`

When a change is written directly in Rust rather than as a `Patch`,
`ClassEditor` pairs the same `At` points with `CodeBuilder`. Each edit
resolves its point against the current code; an edit whose point matches
nothing is an error. `finish` recomputes frames only for the methods that
changed, so the rest of the class is written back as it was.

```rust
let mut e = ClassEditor::parse(&bytes)?;          // .retransform() forbids new members
e.method("score(I)I")?
    .before(At::head(), |c| {                     // if (x == 42) return -1;
        let go_on = c.new_label();
        c.iload(1).iconst(42).if_icmpne(go_on).iconst(-1).ireturn().place(go_on);
    })?
    .replace(At::invoke("Ljava/lang/Math;abs(I)I")?, |c, _call| {
        c.iconst(0).invokestatic("java/lang/Math", "max", "(II)I");
    })?
    .after(At::constant(100).first(), |c| { c.iconst(2).imul(); })?;
e.method("names")?
    .replace(At::new_instance("java/util/ArrayList"), |c, _| { c.new_("java/util/LinkedList"); })?;
let patched = e.finish(&hierarchy)?;
```

Edits: `before`, `after`, `replace` (gets the removed instruction, so it can
wrap it), `remove`, `overwrite`; `find` returns matches without changing
anything. `At` shortcuts: `head`, `ctor_head`, `return_`, `tail`, `invoke`,
`field`, `new_instance`/`any_new`, `constant`, `opcode`, `jump`,
`load`/`store`, plus `.first()`, `.with_ordinal(n)`, `.with_slice(..)`,
`.with_shift(..)`.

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
with `java_class!` (the syntax of `jni::bind_java_type!`; bindings generated
from a jar expand to the same). Classes of the same name from different
class loaders work side by side: a binding uses the class of the instance,
or the one the patched class sees.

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

    // `new` works too: the constructor's arguments in, the object out
    #[redirect(method = "spawn", at = new("com/example/Mob"))]
    fn spawn(env: &mut Env, hp: i32) -> patchit::Result<Mob> { Ok(Mob::new(env, hp * 2)?) }

    // "hp: " + hp + "/" + max: the parts that are not constants
    #[modify_args(method = "status", at = concat)]
    fn status(hp: i32, max: i32) -> (i32, i32) { (hp.max(0), max) }

    // the value of an expression: a call, a field read, a constant, `new`
    #[modify_expression_value(method = "bonus", at = invoke("Lcom/example/Game;helper(I)I", ordinal = 1))]
    fn more(original: i32) -> i32 { original + 7 }

    // the call runs only if the handler says so (operands, then the target's args)
    #[wrap_with_condition(method = "spend", at = invoke("addHp"), slice(from = head, to = invoke("log")))]
    fn allow(recv: Game, delta: i32) -> bool { delta > -10 }

    // another object to call the method on
    #[modify_receiver(method = "otherHelper", at = invoke("helper"))]
    fn on_self(this: Game, recv: Game, x: i32) -> Game { this }
}

let mut mixins = patchit::Mixins::new();
mixins.add::<GameMixin>()?;
// class load: mixins.transformer().transform(..), define the classes, then
mixins.register_natives(env, &out.name, &class, &out.natives)?;
```

A class without a binding is a `JObject` in handlers (an array of them a
`JObjectArray`). A binding with `extends = { Entity }`, which
`patchit-bindgen` writes by itself, has the methods and fields of `Entity`
too.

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

Arrays are handler types too: `JIntArray` is `int[]`, `JObjectArray<JString>`
is `String[]`, `JObjectArray<JIntArray>` is `int[][]`.

A mixin with several targets gets the instance as their common type:
`#[mixin(targets = [Player, Npc], view = Entity)]` makes `&self` deref to
`Entity` (without `view`, to `JObject`). In a constructor, handlers that
take `&self` go to `ctor_head`; before `super(..)` there is no instance yet,
so `head` is an error there.

A mixin applies to a class as a whole or not at all. One that fails (a
method that does not exist, a signature that does not fit) is reported and
left out, and other mixins of the same class still apply
(`Transformer::transform_isolated`, used by the agent;
`Transformer::transform` fails as a whole instead).

### Arguments and local variables

```rust
// all arguments of a call: returned as a tuple
#[modify_args(method = "shoot", at = invoke("spawn"))]
fn spawn(x: f64, y: f64, name: JString) -> (f64, f64, JString) { (x, y + 1.0, name) }

// a variable: by `ordinal` among those of its type, `index` (slot) or `name`
#[modify_variable(method = "damage", at = store, ordinal = 1)]
fn reduced(value: f32) -> f32 { value * 0.5 }

// any handler can read locals of the target method
#[inject(method = "damage", at = invoke("setHealth"))]
fn log(&self, #[local(ordinal = 1)] reduced: f32, #[local] source: Source) {}

// and change those it takes by `&mut`
#[inject(method = "damage", at = invoke("setHealth"))]
fn cap(#[local(ordinal = 1)] reduced: &mut f32) { *reduced = reduced.min(10.0); }
```

Locals are found from the debug table if the class has one, otherwise from
the types data flow gives the slots, so they work in classes compiled
without variable names too (except by `name`). A variable that is not there
or holds another type is an error of the mixin, not a `VerifyError`.

### Unique fields: `#[unique]`

A mixin can add fields to its target (Mixin's `@Unique` fields). Each one
needs a default value:

```rust
#[mixin(target = Game)]
struct GameMixin {
    #[unique(default = 0)]
    hits: i32,
    #[unique(default = "none")]                // String constant
    last: JString,
    #[unique(default = |env| env.new_string("x"))] // computed in Rust
    tag: JString,
    #[unique(default = null, name = "owner", public)]
    owner: JObject,
}

#[mixin_impl]
impl GameMixin {
    #[inject(method = "damage", at = head)]
    fn on_damage(&self, env: &mut Env) -> patchit::Result<()> {
        let n = self.hits(env)?;
        self.set_hits(env, n + 1)
    }
}
```

Defaults: numbers, `true`/`false`, string literals, `null`, a closure
`|env| ..` or `|env, this| ..` returning a `Result`, or any expression. The
Java name is the field's name in lowerCamelCase (`name = ".."` to choose
it); fields are `private` unless marked `public`. `#[unique(static, default
= ..)]` adds a field of the class, read with `Self::total(env)`; the mixin
must then have a single target. Each field gets an
accessor and a setter on the mixin type.

Where the value lives depends on how the class was patched:

* **Patched while loading** (`ClassFileLoadHook`, a jar): a real field.
  It is initialized in every constructor that calls `super(...)`, right
  after that call (before code injected at `CTOR_HEAD`). Constants are
  written as bytecode constants (zero/`null`: nothing to do), closures and
  expressions through a native call.
* **Already loaded** (attach, library mode): JVMTI forbids adding fields on
  retransformation (stock HotSpot rejects any schema change, whatever the
  threads are doing: instances already on the heap have a fixed layout).
  The value goes to a side table in Rust instead, created from the default
  on first access. The accessors find out which case applies per class
  (once, via `GetFieldID`), so mixin code is the same either way.

The side table keys instances by JVMTI object tags (an environment of its
own, `SetTag`/`GetTag`; the field-id cache is keyed by class tags) in
sharded maps, and drops values when the JVM reports the instance
collected (`ObjectFree`). Where tagging is not available it falls back to
`System.identityHashCode` plus weak references. Either way a reference
value is held by a global reference, so a value that points back to its own
instance keeps it alive.

### No `@Shadow`; `mutable` instead of `@Mutable`

Mixin needs `@Shadow` to reach the target's members from Java code. Here
the mixin derefs to the target's binding, and JNI ignores access
modifiers, so every field and method of the binding (private ones too,
with `patchit-bindgen`'s private members on) is already there:
`self.hp(env)`, `self.set_hp(env, 5)`.

Bindings have setters for `final` fields as well. To make writing one well
defined, name it in `mutable`: the transformer drops `final` when it
patches the class as it loads.

```rust
#[mixin(target = Game, mutable = ["armor"])]
struct GameMixin;
// in a handler: self.set_armor(env, 10)?;
```

A class that is already loaded keeps the modifier (retransformation cannot
change it; the agent logs it). JNI still writes an instance field then.
For a `static final` field, compiled code may keep using the old value.
Compile-time constants (`static final int X = 5`, also an instance
`final` field with a constant initializer) are copied by `javac` into the
code that reads them, so no patcher can change them.

## Mappings at compile time

Code is written against *named* identifiers (Yarn, Mojang's names, ...);
the compiled crate only contains *runtime* names (obfuscated or
intermediary). Nothing is remapped at run time.

`patchit-mappings` reads the common formats into one table of namespaces:

| Format | Source | Namespaces |
|---|---|---|
| Tiny v2 / v1 | Fabric (Yarn, Intermediary) | from the header |
| ProGuard | Mojang (`client.txt`) | `named`, `official` |
| SRG, TSRG v1 | Forge / MCP | `official`, `srg` |
| TSRG v2 | MCPConfig | from the header |

Tables that share a namespace merge (`Mojang named→official` +
`Intermediary official→intermediary` = `named→intermediary`), and a
`Remapper` maps classes, fields, methods (with super types),
descriptors, generic signatures and Mixin-style member references.

`patchit-bindgen` runs in `build.rs`. Each `MappingSet` is tied to a Cargo
feature of the crate; at most one may be on, and with none the bindings
use runtime names:

```rust
// build.rs
Builder::new()
    .jar("libs/game.jar")
    .mapping_set(MappingSet::new("yarn").file("mappings/yarn.tiny").runtime("intermediary"))
    .mapping_set(MappingSet::new("mojmap").file("mappings/client.txt")
        .file("mappings/intermediary.tiny").runtime("intermediary"))
    .allow("net.minecraft.world.entity.**")
    .write_to_out_dir("bindings.rs")?;
```

It generates one `java_class!` per class, in modules that follow the named
packages, with `snake_case` methods and fields whose JNI names and
descriptors are the runtime ones:

```rust
::patchit::java_class! {
    @mapped("a", "net/demo/Game", [("tick", "(I)V", "a"), ...])
    pub Game => ".a",
    type_map = { Player => ".b" },
    methods {
        /// `attack(Lnet/demo/Player;)I` (runtime `a(Lb;)I`)
        fn attack { sig = (arg0: Player) -> jint, name = "a" },
        ...
    },
}
```

and sets `PATCHIT_MAPPINGS` for the crate, so the macros rewrite their
attributes while it compiles:

* `at = invoke("Lnet/demo/Player;getHealth()I")`, `field(..)`, `new(..)`, `lambda(..)`,
  `target = ".."`, `constant(class = ..)`, `#[mixin(target = "net/demo/Game")]`
  and descriptors in `method = "name(..)"` are remapped by the macro;
* `method = "tick"` is resolved in a `const` block against the member tables
  of the mixin's targets (`JavaClass::MEMBERS`): a method the target does not
  have, or overloads with different runtime names that the handler's
  signature does not tell apart, is a compile error. The selector gets the
  runtime descriptor, so `a(I)V` never also matches `a()I`.

The build script can also generate code of its own from the same classes.
`Bindings::classes(pattern)` searches everything in the jars, not only what
`allow` picked, and `class(name)` finds one class:

```rust
// build.rs, with the `quote` and `proc-macro2` crates
let bindings = Builder::new()/* ... */.write_to_out_dir("bindings.rs")?;

let mut code = TokenStream::new();
for class in bindings.classes("net.minecraft.world.entity.**") {
    if !class.is_subtype_of("net.minecraft.world.entity.Entity") {
        continue;
    }
    let Some(path) = class.rust_path() else { continue }; // no binding
    let path: TokenStream = path.parse()?;
    let name = class.name();
    code.extend(quote! {
        impl EntityName for mc::#path<'_> { const NAME: &'static str = #name; }
    });
}
let out = PathBuf::from(std::env::var("OUT_DIR")?).join("entities.rs");
std::fs::write(out, code.to_string())?;
```

A `Class` has its names in both namespaces, super types, methods and fields
(with the names of their Rust functions, if bound), and the class file:
`bytes()` as is, `parse()` as a `ClassFile`, `node()` as a `ClassNode` with
instructions. Names inside the class file are runtime ones;
`Bindings::remapper()` turns them into named ones.

`crates/patchit-mapped-example` shows all of it on two obfuscated classes,
with a `yarn` (Tiny) and a `mojmap` (ProGuard) feature, and runs the result
in a JVM.

## Runtime: the JVMTI agent

Build the mixins into a `cdylib` and declare the agent with one line:

```rust
// Cargo.toml: [lib] crate-type = ["cdylib"]
#[mixin(target = Game)]
struct GameMixin;
#[mixin_impl]
impl GameMixin { /* handlers */ }

patchit::agent!();                      // every #[mixin] of the library
// patchit::agent!(GameMixin, HudMixin); // or a list
// patchit::agent!(setup = setup);       // or fn setup(&mut AgentBuilder) -> patchit::Result<()>
```

```text
java -agentpath:/path/libmymod.so=verbose -jar game.jar        # at startup
jcmd <pid> JVMTI.agent_load /path/libmymod.so verbose          # into a running JVM
```

`#[mixin_impl]` registers each mixin, so `Mixins::add_all()` (what
`agent!()` uses) finds all of them; they are added by priority, then by
name. A setup function gets an `AgentBuilder`: the agent's options
(`option("key")`, `flag("verbose")`), `add::<M>()`, `add_all()`, and
`transform("a/B", |bytes, env| ..)` for hand-written `ClassEditor` patches.

(`jcmd` cuts an option at `=` unless it is in double quotes of its own.)

What the agent does:

* classes loaded after it are patched in `ClassFileLoadHook`; handlers are
  `static native` methods of the class, bound on `ClassPrepare`, before
  any of its code runs;
* classes already loaded (attach, or loaded before `VMInit`) are
  retransformed; their handlers go to `<Class>$patchit$Bridge` (a fresh one
  per retransformation) defined in the class's loader;
* runtime classes (`CallbackInfo`, `Operation`, ...) are defined once in
  the bootstrap loader;
* frames are computed with super classes read from the loader's resources,
  so patching never loads classes;
* the class file in the loader's jar is compared with what the JVM is given,
  so injections survive the original Mixin and its `CallbackInfo`,
  `@Redirect`s and `@WrapOperation`s (see "On top of the original Mixin");
* a mixin that fails to apply to a class is left out as a whole, and
  the error is logged; `patchit::agent::failures()` returns the list with
  the reasons;
* when the JVM exits, it warns about targets that were never loaded and
  that no known loader can find (a misspelled name, missing mappings);
  `patchit::agent::unloaded_targets()` lists the ones not loaded so far.

A class patched on load and retransformed later (another agent, a second
attach) is transformed as on load, so its natives stay bound.
`crates/patchit-agent-example/tests/agent.rs` runs both ways in a real JVM
(`-Xverify:all -Xcheck:jni`), attaching twice with `jcmd`.

### Logs

patchit writes to [`tracing`](https://docs.rs/tracing), never to stderr:
`ERROR` for a patch that is not applied, `WARN`, `INFO` for the summary at
startup, `DEBUG` for every patched class, `TRACE` for every injection. The
targets start with `patchit::agent`. Without a subscriber nothing is shown,
errors included, and a `cdylib` has its own copy of `tracing`, so install one
first thing in the setup function:

```rust
fn setup(agent: &mut AgentBuilder) -> patchit::Result<()> {
    let _ = tracing_subscriber::fmt().with_writer(std::io::stderr).try_init();
    agent.add_all()?;
    Ok(())
}
patchit::agent!(setup = setup);
```

### Dumping the patched classes

For every target class it processes, the agent can hand out a `ClassDump`:
the class file it got from the JVM (`input`), the one in the jar
(`original`), the result (`patched`), the bridge and runtime classes it needs
(`generated`, `runtime`), and what was injected, bound or failed.

```rust
agent.on_class_dump(|c| { .. });        // your callback, as classes load
agent.keep_class_dumps();               // keep them in memory, and at any time:
for c in patchit::agent::class_dumps() {
    my_store(&c.name, &c.patched);
}
```

patchit only hands the bytes over: where they go is up to you.
`crates/patchit-agent-example` writes them as `.class` files (`write_classes`).

### Library mode: a mod that gets the JVM

A mod can own its initialization: its modules register their mixins
when the library loads (no JVM needed), and once the mod has the JVM it
passes it to patchit, which installs them:

```rust
use patchit::agent::AgentBuilder;

// When the library loads (a constructor, DllMain, the mod's own init):
let mut patches = AgentBuilder::new();
combat::register(&mut patches)?;   // patches.add::<DamageMixin>()?; patches.transform(..);
hud::register(&mut patches)?;

// Later, with the JVM:
patches.install(&jvm)?;            // jni::JavaVM; or install_raw(JavaVM*), install_env(&mut Env)
```

`install` attaches the calling thread if needed, retransforms the loaded
targets and patches the rest as they load. One install per process (a
second one is an error). Install once the JVM runs, from a thread that may
call Java (on Windows not inside `DllMain`: start a thread there). In a
load-time constructor add mixins by type: `add_all()` reads a registry
filled by constructors too, in no set order. See
`crates/patchit-agent-example/src/modded.rs` (modules registered in a
`#[ctor]`, `mod_start(JavaVM*)` export) and `tests/mod_host.rs`.

### Library mode: ready-made exports

The agent can also be started by host code that loads the `cdylib` itself
(a launcher, an injector, a Java class after `System.load`) and hands it
the JVM, instead of the JVM loading it as an agent. `patchit::library!`
(same forms as `agent!`, both can be in one library) exports:

```c
jint patchit_init(JavaVM *vm, const char *options, void *context);      // attaches the thread if needed
jint patchit_init_env(JNIEnv *env, const char *options, void *context); // the calling thread's env
jint patchit_unhook(jint timeout_ms);                                   // removes the patches, see below
```

`0` means success. `context` is any instance of the host's, given to the
setup as `AgentBuilder::context()`; `load_mode()` says how the agent was
started (`Startup`, `Attach`, `Library`). For other signatures, e.g. a
Java `native` method that passes objects, write the export by hand and
call `patchit::agent::init(env, options, |agent| { .. })`: the closure
can use whatever the host passed. The setup runs once per process; later
calls (or an `-agentpath`/attach agent already running) only retransform
the targets again. Call it once the JVM runs, on a JVM thread (on Windows
never from `DllMain`). No `-XX:+EnableDynamicAgentLoading` is needed.

`crates/patchit-agent-example` has both: `tests/library.rs` (Java host:
`System.load` + `Host.init("verbose", new Config(false))`) and
`tests/native_host.rs` (a JVM created through the invocation API, the
library opened with `libloading`, `patchit_init(vm, "verbose",
&HostConfig { .. })`).

### Unhook: taking the patches out and unloading the library

```rust
// On a thread of the mod, not in a handler:
patchit::agent::unhook()?;            // or unhook_timeout(..); from C: patchit_unhook(ms)
// now the host may call dlclose / FreeLibrary

// Windows, an injected DLL that unloads itself; can be called anywhere:
unsafe { patchit::agent::unload(patchit::agent::UNHOOK_TIMEOUT, || { /* end own threads */ })? };
```

`unhook` gives the patched classes their original code back, waits until no
thread is in a handler or in a patched method called earlier, unbinds the
natives and turns the JVMTI events off. If something still needs the
library when the time is up, it returns an error that names the method and
the thread, and **the library must stay loaded**; call it again later to
finish.

After it, the mod (or a new build of it) can be loaded into the same JVM
again. Limits:

* What handlers did to the state of the game stays.
* A class that was patched while it loaded keeps the added natives and
  `#[unique]` fields, unused: the JVM does not let them go. Their names are
  kept in system properties `patchit.kept.*`, for the next start. Until
  then, another JVMTI agent cannot retransform such a class.
* End the mod's own threads before unloading. A thread that attached itself
  with `attach_current_thread` calls the library when it ends;
  `attach_current_thread_for_scope` avoids that.
* A few JNI references to classes used by bindings are not released.
* A `tracing` subscriber belongs to the mod. End its threads first (drop the
  guard of `tracing_appender::non_blocking`). On Linux `tracing_subscriber::fmt`
  leaves thread-locals with destructors in the threads that logged, and glibc
  keeps the library mapped until they end: `dlclose` is safe but does not
  unload it. On Windows they do not hold the DLL.
* A library that the JVM loaded as an agent (`-agentpath`, `jcmd`) or with
  `System.load` can be unhooked, but it is the JVM that holds it.

`crates/patchit-unhook-tests` runs it in a JVM, over and over, with other
threads calling patched methods and loading patched classes, and checks
that the library is gone from the process.

## Examples

* `cargo run -p patchit-inject --example patcher`: the patcher alone, with
  Java handlers (`Inject` + `CallbackInfo`, `ModifyArg`, `WrapOperation`,
  `ModifyReturnValue`); runs the class before and after if `java` is on
  `PATH`.
* `cargo run -p patchit --example mixin`: a mixin written with the macros,
  run in a JVM started through JNI (needs a JDK).
* `cargo test -p patchit-mapped-example [--no-default-features --features
  mojmap]`: named mixins against obfuscated classes, run in a JVM.
* `cargo test -p patchit-agent-example`: the agent loaded with
  `-agentpath`, attached with `jcmd`, and started by a Java and a native
  host in the library mode (see the crate docs to run it by hand).
* `cargo run -p patchit-classfile --example dump -- Foo.class`: print a
  class as a tree.
