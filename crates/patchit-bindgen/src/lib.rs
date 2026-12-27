//! Generates [patchit](https://docs.rs/patchit) bindings to Java classes
//! from jars, in `build.rs`, with obfuscation mappings applied while
//! generating.
//!
//! The classes in a jar have *runtime* names (obfuscated, or
//! intermediary). With mappings, the Rust side is written in *named*
//! identifiers — modules, types, methods and fields come from the named
//! namespace — while everything the bindings pass to JNI (class names,
//! member names, descriptors) is the runtime name. Nothing is looked up
//! at run time: the names are baked into the generated code.
//!
//! ```no_run
//! // build.rs
//! use patchit_bindgen::{Builder, MappingSet};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     Builder::new()
//!         .jar("libs/game.jar")
//!         // Used when the crate's `yarn` feature is on.
//!         .mapping_set(MappingSet::new("yarn").file("mappings/yarn.tiny").named("named").runtime("intermediary"))
//!         // Used when the `mojmap` feature is on: Mojang's names merged
//!         // with Intermediary through their shared `official` namespace.
//!         .mapping_set(
//!             MappingSet::new("mojmap")
//!                 .file("mappings/client.txt")
//!                 .file("mappings/intermediary.tiny")
//!                 .named("named")
//!                 .runtime("intermediary"),
//!         )
//!         .allow("net.minecraft.world.entity.**")
//!         .write_to_out_dir("bindings.rs")?;
//!     Ok(())
//! }
//! ```
//!
//! ```ignore
//! // src/lib.rs
//! mod mc {
//!     include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
//! }
//! ```
//!
//! # What is generated
//!
//! One `patchit::java_class!` per class (the syntax of `jni::bind_java_type!`),
//! in modules that follow the named packages: `net.minecraft.world.World`
//! becomes `net::minecraft::world::World`. Methods and fields get
//! `snake_case` names (`getHealth` → `get_health`; overloads get their
//! parameter types appended: `damage_float`), signatures use the bindings
//! of other generated classes where there are any, and `is_instance_of`
//! lists the generated super types. `extends` names the nearest super class
//! among them, whose methods and fields can be used directly on the
//! binding of the subclass. Each binding also carries its named
//! and runtime member names, which `#[mixin_impl]` uses to resolve
//! `method = "..."` at compile time.
//!
//! # Mappings for the macros
//!
//! [`Bindings::write_to_out_dir`] also writes the named → runtime mappings
//! to `OUT_DIR` and sets `PATCHIT_MAPPINGS` for the crate being built, so
//! `#[mixin]`/`#[mixin_impl]` rewrite the names in their attributes
//! (`at = invoke("Lnet/minecraft/World;tick()V")`, `target = "..."`, ...)
//! while the crate compiles.
//!
//! # Generating your own code from the classes
//!
//! [`Bindings::classes`] gives every class of the inputs that matches a
//! pattern, whether it has bindings or not: names in both namespaces,
//! members, super types, the Rust names in the bindings, and the class file
//! itself, raw or parsed. What to generate from them, and how, is up to the
//! build script (here with the `quote` crate):
//!
//! ```ignore
//! let bindings = Builder::new()
//!     .jar("libs/game.jar")
//!     .allow("net.minecraft.world.entity.**")
//!     .write_to_out_dir("bindings.rs")?;
//!
//! let names = bindings.classes("net.minecraft.world.**").map(|c| c.name());
//! let code = quote! { pub const CLASSES: &[&str] = &[#(#names),*]; };
//! let out = PathBuf::from(std::env::var("OUT_DIR")?).join("classes.rs");
//! std::fs::write(out, code.to_string())?;
//! ```
//!
//! # Choosing mappings with Cargo features
//!
//! Each [`MappingSet`] is tied to a Cargo feature of the crate whose
//! `build.rs` runs the generator, and is used only when that feature is on.
//! At most one set may be on; with none, the bindings use runtime names.

mod class;
mod codegen;
mod error;
mod input;
mod naming;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

use patchit_mappings::{Mappings, Remapper};

pub use class::{Class, Field, Method};
pub use error::{Error, Result};
pub use patchit_classfile as classfile;
pub use patchit_mappings as mappings;

/// Mappings tied to a Cargo feature: used when `CARGO_FEATURE_<NAME>` is
/// set for the build script (the feature `name` is enabled).
#[derive(Debug, Clone)]
pub struct MappingSet {
    feature: String,
    files: Vec<PathBuf>,
    loaded: Vec<Mappings>,
    named: String,
    runtime: String,
}

impl MappingSet {
    /// A set used when feature `feature` is enabled. Namespaces default
    /// to `named` (what the code is written in) and `official` (what the
    /// jar has).
    pub fn new(feature: impl Into<String>) -> Self {
        MappingSet {
            feature: feature.into(),
            files: Vec::new(),
            loaded: Vec::new(),
            named: "named".into(),
            runtime: "official".into(),
        }
    }

    /// Adds a mappings file (format detected). Several files are
    /// [merged](Mappings::merge) in order, through the namespaces they
    /// share.
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.files.push(path.into());
        self
    }

    /// Adds mappings already in memory; merged like files, after them.
    pub fn mappings(mut self, m: Mappings) -> Self {
        self.loaded.push(m);
        self
    }

    /// The namespace user code is written in.
    pub fn named(mut self, ns: impl Into<String>) -> Self {
        self.named = ns.into();
        self
    }

    /// The namespace of the classes in the jar (and at run time).
    pub fn runtime(mut self, ns: impl Into<String>) -> Self {
        self.runtime = ns.into();
        self
    }

    pub fn feature(&self) -> &str {
        &self.feature
    }

    /// Whether the feature is enabled for the running build script.
    pub fn is_enabled(&self) -> bool {
        std::env::var_os(feature_env(&self.feature)).is_some()
    }

    fn load(&self) -> Result<Mappings> {
        let mut all = Vec::new();
        for f in &self.files {
            all.push(Mappings::read(f).map_err(|e| Error::MappingsFile {
                path: f.display().to_string(),
                source: e,
            })?);
        }
        all.extend(self.loaded.iter().cloned());
        let mut it = all.into_iter();
        let mut m = it
            .next()
            .ok_or_else(|| Error::Other(format!("mapping set `{}` has no files", self.feature)))?;
        for next in it {
            m = m.merge(&next)?;
        }
        Ok(m)
    }
}

fn feature_env(feature: &str) -> String {
    format!("CARGO_FEATURE_{}", feature.to_uppercase().replace('-', "_"))
}

/// Configures and runs the generator.
#[derive(Debug, Default)]
pub struct Builder {
    inputs: Vec<PathBuf>,
    sets: Vec<MappingSet>,
    fixed: Option<MappingSet>,
    allow: Vec<String>,
    deny: Vec<String>,
    private_members: bool,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a jar.
    pub fn jar(self, path: impl Into<PathBuf>) -> Self {
        self.input(path)
    }

    /// Adds a directory of `.class` files (package directories inside).
    pub fn classes_dir(self, path: impl Into<PathBuf>) -> Self {
        self.input(path)
    }

    /// Adds a jar or a directory.
    pub fn input(mut self, path: impl Into<PathBuf>) -> Self {
        self.inputs.push(path.into());
        self
    }

    /// Mappings that are always applied (not tied to a feature).
    pub fn mappings(mut self, m: Mappings, named: &str, runtime: &str) -> Self {
        self.fixed = Some(
            MappingSet::new("")
                .mappings(m)
                .named(named)
                .runtime(runtime),
        );
        self
    }

    /// Feature-gated mappings; see [`MappingSet`].
    pub fn mapping_set(mut self, set: MappingSet) -> Self {
        self.sets.push(set);
        self
    }

    /// Generates bindings for classes whose *named* name matches:
    /// `com.x.Game`, `com.x.*` (one package), `com.x.**` (subpackages
    /// too), `**` (everything). Inner classes are `Outer$Inner`.
    pub fn allow(mut self, pattern: impl Into<String>) -> Self {
        self.allow.push(pattern.into());
        self
    }

    /// Excludes classes, with the same patterns as [`Builder::allow`].
    pub fn deny(mut self, pattern: impl Into<String>) -> Self {
        self.deny.push(pattern.into());
        self
    }

    /// Also bind private fields and methods (JNI can reach them).
    /// Off by default.
    pub fn private_members(mut self, on: bool) -> Self {
        self.private_members = on;
        self
    }

    /// The mapping set in use: the fixed one, or the one whose feature is
    /// on.
    fn active_set(&self) -> Result<Option<&MappingSet>> {
        if let Some(f) = &self.fixed {
            return Ok(Some(f));
        }
        let on: Vec<&MappingSet> = self.sets.iter().filter(|s| s.is_enabled()).collect();
        match on.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(*one)),
            many => Err(Error::ConflictingMappingSets(
                many.iter()
                    .map(|s| format!("`{}`", s.feature))
                    .collect::<Vec<_>>()
                    .join(", "),
            )),
        }
    }

    /// Reads the inputs and generates the bindings.
    pub fn generate(&self) -> Result<Bindings> {
        if self.inputs.is_empty() {
            return Err(Error::NoInputs);
        }
        let mut classes = BTreeMap::new();
        for i in &self.inputs {
            input::load(i, &mut classes)?;
        }
        let set = self.active_set()?;
        let (to_named, named_to_runtime, feature) = match set {
            Some(s) => {
                let m = s.load()?;
                let supers: HashMap<String, Vec<String>> = classes
                    .values()
                    .map(|c| (c.name.clone(), c.supers()))
                    .collect();
                let to_named = m.remapper(&s.runtime, &s.named)?.with_supers(supers);
                let n2r = m.select(&[s.named.as_str(), s.runtime.as_str()])?;
                (
                    to_named,
                    Some(n2r),
                    Some(s.feature.clone()).filter(|f| !f.is_empty()),
                )
            }
            None => (Remapper::identity(), None, None),
        };

        let mut selected: Vec<(String, String)> = classes
            .values()
            .filter(|c| codegen::bindable(c))
            .filter_map(|c| {
                let named = to_named.class(&c.name).into_owned();
                let dotted = named.replace('/', ".");
                let ok = self.allow.iter().any(|p| glob(p, &dotted))
                    && !self.deny.iter().any(|p| glob(p, &dotted));
                ok.then(|| (c.name.clone(), named))
            })
            .collect();
        selected.sort_by(|a, b| a.1.cmp(&b.1));
        let ctx = codegen::Ctx {
            classes: &classes,
            locs: codegen::locate(&selected),
            to_named: &to_named,
            private_members: self.private_members,
        };
        let mut items = Vec::new();
        let mut rust = HashMap::new();
        for (rt, _) in &selected {
            let loc = &ctx.locs[rt];
            let (code, names) = codegen::class(&classes[rt], &ctx);
            items.push((loc.module.clone(), code));
            rust.insert(rt.clone(), names);
        }
        let mut code = String::from("// Generated by patchit-bindgen. Do not edit.\n");
        if let Some(f) = &feature {
            code.push_str(&format!("// Mappings: feature `{f}`.\n"));
        }
        code.push_str(&codegen::render(items));
        Ok(Bindings {
            code,
            bound: selected.len(),
            classes: class::Classes::new(classes, to_named, rust),
            mappings: named_to_runtime,
            inputs: self.inputs.clone(),
            mapping_files: set.map(|s| s.files.clone()).unwrap_or_default(),
            feature,
        })
    }

    /// `generate()` + [`Bindings::write_to_out_dir`].
    pub fn write_to_out_dir(&self, file_name: &str) -> Result<Bindings> {
        for s in &self.sets {
            println!("cargo:rerun-if-env-changed={}", feature_env(&s.feature));
        }
        let b = self.generate()?;
        b.write_to_out_dir(file_name)?;
        Ok(b)
    }
}

/// Generated bindings.
pub struct Bindings {
    code: String,
    bound: usize,
    classes: class::Classes,
    mappings: Option<Mappings>,
    inputs: Vec<PathBuf>,
    mapping_files: Vec<PathBuf>,
    feature: Option<String>,
}

impl fmt::Debug for Bindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bindings")
            .field("classes", &self.bound)
            .field("bytes", &self.code.len())
            .field("mapped", &self.mappings.is_some())
            .field("feature", &self.feature)
            .finish()
    }
}

impl fmt::Display for Bindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.code)
    }
}

impl Bindings {
    /// Number of classes with bindings.
    pub fn len(&self) -> usize {
        self.bound
    }

    pub fn is_empty(&self) -> bool {
        self.bound == 0
    }

    /// Every class of the inputs whose *named* name matches `pattern`,
    /// sorted by that name. The patterns are those of [`Builder::allow`].
    ///
    /// `allow` and `deny` do not matter here: they only choose what gets
    /// bindings ([`Class::rust_path`] tells). Synthetic and anonymous
    /// classes, `package-info` and `module-info` are included too.
    pub fn classes<'a>(&'a self, pattern: &str) -> impl Iterator<Item = Class<'a>> + use<'a> {
        let pattern = pattern.replace('/', ".");
        self.classes
            .iter()
            .filter(move |c| glob(&pattern, &c.java_name()))
    }

    /// The class with this *named* name (`com.x.Game` or `com/x/Game`), from
    /// all the inputs.
    pub fn class(&self, name: &str) -> Option<Class<'_>> {
        self.classes.by_name(&name.replace('.', "/"))
    }

    /// The class with this runtime name, from all the inputs.
    pub fn class_by_runtime_name(&self, name: &str) -> Option<Class<'_>> {
        self.classes.by_runtime_name(&name.replace('.', "/"))
    }

    /// Maps runtime names to named ones, super types of the input classes
    /// included. For names found in [`Class::parse`] and [`Class::node`].
    pub fn remapper(&self) -> &Remapper {
        self.classes.remapper()
    }

    /// The named → runtime mappings, if any (namespaces: named, runtime).
    pub fn mappings(&self) -> Option<&Mappings> {
        self.mappings.as_ref()
    }

    pub fn write_to_file(&self, path: impl AsRef<Path>) -> Result<()> {
        write_if_changed(path.as_ref(), self.code.as_bytes())
    }

    /// For `build.rs`: writes the bindings to `$OUT_DIR/<file_name>`, the
    /// mappings to `$OUT_DIR/patchit-mappings.tiny`, points
    /// `PATCHIT_MAPPINGS` of the crate at them (for `#[mixin]` and
    /// `#[mixin_impl]`) and asks Cargo to rerun when the inputs change.
    pub fn write_to_out_dir(&self, file_name: &str) -> Result<()> {
        let out =
            PathBuf::from(std::env::var_os("OUT_DIR").ok_or_else(|| {
                Error::Other("OUT_DIR is not set; call this from build.rs".into())
            })?);
        self.write_to_file(out.join(file_name))?;
        let maps = out.join("patchit-mappings.tiny");
        match &self.mappings {
            Some(m) => write_if_changed(&maps, m.to_tiny_v2().as_bytes())?,
            // No mappings: an empty table, so the macros know names are
            // runtime names already.
            None => write_if_changed(&maps, b"tiny\t2\t0\tnamed\truntime\n")?,
        }
        println!("cargo:rustc-env=PATCHIT_MAPPINGS={}", maps.display());
        for p in self.inputs.iter().chain(&self.mapping_files) {
            println!("cargo:rerun-if-changed={}", p.display());
        }
        Ok(())
    }
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

/// `*` matches within a package segment, `**` across segments.
fn glob(pattern: &str, name: &str) -> bool {
    fn go(p: &[u8], n: &[u8]) -> bool {
        match p {
            [] => n.is_empty(),
            [b'*', b'*', rest @ ..] => (0..=n.len()).any(|i| go(rest, &n[i..])),
            [b'*', rest @ ..] => (0..=n.len())
                .take_while(|&i| i == 0 || n[i - 1] != b'.')
                .any(|i| go(rest, &n[i..])),
            [c, rest @ ..] => n.first() == Some(c) && go(rest, &n[1..]),
        }
    }
    go(pattern.as_bytes(), name.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn globs() {
        assert!(glob("**", "a.b.C"));
        assert!(glob("a.b.*", "a.b.C"));
        assert!(!glob("a.*", "a.b.C"));
        assert!(glob("a.**", "a.b.C$D"));
        assert!(glob("a.b.C", "a.b.C"));
        assert!(!glob("a.b.C", "a.b.Cd"));
        assert!(glob("*.Game", "x.Game"));
    }
}
