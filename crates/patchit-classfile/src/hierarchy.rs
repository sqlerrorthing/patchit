//! Class hierarchy information needed to compute stack map frames.
//!
//! When two control flow paths meet with different reference types in the
//! same slot, the frame must hold their common super class. Finding it
//! requires knowing the super classes of both types, which the class file
//! alone does not tell. A [`ClassHierarchy`] supplies that knowledge — from
//! a map filled by hand ([`Hierarchy`]), from a closure ([`from_fn`]; for
//! example one that asks a running JVM), or from several sources chained
//! with [`ClassHierarchyExt::or`].

use std::collections::HashMap;

use crate::AccessFlags;
use crate::error::{Error, Result};
use crate::jstr::JStr;
use crate::raw::ClassFile;
use crate::tree::ClassNode;

const OBJECT: &[u8] = b"java/lang/Object";

/// What frame computation needs to know about one class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassInfo<'h> {
    /// Internal name of the super class; `None` only for `java/lang/Object`.
    pub super_name: Option<JStr<'h>>,
    pub is_interface: bool,
}

/// A source of super class information.
///
/// `java/lang/Object` never needs to be known: it is always assumed.
pub trait ClassHierarchy {
    /// Information about the class with the given internal name, or `None`
    /// if it is unknown.
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>>;
}

impl<T: ClassHierarchy + ?Sized> ClassHierarchy for &T {
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>> {
        (**self).class_info(name)
    }
}

impl<T: ClassHierarchy + ?Sized> ClassHierarchy for Box<T> {
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>> {
        (**self).class_info(name)
    }
}

/// Combinators for [`ClassHierarchy`].
pub trait ClassHierarchyExt: ClassHierarchy + Sized {
    /// Asks `self` first and `other` when `self` doesn't know the class.
    fn or<B: ClassHierarchy>(self, other: B) -> Chain<Self, B> {
        Chain(self, other)
    }
}

impl<T: ClassHierarchy> ClassHierarchyExt for T {}

/// Two hierarchies asked in order, see [`ClassHierarchyExt::or`].
#[derive(Debug, Clone)]
pub struct Chain<A, B>(pub A, pub B);

impl<A: ClassHierarchy, B: ClassHierarchy> ClassHierarchy for Chain<A, B> {
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>> {
        self.0.class_info(name).or_else(|| self.1.class_info(name))
    }
}

/// A hierarchy backed by a closure, see [`from_fn`].
#[derive(Clone)]
pub struct FromFn<F>(F);

impl<F> std::fmt::Debug for FromFn<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FromFn")
    }
}

/// Wraps a closure that looks classes up, e.g. through JNI or by reading
/// class files on demand.
///
/// ```
/// use patchit_classfile::hierarchy::{from_fn, ClassInfo};
///
/// let h = from_fn(|name| {
///     (name == "demo/Base").then(|| ClassInfo { super_name: Some("java/lang/Object".into()), is_interface: false })
/// });
/// # let _ = h;
/// ```
pub fn from_fn<F>(f: F) -> FromFn<F>
where
    F: Fn(&JStr<'_>) -> Option<ClassInfo<'static>>,
{
    FromFn(f)
}

impl<F> ClassHierarchy for FromFn<F>
where
    F: Fn(&JStr<'_>) -> Option<ClassInfo<'static>>,
{
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>> {
        (self.0)(name)
    }
}

/// A hierarchy that knows nothing besides `java/lang/Object`.
///
/// Frame computation with it succeeds as long as no two different classes
/// have to be merged.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoHierarchy;

impl ClassHierarchy for NoHierarchy {
    fn class_info(&self, _: &JStr<'_>) -> Option<ClassInfo<'_>> {
        None
    }
}

/// An in-memory map from class names to their super class.
///
/// ```
/// use patchit_classfile::Hierarchy;
///
/// let mut h = Hierarchy::new();
/// h.insert("java/lang/Throwable", Some("java/lang/Object"), false)
///  .insert("java/lang/Exception", Some("java/lang/Throwable"), false)
///  .insert("java/lang/Error", Some("java/lang/Throwable"), false);
/// ```
#[derive(Debug, Clone, Default)]
pub struct Hierarchy {
    classes: HashMap<JStr<'static>, ClassInfo<'static>>,
}

impl Hierarchy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a class. Names are internal names (`java/lang/String`).
    pub fn insert(
        &mut self,
        name: impl Into<JStr<'static>>,
        super_name: Option<impl Into<JStr<'static>>>,
        is_interface: bool,
    ) -> &mut Self {
        self.classes.insert(
            name.into(),
            ClassInfo {
                super_name: super_name.map(Into::into),
                is_interface,
            },
        );
        self
    }

    /// Records a class from its tree.
    pub fn add_node(&mut self, class: &ClassNode<'_>) -> &mut Self {
        self.insert(
            class.name.clone().into_owned(),
            class.super_name.clone().map(JStr::into_owned),
            class.access.contains(AccessFlags::INTERFACE),
        )
    }

    /// Records a class from its zero-copy view.
    pub fn add_class_file(&mut self, class: &ClassFile<'_>) -> Result<&mut Self> {
        Ok(self.insert(
            class.name()?.into_owned(),
            class.super_name()?.map(JStr::into_owned),
            class.access.contains(AccessFlags::INTERFACE),
        ))
    }

    /// Parses a class file and records it.
    pub fn add_bytes(&mut self, bytes: &[u8]) -> Result<&mut Self> {
        let class = ClassFile::parse(bytes)?;
        self.add_class_file(&class)
    }

    pub fn len(&self) -> usize {
        self.classes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.classes.is_empty()
    }
}

impl ClassHierarchy for Hierarchy {
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>> {
        self.classes.get(name.as_bytes()).map(|i| ClassInfo {
            super_name: i.super_name.as_ref().map(JStr::borrowed),
            is_interface: i.is_interface,
        })
    }
}

fn info<'h>(h: &'h dyn ClassHierarchy, name: &[u8]) -> Result<ClassInfo<'h>> {
    if name == OBJECT {
        return Ok(ClassInfo {
            super_name: None,
            is_interface: false,
        });
    }
    h.class_info(&JStr::from_mutf8(name))
        .ok_or_else(|| Error::UnknownClass(JStr::from_mutf8(name).to_string()))
}

/// The most specific common super class of two classes (internal names,
/// not arrays). Interfaces merge to `java/lang/Object`, like the JVM's
/// verifier treats them.
pub fn common_super_class(h: &dyn ClassHierarchy, a: &[u8], b: &[u8]) -> Result<Vec<u8>> {
    if a == b {
        return Ok(a.to_vec());
    }
    if a == OBJECT || b == OBJECT {
        return Ok(OBJECT.to_vec());
    }
    let ia = info(h, a)?;
    let ib = info(h, b)?;
    if ia.is_interface || ib.is_interface {
        return Ok(OBJECT.to_vec());
    }
    // Ancestors of `a`, including itself.
    let mut ancestors: Vec<Vec<u8>> = vec![a.to_vec()];
    let mut next = ia.super_name.map(|s| s.as_bytes().to_vec());
    while let Some(s) = next {
        if ancestors.len() > 1000 {
            return Err(Error::Malformed("cyclic class hierarchy"));
        }
        next = info(h, &s)?.super_name.map(|s| s.as_bytes().to_vec());
        ancestors.push(s);
    }
    let mut cur = b.to_vec();
    let mut steps = 0;
    loop {
        if ancestors.contains(&cur) {
            return Ok(cur);
        }
        steps += 1;
        if steps > 1000 {
            return Err(Error::Malformed("cyclic class hierarchy"));
        }
        match info(h, &cur)?.super_name {
            Some(s) => cur = s.as_bytes().to_vec(),
            None => return Ok(OBJECT.to_vec()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_super() {
        let mut h = Hierarchy::new();
        h.insert("A", Some("java/lang/Object"), false)
            .insert("B", Some("A"), false)
            .insert("C", Some("A"), false)
            .insert("D", Some("C"), false)
            .insert("I", Some("java/lang/Object"), true);
        let cs = |a: &str, b: &str| {
            String::from_utf8(common_super_class(&h, a.as_bytes(), b.as_bytes()).unwrap()).unwrap()
        };
        assert_eq!(cs("B", "D"), "A");
        assert_eq!(cs("D", "C"), "C");
        assert_eq!(cs("C", "D"), "C");
        assert_eq!(cs("B", "B"), "B");
        assert_eq!(cs("B", "I"), "java/lang/Object");
        assert!(matches!(
            common_super_class(&h, b"B", b"X"),
            Err(Error::UnknownClass(n)) if n == "X"
        ));
        let chained = NoHierarchy.or(&h);
        assert_eq!(common_super_class(&chained, b"B", b"D").unwrap(), b"A");
    }
}
