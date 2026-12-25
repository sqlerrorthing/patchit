//! What the agent did to each class, for the caller to look at or save.

use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use patchit_inject::{Applied, GeneratedClass, NativeMethod, TransformOutput};

use super::Failure;

/// When a class was processed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DumpKind {
    /// As it was loaded.
    Load,
    /// It was already loaded when the agent started: only method bodies
    /// change, handlers are in a bridge class.
    Retransform,
    /// Patched as it was loaded and retransformed later, the same way.
    RetransformAsLoaded,
}

impl fmt::Display for DumpKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DumpKind::Load => "on load",
            DumpKind::Retransform => "retransformed",
            DumpKind::RetransformAsLoaded => "retransformed as on load",
        })
    }
}

/// Everything the agent knows about one target class it processed: the
/// class files before and after, and what was done.
///
/// See [`AgentBuilder::on_class_dump`](super::AgentBuilder::on_class_dump).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClassDump {
    /// Internal name (`com/example/Game`).
    pub name: String,
    /// The defining class loader as `<class>@<identity hash>`, to tell
    /// classes of the same name apart; `None` for the bootstrap loader.
    pub loader: Option<String>,
    pub kind: DumpKind,
    /// The class file the JVM gave the agent, with the changes of whoever
    /// came first (the original Mixin, other agents).
    pub input: Vec<u8>,
    /// The class file in the loader's jar, if it has one.
    pub original: Option<Vec<u8>>,
    /// The class file after all mixins and transforms. `None` if nothing
    /// was applied: every patch failed, or a hand-written transform did.
    pub patched: Option<Vec<u8>>,
    /// Classes generated for this one, such as `<Class>$patchit$Bridge`.
    pub generated: Vec<GeneratedClass>,
    /// [Runtime classes](patchit_inject::runtime) the patched code uses
    /// (`CallbackInfo`, ...). The same for every class that uses them.
    pub runtime: Vec<GeneratedClass>,
    /// Native methods bound to the handlers.
    pub natives: Vec<NativeMethod>,
    /// The injections, with the number of points each was applied at.
    pub applied: Vec<Applied>,
    /// Patches that were left out.
    pub failures: Vec<Failure>,
    pub warnings: Vec<String>,
}

impl ClassDump {
    pub(super) fn new(
        (name, loader, kind): (&str, Option<String>, DumpKind),
        input: &[u8],
        original: Option<Vec<u8>>,
        patched: Option<Vec<u8>>,
        out: Option<&TransformOutput>,
        failures: Vec<Failure>,
    ) -> Self {
        // If a hand-written transform failed, the mixins' work is dropped too.
        let out = out.filter(|_| patched.is_some());
        ClassDump {
            name: name.to_owned(),
            loader,
            kind,
            input: input.to_owned(),
            original,
            patched,
            generated: out.map(|o| o.extra_classes.clone()).unwrap_or_default(),
            runtime: out
                .into_iter()
                .flat_map(|o| &o.runtime_classes)
                .filter_map(|c| patchit_inject::runtime::class(c))
                .collect(),
            natives: out.map(|o| o.natives.clone()).unwrap_or_default(),
            applied: out.map(|o| o.applied.clone()).unwrap_or_default(),
            failures,
            warnings: out.map(|o| o.warnings.clone()).unwrap_or_default(),
        }
    }

    /// Writes the class files under `dir`, creating directories as needed:
    ///
    /// * `patched/`: [`patched`](Self::patched), with the
    ///   [`generated`](Self::generated) and [`runtime`](Self::runtime)
    ///   classes it needs, so that a decompiler or `javap` finds them;
    /// * `input/`: [`input`](Self::input);
    /// * `original/`: [`original`](Self::original).
    ///
    /// Each is a tree of packages (`patched/com/example/Game.class`).
    /// The directory is not cleaned. Existing files are replaced, so of several classes with one name (in
    /// different loaders, or names that differ only in case on a file
    /// system that ignores it) the last one stays.
    pub fn write_to(&self, dir: impl AsRef<Path>) -> io::Result<()> {
        let dir = dir.as_ref();
        write_class(&dir.join("input"), &self.name, &self.input)?;
        if let Some(b) = &self.original {
            write_class(&dir.join("original"), &self.name, b)?;
        }
        let patched = dir.join("patched");
        if let Some(b) = &self.patched {
            write_class(&patched, &self.name, b)?;
        }
        for c in self.generated.iter().chain(&self.runtime) {
            write_class(&patched, &c.name, &c.bytes)?;
        }
        Ok(())
    }
}

/// Writes `<root>/<name>.class`. The name comes from a class file: it must
/// not lead out of `root`.
fn write_class(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let bad = |part: &str| matches!(part, "" | "." | "..") || part.contains(['\\', ':', '\0']);
    if name.split('/').any(bad) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("class name {name:?} is not a file name"),
        ));
    }
    let path: PathBuf = root.join(format!("{name}.class"));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

type Callback = Box<dyn Fn(&ClassDump) + Send + Sync>;

/// Who gets the [`ClassDump`]s.
#[derive(Default)]
pub(super) struct Dumps {
    callbacks: Vec<Callback>,
    kept: Option<Mutex<Vec<Arc<ClassDump>>>>,
}

impl fmt::Debug for Dumps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dumps")
            .field("callbacks", &self.callbacks.len())
            .field("keep", &self.kept.is_some())
            .finish()
    }
}

impl Dumps {
    pub(super) fn add(&mut self, f: Callback) {
        self.callbacks.push(f);
    }

    pub(super) fn keep(&mut self) {
        self.kept.get_or_insert_default();
    }

    /// Whether anyone wants dumps; making them copies the class files.
    pub(super) fn enabled(&self) -> bool {
        self.kept.is_some() || !self.callbacks.is_empty()
    }

    pub(super) fn emit(&self, dump: ClassDump) {
        for f in &self.callbacks {
            if catch_unwind(AssertUnwindSafe(|| f(&dump))).is_err() {
                tracing::error!("a class dump callback panicked on {}", dump.name);
            }
        }
        if let Some(kept) = &self.kept {
            let mut kept = kept.lock().unwrap();
            let old = kept
                .iter()
                .position(|d| d.name == dump.name && d.loader == dump.loader);
            match old {
                Some(i) => kept[i] = Arc::new(dump),
                None => kept.push(Arc::new(dump)),
            }
        }
    }

    pub(super) fn kept(&self) -> Vec<Arc<ClassDump>> {
        self.kept
            .as_ref()
            .map(|k| k.lock().unwrap().clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump(name: &str, loader: &str, input: &[u8]) -> ClassDump {
        ClassDump::new(
            (name, Some(loader.to_owned()), DumpKind::Load),
            input,
            None,
            None,
            None,
            Vec::new(),
        )
    }

    #[test]
    fn keeps_the_last_dump_per_loader() {
        let mut d = Dumps::default();
        d.emit(dump("a/B", "x", b"0"));
        assert!(d.kept().is_empty() && !d.enabled());
        d.keep();
        assert!(d.enabled());
        d.emit(dump("a/B", "x", b"1"));
        d.emit(dump("a/B", "y", b"2"));
        d.emit(dump("a/B", "x", b"3"));
        let kept: Vec<Vec<u8>> = d.kept().iter().map(|c| c.input.clone()).collect();
        assert_eq!(kept, [b"3", b"2"]);
    }

    #[test]
    fn a_panicking_callback_is_contained() {
        let mut d = Dumps::default();
        d.add(Box::new(|_| panic!("expected by the test")));
        d.keep();
        d.emit(dump("a/B", "x", b"1"));
        assert_eq!(d.kept().len(), 1);
    }

    #[test]
    fn names_stay_inside_the_directory() {
        let dir = std::env::temp_dir().join(format!("patchit-dump-names-{}", std::process::id()));
        for name in ["../x", "/x", "a//b", "a/../../b", "C:x", "a\\b"] {
            let e = dump(name, "x", b"").write_to(&dir).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{name}");
        }
        assert!(!dir.exists());
    }
}
