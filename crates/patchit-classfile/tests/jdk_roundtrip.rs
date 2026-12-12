//! Round-trips every class of the JDK's `java.base` module.
//! Skipped when no JDK with `jimage` is available.

mod common;

use common::*;
use patchit_classfile::*;

#[test]
fn java_base_round_trips() {
    let Some(home) = require_jdk("java_base_round_trips") else {
        return;
    };
    let modules = home.join("lib/modules");
    if !modules.exists() || !home.join("bin/jimage").exists() {
        eprintln!("skipping: no jimage");
        return;
    }
    let dir = scratch_dir("jdk-java-base");
    let mut c = tool(&home, "jimage");
    c.arg("extract")
        .arg("--include")
        .arg("regex:/java.base/.*")
        .arg("--dir")
        .arg(&dir)
        .arg(&modules);
    run(c);

    let files = class_files(&dir);
    assert!(files.len() > 1000, "only {} classes extracted", files.len());
    let mut with_code = 0;
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        let raw = ClassFile::parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let node = ClassNode::from_class_file(&raw, ParseOptions::default())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let out = node
            .to_bytes()
            .unwrap_or_else(|e| panic!("{}: write: {e}", path.display()));
        let again =
            ClassNode::parse(&out).unwrap_or_else(|e| panic!("{}: reparse: {e}", path.display()));
        assert!(
            again == node,
            "{}: tree changed after round trip",
            path.display()
        );
        // Nothing changed, so the copied pool must be reused as is.
        assert_eq!(
            ClassFile::parse(&out).unwrap().pool.count(),
            raw.pool.count(),
            "{}",
            path.display()
        );
        with_code += node.methods.iter().filter(|m| m.code.is_some()).count();
    }
    eprintln!(
        "{} classes, {with_code} method bodies round-tripped",
        files.len()
    );
}
