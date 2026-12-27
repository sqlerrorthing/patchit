//! Reading classes from jars and directories.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use patchit_classfile::{AccessFlags, ClassFile};

use crate::error::{Error, Result};

#[derive(Debug, Clone)]
pub(crate) struct Member {
    pub name: String,
    pub desc: String,
    pub access: AccessFlags,
}

/// What the generator needs to know about a class, in runtime names.
#[derive(Debug, Clone)]
pub(crate) struct ClassInfo {
    pub name: String,
    pub access: AccessFlags,
    pub super_name: Option<String>,
    pub interfaces: Vec<String>,
    pub fields: Vec<Member>,
    pub methods: Vec<Member>,
    /// The class file itself.
    pub bytes: Vec<u8>,
}

impl ClassInfo {
    pub fn parse(bytes: Vec<u8>) -> patchit_classfile::Result<Self> {
        let cf = ClassFile::parse(&bytes)?;
        let s = |j: patchit_classfile::JStr<'_>| j.to_str().into_owned();
        let members = |ms: &[patchit_classfile::raw::RawMember<'_>]| -> patchit_classfile::Result<Vec<Member>> {
            ms.iter()
                .map(|m| {
                    Ok(Member {
                        name: s(cf.pool.utf8(m.name_index)?),
                        desc: s(cf.pool.utf8(m.descriptor_index)?),
                        access: m.access,
                    })
                })
                .collect()
        };
        let mut info = ClassInfo {
            name: s(cf.name()?),
            access: cf.access,
            super_name: cf.super_name()?.map(s),
            interfaces: cf
                .interfaces()
                .map(|i| i.map(s))
                .collect::<Result<_, _>>()?,
            fields: members(&cf.fields)?,
            methods: members(&cf.methods)?,
            bytes: Vec::new(),
        };
        info.bytes = bytes;
        Ok(info)
    }

    pub fn supers(&self) -> Vec<String> {
        self.super_name
            .iter()
            .chain(&self.interfaces)
            .cloned()
            .collect()
    }
}

/// Adds every class of a jar or a directory tree of `.class` files.
pub(crate) fn load(path: &Path, out: &mut BTreeMap<String, ClassInfo>) -> Result<()> {
    let bad = |e: patchit_classfile::Error, what: &str| Error::Class {
        path: format!("{}!{what}", path.display()),
        source: e,
    };
    if path.is_dir() {
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir)? {
                let p = entry?.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "class") {
                    let bytes = fs::read(&p)?;
                    let c =
                        ClassInfo::parse(bytes).map_err(|e| bad(e, &p.display().to_string()))?;
                    out.insert(c.name.clone(), c);
                }
            }
        }
        return Ok(());
    }
    let file = fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| Error::Jar {
        path: path.display().to_string(),
        msg: e.to_string(),
    })?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| Error::Jar {
            path: path.display().to_string(),
            msg: e.to_string(),
        })?;
        let name = entry.name().to_owned();
        if !name.ends_with(".class") || name.starts_with("META-INF/") {
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        let c = ClassInfo::parse(bytes).map_err(|e| bad(e, &name))?;
        out.insert(c.name.clone(), c);
    }
    Ok(())
}
