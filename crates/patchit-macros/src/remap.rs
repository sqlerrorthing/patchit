//! Compile-time mappings: names in attributes are written in the *named*
//! namespace and replaced here by *runtime* names.
//!
//! The mappings come from the file `PATCHIT_MAPPINGS` points to (set by
//! `patchit-bindgen` from the crate's `build.rs`): Tiny v2 whose first
//! namespace is the named one and second the runtime one. Without it,
//! names are taken as runtime names.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use patchit_mappings::{Mappings, Remapper};

type Cache = Mutex<HashMap<std::path::PathBuf, (std::time::SystemTime, Arc<Loaded>)>>;

/// `(named, runtime desc, runtime)` of a member.
pub type MemberRow = (String, String, String);

pub struct Loaded {
    pub mappings: Mappings,
    pub remapper: Remapper,
}

/// The mappings of the crate being compiled, if any. Parsed once per
/// file per compiler process.
pub fn current() -> Result<Option<Arc<Loaded>>, String> {
    let Some(path) = std::env::var_os("PATCHIT_MAPPINGS") else {
        return Ok(None);
    };
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let path = std::path::PathBuf::from(path);
    let mtime = std::fs::metadata(&path)
        .and_then(|m| m.modified())
        .map_err(|e| format!("PATCHIT_MAPPINGS={}: {e}", path.display()))?;
    let cache = CACHE.get_or_init(Default::default);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, l)) = cache.get(&path) {
        if *t == mtime {
            return Ok(Some(l.clone()));
        }
    }
    let m =
        Mappings::read(&path).map_err(|e| format!("PATCHIT_MAPPINGS={}: {e}", path.display()))?;
    let ns = m.namespaces();
    if ns.len() < 2 {
        return Err(format!(
            "PATCHIT_MAPPINGS={}: needs two namespaces",
            path.display()
        ));
    }
    let remapper = m
        .remapper(&ns[0].clone(), &ns[1].clone())
        .map_err(|e| e.to_string())?;
    let loaded = Arc::new(Loaded {
        mappings: m,
        remapper,
    });
    cache.insert(path, (mtime, loaded.clone()));
    Ok(Some(loaded))
}

/// Runs `f` with the remapper, or returns `s` unchanged without mappings.
fn with(s: &str, f: impl FnOnce(&Remapper, &str) -> String) -> Result<String, String> {
    Ok(match current()? {
        Some(l) => f(&l.remapper, s),
        None => s.to_owned(),
    })
}

/// A class name, slashed or dotted (dots are kept dots).
pub fn class(s: &str) -> Result<String, String> {
    with(s, |r, s| {
        if s.contains('/') || !s.contains('.') {
            r.class(s).into_owned()
        } else {
            r.class_dotted(s)
        }
    })
}

/// `Lowner;name(desc)`, `owner.name:desc`, `name(desc)`, ...
pub fn member_ref(s: &str) -> Result<String, String> {
    with(s, |r, s| r.member_ref(s))
}

/// A descriptor.
pub fn desc(s: &str) -> Result<String, String> {
    with(s, |r, s| r.desc(s).into_owned())
}

/// The runtime name and member table (named, runtime desc, runtime) of a
/// class given by its named internal name; `None` without mappings or if
/// the mappings do not know the class.
pub fn class_table(named: &str) -> Result<Option<(String, Vec<MemberRow>)>, String> {
    let Some(l) = current()? else { return Ok(None) };
    let named = named.replace('.', "/");
    let Some(c) = l.mappings.class(&named) else {
        return Ok(None);
    };
    let r = &l.remapper;
    let mut members = Vec::new();
    for m in c.fields.iter().chain(&c.methods) {
        let desc = m
            .desc
            .as_deref()
            .map(|d| r.desc(d).into_owned())
            .unwrap_or_default();
        members.push((m.names[0].clone(), desc, m.names[1].clone()));
    }
    Ok(Some((c.names[1].clone(), members)))
}
