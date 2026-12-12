//! Natives declared in a bridge class (what retransforming an already
//! loaded class needs).

mod common;

#[test]
fn natives_in_bridge_class() {
    common::run(patchit::inject::NativePlacement::Bridge);
}
