//! Picking a local variable of the target method, for
//! [`ModifyVariable`](crate::injectors::ModifyVariable) and for locals passed
//! to handlers ([`Injection::local`](crate::Injection::local)).

use patchit_classfile::descriptor::{method_types, type_size};
use patchit_classfile::{AccessFlags, ClassHierarchy, Code, JStr, MethodNode, VType};

use crate::error::{ErrorKind, Result};

/// Which local variable is meant (Mixin's `@Local` and the discriminators
/// of `@ModifyVariable`). Only variables of type [`ty`](Self::ty) are
/// considered.
///
/// Resolution, at each point: an explicit `index` wins; then `name`, looked
/// up in the `LocalVariableTable` entries that cover the point; then
/// `ordinal`, the n-th variable of the type in slot order. With none given,
/// the variable must be the only one of its type.
///
/// The variables counted for `ordinal` are the parameters if `args_only`;
/// otherwise the table entries that cover the point (for a store, the
/// instruction after it), or, in a method compiled without a table, the
/// slots whose type is known at the point by data flow, where `boolean`,
/// `byte`, `char` and `short` look like `int`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalSelector {
    /// Field type, e.g. `I` or `Ljava/lang/String;`.
    pub ty: String,
    pub index: Option<u16>,
    pub name: Option<String>,
    pub ordinal: Option<usize>,
    pub args_only: bool,
    /// The handler may change the variable: for
    /// [`Injection::local`](crate::Injection::local), the parameter is an
    /// array with one element, the value, which is stored back when the
    /// handler returns. Its type is `[T` for a primitive `T` and
    /// `[Ljava/lang/Object;` for references.
    pub mutable: bool,
}

/// A local variable passed to a handler.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CapturedLocal {
    /// Field type.
    pub ty: String,
    pub slot: u16,
    /// See [`LocalSelector::mutable`].
    pub mutable: bool,
}

impl CapturedLocal {
    /// The type of the handler's parameter.
    pub fn param(&self) -> &str {
        if self.mutable {
            LocalSelector::cell_desc(&self.ty)
        } else {
            &self.ty
        }
    }
}

/// What is known about the slots at a point beyond the debug table.
pub(crate) struct Slots<'c, 'a> {
    pub types: Vec<VType<'a>>,
    pub hierarchy: &'c dyn ClassHierarchy,
    /// Slots from this one on are not variables of the original method.
    pub limit: Option<u16>,
}

fn is_ref(ty: &str) -> bool {
    ty.starts_with(['L', '['])
}

/// Whether a value of class (or array type) `name` can be passed as `ty`.
/// The verifier treats interfaces as `Object`; unknown classes count as
/// fitting.
pub(crate) fn assignable(name: &str, ty: &str, hierarchy: &dyn ClassHierarchy) -> bool {
    if name == ty || ty == "java/lang/Object" {
        return true;
    }
    if let Some(ty) = ty.strip_prefix('[') {
        // Arrays of references are covariant.
        return name.strip_prefix('[').is_some_and(|name| {
            name == ty
                || is_ref(name) && is_ref(ty) && {
                    assignable(internal(name), internal(ty), hierarchy)
                }
        });
    }
    if hierarchy
        .class_info(&JStr::new(ty))
        .is_none_or(|i| i.is_interface)
    {
        return true;
    }
    if name.starts_with('[') {
        return false;
    }
    let mut next = Some(name.to_owned());
    while let Some(n) = next {
        if n == ty {
            return true;
        }
        if n == "java/lang/Object" {
            return false;
        }
        match hierarchy.class_info(&JStr::new(&n)) {
            Some(i) => next = i.super_name.map(|s| s.to_string()),
            None => return true,
        }
    }
    false
}

impl Slots<'_, '_> {
    /// Whether the slot holds a value that can be passed as `ty`.
    fn holds(&self, slot: u16, ty: &str) -> bool {
        match self.types.get(slot as usize) {
            Some(VType::Integer) => matches!(ty, "I" | "Z" | "B" | "C" | "S"),
            Some(VType::Float) => ty == "F",
            Some(VType::Long) => ty == "J",
            Some(VType::Double) => ty == "D",
            Some(VType::Null) => is_ref(ty),
            Some(VType::Object(n)) => {
                is_ref(ty) && assignable(&n.to_string(), internal(ty), self.hierarchy)
            }
            _ => false,
        }
    }

    /// Whether the slot's type is `ty` itself.
    fn is(&self, slot: u16, ty: &str) -> bool {
        match self.types.get(slot as usize) {
            Some(VType::Object(n)) => is_ref(ty) && *n == *internal(ty),
            Some(VType::Null) => false,
            _ => self.holds(slot, ty),
        }
    }
}

/// `Lcom/x/Foo;` -> `com/x/Foo`; arrays stay as they are.
fn internal(ty: &str) -> &str {
    ty.strip_prefix('L')
        .and_then(|t| t.strip_suffix(';'))
        .unwrap_or(ty)
}

impl LocalSelector {
    pub fn of_type(ty: &str) -> Self {
        LocalSelector {
            ty: ty.to_owned(),
            ..Default::default()
        }
    }

    pub fn index(mut self, index: u16) -> Self {
        self.index = Some(index);
        self
    }

    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_owned());
        self
    }

    pub fn ordinal(mut self, n: usize) -> Self {
        self.ordinal = Some(n);
        self
    }

    pub fn args_only(mut self) -> Self {
        self.args_only = true;
        self
    }

    /// See [`mutable`](Self::mutable).
    pub fn mutable(mut self) -> Self {
        self.mutable = true;
        self
    }

    /// The descriptor of the array a [`mutable`](Self::mutable) variable of
    /// type `ty` is passed in.
    pub fn cell_desc(ty: &str) -> &'static str {
        match ty {
            "Z" => "[Z",
            "B" => "[B",
            "C" => "[C",
            "S" => "[S",
            "I" => "[I",
            "J" => "[J",
            "F" => "[F",
            "D" => "[D",
            _ => "[Ljava/lang/Object;",
        }
    }

    /// The slot of the selected variable at index `at` of the method's code,
    /// from the method's descriptor and debug table alone.
    pub fn resolve(&self, method: &MethodNode<'_>, code: &Code<'_>, at: usize) -> Result<u16> {
        self.resolve_with(method, code, at, None, false)
    }

    /// `slots`: the types of the slots at `at`, if known; the variable must
    /// then really hold a value of the type there. `read_only`: with `index`
    /// or `name`, the variable's declared type may be a subtype of an
    /// `Object` selector.
    pub(crate) fn resolve_with(
        &self,
        method: &MethodNode<'_>,
        code: &Code<'_>,
        at: usize,
        slots: Option<&Slots<'_, '_>>,
        read_only: bool,
    ) -> Result<u16> {
        let not_found = |why: &str| {
            crate::Error::from(ErrorKind::Unsupported(format!(
                "cannot find local variable of type {}: {why}",
                self.ty
            )))
        };
        let fits = |desc: &str| {
            desc == self.ty || read_only && self.ty == "Ljava/lang/Object;" && is_ref(desc)
        };
        let covering: Vec<(u16, String, String)> = code
            .local_variables
            .iter()
            .filter(
                |v| match (code.label_position(v.start), code.label_position(v.end)) {
                    (Some(s), Some(e)) => s <= at && at < e,
                    _ => false,
                },
            )
            .map(|v| (v.index, v.name.to_string(), v.desc.to_string()))
            .collect();
        let known = |what: &str, slot: u16| -> Result<u16> {
            if let Some((_, n, d)) = covering.iter().find(|(i, _, _)| *i == slot) {
                if !fits(d) {
                    return Err(not_found(&format!("{what} is {n}, of type {d}")));
                }
            }
            if slots.is_some_and(|s| !s.holds(slot, &self.ty)) {
                return Err(not_found(&format!(
                    "{what} (slot {slot}) holds no such value here"
                )));
            }
            Ok(slot)
        };
        if let Some(i) = self.index {
            return known(&format!("variable {i}"), i);
        }
        if let Some(name) = &self.name {
            let slot = covering
                .iter()
                .find(|(_, n, d)| n == name && fits(d))
                .or_else(|| covering.iter().find(|(_, n, _)| n == name))
                .map(|(i, _, _)| *i)
                .ok_or_else(|| {
                    not_found(&if code.local_variables.is_empty() {
                        "the class has no variable names, use an index or an ordinal".to_owned()
                    } else {
                        format!("no variable named {name} here")
                    })
                })?;
            return known(name, slot);
        }
        let mut candidates: Vec<u16> = if self.args_only {
            self.params(method)?
        } else if !code.local_variables.is_empty() {
            covering
                .iter()
                .filter(|(_, _, d)| *d == self.ty)
                .map(|(i, _, _)| *i)
                .collect()
        } else if let Some(s) = slots {
            let first = (!method.access.contains(AccessFlags::STATIC)) as u16;
            (first
                ..s.limit
                    .map_or(s.types.len(), |l| s.types.len().min(l as usize))
                    as u16)
                .filter(|&i| s.is(i, &self.ty))
                .collect()
        } else {
            self.params(method)?
        };
        candidates.sort_unstable();
        candidates.dedup();
        match self.ordinal {
            Some(n) => {
                let slot = candidates
                    .get(n)
                    .copied()
                    .ok_or_else(|| not_found(&format!("no variable #{n}")))?;
                known(&format!("variable #{n}"), slot)
            }
            None if candidates.len() == 1 => known("the variable", candidates[0]),
            None => Err(not_found(&format!(
                "{} candidates, give an index, name or ordinal",
                candidates.len()
            ))),
        }
    }

    /// Slots of the parameters of the type.
    fn params(&self, method: &MethodNode<'_>) -> Result<Vec<u16>> {
        let desc = method.desc.to_string();
        let (params, _) = method_types(desc.as_bytes())?;
        let mut var = (!method.access.contains(AccessFlags::STATIC)) as u16;
        let mut out = Vec::new();
        for p in params {
            if p == self.ty.as_bytes() {
                out.push(var);
            }
            var += type_size(p);
        }
        Ok(out)
    }
}
