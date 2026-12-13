//! `#[mixin_impl]` registers every mixin for `Mixins::add_all`.

use patchit::Mixins;
use patchit::prelude::*;

patchit::java_class! { pub Thing => demo.Thing }

#[mixin(target = Thing)]
struct FirstMixin;

#[mixin_impl]
impl FirstMixin {
    #[inject(method = "run", at = head)]
    fn run(&self) {}
}

#[mixin(target = Thing, priority = 500)]
struct EarlyMixin;

#[mixin_impl]
impl EarlyMixin {
    #[inject(method = "stop", at = head)]
    fn stop(&self) {}
}

#[test]
fn add_all_collects_every_mixin_by_priority() {
    let names = Mixins::registered();
    assert_eq!(names, ["registry::EarlyMixin", "registry::FirstMixin"]);

    let mut mixins = Mixins::new();
    mixins.add_all().unwrap();
    // Adding again (or one by one) changes nothing.
    mixins.add_all().unwrap().add::<FirstMixin>().unwrap();
    let patches: Vec<&str> = mixins
        .transformer()
        .patches()
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(patches, ["registry::EarlyMixin", "registry::FirstMixin"]);
    assert!(mixins.transformer().is_target("demo/Thing"));
}
