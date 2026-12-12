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

/// Recomputes the frames of every `java.base` class from scratch and checks
/// them with the JDK's own verifier (`jdk.internal.classfile`, a port of
/// HotSpot's type checker, available since JDK 21).
#[test]
fn java_base_recomputed_frames_verify() {
    let Some(home) = require_jdk("java_base_recomputed_frames_verify") else {
        return;
    };
    let Some(base) = java_base_dir(&home) else {
        return;
    };
    let Some(hierarchy) = java_base_hierarchy(&home) else {
        return;
    };
    let harness = scratch_dir("verify-harness");
    let mut c = tool(&home, "javac");
    c.arg("--add-exports")
        .arg("java.base/jdk.internal.classfile=ALL-UNNAMED")
        .arg("-d")
        .arg(&harness)
        .arg(fixtures_dir().join("Verify.java"));
    if !c.status().unwrap().success() {
        eprintln!("skipping: this JDK has no jdk.internal.classfile verifier");
        return;
    }

    let out_dir = scratch_dir("java-base-frames");
    let files = class_files(&base);
    for path in &files {
        let bytes = std::fs::read(path).unwrap();
        let out = ClassNode::parse(&bytes)
            .and_then(|n| n.to_bytes_with(WriteOptions::frames(&hierarchy)))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let dest = out_dir.join(path.strip_prefix(&base).unwrap());
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest, out).unwrap();
    }
    let mut c = tool(&home, "java");
    c.arg("--add-exports")
        .arg("java.base/jdk.internal.classfile=ALL-UNNAMED")
        .arg("-cp")
        .arg(&harness)
        .arg("Verify")
        .arg(&out_dir);
    let report = run(c);
    eprintln!("{}", report.lines().last().unwrap_or_default());
}
