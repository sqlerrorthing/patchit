//! The agent in a real JVM: loaded with `-agentpath`, and attached to a
//! running JVM with `jcmd <pid> JVMTI.agent_load` (twice, to check that a
//! second retransformation keeps everything working).
//!
//! Both JVMs run with `-Xverify:all -Xcheck:jni`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

const UNPATCHED: &str = "hp=-85 alive=false title=<game> max=100 price=10";
const PATCHED: &str = "hp=15 alive=true title=<GAME> max=300 price=20 late=42";

fn java_home() -> Option<PathBuf> {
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

fn command(home: &Path, tool: &str) -> Command {
    let mut c = Command::new(home.join("bin").join(tool));
    // Keep the output of the JVM to what the test reads.
    c.env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS");
    c
}

/// Compiles `java/demo/*.java` into a fresh directory.
fn compile(home: &Path, test: &str) -> PathBuf {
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

/// The agent library cargo built for this test. Where it lands depends
/// on cargo's layout (`target/<profile>/deps/`, or
/// `target/<profile>/build/<pkg>/<hash>/out/` in newer versions), so search
/// the profile directory (the parent of `deps` or `build` above the test
/// binary) and take the newest.
fn agent_lib() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let name = format!(
        "{}patchit_agent_example{}",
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

#[test]
fn agentpath() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "load");
    let out = command(&home, "java")
        .args(["-Xverify:all", "-Xcheck:jni"])
        .arg(format!("-agentpath:{}=verbose", agent_lib().display()))
        .arg("-cp")
        .arg(&classes)
        .arg("demo.Main")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert_eq!(stdout.trim(), format!("run {PATCHED}"), "{stderr}");
    for line in [
        "[patchit] agent loaded: 3 patch(es) for 3 class(es)",
        "[patchit] patched demo/Game (on load, 4 injection point(s), 4 native(s))",
        "[patchit] bound 4 native(s) of demo/Game",
        "[patchit] patched demo/Shop (hand-written transforms)",
        "[patchit] bound 1 native(s) of demo/Late",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in\n{stderr}");
    }
    assert!(!stderr.contains("error"), "{stderr}");
}

struct App {
    child: Child,
    stdout: BufReader<ChildStdout>,
}

impl App {
    fn line(&mut self) -> String {
        let mut s = String::new();
        self.stdout.read_line(&mut s).unwrap();
        s.trim_end().to_owned()
    }

    fn report(&mut self, tag: &str) -> String {
        writeln!(self.child.stdin.as_mut().unwrap(), "{tag}").unwrap();
        self.line()
    }
}

fn attach(home: &Path, pid: u32, options: &str) {
    let out = command(home, "jcmd")
        .arg(pid.to_string())
        .arg("JVMTI.agent_load")
        .arg(agent_lib())
        .arg(options)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("return code: 0"),
        "jcmd failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn attach_to_running_jvm() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "attach");
    let mut child = command(&home, "java")
        .args([
            "-XX:+EnableDynamicAgentLoading",
            "-Xverify:all",
            "-Xcheck:jni",
            "-cp",
        ])
        .arg(&classes)
        .args(["demo.Main", "wait"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    let mut app = App { child, stdout };

    // Game and Shop are loaded, unpatched; Late is not loaded yet.
    assert_eq!(app.line(), format!("before {UNPATCHED}"));
    assert!(app.line().starts_with("READY"));
    let pid = app.child.id();

    // Game and Shop are retransformed, Late is patched when it loads.
    attach(&home, pid, "verbose");
    assert_eq!(app.report("first"), format!("first {PATCHED}"));

    // Again: Game gets a new bridge, Late (patched on load) keeps its
    // natives.
    attach(&home, pid, "verbose");
    assert_eq!(app.report("second"), format!("second {PATCHED}"));

    writeln!(app.child.stdin.as_mut().unwrap(), "quit").unwrap();
    let out = app.child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    for line in [
        "[patchit] agent attached: 3 patch(es) for 3 class(es)",
        "[patchit] patched demo/Game (retransformed, 4 injection point(s), 4 native(s), defined demo/Game$patchit$Bridge)",
        "[patchit] patched demo/Late (on load, 1 injection point(s), 1 native(s))",
        "[patchit] retransformed 2 loaded class(es)",
        "[patchit] patched demo/Late (retransformed as on load,",
        "defined demo/Game$patchit$Bridge2",
        "[patchit] retransformed 3 loaded class(es)",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in\n{stderr}");
    }
    assert!(!stderr.contains("error"), "{stderr}");
}
