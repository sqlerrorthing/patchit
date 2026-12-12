//! What the macros lower to, checked without a JVM.

use patchit::classfile::{AccessFlags as A, ClassBuilder, Hierarchy};
use patchit::inject::TransformEnv;
use patchit::prelude::*;
use patchit::{Error, Mixins};

patchit::java_class! { pub Demo => demo.Demo }

fn demo_class() -> Vec<u8> {
    ClassBuilder::new("demo/Demo")
        .default_constructor()
        .method(A::PUBLIC, "tick", "(I)V", |c| {
            c.return_();
        })
        .method(A::PUBLIC, "tick", "(J)V", |c| {
            c.return_();
        })
        .method(A::PUBLIC, "size", "()I", |c| {
            c.iconst(1).ireturn();
        })
        .to_bytes(&Hierarchy::new())
        .unwrap()
}

#[mixin(target = Demo, priority = 900)]
struct Good;

#[mixin_impl]
impl Good {
    /// `method = "tick"` + an `i32` argument selects `tick(I)V` only.
    #[inject(method = "tick", at = head)]
    fn on_tick(&self, n: i32) {
        let _ = (self, n);
    }

    #[modify_return_value(method = "size")]
    fn size(original: i32) -> i32 {
        original + 1
    }
}

#[mixin(targets = ["demo/Demo"], view = Demo)]
struct Bad;

#[mixin_impl]
impl Bad {
    /// Targets `tick(I)V` but takes an `i64`.
    #[inject(method = "tick(I)V", at = head)]
    fn wrong(this: Demo, n: i64) {
        let _ = (this, n);
    }
}

#[mixin(target = Demo)]
struct WrongOperation;

#[mixin_impl]
impl WrongOperation {
    /// `Operation<i64>` but returns `i32`.
    #[wrap_operation(method = "size", at = invoke("x"))]
    fn wrap(original: Operation<i64>) -> i32 {
        let _ = original;
        0
    }
}

#[test]
fn operation_type_must_match_the_return_type() {
    let err = Mixins::new().add::<WrongOperation>().unwrap_err();
    assert!(
        err.to_string().contains("Operation<J> but returns I"),
        "{err}"
    );
}

#[test]
fn header() {
    use patchit::MixinHeader;
    assert_eq!(Good::NAME, "spec::Good");
    assert_eq!(Good::PRIORITY, 900);
    assert_eq!(Good::targets(), ["demo/Demo"]);
    assert_eq!(Bad::targets(), ["demo/Demo"]);
}

#[test]
fn descriptors_are_inferred_from_the_signature() {
    let mut mixins = Mixins::new();
    mixins.add::<Good>().unwrap();
    let patch = &mixins.transformer().patches()[0];
    assert_eq!(patch.priority, 900);
    let sel = &patch.injections[0].methods[0];
    assert_eq!(sel.name.as_deref(), Some("tick"));
    assert_eq!(sel.desc.as_deref(), Some("(I)"));

    let h = Hierarchy::new();
    let out = mixins
        .transformer()
        .transform(&demo_class(), &TransformEnv::define(&h))
        .unwrap()
        .unwrap();
    // Only tick(I)V was patched, not tick(J)V.
    let applied: Vec<_> = out.applied.iter().map(|a| a.method.as_str()).collect();
    assert_eq!(applied, ["tick(I)V", "size()I"]);
    mixins.check(&out.natives).unwrap();
    let descs: Vec<_> = out.natives.iter().map(|n| n.desc.as_str()).collect();
    assert_eq!(descs, ["(Ldemo/Demo;I)V", "(I)I"]);
}

#[test]
fn a_signature_that_does_not_fit_is_refused() {
    let mut mixins = Mixins::new();
    mixins.add::<Bad>().unwrap();
    let h = Hierarchy::new();
    let out = mixins
        .transformer()
        .transform(&demo_class(), &TransformEnv::define(&h))
        .unwrap()
        .unwrap();
    match mixins.check(&out.natives) {
        Err(Error::DescriptorMismatch {
            handler_desc,
            method_desc,
            ..
        }) => {
            assert_eq!(handler_desc, "(Ldemo/Demo;J)V");
            assert_eq!(method_desc, "(Ldemo/Demo;I)V");
        }
        other => panic!("{other:?}"),
    }
}
