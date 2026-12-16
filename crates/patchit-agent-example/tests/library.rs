//! The library mode with a Java host: `System.load` of the library, then
//! `demo.Host.init(options, config)`, a native method that hands the JVM
//! and a `Config` object to `patchit::agent::init`.

mod common;

use common::*;

#[test]
fn java_host() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "java-host");
    // No -XX:+EnableDynamicAgentLoading: nothing is attached.
    let out = command(&home, "java")
        .args(["-Xverify:all", "-Xcheck:jni", "-cp"])
        .arg(&classes)
        .args(["demo.Main", "host"])
        .arg(agent_lib())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    // `Config(editor = false)`: no Shop transform.
    let after = PATCHED.replace("price=20", "price=10");
    assert_eq!(
        stdout.trim(),
        format!("before {UNPATCHED}\nafter {after}"),
        "{stderr}"
    );
    for line in [
        "[patchit] agent initialized by the host: 2 patch(es) for 2 class(es)",
        "[patchit] patched demo/Game (retransformed, 4 injection point(s), 4 native(s), defined demo/Game$patchit$Bridge)",
        "[patchit] retransformed 1 loaded class(es)",
        "[patchit] patched demo/Late (on load, 1 injection point(s), 1 native(s))",
        "[patchit] bound 1 native(s) of demo/Late",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in\n{stderr}");
    }
    assert!(!stderr.contains("error"), "{stderr}");
    assert!(!stderr.contains("WARNING"), "{stderr}");
}
