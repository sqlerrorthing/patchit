//! Items the macros expand to. Not public API.

pub use inventory;
pub use jni;
pub use jni::EnvUnowned;
pub use jni::errors::ThrowRuntimeExAndDefault;
pub use jni::sys::{jclass, jobject};
pub use patchit_classfile::Opcode;
pub use patchit_inject::injectors;
pub use patchit_inject::{AtSpec, Handler, Injection, MemberRef, Shift};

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
    Ok(MemberRef::parse(&text)?)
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
