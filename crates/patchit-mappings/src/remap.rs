//! Translating names from one namespace to another.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::desc::{map_desc, map_signature};
use crate::model::Mappings;

/// Translates names from one namespace of a [`Mappings`] to another.
///
/// Anything the mappings do not know is returned unchanged, so a
/// `Remapper` can be applied to any name: `java/lang/String` stays
/// `java/lang/String`. Inner classes missing from the mappings are mapped
/// through their outer class (`a$1` → `com/x/Foo$1`).
///
/// Members are looked up in their owner and then in the owner's super
/// types, if they were given with [`Remapper::with_supers`].
#[derive(Debug, Clone, Default)]
pub struct Remapper {
    classes: HashMap<String, String>,
    /// (owner, name, desc) -> name, all in the source namespace.
    fields: HashMap<(String, String, String), String>,
    /// (owner, name) -> name, when the name alone is unambiguous.
    fields_by_name: HashMap<(String, String), Option<String>>,
    methods: HashMap<(String, String, String), String>,
    /// (owner, name) -> every (desc, name).
    methods_by_name: HashMap<(String, String), Vec<(String, String)>>,
    /// Source-namespace class -> super class and interfaces.
    supers: HashMap<String, Vec<String>>,
}

impl Remapper {
    pub(crate) fn new(m: &Mappings, from: usize, to: usize) -> Self {
        let to_from = m.class_map_from_first(from);
        let desc_from = |d: &str| -> String {
            map_desc(d, |n| {
                Cow::Owned(to_from.get(n).copied().unwrap_or(n).to_owned())
            })
            .into_owned()
        };
        let mut r = Remapper::default();
        for c in m.classes() {
            let owner = c.names[from].clone();
            if c.names[from] != c.names[to] {
                r.classes.insert(owner.clone(), c.names[to].clone());
            }
            for f in &c.fields {
                let (a, b) = (f.names[from].clone(), f.names[to].clone());
                if let Some(d) = &f.desc {
                    r.fields
                        .insert((owner.clone(), a.clone(), desc_from(d)), b.clone());
                }
                r.fields_by_name
                    .entry((owner.clone(), a))
                    .and_modify(|e| {
                        if e.as_ref() != Some(&b) {
                            *e = None;
                        }
                    })
                    .or_insert(Some(b));
            }
            for me in &c.methods {
                let Some(d) = &me.desc else { continue };
                let d = desc_from(d);
                let (a, b) = (me.names[from].clone(), me.names[to].clone());
                r.methods
                    .insert((owner.clone(), a.clone(), d.clone()), b.clone());
                r.methods_by_name
                    .entry((owner.clone(), a))
                    .or_default()
                    .push((d, b));
            }
        }
        r
    }

    /// Identity: maps nothing.
    pub fn identity() -> Self {
        Self::default()
    }

    /// Whether this remapper changes nothing.
    pub fn is_identity(&self) -> bool {
        self.classes.is_empty()
            && self.fields.iter().all(|((_, a, _), b)| a == b)
            && self.methods.iter().all(|((_, a, _), b)| a == b)
    }

    /// Super types for member lookups: `supers(class)` gives the super
    /// class and interfaces of a class, in the source namespace.
    pub fn with_supers(mut self, supers: HashMap<String, Vec<String>>) -> Self {
        self.supers = supers;
        self
    }

    pub fn add_supers(&mut self, class: impl Into<String>, supers: Vec<String>) {
        self.supers.insert(class.into(), supers);
    }

    /// A class name (`com/x/Foo`, `com/x/Foo$Bar`, or an array descriptor
    /// `[Lcom/x/Foo;` as used by `invoke*` owners).
    pub fn class<'a>(&self, name: &'a str) -> Cow<'a, str> {
        if name.starts_with('[') {
            return self.desc(name);
        }
        if let Some(m) = self.classes.get(name) {
            return Cow::Owned(m.clone());
        }
        if let Some(i) = name.rfind('$') {
            let outer = &name[..i];
            let mapped = self.class(outer);
            if mapped != outer {
                return Cow::Owned(format!("{mapped}{}", &name[i..]));
            }
        }
        Cow::Borrowed(name)
    }

    /// A dotted class name (`com.x.Foo$Bar`).
    pub fn class_dotted(&self, name: &str) -> String {
        self.class(&name.replace('.', "/")).replace('/', ".")
    }

    /// A field or method descriptor.
    pub fn desc<'a>(&self, desc: &'a str) -> Cow<'a, str> {
        map_desc(desc, |n| self.class(n))
    }

    /// A generic signature.
    pub fn signature<'a>(&self, sig: &'a str) -> Cow<'a, str> {
        map_signature(sig, |n| self.class(n))
    }

    /// The name of a field. `desc` (source namespace) picks among fields
    /// with the same name; without it the name must be unambiguous.
    pub fn field<'a>(&self, owner: &str, name: &'a str, desc: Option<&str>) -> Cow<'a, str> {
        self.find(owner, &mut |o| {
            if let Some(d) = desc {
                if let Some(n) = self
                    .fields
                    .get(&(o.to_owned(), name.to_owned(), d.to_owned()))
                {
                    return Some(n.clone());
                }
            }
            match self.fields_by_name.get(&(o.to_owned(), name.to_owned())) {
                Some(Some(n)) => Some(n.clone()),
                _ => None,
            }
        })
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(name))
    }

    /// The name of a method with a full descriptor (source namespace).
    pub fn method<'a>(&self, owner: &str, name: &'a str, desc: &str) -> Cow<'a, str> {
        if name.starts_with('<') {
            return Cow::Borrowed(name);
        }
        self.find(owner, &mut |o| {
            self.methods
                .get(&(o.to_owned(), name.to_owned(), desc.to_owned()))
                .cloned()
        })
        .map(Cow::Owned)
        .unwrap_or(Cow::Borrowed(name))
    }

    /// Every method of `owner` (not its super types) called `name`, as
    /// `(source desc, target name)`.
    pub fn overloads(&self, owner: &str, name: &str) -> &[(String, String)] {
        self.methods_by_name
            .get(&(owner.to_owned(), name.to_owned()))
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// The target name of a method given by name and, optionally, a
    /// parameter-only descriptor `(I)` or a full one. `Err` lists the
    /// candidates if the name is ambiguous.
    pub fn method_by_prefix<'a>(
        &self,
        owner: &str,
        name: &'a str,
        desc: Option<&str>,
    ) -> Result<Cow<'a, str>, Vec<String>> {
        if let Some(d) = desc.filter(|d| d.contains(')') && !d.ends_with(')')) {
            return Ok(self.method(owner, name, d));
        }
        let mut found: Vec<&(String, String)> = Vec::new();
        let _ = self.find(owner, &mut |o| {
            let c: Vec<_> = self
                .methods_by_name
                .get(&(o.to_owned(), name.to_owned()))
                .into_iter()
                .flatten()
                .filter(|(d, _)| desc.is_none_or(|p| d.starts_with(p)))
                .collect();
            if c.is_empty() {
                None
            } else {
                found = c;
                Some(String::new())
            }
        });
        let mut names: Vec<&str> = found.iter().map(|(_, n)| n.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        match names.as_slice() {
            [] => Ok(Cow::Borrowed(name)),
            [one] => Ok(Cow::Owned((*one).to_owned())),
            _ => Err(found
                .iter()
                .map(|(d, n)| format!("{name}{d} -> {n}"))
                .collect()),
        }
    }

    /// Looks a member up in `owner` and its super types.
    fn find(&self, owner: &str, f: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
        let mut stack = vec![owner.to_owned()];
        let mut seen = std::collections::HashSet::new();
        while let Some(o) = stack.pop() {
            if !seen.insert(o.clone()) {
                continue;
            }
            if let Some(n) = f(&o) {
                return Some(n);
            }
            if let Some(s) = self.supers.get(&o) {
                stack.extend(s.iter().rev().cloned());
            }
        }
        None
    }

    /// A member reference as used in injection points:
    /// `Lowner;name(desc)`, `Lowner;name:desc`, `owner.name(desc)`,
    /// `name(desc)`, `owner` alone, ... Without an owner only the
    /// descriptor is mapped. Wildcards (`*`) are kept.
    pub fn member_ref(&self, text: &str) -> String {
        let t = text.trim();
        // Owner.
        let (owner, rest, l_form) = if let Some(r) = t.strip_prefix('L').filter(|r| {
            r.find(';')
                .is_some_and(|semi| r.find(['(', ':']).is_none_or(|p| semi < p))
        }) {
            let end = r.find(';').unwrap_or(0);
            (Some(r[..end].to_owned()), &r[end + 1..], true)
        } else {
            let head_end = t.find(['(', ':']).unwrap_or(t.len());
            match t[..head_end].rfind('.') {
                Some(dot) => (Some(t[..dot].replace('.', "/")), &t[dot + 1..], false),
                None => (None, t, false),
            }
        };
        let (name, sep, desc) = match rest.find(['(', ':']) {
            Some(i) if rest.as_bytes()[i] == b':' => (&rest[..i], ":", Some(&rest[i + 1..])),
            Some(i) => (&rest[..i], "", Some(&rest[i..])),
            None => (rest, "", None),
        };
        let mapped_owner = owner.as_deref().map(|o| self.class(o).into_owned());
        let mapped_desc = desc.map(|d| self.desc(d).into_owned());
        let mapped_name = match (&owner, name) {
            (_, "" | "*") | (None, _) => name.to_owned(),
            (Some(o), n) if sep == ":" => self.field(o, n, desc).into_owned(),
            (Some(o), n) => match desc {
                Some(d) => match self.method_by_prefix(o, n, Some(d)) {
                    Ok(x) => x.into_owned(),
                    Err(_) => n.to_owned(),
                },
                // A bare name: a field or a method.
                None => match self.method_by_prefix(o, n, None) {
                    Ok(x) if x != n => x.into_owned(),
                    _ => self.field(o, n, None).into_owned(),
                },
            },
        };
        let mut out = String::new();
        if let Some(o) = &mapped_owner {
            if l_form {
                out.push('L');
                out.push_str(o);
                out.push(';');
            } else {
                out.push_str(o);
                if !rest.is_empty() {
                    out.push('.');
                }
            }
        }
        out.push_str(&mapped_name);
        out.push_str(sep);
        if let Some(d) = &mapped_desc {
            out.push_str(d);
        }
        out
    }
}
