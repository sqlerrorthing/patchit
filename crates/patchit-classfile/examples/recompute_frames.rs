//! Recomputes stack map frames of every class under a directory from
//! scratch and writes the results to another directory.
//!
//! ```text
//! cargo run --release --example recompute_frames -- <in-dir> <out-dir> [<classpath-dir>...]
//! ```
//!
//! The class hierarchy is built from `<in-dir>` and the extra directories
//! (e.g. an extracted `java.base`). Feed the output to a verifier
//! (`tests/fixtures/Verify.java`) to check the frames.

use std::path::{Path, PathBuf};

use patchit_classfile::{ClassNode, Hierarchy, WriteOptions};

fn class_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            class_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "class") {
            out.push(p);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, rest @ ..] = &args[..] else {
        eprintln!("usage: recompute_frames <in-dir> <out-dir> [<classpath-dir>...]");
        std::process::exit(2);
    };
    let input = Path::new(input);
    let mut hierarchy = Hierarchy::new();
    for dir in std::iter::once(input.to_str().unwrap()).chain(rest.iter().map(String::as_str)) {
        let mut files = Vec::new();
        class_files(Path::new(dir), &mut files);
        for f in files {
            let bytes = std::fs::read(&f).unwrap();
            if let Err(e) = hierarchy.add_bytes(&bytes) {
                eprintln!("{}: {e}", f.display());
            }
        }
    }
    let mut files = Vec::new();
    class_files(input, &mut files);
    let (mut ok, mut failed) = (0, 0);
    let start = std::time::Instant::now();
    for f in &files {
        let bytes = std::fs::read(f).unwrap();
        let result = ClassNode::parse(&bytes)
            .and_then(|node| node.to_bytes_with(WriteOptions::frames(&hierarchy)));
        match result {
            Ok(out) => {
                let dest = Path::new(output).join(f.strip_prefix(input).unwrap());
                std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                std::fs::write(dest, out).unwrap();
                ok += 1;
            }
            Err(e) => {
                eprintln!("{}: {e}", f.display());
                failed += 1;
            }
        }
    }
    eprintln!(
        "{ok} classes rewritten, {failed} failed, in {:.2?}",
        start.elapsed()
    );
    if failed > 0 {
        std::process::exit(1);
    }
}
