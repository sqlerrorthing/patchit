#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// The JDK used for tests: `$JAVA_HOME`, or the one `javac` on `PATH` belongs to.
pub fn java_home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("JAVA_HOME").map(PathBuf::from) {
        if h.join("bin/javac").exists() {
            return Some(h);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let javac = dir.join("javac");
        if javac.exists() {
            let real = std::fs::canonicalize(javac).ok()?;
            return real.parent()?.parent().map(Path::to_path_buf);
        }
    }
    None
}

/// Returns the JDK, or prints why the test is skipped.
pub fn require_jdk(test: &str) -> Option<PathBuf> {
    let h = java_home();
    if h.is_none() {
        eprintln!("skipping {test}: no JDK found (set JAVA_HOME)");
    }
    h
}

pub fn tool(home: &Path, name: &str) -> Command {
    let mut c = Command::new(home.join("bin").join(name));
    c.env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS");
    c
}

/// Runs a command and returns stdout, panicking with stderr on failure.
pub fn run(mut c: Command) -> String {
    let out = c.output().expect("failed to start command");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "command {c:?} failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    stdout
}

/// A fresh directory under the target dir.
pub fn scratch_dir(name: &str) -> PathBuf {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    base
}

pub fn class_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "class") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Compiles `tests/fixtures/<file>` into a fresh directory.
pub fn compile_fixture(home: &Path, file: &str, dir_name: &str) -> PathBuf {
    let out = scratch_dir(dir_name);
    let mut c = tool(home, "javac");
    c.arg("-g")
        .arg("-d")
        .arg(&out)
        .arg(fixtures_dir().join(file));
    run(c);
    out
}

/// Extracts `java.base` with `jimage` (once per test binary run).
pub fn java_base_dir(home: &Path) -> Option<PathBuf> {
    let modules = home.join("lib/modules");
    if !modules.exists() || !home.join("bin/jimage").exists() {
        eprintln!("skipping: no jimage");
        return None;
    }
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    Some(
        DIR.get_or_init(|| {
            let dir = scratch_dir(&format!("java-base-{}", std::process::id()));
            let mut c = tool(home, "jimage");
            c.arg("extract")
                .arg("--include")
                .arg("regex:/java.base/.*\\.class")
                .arg("--dir")
                .arg(&dir)
                .arg(&modules);
            run(c);
            dir
        })
        .clone(),
    )
}

/// A class hierarchy with every class of `java.base`.
pub fn java_base_hierarchy(home: &Path) -> Option<patchit_classfile::Hierarchy> {
    let dir = java_base_dir(home)?;
    let mut h = patchit_classfile::Hierarchy::new();
    for f in class_files(&dir) {
        h.add_bytes(&std::fs::read(f).unwrap()).unwrap();
    }
    Some(h)
}
