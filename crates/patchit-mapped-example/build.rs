use std::error::Error;
use std::path::PathBuf;

use patchit_bindgen::{Bindings, Builder, MappingSet};
use proc_macro2::TokenStream;
use quote::quote;

fn main() -> Result<(), Box<dyn Error>> {
    // Bindings to the obfuscated classes in `classes/`, written with the
    // names of whichever mapping set the enabled feature picks.
    let bindings = Builder::new()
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
        .write_to_out_dir("bindings.rs")?;

    // Code of our own, generated from the same classes.
    let out = PathBuf::from(std::env::var("OUT_DIR")?);
    std::fs::write(out.join("methods.rs"), methods(&bindings)?.to_string())?;
    Ok(())
}

/// `impl Methods for <binding>` for every class with a binding.
fn methods(bindings: &Bindings) -> Result<TokenStream, Box<dyn Error>> {
    let mut code = TokenStream::new();
    for class in bindings.classes("net.demo.*") {
        let Some(path) = class.rust_path() else {
            continue;
        };
        let path: TokenStream = path.parse()?;
        let methods = class.methods().filter(|m| !m.is_constructor()).map(|m| {
            let (name, runtime) = (m.name(), m.runtime_name());
            quote! { (#name, #runtime) }
        });
        code.extend(quote! {
            impl Methods for bindings::#path<'_> {
                const METHODS: &'static [(&'static str, &'static str)] = &[#(#methods),*];
            }
        });
    }
    Ok(code)
}
