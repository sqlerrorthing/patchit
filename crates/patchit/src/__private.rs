//! Items the macros expand to. Not public API.

pub use inventory;
pub use jni;
pub use jni::EnvUnowned;
pub use jni::errors::ThrowRuntimeExAndDefault;
pub use jni::sys::{jclass, jobject};
pub use patchit_classfile::Opcode;
pub use patchit_inject::injectors;
pub use patchit_inject::{AtSpec, Handler, Injection, MemberRef, Shift};

pub use crate::binding::{BoundClass, Callers, Entered, Member, MemberKind, borrowed, enter};
pub use crate::cell::{cell_desc, cell_get, cell_set};
pub use crate::operation::Operands;
pub use patchit_inject::injectors::LocalSelector;
pub use patchit_macros::__bind_class;

pub use crate::mapped::{MemberName, TargetNames, check_method, method_refs};
pub use crate::types::{FromJni, IntoJni, JavaClass, JavaType};

/// Length of the internal name for a `jni_sig!`-style class name.
pub const fn internal_name_len(java: &str) -> usize {
    let b = java.as_bytes();
    if !b.is_empty() && b[0] == b'.' {
        b.len() - 1
    } else {
        b.len()
    }
}

/// `com.x.Foo` -> `com/x/Foo`, `.a` -> `a`.
pub const fn internal_name_bytes<const N: usize>(java: &str) -> [u8; N] {
    let b = java.as_bytes();
    let skip = if !b.is_empty() && b[0] == b'.' { 1 } else { 0 };
    let mut out = [0u8; N];
    let mut i = 0;
    while i < N {
        let c = b[i + skip];
        out[i] = if c == b'.' { b'/' } else { c };
        i += 1;
    }
    out
}

/// `com/x/Foo` -> `Lcom/x/Foo;`.
pub const fn class_desc_bytes<const N: usize>(internal: &str) -> [u8; N] {
    let b = internal.as_bytes();
    let mut out = [0u8; N];
    out[0] = b'L';
    let mut i = 0;
    while i < b.len() {
        out[i + 1] = b[i];
        i += 1;
    }
    out[N - 1] = b';';
    out
}

/// `(params)ret`.
pub fn desc(params: &[&str], ret: &str) -> String {
    let mut d = String::from("(");
    for p in params {
        d.push_str(p);
    }
    d.push(')');
    d.push_str(ret);
    d
}

/// The target-method selector of a handler: `method` as written if it
/// has a descriptor, otherwise the name plus what the handler's signature
/// tells: `name(params)` or `name(params)ret`.
pub fn selector(
    method: &str,
    params: Option<&[&str]>,
    ret: Option<&str>,
) -> crate::Result<MemberRef> {
    if method.contains('(') || method.contains(':') || params.is_none() {
        return Ok(MemberRef::parse(method)?);
    }
    let mut text = method.to_owned();
    if let Some(params) = params {
        text.push('(');
        for p in params {
            text.push_str(p);
        }
        text.push(')');
        if let Some(r) = ret {
            text.push_str(r);
        }
    }
    Ok(MemberRef::parse(&text)?.loose())
}

/// The selector for a method resolved to its runtime `name`: with its
/// runtime descriptor from the member table, else the descriptor written
/// in `method = "name(..)"`, else as [`selector`] infers it.
pub fn selector_with(
    resolved: (&str, Option<&str>),
    desc: Option<&str>,
    params: Option<&[&str]>,
    ret: Option<&str>,
) -> crate::Result<MemberRef> {
    let (name, table_desc) = resolved;
    match table_desc.or(desc) {
        Some(d) => Ok(MemberRef::parse(&format!("{name}{d}"))?),
        None => selector(name, params, ret),
    }
}

/// `Ok`-wraps a plain value. The macros call this for handlers whose
/// return type is not written as `Result<..>`.
#[inline]
pub fn plain<T>(v: T) -> crate::Result<T> {
    Ok(v)
}

/// Converts the error of a handler returning `Result<T, E>`.
#[inline]
pub fn result<T, E: Into<crate::Error>>(r: Result<T, E>) -> crate::Result<T> {
    r.map_err(Into::into)
}

/// Reinterprets a JNI value. The trampolines are generic over their C
/// types (so that their signatures need no lifetimes) and are only ever
/// instantiated with `<T as JavaType>::Abi`, so `A` and `B` are the same
/// type; this only makes that visible to the compiler.
#[inline(always)]
pub fn cast<A: Copy + 'static, B: Copy + 'static>(a: A) -> B {
    assert!(std::any::TypeId::of::<A>() == std::any::TypeId::of::<B>());
    // Safety: same type.
    unsafe { std::mem::transmute_copy(&a) }
}

/// Type equality, for checking a handler's `this: T` against the mixin's
/// target binding at compile time.
#[diagnostic::on_unimplemented(
    message = "`this` has type `{Self}`, but the mixin targets `{T}`",
    label = "use the mixin's target binding (or take `&self`)"
)]
pub trait SameType<T> {}
impl<T> SameType<T> for T {}

#[inline(always)]
pub fn same_type<A: SameType<B>, B>() {}

// ---- #[unique] fields ----

/// The class object that holds a static unique field.
pub fn class_object(
    class: &'static BoundClass,
    env: &crate::Env<'_>,
) -> crate::Result<&'static jni::objects::JObject<'static>> {
    let class = class.lookup(env, &jni::refs::LoaderContext::None)?;
    Ok(class.as_ref())
}

pub use crate::unique::UniqueSpec;
pub use patchit_classfile::{AccessFlags, Constant};
pub use patchit_inject::{FieldInit, UniqueField};

/// The bytecode initializer for an integer literal default of a field of
/// type `desc`. Zero is the JVM's default: no code.
pub fn unique_int(desc: &str, v: i64) -> FieldInit {
    match desc {
        _ if v == 0 => FieldInit::JvmDefault,
        "J" => FieldInit::Constant(Constant::Long(v)),
        "F" => FieldInit::Constant(Constant::Float(v as f32)),
        "D" => FieldInit::Constant(Constant::Double(v as f64)),
        _ => FieldInit::Constant(Constant::Int(v as i32)),
    }
}

/// The bytecode initializer for a float literal default.
pub fn unique_float(desc: &str, v: f64) -> FieldInit {
    match desc {
        _ if v.to_bits() == 0 => FieldInit::JvmDefault,
        "F" => FieldInit::Constant(Constant::Float(v as f32)),
        _ => FieldInit::Constant(Constant::Double(v)),
    }
}

/// Whether a field of type `desc` can hold a `String`.
pub const fn holds_string(desc: &str) -> bool {
    const_eq(desc, "Ljava/lang/String;")
        || const_eq(desc, "Ljava/lang/Object;")
        || const_eq(desc, "Ljava/lang/CharSequence;")
}

/// Whether `desc` is a reference type.
pub const fn is_reference(desc: &str) -> bool {
    let b = desc.as_bytes();
    !b.is_empty() && (b[0] == b'L' || b[0] == b'[')
}

pub const fn const_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// A string literal default as a value of the field's type (checked by
/// [`holds_string`] at compile time).
pub fn unique_string<'local, T: FromJni<'local>>(
    env: &mut jni::Env<'local>,
    s: &str,
) -> crate::Result<T> {
    let js = env.new_string(s)?;
    let raw = crate::RawRef::new(js.into_raw());
    // Safety: `T` holds a String (or a super type), so it is a reference.
    Ok(unsafe { T::from_abi(env, cast(raw)) })
}

/// `null` as a value of a reference field type (checked by
/// [`is_reference`] at compile time).
pub fn unique_null<'local, T: FromJni<'local>>(env: &mut jni::Env<'local>) -> crate::Result<T> {
    // Safety: `T` is a reference type.
    Ok(unsafe { T::from_abi(env, cast(crate::RawRef::null())) })
}

/// Calls a `|env| ..` default (the bound gives the closure its types).
#[inline]
pub fn unique_default1<'local, T, E, F>(f: F, env: &mut jni::Env<'local>) -> crate::Result<T>
where
    F: FnOnce(&mut jni::Env<'local>) -> Result<T, E>,
    E: Into<crate::Error>,
{
    f(env).map_err(Into::into)
}

/// Calls a `|env, this| ..` default.
#[inline]
pub fn unique_default2<'local, S, T, E, F>(
    f: F,
    env: &mut jni::Env<'local>,
    this: &S,
) -> crate::Result<T>
where
    F: FnOnce(&mut jni::Env<'local>, &S) -> Result<T, E>,
    E: Into<crate::Error>,
{
    f(env, this).map_err(Into::into)
}

/// Runtime names of the field `named` in the mixin's targets (as written
/// when a target has no member table).
pub fn field_runtime_names(
    targets: &[crate::TargetNames],
    named: &'static str,
) -> Vec<&'static str> {
    let mut out = Vec::new();
    for t in targets {
        let n = t
            .members
            .iter()
            .find(|m| m.named == named && !m.desc.starts_with('('))
            .map_or(named, |m| m.runtime);
        if !out.contains(&n) {
            out.push(n);
        }
    }
    if out.is_empty() {
        out.push(named);
    }
    out
}
