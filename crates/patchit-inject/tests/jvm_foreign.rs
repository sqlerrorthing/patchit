//! Patches on a class that the original Mixin and MixinExtras have already
//! changed, run on a real JVM with `-Xverify:all`.
//!
//! `fixtures/fm/classes/Shop.mixed` is what they made of `Shop.class` with
//! the mixin `fixtures/fm/gen/mix/ShopMixin.java`; see `gen/generate.sh`.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use patchit_classfile::Opcode;
use patchit_classfile::hierarchy::{ClassInfo, from_fn};
use patchit_inject::injectors::*;
use patchit_inject::*;

const PRICE: &str = "Lfm/Shop;price(I)I";

fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

fn hook(name: &str, desc: &str) -> Handler {
    Handler::static_method(
        "fm/Hooks",
        name,
        &desc.replace("OP", "Lpatchit/runtime/Operation;"),
    )
}

fn wrap(name: &str, desc: &str) -> WrapOperation {
    WrapOperation::new(hook(name, desc))
}

fn price() -> At {
    At::invoke(PRICE).unwrap()
}

fn field(op: Opcode) -> At {
    At::new(point::FieldAccess::new(m("Lfm/Shop;hp:I")).with_opcode(op))
}

fn on(method: &str, name: &str, injector: impl Injector + 'static, at: At) -> Injection {
    Injection::new(name, injector).method(m(method)).at(at)
}

/// What needs only to tell the code around a `CallbackInfo` apart.
fn callbacks() -> Patch {
    let inject = |name| Inject::new(hook(name, "(Lfm/Shop;I)V"));
    Patch::new("Callbacks")
        .target("fm/Shop")
        .inject(on("tick", "head", inject("head"), At::head()))
        .inject(on(
            "tick",
            "first_return",
            inject("firstReturn"),
            At::return_().first(),
        ))
        .inject(on("tick", "tail", inject("tail"), At::tail()))
        .inject(on(
            "early",
            "second_return",
            ModifyReturnValue::new(hook("inc", "(I)I")),
            At::return_().with_ordinal(1),
        ))
        // A plain `return` is every way out, also those of the mixin.
        .inject(on(
            "early",
            "exit",
            Inject::new(hook("exit", "()V"))
                .with_this(false)
                .with_args(false),
            At::return_(),
        ))
        // The `1`s of the game, not the `true` of `new CallbackInfo`.
        .inject(
            on(
                "constants",
                "one",
                ModifyConstant::new(hook("inc", "(I)I")),
                At::constant(1),
            )
            .require(2)
            .allow(2),
        )
}

fn operations() -> Patch {
    let mev = |name, desc| ModifyExpressionValue::new(hook(name, desc));
    Patch::new("Operations")
        .target("fm/Shop")
        .inject(on(
            "redirected",
            "redirected",
            wrap("times10", "(Lfm/Shop;IOP)I"),
            price(),
        ))
        .inject(on(
            "wrapped",
            "wrapped",
            Redirect::new(hook("always500", "(Lfm/Shop;I)I")).with_this(false),
            price(),
        ))
        .inject(on(
            "both",
            "both",
            wrap("plus1000", "(Lfm/Shop;IOP)I"),
            price(),
        ))
        .inject(on("twice", "first", mev("twice", "(I)I"), price().first()))
        .inject(on(
            "twice",
            "second",
            mev("inc", "(I)I"),
            price().with_ordinal(1),
        ))
        .inject(on(
            "readField",
            "read",
            mev("inc", "(I)I"),
            field(Opcode::Getfield),
        ))
        .inject(on(
            "writeField",
            "write",
            wrap("writeTwice", "(Lfm/Shop;IOP)V"),
            field(Opcode::Putfield),
        ))
        .inject(on(
            "statics",
            "tax",
            ModifyArg::new(hook("twice", "(I)I"), 0),
            At::invoke("tax").unwrap(),
        ))
        .inject(on(
            "made",
            "made",
            wrap("shout", "(Ljava/lang/String;OP)Lfm/Item;"),
            At::new_with("fm/Item", "(Ljava/lang/String;)V"),
        ))
        .inject(on(
            "madeWrapped",
            "made_wrapped",
            mev("ask", "(Lfm/Item;)Lfm/Item;"),
            At::new_instance("fm/Item"),
        ))
        .inject(on(
            "overwritten",
            "overwritten",
            mev("inc", "(I)I"),
            price(),
        ))
        .inject(on(
            "wrappedMethod",
            "wrapped_method",
            mev("inc", "(I)I"),
            price(),
        ))
        .inject(
            on(
                "locals",
                "locals",
                wrap("plusLocal", "(Lfm/Shop;IOPI)I"),
                price(),
            )
            .local(LocalSelector::of_type("I").ordinal(1)),
        )
        .inject(on(
            "conditional",
            "conditional",
            ModifyArg::new(hook("plus100", "(I)I"), 0),
            At::invoke("writeField").unwrap().with_ordinal(1),
        ))
        .inject(on(
            "isText",
            "is_text",
            mev("not", "(Z)Z"),
            At::opcode(Opcode::Instanceof),
        ))
        .inject(on(
            "cancellable",
            "cancellable",
            wrap("times10", "(Lfm/Shop;IOP)I"),
            price(),
        ))
}

fn class_file(name: &str) -> Vec<u8> {
    std::fs::read(fixtures_dir().join("fm/classes").join(name)).unwrap()
}

/// Transforms the class the mixin was applied to.
fn transform(
    patches: Vec<Patch>,
    original: Option<&[u8]>,
    define: bool,
) -> Result<TransformOutput> {
    let h = from_fn(|_| {
        Some(ClassInfo {
            super_name: Some("java/lang/Object".into()),
            is_interface: false,
        })
    });
    let env = if define {
        TransformEnv::define(&h)
    } else {
        TransformEnv::retransform(&h)
    };
    let mut t = Transformer::new();
    for p in patches {
        t.add(p);
    }
    let out = t.transform(&class_file("Shop.mixed"), &env.with_original(original))?;
    Ok(out.unwrap())
}

fn compile(home: &Path, name: &str) -> (PathBuf, PathBuf) {
    let rt = scratch_dir(&format!("{name}-runtime"));
    for c in runtime::all() {
        let p = rt.join(format!("{}.class", c.name));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, &c.bytes).unwrap();
    }
    let dir = scratch_dir(name);
    copy_dir(&fixtures_dir().join("fm/classes/fm"), &dir.join("fm"));
    let src = fixtures_dir().join("fm/run");
    let mut c = tool(home, "javac");
    c.arg("-d").arg(&dir);
    c.arg("-cp").arg(std::env::join_paths([&dir, &rt]).unwrap());
    c.arg("-sourcepath").arg(&src);
    c.arg(src.join("fm/Main.java"));
    c.arg(src.join("com/llamalad7/mixinextras/sugar/impl/ref/generated/LocalIntRefImpl.java"));
    c.arg(src.join("com/llamalad7/mixinextras/injector/wrapoperation/WrapOperationRuntime.java"));
    c.arg(src.join("com/llamalad7/mixinextras/injector/wrapoperation/Operation.java"));
    c.arg(src.join("org/spongepowered/asm/mixin/injection/callback/CallbackInfoReturnable.java"));
    run(c);
    (dir, rt)
}

fn run_main(home: &Path, dir: &Path, rt: &Path, class: &[u8], args: &[&str]) -> String {
    std::fs::write(dir.join("fm/Shop.class"), class).unwrap();
    let mut c = tool(home, "java");
    c.arg("-Xverify:all")
        .arg(format!("-Xbootclasspath/a:{}", rt.display()))
        .arg("-cp")
        .arg(dir)
        .arg("fm.Main")
        .args(args);
    run(c)
}

const CALLBACKS: &str = "\
tick 1 P.head;F.head1;tick1;F.tail;P.tail;
tick -1 P.head;F.head-1;P.return0;
tick 7 P.head;F.head7;
early 1 10 in 1
early 2 21 in 1
early 3 30 in 1
early 7 70 in 1
early 8 80 in 1
constants 22 -1
";

#[test]
fn patches_on_top_of_a_mixin() {
    let Some(home) = require_jdk("patches_on_top_of_a_mixin") else {
        return;
    };
    let (dir, rt) = compile(&home, "foreign");
    let original = class_file("fm/Shop.class");
    for define in [true, false] {
        let patches = vec![callbacks(), operations()];
        let out = transform(patches, Some(&original), define).unwrap();
        assert!(out.extra_classes.is_empty(), "no member is added");
        assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
        assert!(
            out.warnings[0].contains("overwritten(I)I was overwritten by mix.ShopMixin"),
            "{:?}",
            out.warnings
        );
        let expected = format!(
            "{CALLBACKS}\
redirected 141
wrapped 501
both 1023
twice 2009
readField 42
writeField 7
statics 207
made a!R aW?
overwritten 29
wrappedMethod 1010
locals 8
conditional 67 223
isText false true false
cancellable 61 -7
"
        );
        assert_eq!(run_main(&home, &dir, &rt, &out.class, &[]), expected);
    }
}

#[test]
fn callbacks_are_recognized_without_the_original() {
    let Some(home) = require_jdk("callbacks_are_recognized_without_the_original") else {
        return;
    };
    let (dir, rt) = compile(&home, "foreign-callbacks");
    let out = transform(vec![callbacks()], None, true).unwrap();
    assert_eq!(
        run_main(&home, &dir, &rt, &out.class, &["callbacks"]),
        CALLBACKS
    );
}

#[test]
fn what_nobody_changed_is_as_before() {
    let original = class_file("fm/Shop.class");
    let h = patchit_classfile::hierarchy::NoHierarchy;
    let mut t = Transformer::new();
    t.add(callbacks());
    let env = TransformEnv::define(&h);
    let plain = t.transform(&original, &env).unwrap();
    let with = t
        .transform(&original, &env.with_original(Some(&original)))
        .unwrap();
    assert_eq!(plain, with);
}

#[test]
fn removed_targets_are_explained() {
    let patch = |method: &str, at: At| {
        Patch::new("P").target("fm/Shop").inject(on(
            method,
            "gone",
            Inject::new(hook("exit", "()V"))
                .with_this(false)
                .with_args(false),
            at,
        ))
    };
    let original = class_file("fm/Shop.class");
    // The call of the constructor is gone, its handler makes the object.
    let init = At::invoke("Lfm/Item;<init>(Ljava/lang/String;)V").unwrap();
    let e = transform(vec![patch("made", init)], Some(&original), true).unwrap_err();
    assert!(
        matches!(&e.kind, ErrorKind::Removed { required: 1, found: 0, reason }
            if reason.contains("fm/Item.<init>") && reason.contains("mix.ShopMixin")),
        "{e}"
    );
    // An ordinal past the original calls does not pick those of others.
    let e = transform(
        vec![patch("tick", At::return_().with_ordinal(2))],
        Some(&original),
        true,
    )
    .unwrap_err();
    assert!(matches!(e.kind, ErrorKind::NotEnoughTargets { .. }), "{e}");
}
