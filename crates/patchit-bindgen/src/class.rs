//! The classes of the inputs, for build scripts that generate code of
//! their own.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;

use patchit_classfile::{AccessFlags, ClassFile, ClassNode};
use patchit_mappings::Remapper;

use crate::codegen::RustNames;
use crate::error::{Error, Result};
use crate::input::{ClassInfo, Member};
use crate::naming::split_method_desc;

/// Every class of the inputs.
pub(crate) struct Classes {
    /// With their named names, sorted by them. Two classes can have the same
    /// one if the mappings are incomplete; both are kept.
    entries: Vec<(String, ClassInfo)>,
    /// Runtime name -> index in `entries`.
    by_runtime: HashMap<String, usize>,
    to_named: Remapper,
    /// Classes with bindings, by runtime name.
    rust: HashMap<String, RustNames>,
}

impl Classes {
    pub fn new(
        infos: BTreeMap<String, ClassInfo>,
        to_named: Remapper,
        rust: HashMap<String, RustNames>,
    ) -> Self {
        let mut entries: Vec<_> = infos
            .into_values()
            .map(|c| (to_named.class(&c.name).into_owned(), c))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let by_runtime = entries
            .iter()
            .enumerate()
            .map(|(i, (_, c))| (c.name.clone(), i))
            .collect();
        Classes {
            entries,
            by_runtime,
            to_named,
            rust,
        }
    }

    fn at(&self, index: usize) -> Class<'_> {
        let (name, info) = &self.entries[index];
        Class {
            all: self,
            name,
            info,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Class<'_>> {
        (0..self.entries.len()).map(|i| self.at(i))
    }

    pub fn by_name(&self, name: &str) -> Option<Class<'_>> {
        let i = self.entries.partition_point(|(n, _)| n.as_str() < name);
        (self.entries.get(i)?.0 == name).then(|| self.at(i))
    }

    pub fn by_runtime_name(&self, name: &str) -> Option<Class<'_>> {
        self.by_runtime.get(name).map(|&i| self.at(i))
    }

    pub fn remapper(&self) -> &Remapper {
        &self.to_named
    }
}

/// A class of the inputs; see [`Bindings::classes`](crate::Bindings::classes).
///
/// Names are in the internal form (`com/x/Outer$Inner`). Those without
/// `runtime` in the method's name are *named* ones, with the mappings
/// applied; without mappings both are the same.
#[derive(Clone, Copy)]
pub struct Class<'a> {
    all: &'a Classes,
    name: &'a str,
    info: &'a ClassInfo,
}

impl<'a> Class<'a> {
    /// `com/x/Outer$Inner`.
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// The name in the jar.
    pub fn runtime_name(&self) -> &'a str {
        &self.info.name
    }

    /// The name with dots: `com.x.Outer$Inner`.
    pub fn java_name(&self) -> String {
        self.name.replace('/', ".")
    }

    /// `com/x`; empty for the default package.
    pub fn package(&self) -> &'a str {
        self.name.rsplit_once('/').map_or("", |(p, _)| p)
    }

    /// The name without the package: `Outer$Inner`.
    pub fn simple_name(&self) -> &'a str {
        self.name.rsplit_once('/').map_or(self.name, |(_, s)| s)
    }

    pub fn access(&self) -> AccessFlags {
        self.info.access
    }

    pub fn is_interface(&self) -> bool {
        self.info.access.contains(AccessFlags::INTERFACE)
    }

    /// The super class; `None` only for `java/lang/Object` and
    /// `module-info`.
    pub fn super_name(&self) -> Option<Cow<'a, str>> {
        self.runtime_super_name()
            .map(|s| self.all.to_named.class(s))
    }

    pub fn runtime_super_name(&self) -> Option<&'a str> {
        self.info.super_name.as_deref()
    }

    /// The super class, if it is in the inputs.
    pub fn super_class(&self) -> Option<Class<'a>> {
        self.all.by_runtime_name(self.runtime_super_name()?)
    }

    /// Interfaces the class itself declares.
    pub fn interfaces(&self) -> impl Iterator<Item = Cow<'a, str>> + use<'a> {
        let to_named = &self.all.to_named;
        self.runtime_interfaces().map(|i| to_named.class(i))
    }

    pub fn runtime_interfaces(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.info.interfaces.iter().map(String::as_str)
    }

    /// Whether `name` (named, `com.x.Entity` or `com/x/Entity`) is a super
    /// class or interface of this class, directly or not. The class is not a
    /// subtype of itself. The search ends at classes that are not in the
    /// inputs, such as those of the JDK.
    pub fn is_subtype_of(&self, name: &str) -> bool {
        let name = name.replace('.', "/");
        let mut seen = HashSet::new();
        let mut stack = self.info.supers();
        while let Some(s) = stack.pop() {
            if self.all.to_named.class(&s) == name {
                return true;
            }
            if let Some(class) = self.all.by_runtime_name(&s) {
                if seen.insert(s) {
                    stack.extend(class.info.supers());
                }
            }
        }
        false
    }

    /// All methods in class file order, with constructors (`<init>`), the
    /// static initializer (`<clinit>`), private and synthetic ones.
    pub fn methods(&self) -> impl Iterator<Item = Method<'a>> + use<'a> {
        let class = *self;
        self.info
            .methods
            .iter()
            .map(move |member| Method { class, member })
    }

    /// All fields in class file order, with private and synthetic ones.
    pub fn fields(&self) -> impl Iterator<Item = Field<'a>> + use<'a> {
        let class = *self;
        self.info
            .fields
            .iter()
            .map(move |member| Field { class, member })
    }

    /// The class file as it is in the jar.
    pub fn bytes(&self) -> &'a [u8] {
        &self.info.bytes
    }

    /// The structure of the class file: constant pool, members and
    /// attributes. Names in it are runtime ones; see
    /// [`Bindings::remapper`](crate::Bindings::remapper).
    pub fn parse(&self) -> Result<ClassFile<'a>> {
        ClassFile::parse(self.bytes()).map_err(|e| self.error(e))
    }

    /// The class file fully decoded, with the instructions of its methods.
    /// Names in it are runtime ones, as in [`parse`](Self::parse).
    pub fn node(&self) -> Result<ClassNode<'a>> {
        ClassNode::parse(self.bytes()).map_err(|e| self.error(e))
    }

    fn error(&self, source: patchit_classfile::Error) -> Error {
        Error::Class {
            path: self.info.name.clone(),
            source,
        }
    }

    /// The path of the binding inside the generated file, such as
    /// `com::x::Game`: relative to the module that includes it. `None` if the
    /// class has no binding.
    pub fn rust_path(&self) -> Option<&'a str> {
        self.rust().map(|r| r.path.as_str())
    }

    fn rust(&self) -> Option<&'a RustNames> {
        self.all.rust.get(&self.info.name)
    }
}

impl fmt::Debug for Class<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Class")
            .field("name", &self.name)
            .field("runtime_name", &self.info.name)
            .field("rust_path", &self.rust_path())
            .finish()
    }
}

/// A method of a [`Class`].
#[derive(Clone, Copy)]
pub struct Method<'a> {
    class: Class<'a>,
    member: &'a Member,
}

impl<'a> Method<'a> {
    /// The class that declares it.
    pub fn class(&self) -> Class<'a> {
        self.class
    }

    pub fn name(&self) -> Cow<'a, str> {
        let m = self.member;
        self.class
            .all
            .to_named
            .method(&self.class.info.name, &m.name, &m.desc)
    }

    pub fn runtime_name(&self) -> &'a str {
        &self.member.name
    }

    /// The descriptor in named names: `(Lcom/x/Player;)I`.
    pub fn descriptor(&self) -> Cow<'a, str> {
        self.class.all.to_named.desc(&self.member.desc)
    }

    pub fn runtime_descriptor(&self) -> &'a str {
        &self.member.desc
    }

    /// Descriptors of the parameters, in named names.
    pub fn parameters(&self) -> Vec<Cow<'a, str>> {
        let (params, _) = split_method_desc(&self.member.desc).unwrap_or_default();
        params
            .into_iter()
            .map(|p| self.class.all.to_named.desc(p))
            .collect()
    }

    /// Descriptor of the return type, in named names; `V` for `void`.
    pub fn return_type(&self) -> Cow<'a, str> {
        let (_, ret) = split_method_desc(&self.member.desc).unwrap_or((Vec::new(), "V"));
        self.class.all.to_named.desc(ret)
    }

    pub fn access(&self) -> AccessFlags {
        self.member.access
    }

    pub fn is_static(&self) -> bool {
        self.member.access.contains(AccessFlags::STATIC)
    }

    pub fn is_constructor(&self) -> bool {
        self.member.name == "<init>"
    }

    /// The function of the binding that calls this method. `None` if there
    /// is none: the class has no binding, or the method is left out of it.
    pub fn rust_name(&self) -> Option<&'a str> {
        let key = (self.member.name.clone(), self.member.desc.clone());
        self.class.rust()?.methods.get(&key).map(String::as_str)
    }
}

impl fmt::Debug for Method<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Method")
            .field("name", &self.name())
            .field("descriptor", &self.descriptor())
            .field("runtime_name", &self.member.name)
            .field("rust_name", &self.rust_name())
            .finish()
    }
}

/// A field of a [`Class`].
#[derive(Clone, Copy)]
pub struct Field<'a> {
    class: Class<'a>,
    member: &'a Member,
}

impl<'a> Field<'a> {
    /// The class that declares it.
    pub fn class(&self) -> Class<'a> {
        self.class
    }

    pub fn name(&self) -> Cow<'a, str> {
        let m = self.member;
        self.class
            .all
            .to_named
            .field(&self.class.info.name, &m.name, Some(&m.desc))
    }

    pub fn runtime_name(&self) -> &'a str {
        &self.member.name
    }

    /// The descriptor in named names: `Lcom/x/Player;`.
    pub fn descriptor(&self) -> Cow<'a, str> {
        self.class.all.to_named.desc(&self.member.desc)
    }

    pub fn runtime_descriptor(&self) -> &'a str {
        &self.member.desc
    }

    pub fn access(&self) -> AccessFlags {
        self.member.access
    }

    pub fn is_static(&self) -> bool {
        self.member.access.contains(AccessFlags::STATIC)
    }

    /// The function of the binding that reads this field; `None` if the
    /// field has no binding.
    pub fn rust_getter(&self) -> Option<&'a str> {
        self.rust().map(|(get, _)| get.as_str())
    }

    /// The function of the binding that writes this field; `None` if the
    /// field has no binding.
    pub fn rust_setter(&self) -> Option<&'a str> {
        self.rust().map(|(_, set)| set.as_str())
    }

    fn rust(&self) -> Option<&'a (String, String)> {
        let key = (self.member.name.clone(), self.member.desc.clone());
        self.class.rust()?.fields.get(&key)
    }
}

impl fmt::Debug for Field<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Field")
            .field("name", &self.name())
            .field("descriptor", &self.descriptor())
            .field("runtime_name", &self.member.name)
            .field("rust_getter", &self.rust_getter())
            .finish()
    }
}
