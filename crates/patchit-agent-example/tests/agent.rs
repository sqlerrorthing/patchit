//! The agent in a real JVM: loaded with `-agentpath`, and attached to a
//! running JVM with `jcmd <pid> JVMTI.agent_load` (twice, to check that a
//! second retransformation keeps everything working).
//!
//! Both JVMs run with `-Xverify:all -Xcheck:jni`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Stdio};

mod common;

use common::*;

#[test]
fn agentpath() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "load");
    let dir = classes.join("dump");
    let out = command(&home, "java")
        .args(["-Xverify:all", "-Xcheck:jni"])
        .arg(format!(
            "-agentpath:{}=verbose,dump={}",
            agent_lib().display(),
            dir.display()
        ))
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
        "agent loaded: 3 patch(es) for 3 class(es)",
        "patched demo/Game (on load, 4 injection point(s), 4 native(s))",
        "bound 4 native(s) of demo/Game",
        "patched demo/Shop (hand-written transforms)",
        "bound 2 native(s) of demo/Late",
        "demo/Game: added unique field(s) GameMixin$hits:I, GameMixin$lastBlocked:Ljava/lang/String;",
        "demo/Late: added unique field(s) LateMixin$bonus:I",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in\n{stderr}");
    }
    assert!(!stderr.contains("ERROR"), "{stderr}");
    assert!(!stderr.contains("stay final"), "{stderr}");

    for class in ["demo/Game", "demo/Late", "demo/Shop"] {
        let compiled = class_file(&classes, class);
        assert_eq!(class_file(&dir.join("input"), class), compiled);
        assert_eq!(class_file(&dir.join("original"), class), compiled);
        assert_ne!(class_file(&dir.join("patched"), class), compiled);
    }
    let patched = dir.join("patched");
    // `javap` reads the patched classes: handlers and unique fields are there.
    let game = javap(&home, &patched, "demo.Game");
    assert!(
        game.contains("native") && game.contains("GameMixin$hits"),
        "{game}"
    );
    javap(&home, &patched, "patchit.runtime.CallbackInfo");
    // Nothing but the targets and what they need.
    assert!(!patched.join("demo/Main.class").exists());
}

/// The agent refuses to start, and says why.
#[test]
fn dump_without_a_directory() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let out = command(&home, "java")
        .arg(format!("-agentpath:{}=dump", agent_lib().display()))
        .arg("-version")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("dump needs a directory"), "{stderr}");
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
    let dir = classes.join("dump");
    // Quoted: jcmd drops what follows `=` otherwise.
    attach(&home, pid, &format!("\"verbose,dump={}\"", dir.display()));
    assert_eq!(app.report("first"), format!("first {PATCHED}"));

    // Again: Game gets a new bridge, Late (patched on load) keeps its
    // natives.
    attach(&home, pid, "verbose");
    assert_eq!(app.report("second"), format!("second {PATCHED}"));

    // The bridges of both rounds are next to the class that calls them.
    let patched = dir.join("patched");
    let game = javap(&home, &patched, "demo.Game");
    assert!(game.contains("Bridge2"), "{game}");
    for bridge in ["demo.Game$patchit$Bridge", "demo.Game$patchit$Bridge2"] {
        assert!(javap(&home, &patched, bridge).contains("native"));
    }

    writeln!(app.child.stdin.as_mut().unwrap(), "quit").unwrap();
    let out = app.child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    for line in [
        "agent attached: 3 patch(es) for 3 class(es)",
        "patched demo/Game (retransformed, 4 injection point(s), 4 native(s), defined demo/Game$patchit$Bridge)",
        "patched demo/Late (on load, 1 injection point(s), 2 native(s))",
        // Game was loaded before the agent: its unique fields live in a
        // side table; Late loads afterwards and gets real fields.
        "demo/Game: unique field(s) GameMixin$hits:I, GameMixin$lastBlocked:Ljava/lang/String; kept in a side table",
        "demo/Late: added unique field(s) LateMixin$bonus:I",
        "retransformed 2 loaded class(es)",
        // `final` cannot be dropped on retransformation; JNI still writes
        // the instance field (armor=3 in the report).
        "demo/Game: field(s) armor:I stay final",
        "patched demo/Late (retransformed as on load,",
        "defined demo/Game$patchit$Bridge2",
        "retransformed 3 loaded class(es)",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in\n{stderr}");
    }
    assert!(!stderr.contains("ERROR"), "{stderr}");
}
