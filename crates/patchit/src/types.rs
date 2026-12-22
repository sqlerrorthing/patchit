//! Rust types that stand for Java types in handler signatures.

use jni::Env;
use jni::objects::{JClass, JObject, JObjectArray, JPrimitiveArray, JString, JThrowable};
use jni::refs::Reference;
use jni::sys::jobject;

use crate::callback::Boxable;
use crate::operation::IntoObject;

/// A Rust type with a fixed JVM type descriptor.
///
/// # Safety
///
/// `DESC` must be the descriptor of the values the type holds at the JNI
/// boundary: trampolines are bound to native methods by comparing
/// descriptors built from it.
pub unsafe trait JavaType {
    /// The field descriptor, e.g. `I` or `Ljava/lang/String;`; `V` for `()`.
    const DESC: &'static str;
    /// The C type JNI uses for it: `jint`, ..., [`RawRef`] for references,
    /// `()` for `void`. `Default` is what a native method returns when its
    /// handler fails (the JVM ignores it, since an exception is pending).
    type Abi: Copy + Default + 'static;
}

/// A binding to a class (a reference type with a known class).
///
/// # Safety
///
/// `DESC` must be `L{INTERNAL_NAME};`.
pub unsafe trait JavaClass: JavaType {
    /// The internal name, e.g. `com/example/Player`: the name the class
    /// has at run time.
    const INTERNAL_NAME: &'static str;
    /// The name in the namespace the code is written in, for bindings
    /// generated with mappings (`net/minecraft/world/World` for runtime
    /// `net/minecraft/class_1937`). Defaults to [`Self::INTERNAL_NAME`].
    const NAMED_NAME: &'static str = Self::INTERNAL_NAME;
    /// Named and runtime names of the class's members, for resolving
    /// `method = "..."` at compile time. Empty (the default) means the
    /// names in the code are runtime names.
    const MEMBERS: &'static [crate::MemberName] = &[];
}

/// A handler parameter: built from the raw JNI value a native method
/// receives.
///
/// # Safety
///
/// `from_abi` must accept any value of the Java type.
pub unsafe trait FromJni<'local>: JavaType + Sized {
    /// # Safety
    ///
    /// `raw` must be a value of the Java type, received by the native
    /// method running in the frame of `env`; a reference must be a local
    /// reference of that frame (or null).
    unsafe fn from_abi(env: &Env<'local>, raw: Self::Abi) -> Self;
}

/// A handler return value, converted to what the native method returns.
pub trait IntoJni: JavaType {
    fn into_abi(self) -> Self::Abi;
}

/// A `jobject` passed to or returned from a native method. Unlike a raw
/// pointer it has a `Default` (null), as the JNI error policies need.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawRef(jobject);

impl RawRef {
    pub const fn new(raw: jobject) -> Self {
        RawRef(raw)
    }

    pub const fn null() -> Self {
        RawRef(std::ptr::null_mut())
    }

    pub const fn as_raw(self) -> jobject {
        self.0
    }
}

impl Default for RawRef {
    fn default() -> Self {
        RawRef::null()
    }
}

unsafe impl JavaType for () {
    const DESC: &'static str = "V";
    type Abi = ();
}

impl IntoJni for () {
    fn into_abi(self) {}
}

macro_rules! primitives {
    ($($ty:ty => $desc:literal),* $(,)?) => {$(
        unsafe impl JavaType for $ty {
            const DESC: &'static str = $desc;
            type Abi = $ty;
        }
        unsafe impl<'local> FromJni<'local> for $ty {
            #[inline]
            unsafe fn from_abi(_: &Env<'local>, raw: $ty) -> $ty {
                raw
            }
        }
        impl IntoJni for $ty {
            #[inline]
            fn into_abi(self) -> $ty {
                self
            }
        }
    )*};
}

primitives! {
    bool => "Z",
    i8 => "B",
    u16 => "C",
    i16 => "S",
    i32 => "I",
    i64 => "J",
    f32 => "F",
    f64 => "D",
}

macro_rules! references {
    ($($name:ident => $internal:literal),* $(,)?) => {$(
        unsafe impl JavaType for $name<'_> {
            const DESC: &'static str = concat!("L", $internal, ";");
            type Abi = RawRef;
        }
        unsafe impl JavaClass for $name<'_> {
            const INTERNAL_NAME: &'static str = $internal;
        }
        unsafe impl<'local> FromJni<'local> for $name<'local> {
            #[inline]
            unsafe fn from_abi(env: &Env<'local>, raw: RawRef) -> Self {
                unsafe { $name::from_raw(env, raw.as_raw() as _) }
            }
        }
        impl IntoJni for $name<'_> {
            #[inline]
            fn into_abi(self) -> RawRef {
                RawRef::new(jni::refs::Reference::as_raw(&self))
            }
        }
    )*};
}

references! {
    JObject => "java/lang/Object",
    JString => "java/lang/String",
    JClass => "java/lang/Class",
    JThrowable => "java/lang/Throwable",
}

/// `[` + the descriptor of `T`, as a constant (`concat!` cannot take the
/// `DESC` of a type parameter).
struct ArrayDesc<T>(std::marker::PhantomData<T>);

impl<T: JavaType> ArrayDesc<T> {
    const LEN: usize = T::DESC.len() + 1;
    const BUF: [u8; 1024] = {
        assert!(Self::LEN <= 1024, "the array's type descriptor is too long");
        let elem = T::DESC.as_bytes();
        let mut out = [0u8; 1024];
        out[0] = b'[';
        let mut i = 0;
        while i < elem.len() {
            out[i + 1] = elem[i];
            i += 1;
        }
        out
    };
    const BYTES: &'static [u8] = &Self::BUF;
    const DESC: &'static str = match std::str::from_utf8(Self::BYTES.split_at(Self::LEN).0) {
        Ok(s) => s,
        Err(_) => panic!("bad element descriptor"),
    };
}

macro_rules! primitive_arrays {
    ($($elem:ty),*) => {$(
        unsafe impl JavaType for JPrimitiveArray<'_, $elem> {
            const DESC: &'static str = ArrayDesc::<$elem>::DESC;
            type Abi = RawRef;
        }
        unsafe impl<'local> FromJni<'local> for JPrimitiveArray<'local, $elem> {
            #[inline]
            unsafe fn from_abi(env: &Env<'local>, raw: RawRef) -> Self {
                unsafe { JPrimitiveArray::from_raw(env, raw.as_raw() as _) }
            }
        }
        impl IntoJni for JPrimitiveArray<'_, $elem> {
            #[inline]
            fn into_abi(self) -> RawRef {
                RawRef::new(jni::refs::Reference::as_raw(&self))
            }
        }
        impl<'local> Boxable<'local> for JPrimitiveArray<'local, $elem> {
            fn box_value(self, _env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
                Ok(self.into())
            }

            fn unbox(env: &mut Env<'local>, obj: JObject<'local>) -> jni::errors::Result<Self> {
                env.cast_local::<JPrimitiveArray<$elem>>(obj)
            }
        }
        impl<'local> IntoObject<'local> for JPrimitiveArray<'_, $elem> {
            fn into_object(self, env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
                // Safety: see `__into_object_ref!`.
                Ok(unsafe { JObject::from_raw(env, jni::refs::Reference::as_raw(&self)) })
            }
        }
    )*};
}

primitive_arrays!(bool, i8, u16, i16, i32, i64, f32, f64);

/// `E[]`; `E` is any reference type, including another array.
unsafe impl<E: JavaType + Reference> JavaType for JObjectArray<'_, E> {
    const DESC: &'static str = ArrayDesc::<E>::DESC;
    type Abi = RawRef;
}

unsafe impl<'local, E> FromJni<'local> for JObjectArray<'local, E>
where
    E: JavaType + Reference<Kind<'local> = E> + 'local,
{
    #[inline]
    unsafe fn from_abi(env: &Env<'local>, raw: RawRef) -> Self {
        unsafe { JObjectArray::<E>::from_raw(env, raw.as_raw() as _) }
    }
}

impl<'a, E: JavaType + Reference + 'a> IntoJni for JObjectArray<'a, E> {
    #[inline]
    fn into_abi(self) -> RawRef {
        RawRef::new(Reference::as_raw(&self))
    }
}

impl<'local, E> Boxable<'local> for JObjectArray<'local, E>
where
    E: Reference<Kind<'local> = E> + 'local,
{
    fn box_value(self, _env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
        Ok(self.into())
    }

    fn unbox(env: &mut Env<'local>, obj: JObject<'local>) -> jni::errors::Result<Self> {
        env.cast_local::<JObjectArray<E>>(obj)
    }
}

impl<'local, 'a, E: Reference + 'a> IntoObject<'local> for JObjectArray<'a, E> {
    fn into_object(self, env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
        // Safety: see `__into_object_ref!`.
        Ok(unsafe { JObject::from_raw(env, Reference::as_raw(&self)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn array_descriptors() {
        assert_eq!(<JPrimitiveArray<'_, i32> as JavaType>::DESC, "[I");
        assert_eq!(<JPrimitiveArray<'_, bool> as JavaType>::DESC, "[Z");
        assert_eq!(
            <JObjectArray<'_, JString<'_>> as JavaType>::DESC,
            "[Ljava/lang/String;"
        );
        assert_eq!(
            <JObjectArray<'_, JObjectArray<'_, JPrimitiveArray<'_, i64>>> as JavaType>::DESC,
            "[[[J"
        );
    }
}
