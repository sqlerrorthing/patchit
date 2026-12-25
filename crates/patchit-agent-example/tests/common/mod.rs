//! Helpers shared by the tests: the JDK, the demo classes, the library.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;

pub const UNPATCHED: &str = "hp=-85 armor=1 alive=false title=<game> max=100 price=10";
pub const PATCHED: &str = "hp=15 armor=3 alive=true title=<GAME>#2/100 max=300 price=20 late=42";

pub fn java_home() -> Option<PathBuf> {
    let javac = format!("javac{}", std::env::consts::EXE_SUFFIX);
    if let Some(h) = std::env::var_os("JAVA_HOME").map(PathBuf::from) {
        if h.join("bin").join(&javac).exists() {
            return Some(h);
        }
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let javac = dir.join(&javac);
        if javac.exists() {
            let real = std::fs::canonicalize(javac).ok()?;
            return real.parent()?.parent().map(Path::to_path_buf);
        }
    }
    None
}

pub fn command(home: &Path, tool: &str) -> Command {
    let mut c = Command::new(home.join("bin").join(tool));
    // Keep the output of the JVM to what the test reads.
    c.env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS");
    c
}

/// Compiles `java/demo/*.java` into a fresh directory.
pub fn compile(home: &Path, test: &str) -> PathBuf {
    let out = std::env::temp_dir().join(format!("patchit-agent-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("java/demo");
    let mut c = command(home, "javac");
    c.args(["--release", "17", "-d"]).arg(&out);
    for f in std::fs::read_dir(src).unwrap() {
        c.arg(f.unwrap().path());
    }
    assert!(c.status().unwrap().success(), "javac failed");
    out
}

/// The bytes of a class (internal name) under `root`.
pub fn class_file(root: &Path, class: &str) -> Vec<u8> {
    let path = root.join(format!("{class}.class"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `javap -p -c` of a class under `root`.
pub fn javap(home: &Path, root: &Path, class: &str) -> String {
    let out = command(home, "javap")
        .args(["-p", "-c", "-cp"])
        .arg(root)
        .arg(class)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

/// The agent library cargo built for this test. Where it lands depends
/// on cargo's layout (`target/<profile>/deps/`, or
/// `target/<profile>/build/<pkg>/<hash>/out/` in newer versions), so search
/// the profile directory (the parent of `deps` or `build` above the test
/// binary) and take the newest.
pub fn agent_lib() -> PathBuf {
    lib_named("patchit_agent_example")
}

pub fn lib_named(crate_name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = format!(
        "{}{crate_name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let profile = exe
        .ancestors()
        .find(|d| {
            matches!(
                d.file_name().and_then(|n| n.to_str()),
                Some("deps" | "build")
            )
        })
        .and_then(Path::parent)
        .expect("test binary outside a cargo target directory");
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    find(profile, &name, 5, &mut found);
    found.sort();
    found
        .pop()
        .map(|(_, p)| p)
        .unwrap_or_else(|| panic!("{name} not built under {}", profile.display()))
}

fn find(dir: &Path, name: &str, depth: u32, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let Ok(ty) = e.file_type() else { continue };
        if ty.is_dir() && depth > 0 {
            find(&path, name, depth - 1, out);
        } else if ty.is_file() && e.file_name() == name {
            if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                out.push((t, path));
            }
        }
    }
}
