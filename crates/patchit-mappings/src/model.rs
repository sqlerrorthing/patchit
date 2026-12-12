//! The mapping table.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::desc::map_desc;
use crate::error::{Error, Result};
use crate::format::Format;
use crate::remap::Remapper;

/// A class and its members, with one name per namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassMapping {
    /// Internal names (`com/x/Foo$Bar`), one per namespace.
    pub names: Vec<String>,
    pub fields: Vec<MemberMapping>,
    pub methods: Vec<MemberMapping>,
}

/// A field or method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberMapping {
    /// One name per namespace.
    pub names: Vec<String>,
    /// The descriptor in the first namespace. Always present for methods;
    /// fields from SRG and TSRG v1 have none.
    pub desc: Option<String>,
}

impl ClassMapping {
    pub fn name(&self, ns: usize) -> &str {
        &self.names[ns]
    }
}

impl MemberMapping {
    pub fn name(&self, ns: usize) -> &str {
        &self.names[ns]
    }
}

/// Names of classes, fields and methods in several namespaces.
///
/// Every name is filled in: where a source format leaves a name out (the
/// member is not obfuscated, or a namespace does not rename it), the name
/// of the first namespace is used.
#[derive(Debug, Clone, Default)]
pub struct Mappings {
    namespaces: Vec<String>,
    classes: Vec<ClassMapping>,
    /// First-namespace class name -> index.
    index: HashMap<String, usize>,
}

impl Mappings {
    /// Empty mappings with the given namespaces.
    pub fn new<S: Into<String>>(namespaces: impl IntoIterator<Item = S>) -> Result<Self> {
        let namespaces: Vec<String> = namespaces.into_iter().map(Into::into).collect();
        for (i, n) in namespaces.iter().enumerate() {
            if namespaces[..i].contains(n) {
                return Err(Error::DuplicateNamespace(n.clone()));
            }
        }
        Ok(Mappings {
            namespaces,
            classes: Vec::new(),
            index: HashMap::new(),
        })
    }

    /// Parses mappings, detecting the format.
    pub fn parse(text: &str) -> Result<Self> {
        let format = Format::detect(text).ok_or(Error::UnknownFormat)?;
        format.parse(text)
    }

    /// Reads and parses a mappings file, detecting the format.
    pub fn read(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Self::parse(&std::fs::read_to_string(path)?)
    }

    pub fn namespaces(&self) -> &[String] {
        &self.namespaces
    }

    /// The index of a namespace.
    pub fn namespace(&self, name: &str) -> Result<usize> {
        self.namespaces
            .iter()
            .position(|n| n == name)
            .ok_or_else(|| Error::NoNamespace(name.to_owned(), self.namespaces.join(", ")))
    }

    pub fn classes(&self) -> &[ClassMapping] {
        &self.classes
    }

    pub fn len(&self) -> usize {
        self.classes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.classes.is_empty()
    }

    /// A class by its name in the first namespace.
    pub fn class(&self, first_ns_name: &str) -> Option<&ClassMapping> {
        self.index.get(first_ns_name).map(|&i| &self.classes[i])
    }

    /// A class by its name in the first namespace, added (named the same
    /// in every namespace) if missing.
    pub fn class_mut(&mut self, first_ns_name: &str) -> &mut ClassMapping {
        let n = self.namespaces.len();
        let i = *self
            .index
            .entry(first_ns_name.to_owned())
            .or_insert_with(|| {
                self.classes.push(ClassMapping {
                    names: vec![first_ns_name.to_owned(); n],
                    fields: Vec::new(),
                    methods: Vec::new(),
                });
                self.classes.len() - 1
            });
        &mut self.classes[i]
    }

    /// Adds or replaces a class. Empty names become the first one.
    pub fn add_class(&mut self, names: &[&str]) -> &mut ClassMapping {
        let names = self.fill(names);
        let c = self.class_mut(&names[0]);
        c.names = names;
        c
    }

    /// Adds a field of the class named `owner` (first namespace). Empty
    /// names become the first one.
    pub fn add_field(&mut self, owner: &str, desc: Option<&str>, names: &[&str]) {
        let names = self.fill(names);
        let desc = desc.filter(|d| !d.is_empty()).map(str::to_owned);
        let c = self.class_mut(owner);
        if let Some(f) = c.fields.iter_mut().find(|f| {
            f.names[0] == names[0] && (f.desc == desc || f.desc.is_none() || desc.is_none())
        }) {
            f.names = names;
            if f.desc.is_none() {
                f.desc = desc;
            }
        } else {
            c.fields.push(MemberMapping { names, desc });
        }
    }

    /// Adds a method of the class named `owner` (first namespace).
    pub fn add_method(&mut self, owner: &str, desc: &str, names: &[&str]) {
        let names = self.fill(names);
        let c = self.class_mut(owner);
        if let Some(m) = c
            .methods
            .iter_mut()
            .find(|m| m.names[0] == names[0] && m.desc.as_deref() == Some(desc))
        {
            m.names = names;
        } else {
            c.methods.push(MemberMapping {
                names,
                desc: Some(desc.to_owned()),
            });
        }
    }

    fn fill(&self, names: &[&str]) -> Vec<String> {
        let first = names.first().copied().unwrap_or_default();
        (0..self.namespaces.len())
            .map(|i| match names.get(i) {
                Some(n) if !n.is_empty() => (*n).to_owned(),
                _ => first.to_owned(),
            })
            .collect()
    }

    /// Renames a namespace (`named` → `mojmap`, ...).
    pub fn rename_namespace(&mut self, from: &str, to: &str) -> Result<&mut Self> {
        let i = self.namespace(from)?;
        if from != to && self.namespaces.iter().any(|n| n == to) {
            return Err(Error::DuplicateNamespace(to.to_owned()));
        }
        self.namespaces[i] = to.to_owned();
        Ok(self)
    }

    /// Class name conversion from the first namespace to `ns`, for
    /// descriptors.
    pub(crate) fn class_map_from_first(&self, ns: usize) -> HashMap<&str, &str> {
        self.classes
            .iter()
            .filter(|c| c.names[0] != c.names[ns])
            .map(|c| (c.names[0].as_str(), c.names[ns].as_str()))
            .collect()
    }

    /// The same mappings with only the given namespaces, in this order.
    /// Descriptors are converted to the new first namespace.
    pub fn select<S: AsRef<str>>(&self, namespaces: &[S]) -> Result<Mappings> {
        let idx: Vec<usize> = namespaces
            .iter()
            .map(|n| self.namespace(n.as_ref()))
            .collect::<Result<_>>()?;
        let first = *idx
            .first()
            .ok_or_else(|| Error::NoNamespace(String::new(), self.namespaces.join(", ")))?;
        let cm = self.class_map_from_first(first);
        let conv = |d: &Option<String>| {
            d.as_deref().map(|d| {
                map_desc(d, |n| {
                    Cow::Owned(cm.get(n).copied().unwrap_or(n).to_owned())
                })
                .into_owned()
            })
        };
        let mut out = Mappings::new(namespaces.iter().map(|n| n.as_ref().to_owned()))?;
        for c in &self.classes {
            let pick = |names: &[String]| idx.iter().map(|&i| names[i].clone()).collect::<Vec<_>>();
            let k = out.classes.len();
            out.index.insert(c.names[first].clone(), k);
            out.classes.push(ClassMapping {
                names: pick(&c.names),
                fields: c
                    .fields
                    .iter()
                    .map(|f| MemberMapping {
                        names: pick(&f.names),
                        desc: conv(&f.desc),
                    })
                    .collect(),
                methods: c
                    .methods
                    .iter()
                    .map(|m| MemberMapping {
                        names: pick(&m.names),
                        desc: conv(&m.desc),
                    })
                    .collect(),
            });
        }
        Ok(out)
    }

    /// Joins two mappings on a namespace they share (the first one of
    /// `self`'s namespaces that `other` also has). The result has the
    /// shared namespace first, then `self`'s other namespaces, then
    /// `other`'s. Classes and members missing on one side keep their
    /// shared name in that side's namespaces.
    ///
    /// Mojang's mappings (`named`, `official`) merged with Intermediary
    /// (`official`, `intermediary`) give `official`, `named`,
    /// `intermediary`: everything needed to compile code written against
    /// Mojang's names for a game that runs with intermediary names.
    pub fn merge(&self, other: &Mappings) -> Result<Mappings> {
        let shared = self
            .namespaces
            .iter()
            .find(|n| other.namespaces.contains(n))
            .ok_or_else(|| {
                Error::NoSharedNamespace(self.namespaces.join(", "), other.namespaces.join(", "))
            })?
            .clone();
        let a = self.select(&reorder(&self.namespaces, &shared))?;
        let b = other.select(&reorder(&other.namespaces, &shared))?;
        let mut names: Vec<String> = a.namespaces.clone();
        for n in &b.namespaces[1..] {
            if names.contains(n) {
                return Err(Error::DuplicateNamespace(n.clone()));
            }
            names.push(n.clone());
        }
        let mut out = Mappings::new(names)?;
        let (na, nb) = (a.namespaces.len(), b.namespaces.len());
        let combine = |x: Option<&[String]>, y: Option<&[String]>, shared_name: &str| {
            let mut v = Vec::with_capacity(na + nb - 1);
            v.push(shared_name.to_owned());
            match x {
                Some(x) => v.extend(x[1..].iter().cloned()),
                None => v.extend(std::iter::repeat_n(shared_name.to_owned(), na - 1)),
            }
            match y {
                Some(y) => v.extend(y[1..].iter().cloned()),
                None => v.extend(std::iter::repeat_n(shared_name.to_owned(), nb - 1)),
            }
            v
        };
        let mut seen = std::collections::HashSet::new();
        for ca in &a.classes {
            let cb = b.class(&ca.names[0]);
            seen.insert(ca.names[0].clone());
            out.push_class(merge_class(ca, cb, &combine));
        }
        for cb in &b.classes {
            if !seen.contains(&cb.names[0]) {
                out.push_class(merge_class_rev(cb, &combine));
            }
        }
        Ok(out)
    }

    fn push_class(&mut self, c: ClassMapping) {
        self.index.insert(c.names[0].clone(), self.classes.len());
        self.classes.push(c);
    }

    /// A remapper from namespace `from` to namespace `to`.
    pub fn remapper(&self, from: &str, to: &str) -> Result<Remapper> {
        Ok(Remapper::new(
            self,
            self.namespace(from)?,
            self.namespace(to)?,
        ))
    }

    /// Fills in missing field descriptors, e.g. from the classes of a jar:
    /// `lookup(owner, name)` gets first-namespace names.
    pub fn complete_field_descs(&mut self, mut lookup: impl FnMut(&str, &str) -> Option<String>) {
        for c in &mut self.classes {
            for f in &mut c.fields {
                if f.desc.is_none() {
                    f.desc = lookup(&c.names[0], &f.names[0]);
                }
            }
        }
    }

    /// Writes Tiny v2. Fields without a descriptor get an empty one,
    /// which [`Mappings::parse`] reads back.
    pub fn to_tiny_v2(&self) -> String {
        crate::format::tiny::write_v2(self)
    }
}

fn reorder(namespaces: &[String], first: &str) -> Vec<String> {
    let mut v = vec![first.to_owned()];
    v.extend(namespaces.iter().filter(|n| *n != first).cloned());
    v
}

type Combine<'a> = dyn Fn(Option<&[String]>, Option<&[String]>, &str) -> Vec<String> + 'a;

fn merge_class(
    ca: &ClassMapping,
    cb: Option<&ClassMapping>,
    combine: &Combine<'_>,
) -> ClassMapping {
    let names = combine(
        Some(&ca.names),
        cb.map(|c| c.names.as_slice()),
        &ca.names[0],
    );
    let members = |xa: &[MemberMapping], xb: Option<&[MemberMapping]>| {
        let xb = xb.unwrap_or_default();
        let mut used = vec![false; xb.len()];
        let mut out: Vec<MemberMapping> = xa
            .iter()
            .map(|ma| {
                let found = xb.iter().enumerate().find(|(k, mb)| {
                    !used[*k]
                        && mb.names[0] == ma.names[0]
                        && (mb.desc == ma.desc || mb.desc.is_none() || ma.desc.is_none())
                });
                let mb = found.map(|(k, mb)| {
                    used[k] = true;
                    mb
                });
                MemberMapping {
                    names: combine(
                        Some(&ma.names),
                        mb.map(|m| m.names.as_slice()),
                        &ma.names[0],
                    ),
                    desc: ma.desc.clone().or_else(|| mb.and_then(|m| m.desc.clone())),
                }
            })
            .collect();
        for (k, mb) in xb.iter().enumerate() {
            if !used[k] {
                out.push(MemberMapping {
                    names: combine(None, Some(&mb.names), &mb.names[0]),
                    desc: mb.desc.clone(),
                });
            }
        }
        out
    };
    ClassMapping {
        names,
        fields: members(&ca.fields, cb.map(|c| c.fields.as_slice())),
        methods: members(&ca.methods, cb.map(|c| c.methods.as_slice())),
    }
}

fn merge_class_rev(cb: &ClassMapping, combine: &Combine<'_>) -> ClassMapping {
    let m = |xs: &[MemberMapping]| {
        xs.iter()
            .map(|mb| MemberMapping {
                names: combine(None, Some(&mb.names), &mb.names[0]),
                desc: mb.desc.clone(),
            })
            .collect()
    };
    ClassMapping {
        names: combine(None, Some(&cb.names), &cb.names[0]),
        fields: m(&cb.fields),
        methods: m(&cb.methods),
    }
}
