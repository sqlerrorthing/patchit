//! Reads every `.class` file under a directory, writes it back and checks
//! that re-reading the output gives the same tree.
//!
//! ```text
//! cargo run --release --example roundtrip -- <input dir> [<output dir>] [--compute-maxs]
//! ```
//!
//! With an output directory, the rewritten classes are stored there with
//! the same relative paths (useful for running them on a real JVM).

use std::path::{Path, PathBuf};
use std::time::Instant;

use patchit_classfile::{ClassNode, WriteOptions};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("read_dir").flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "class") {
            out.push(p);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let compute_maxs = args.iter().any(|a| a == "--compute-maxs");
    let dirs: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let input = PathBuf::from(
        dirs.first()
            .expect("usage: roundtrip <input dir> [<output dir>]"),
    );
    let output = dirs.get(1).map(PathBuf::from);

    let mut files = Vec::new();
    walk(&input, &mut files);
    files.sort();
    let options = WriteOptions {
        compute_maxs,
        ..Default::default()
    };

    let start = Instant::now();
    let (mut ok, mut failed, mut bytes_in) = (0usize, 0usize, 0usize);
    for path in &files {
        let data = std::fs::read(path).unwrap();
        bytes_in += data.len();
        let result = (|| -> Result<Vec<u8>, String> {
            let node = ClassNode::parse(&data).map_err(|e| format!("parse: {e}"))?;
            let written = node
                .to_bytes_with(options)
                .map_err(|e| format!("write: {e}"))?;
            let again = ClassNode::parse(&written).map_err(|e| format!("reparse: {e}"))?;
            if !compute_maxs && again != node {
                return Err("tree differs after round trip".into());
            }
            Ok(written)
        })();
        match result {
            Ok(written) => {
                ok += 1;
                if let Some(out) = &output {
                    let dest = out.join(path.strip_prefix(&input).unwrap());
                    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
                    std::fs::write(dest, written).unwrap();
                }
            }
            Err(e) => {
                failed += 1;
                if failed <= 20 {
                    eprintln!("{}: {e}", path.display());
                }
            }
        }
    }
    let t = start.elapsed();
    println!(
        "{ok} ok, {failed} failed, {} classes, {:.1} MiB in {:.2?} ({:.0} MiB/s)",
        files.len(),
        bytes_in as f64 / 1048576.0,
        t,
        bytes_in as f64 / 1048576.0 / t.as_secs_f64()
    );
    if failed > 0 {
        std::process::exit(1);
    }
}
