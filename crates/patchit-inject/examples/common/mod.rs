//! Helpers shared by the examples: building classes, printing what a
//! transformation did, writing class files with their listings and running
//! them on a JVM.
//!
//! Use from an example with `mod common;` (Cargo does not treat
//! `examples/common/mod.rs` as an example of its own). Not every example
//! uses every helper.
#![allow(dead_code)]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use patchit_classfile::{ClassBuilder, ClassNode, CodeBuilder, Hierarchy};
use patchit_inject::{MemberRef, TransformOutput, runtime};

pub const SYSTEM: &str = "java/lang/System";
pub const PRINT_STREAM: &str = "java/io/PrintStream";
pub const STRING: &str = "java/lang/String";

/// `System.out.println` in bytecode.
pub trait PrintExt {
    /// `System.out.println("<text>")`.
    fn print_str(&mut self, text: &'static str) -> &mut Self;
    /// `System.out.println(<value>)`: pushes `System.out`, runs `push` (which
    /// must leave one value of type `desc` on the stack) and prints it.
    fn print_value(&mut self, desc: &'static str, push: impl FnOnce(&mut Self)) -> &mut Self;
}

impl PrintExt for CodeBuilder<'_, 'static> {
    fn print_str(&mut self, text: &'static str) -> &mut Self {
        self.print_value("Ljava/lang/String;", |c| {
            c.ldc(text);
        })
    }

    fn print_value(&mut self, desc: &'static str, push: impl FnOnce(&mut Self)) -> &mut Self {
        self.getstatic(SYSTEM, "out", "Ljava/io/PrintStream;");
        push(self);
        let println = match desc {
            "Ljava/lang/String;" => "(Ljava/lang/String;)V",
            "I" => "(I)V",
            "J" => "(J)V",
            "Z" => "(Z)V",
            "D" => "(D)V",
            "F" => "(F)V",
            "C" => "(C)V",
            _ => "(Ljava/lang/Object;)V",
        };
        self.invokevirtual(PRINT_STREAM, "println", println)
    }
}

/// Parses a member reference, panicking on a typo.
pub fn m(s: &str) -> MemberRef {
    MemberRef::parse(s).unwrap()
}

/// Serializes a class whose frames need no hierarchy (no branches merging
/// different reference types).
pub fn build(class: ClassBuilder<'_>) -> Vec<u8> {
    class.to_bytes(&Hierarchy::new()).unwrap()
}

/// A hierarchy of `classes` plus the JDK classes the examples use.
pub fn hierarchy(classes: &[&[u8]]) -> Hierarchy {
    let mut h = Hierarchy::new();
    for bytes in classes {
        h.add_bytes(bytes).unwrap();
    }
    h.insert(STRING, Some("java/lang/Object"), false);
    h
}

/// Prints which injections were applied and the warnings.
pub fn report(output: &TransformOutput) {
    println!("patched {}:", output.name);
    for a in &output.applied {
        println!(
            "  {}::{} -> {} ({} point(s))",
            a.patch, a.injection, a.method, a.points
        );
    }
    for w in &output.warnings {
        println!("  warning: {w}");
    }
    for n in &output.natives {
        println!(
            "  native: {}.{}{} -> {}",
            n.class,
            n.name,
            n.desc,
            n.handler.as_str()
        );
    }
    for c in &output.extra_classes {
        println!("  extra class: {}", c.name);
    }
    for name in &output.runtime_classes {
        println!("  runtime class: {name}");
    }
}

/// Internal name of a class file.
pub fn class_name(bytes: &[u8]) -> String {
    ClassNode::parse(bytes).unwrap().name.to_string()
}

/// The instructions of every method of `bytes` except `<init>`.
pub fn dump(bytes: &[u8]) -> String {
    let class = ClassNode::parse(bytes).unwrap();
    let mut s = String::new();
    for method in &class.methods {
        if method.name == "<init>" {
            continue;
        }
        writeln!(s, "{}{}", method.name, method.desc).unwrap();
        if let Some(code) = &method.code {
            for insn in &code.insns {
                writeln!(s, "    {insn:?}").unwrap();
            }
        }
    }
    s
}

/// Prints [`dump`] under a title.
pub fn print_dump(title: &str, bytes: &[u8]) {
    println!("--- {title} ---\n{}", dump(bytes));
}

/// `<workspace>/target`, found from the example's own path
/// (`target/<profile>/examples/<name>`).
pub fn target_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().nth(3).unwrap().to_path_buf()
}

/// `java` and `javap`: from `$JAVA_HOME/bin`, else from `PATH`.
#[derive(Debug, Clone, Default)]
pub struct Jdk {
    pub java: Option<PathBuf>,
    pub javap: Option<PathBuf>,
}

impl Jdk {
    pub fn find() -> Self {
        Jdk {
            java: tool("java"),
            javap: tool("javap"),
        }
    }
}

fn tool(name: &str) -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        let tool = Path::new(&home).join("bin").join(name);
        if tool.exists() {
            return Some(tool);
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.exists())
}

fn command(tool: &Path) -> Command {
    let mut c = Command::new(tool);
    c.env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS");
    c
}

/// The output directory of one example and the JDK to run it with.
///
/// The directory is the first command-line argument, or
/// `target/patchit-examples/<example>`; it is emptied on creation. Each
/// [`Stage`] (e.g. `before`, `after`) is a classpath directory under it.
#[derive(Debug)]
pub struct Demo {
    pub dir: PathBuf,
    pub jdk: Jdk,
    /// Binary name of the class with `main`, e.g. `demo.Main`; needed only
    /// to run stages.
    pub main: Option<String>,
}

impl Demo {
    pub fn new(example: &str) -> Self {
        let dir = std::env::args()
            .nth(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| target_dir().join("patchit-examples").join(example));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Demo {
            dir,
            jdk: Jdk::find(),
            main: None,
        }
    }

    /// Sets the class whose `main` [`Stage::run`] runs.
    pub fn with_main(mut self, main: &str) -> Self {
        self.main = Some(main.to_owned());
        self
    }

    pub fn stage(&self, name: &str) -> Stage<'_> {
        let dir = self.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        Stage {
            demo: self,
            name: name.to_owned(),
            dir,
        }
    }

    /// Runs `main` from each stage, in order, with `-Xverify:all`. Returns
    /// `false` if no JVM was found.
    pub fn run_all(&self, stages: &[&Stage<'_>]) -> bool {
        if self.jdk.java.is_none() {
            println!("no JVM found (set JAVA_HOME): skipping the run");
            return false;
        }
        let main = self.main.as_deref().expect("Demo::with_main not called");
        for s in stages {
            println!("\n=== java {main} ({}) ===", s.name);
            print!("{}", s.run());
        }
        true
    }
}

/// One classpath directory of a [`Demo`].
#[derive(Debug)]
pub struct Stage<'d> {
    demo: &'d Demo,
    pub name: String,
    pub dir: PathBuf,
}

impl Stage<'_> {
    /// Writes a class file at the path given by its name.
    pub fn class(&self, bytes: &[u8]) -> &Self {
        self.write_class(bytes);
        self
    }

    /// Writes several class files.
    pub fn classes(&self, classes: &[&[u8]]) -> &Self {
        for c in classes {
            self.class(c);
        }
        self
    }

    /// Writes a class file and, next to it, `<Name>.txt` ([`dump`]) and,
    /// with a JDK, `<Name>.javap.txt` (`javap -c -p -v`).
    pub fn listed(&self, bytes: &[u8]) -> &Self {
        let path = self.write_class(bytes);
        std::fs::write(path.with_extension("txt"), dump(bytes)).unwrap();
        if let Some(javap) = &self.demo.jdk.javap {
            let out = command(javap)
                .args(["-c", "-p", "-v"])
                .arg(&path)
                .output()
                .expect("failed to start javap");
            assert!(
                out.status.success(),
                "javap failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            std::fs::write(path.with_extension("javap.txt"), out.stdout).unwrap();
        }
        self
    }

    /// Writes, [listed](Self::listed), every class a transformation
    /// produced: the patched class, its extra classes (bridges, generated
    /// classes) and the runtime classes it uses. Returns their internal names.
    pub fn output(&self, output: &TransformOutput) -> Vec<String> {
        let mut names = vec![output.name.clone()];
        self.listed(&output.class);
        for c in &output.extra_classes {
            self.listed(&c.bytes);
            names.push(c.name.clone());
        }
        for name in &output.runtime_classes {
            let c = runtime::class(name).expect("unknown runtime class");
            self.listed(&c.bytes);
            names.push(c.name);
        }
        names
    }

    fn write_class(&self, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(format!("{}.class", class_name(bytes)));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Runs the demo's `main` from this directory with `-Xverify:all` and
    /// returns stdout. Panics if there is no JVM, no `main` or the run fails.
    pub fn run(&self) -> String {
        let java = self.demo.jdk.java.as_ref().expect("no JVM found");
        let main = self
            .demo
            .main
            .as_deref()
            .expect("Demo::with_main not called");
        let out = command(java)
            .arg("-Xverify:all")
            .arg("-cp")
            .arg(&self.dir)
            .arg(main)
            .output()
            .expect("failed to start java");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "java ({}) failed: {}\n{stdout}{}",
            self.name,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
    }
}
