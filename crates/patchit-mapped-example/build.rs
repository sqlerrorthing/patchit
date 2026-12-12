use patchit_bindgen::{Builder, MappingSet};

fn main() {
    // Bindings to the obfuscated classes in `classes/`, written with the
    // names of whichever mapping set the enabled feature picks.
    let b = Builder::new()
        .classes_dir("classes")
        .mapping_set(
            MappingSet::new("yarn")
                .file("mappings/demo.tiny")
                .named("named")
                .runtime("official"),
        )
        .mapping_set(
            MappingSet::new("mojmap")
                .file("mappings/demo.txt")
                .named("named")
                .runtime("official"),
        )
        .allow("net.demo.**")
        .write_to_out_dir("bindings.rs");
    if let Err(e) = b {
        panic!("patchit-bindgen: {e}");
    }
}
