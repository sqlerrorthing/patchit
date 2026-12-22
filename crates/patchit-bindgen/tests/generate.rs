use std::io::Write;
use std::path::{Path, PathBuf};

use patchit_bindgen::Builder;
use patchit_bindgen::mappings::Mappings;
use patchit_classfile::{ClassBuilder, Hierarchy};

fn classes() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../patchit-mapped-example/classes")
}

fn tiny() -> Mappings {
    Mappings::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../patchit-mapped-example/mappings/demo.tiny"),
    )
    .unwrap()
}

#[test]
fn named_bindings_with_runtime_names() {
    let b = Builder::new()
        .classes_dir(classes())
        .mappings(tiny(), "named", "official")
        .allow("net.demo.**")
        .generate()
        .unwrap();
    assert_eq!(b.len(), 2);
    let code = b.to_string();
    assert!(code.contains("pub mod net {"), "{code}");
    assert!(code.contains("pub Game => \".a\","), "{code}");
    assert!(
        code.contains("fn tick { sig = (arg0: jint) -> void, name = \"a\" }"),
        "{code}"
    );
    assert!(
        code.contains("fn attack { sig = (arg0: Player) -> jint, name = \"a\" }"),
        "{code}"
    );
    assert!(
        code.contains("static fn create { sig = () -> Game, name = \"b\" }"),
        "{code}"
    );
    assert!(
        code.contains("hp { sig = jint, name = \"a\", get = hp, set = set_hp }"),
        "{code}"
    );
    assert!(code.contains("Player => \".b\","), "{code}");
    assert!(code.contains("(\"tick\", \"(I)V\", \"a\")"), "{code}");
    // Macro mappings: named first.
    let m = b.mappings().unwrap();
    assert_eq!(m.namespaces(), ["named", "official"]);
}

#[test]
fn jar_input_and_unbound_types() {
    let m = tiny();
    let to_inter = m.remapper("official", "intermediary").unwrap();
    let dir = std::env::temp_dir().join(format!("patchit-bindgen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let jar = dir.join("game.jar");
    {
        let f = std::fs::File::create(&jar).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for c in ["a", "b"] {
            let bytes = std::fs::read(classes().join(format!("{c}.class"))).unwrap();
            z.start_file(format!("{}.class", to_inter.class(c)), opts)
                .unwrap();
            z.write_all(&bytes).unwrap();
        }
        z.finish().unwrap();
    }
    // Entry names do not matter: classes are read by content.
    let b = Builder::new()
        .jar(&jar)
        .mappings(tiny(), "named", "official")
        .allow("net.demo.Game")
        .generate()
        .unwrap();
    assert_eq!(b.len(), 1);
    let code = b.to_string();
    // Player has no binding here: it stays a Java class name.
    assert!(
        code.contains("fn attack { sig = (arg0: \".b\") -> jint, name = \"a\" }"),
        "{code}"
    );
}

#[test]
fn without_mappings_names_are_runtime_names() {
    let b = Builder::new()
        .classes_dir(classes())
        .allow("**")
        .generate()
        .unwrap();
    let code = b.to_string();
    assert!(b.mappings().is_none());
    // Default package: at the root. Overloads of `a` get their types.
    assert!(code.contains("pub a => \".a\","), "{code}");
    assert!(code.contains("fn a_int {"), "{code}");
    assert!(code.contains("fn a_b {"), "{code}");
    assert!(code.contains("fn a {"), "{code}");
    // A field `a` and a method `a`: the getter moves aside.
    assert!(code.contains("get = a_field"), "{code}");
}

#[test]
fn proguard_set_gives_the_same_names() {
    let pg = Mappings::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../patchit-mapped-example/mappings/demo.txt"),
    )
    .unwrap();
    let a = Builder::new()
        .classes_dir(classes())
        .mappings(tiny(), "named", "official")
        .allow("**")
        .generate()
        .unwrap();
    let b = Builder::new()
        .classes_dir(classes())
        .mappings(pg, "named", "official")
        .allow("**")
        .generate()
        .unwrap();
    assert_eq!(a.to_string(), b.to_string());
}

#[test]
fn bindings_extend_the_nearest_bound_super_class() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("extends");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, parent) in [
        ("p/Top", "java/lang/Object"),
        ("p/Hidden", "p/Top"),
        ("p/Sub", "p/Hidden"),
    ] {
        let bytes = ClassBuilder::new(name)
            .super_class(parent)
            .to_bytes(&Hierarchy::new())
            .unwrap();
        let file = dir.join(format!("{}.class", &name[2..]));
        std::fs::write(file, bytes).unwrap();
    }
    let b = Builder::new()
        .classes_dir(&dir)
        .allow("p.**")
        .deny("p.Hidden")
        .generate()
        .unwrap();
    let code = b.to_string();
    assert_eq!(code.matches("extends = {").count(), 1, "{code}");
    assert!(code.contains("extends = { Top }"), "{code}");
}
