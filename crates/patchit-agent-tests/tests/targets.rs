//! Runs `java/t` with the mixins of this crate, patched on load
//! (`-agentpath`) and in a running JVM (`jcmd JVMTI.agent_load`).

#[path = "../../patchit-agent-example/tests/common/mod.rs"]
mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use common::{command, java_home, lib_named};

const EXPECTED: &[&str] = &[
    "MultiA = 15",
    "MultiB = 25",
    "NotSub = 1",
    "Shared = 11,1",
    "CtorHead = 1",
    "CtorBody = 51",
    "CovariantReturn = patched real",
    "CovariantCount = 1",
    "BridgeOnly = 1",
    "Generated = 8",
    "Arrays_ = 306 [7, 8] z-b [[1], [9, 3]] [4]",
    "Vars = 17 306 9 <a1> 2",
    "Args = 441 2xy5.0 4 3",
    "Locals = 409 23 [4 s 2 8 3][one][two]",
    "LocalWrong = 6",
    "Debug = 1045",
    "Creates = a-1 [[in]31]33 (one)two2 null b6v caught",
    "CtorCall = super",
    "Dynamic = hp_3/90;hp_2/90;hp_1/90; 7b 8,bb c? a11. <11><21><21> r t R ",
    "Old = hp_3/90!;hp_2/90!;hp_1/90!; 101cfalse0.52.57s!null1.5 <ONE!false><S!true> \
     (11[2]) 1? a11.z a71v t33 s511 1h2",
    "OldInterface_ = i11",
    "Wraps = 1023 101113 <[n]> [(a)]. (c2) 3031 12105 [1-x!] 1011 121 11 99",
    "Names = 105 205 105 5 9",
    "Early = 4",
    "Loose = <b><int33!><a><other>y refused refused 2 300 big 7",
    "Overloads = intthread",
    "Mutable = 1 true-1b-2-0.51.0E103s!1099511627776 2 12 24 3",
    "Elements = 742 2007 [5, 2, 3] [51, 22, 33] <b>1 -3 [[1, 18], [3, 4]] false6 31 caught",
    "Statics = 15,20,2004",
    "StaticsNoInit = 2,4",
    "Loaders = 1020:true:11:35:12 2040:true:21:35:24",
    // (price(3) + 1) * 10 * 1000 + price(4) + 1
    "Mixed = 70009",
    "Report = 10 t/Shared t/Mispelled,t/NeverLoaded",
];

/// Mixins that must be refused, with part of the reason.
const REFUSED: &[(&str, &str)] = &[
    ("NotSubMixin", "not a super class"),
    ("SharedTypo", "expected at least 1 injection(s), found 0"),
    ("SharedMismatch", "has descriptor (J)J, but (I)I is needed"),
    ("CtorHeadMixin", "use ctor_head"),
    ("VarsWrongMixin", "holds no such value here"),
    (
        "ArgsWrongMixin",
        "returns 1 argument(s), but the call takes 2",
    ),
    ("CtorCallMixin", "redirect cannot"),
    ("LocalWrongMixin", "0 candidates"),
    ("EarlyMixin", "before it calls super(..)"),
    ("OverloadsMixin", "fit 2 overloads of take"),
];

fn compile(home: &Path, test: &str) -> PathBuf {
    let out = std::env::temp_dir().join(format!("patchit-targets-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    for (release, debug, file) in [
        ("8", "-g:lines", "Old.java"),
        ("17", "-g:lines", "Main.java"),
        ("17", "-g", "Debug.java"),
    ] {
        let st = command(home, "javac")
            .args(["--release", release, debug, "-nowarn", "-d"])
            .arg(&out)
            .arg("-cp")
            .arg(&out)
            .arg(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("java/t")
                    .join(file),
            )
            .status()
            .unwrap();
        assert!(st.success(), "javac failed");
    }
    out
}

fn check(stdout: &str, stderr: &str) {
    let got: Vec<&str> = stdout.lines().filter(|l| l.contains(" = ")).collect();
    assert_eq!(got, EXPECTED, "stderr:\n{stderr}");
    for (mixin, why) in REFUSED {
        assert!(
            stderr
                .lines()
                .any(|l| l.contains(&format!("{mixin} is not applied")) && l.contains(why)),
            "{mixin}: {why} not in\n{stderr}"
        );
    }
    let refused: std::collections::BTreeSet<&str> = stderr
        .lines()
        .filter(|l| l.contains("ERROR patchit::agent"))
        .collect();
    assert_eq!(refused.len(), REFUSED.len(), "{stderr}");
    let warnings: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("WARN patchit::agent"))
        .collect();
    assert!(
        warnings.len() == 1 && warnings[0].contains("t/Mispelled was never loaded"),
        "{warnings:?}"
    );
}

#[test]
fn on_load() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "load");
    let out = command(&home, "java")
        .arg("-Xverify:all")
        .arg(format!(
            "-agentpath:{}=dump={}",
            lib_named("patchit_agent_tests").display(),
            classes.join("dump").display()
        ))
        .arg("-cp")
        .arg(&classes)
        .arg("t.Main")
        .output()
        .unwrap();
    check(
        &String::from_utf8_lossy(&out.stdout),
        &String::from_utf8_lossy(&out.stderr),
    );
    // A class whose only mixin failed is dumped too, without a result.
    let dump = classes.join("dump");
    assert!(dump.join("input/t/NotSub.class").exists());
    assert!(!dump.join("patched/t/NotSub.class").exists());
    // `Shared` has mixins that failed and mixins that did not.
    assert!(dump.join("patched/t/Shared.class").exists());
}

#[test]
fn attached() {
    let Some(home) = java_home() else {
        eprintln!("skipping: no JDK found (set JAVA_HOME)");
        return;
    };
    let classes = compile(&home, "attach");
    let mut child = command(&home, "java")
        .args(["-Xverify:all", "-XX:+EnableDynamicAgentLoading", "-cp"])
        .arg(&classes)
        .args(["t.Main", "wait"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    stdout.read_line(&mut ready).unwrap();
    let pid = ready.trim().strip_prefix("READY ").expect("READY <pid>");
    let st = command(&home, "jcmd")
        .args([pid, "JVMTI.agent_load"])
        .arg(lib_named("patchit_agent_tests"))
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success(), "jcmd failed");
    child.stdin.take().unwrap().write_all(b"\n").unwrap();
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    let out = child.wait_with_output().unwrap();
    check(&rest, &String::from_utf8_lossy(&out.stderr));
}
