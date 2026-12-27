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

#[test]
fn classes_are_found_whether_bound_or_not() {
    let b = Builder::new()
        .classes_dir(classes())
        .mappings(tiny(), "named", "official")
        .allow("net.demo.Game")
        .generate()
        .unwrap();
    let names = |p: &str| b.classes(p).map(|c| c.name()).collect::<Vec<_>>();
    assert_eq!(names("net.demo.*"), ["net/demo/Game", "net/demo/Player"]);
    assert_eq!(names("net/demo/P*"), ["net/demo/Player"]);
    assert!(names("net.*").is_empty());

    let game = b.class("net.demo.Game").unwrap();
    assert_eq!(game.runtime_name(), "a");
    assert_eq!(game.java_name(), "net.demo.Game");
    assert_eq!((game.package(), game.simple_name()), ("net/demo", "Game"));
    assert_eq!(game.rust_path(), Some("net::demo::Game"));
    assert_eq!(game.super_name().unwrap(), "java/lang/Object");
    assert!(game.super_class().is_none());

    let attack = game.methods().find(|m| m.name() == "attack").unwrap();
    assert_eq!(attack.runtime_name(), "a");
    assert_eq!(attack.descriptor(), "(Lnet/demo/Player;)I");
    assert_eq!(attack.runtime_descriptor(), "(Lb;)I");
    assert_eq!(attack.parameters(), ["Lnet/demo/Player;"]);
    assert_eq!(attack.return_type(), "I");
    assert_eq!(attack.rust_name(), Some("attack"));
    let new = game.methods().find(|m| m.is_constructor()).unwrap();
    assert_eq!(new.rust_name(), Some("new"));
    let hp = game.fields().find(|f| f.name() == "hp").unwrap();
    assert_eq!((hp.runtime_name(), hp.descriptor().as_ref()), ("a", "I"));
    assert_eq!(hp.rust_getter(), Some("hp"));
    assert_eq!(hp.rust_setter(), Some("set_hp"));

    // Not allowed: no binding, everything else is there.
    let player = b.class_by_runtime_name("b").unwrap();
    assert_eq!(player.name(), "net/demo/Player");
    assert_eq!(player.rust_path(), None);
    assert!(player.methods().all(|m| m.rust_name().is_none()));
    assert!(player.fields().all(|f| f.rust_getter().is_none()));
    let file = std::fs::read(classes().join("b.class")).unwrap();
    assert_eq!(player.bytes(), file);
    assert_eq!(player.parse().unwrap().methods.len(), 3);
    let node = player.node().unwrap();
    assert_eq!(node.methods.len(), 3);
    assert_eq!(b.remapper().method("b", "a", "()I"), "getHealth");
}

#[test]
fn rust_names_follow_the_generated_code() {
    let b = Builder::new()
        .classes_dir(classes())
        .allow("**")
        .generate()
        .unwrap();
    let code = b.to_string();
    let a = b.class("a").unwrap();
    // The default package is re-exported at the root.
    assert_eq!(a.rust_path(), Some("a"));
    for m in a.methods() {
        let name = m.rust_name().unwrap();
        assert!(code.contains(&format!("fn {name} {{")), "{name}: {code}");
    }
    let field = a.fields().find(|f| f.name() == "a").unwrap();
    assert_eq!(field.rust_getter(), Some("a_field"));
    assert_eq!(field.rust_setter(), Some("set_a_field"));
}

#[test]
fn subtypes() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("subtypes");
    std::fs::create_dir_all(&dir).unwrap();
    let write = |name: &str, class: ClassBuilder<'_>| {
        let bytes = class.to_bytes(&Hierarchy::new()).unwrap();
        std::fs::write(dir.join(format!("{name}.class")), bytes).unwrap();
    };
    write("Shape", ClassBuilder::new("p/Shape").interface_kind());
    write("Base", ClassBuilder::new("p/Base").implements("p/Shape"));
    write("Sub", ClassBuilder::new("p/Sub").super_class("p/Base"));
    // Nothing is allowed: no bindings, but the classes are there.
    let b = Builder::new().classes_dir(&dir).generate().unwrap();
    assert!(b.is_empty());
    let shapes: Vec<_> = b
        .classes("**")
        .filter(|c| c.is_subtype_of("p.Shape"))
        .map(|c| c.name())
        .collect();
    assert_eq!(shapes, ["p/Base", "p/Sub"]);
    let sub = b.class("p.Sub").unwrap();
    assert!(!sub.is_subtype_of("p.Sub"));
    assert!(sub.is_subtype_of("java.lang.Object"));
    assert_eq!(sub.super_class().unwrap().name(), "p/Base");
    let base = b.class("p.Base").unwrap();
    assert_eq!(base.interfaces().collect::<Vec<_>>(), ["p/Shape"]);
    assert!(b.class("p.Shape").unwrap().is_interface());
}
