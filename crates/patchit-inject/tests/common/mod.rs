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

/// Runs a command; returns (success, stdout, stderr).
pub fn output(mut c: Command) -> (bool, String, String) {
    let out = c.output().expect("failed to start command");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Runs a command and returns stdout, panicking with stderr on failure.
pub fn run(c: Command) -> String {
    let dbg = format!("{c:?}");
    let (ok, stdout, stderr) = output(c);
    assert!(
        ok,
        "command {dbg} failed\nstdout:\n{stdout}\nstderr:\n{stderr}"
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

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Compiles all `.java` files of `tests/fixtures/<pkg>` into a fresh directory.
pub fn compile_package(home: &Path, pkg: &str, dir_name: &str) -> PathBuf {
    compile_package_with(home, pkg, dir_name, None)
}

/// Like [`compile_package`], with an extra class path.
pub fn compile_package_with(
    home: &Path,
    pkg: &str,
    dir_name: &str,
    classpath: Option<&Path>,
) -> PathBuf {
    let out = scratch_dir(dir_name);
    let mut c = tool(home, "javac");
    c.arg("-g").arg("-d").arg(&out);
    if let Some(cp) = classpath {
        c.arg("-cp").arg(cp);
    }
    let mut files: Vec<_> = std::fs::read_dir(fixtures_dir().join(pkg))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "java"))
        .collect();
    files.sort();
    c.args(files);
    run(c);
    out
}

/// Copies a directory tree.
pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let p = e.path();
        let t = to.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &t);
        } else {
            std::fs::copy(&p, &t).unwrap();
        }
    }
}
