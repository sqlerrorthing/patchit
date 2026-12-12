//! Natives declared in the patched class itself (first load / jar).

mod common;

#[test]
fn natives_in_target_class() {
    common::run(patchit::inject::NativePlacement::Target);
}
