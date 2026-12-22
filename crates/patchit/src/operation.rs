//! `Operation<R>` for `#[wrap_operation]` handlers.

use std::fmt;
use std::marker::PhantomData;

use jni::Env;
use jni::jni_str;
use jni::objects::{JClass, JObject, JObjectArray, JString, JThrowable};
use jni::refs::Reference;

use crate::callback::Boxable;
use crate::types::{FromJni, JavaClass, JavaType, RawRef};

jni::bind_java_type! {
    jni = ::jni,
    rust_type = RawOperation,
    rust_type_vis = pub(crate),
    java_type = patchit.runtime.Operation,
    methods {
        fn call(operands: JObject[]) -> JObject,
    },
}

/// The wrapped operation of a `#[wrap_operation]` handler: calling it
/// runs the original method call or field access. `R` is what the
/// operation returns (`()` for `void` and field writes).
#[repr(transparent)]
pub struct Operation<'local, R> {
    raw: RawOperation<'local>,
    _ty: PhantomData<fn() -> R>,
}

impl<R> fmt::Debug for Operation<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Operation").field(&self.raw).finish()
    }
}

impl<'local, R: Boxable<'local>> Operation<'local, R> {
    /// Runs the original operation with these operands: the receiver first
    /// (instance calls and field accesses), then the arguments, as a
    /// tuple. A Java exception it throws comes back as
    /// `Err(JavaException)` and is still pending, so returning the error
    /// from the handler rethrows it.
    pub fn call<A: Operands<'local>>(
        &self,
        env: &mut Env<'local>,
        operands: A,
    ) -> jni::errors::Result<R> {
        let array = operands.into_array(env)?;
        let r = self.raw.call(env, &array)?;
        R::unbox(env, r)
    }
}

unsafe impl<R> JavaType for Operation<'_, R> {
    const DESC: &'static str = "Lpatchit/runtime/Operation;";
    type Abi = RawRef;
}

unsafe impl<R> JavaClass for Operation<'_, R> {
    const INTERNAL_NAME: &'static str = "patchit/runtime/Operation";
}

unsafe impl<'local, R> FromJni<'local> for Operation<'local, R> {
    unsafe fn from_abi(env: &Env<'local>, raw: RawRef) -> Self {
        Operation {
            raw: unsafe { RawOperation::from_raw(env, raw.as_raw()) },
            _ty: PhantomData,
        }
    }
}

/// A value that can be passed as an `Object` operand: primitives (boxed)
/// and references of any frame.
pub trait IntoObject<'local> {
    fn into_object(self, env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>>;
}

macro_rules! primitive_into_object {
    ($($t:ty),*) => {$(
        impl<'local> IntoObject<'local> for $t {
            fn into_object(self, env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
                self.box_value(env)
            }
        }
    )*};
}

primitive_into_object!(bool, i8, u16, i16, i32, i64, f32, f64);

/// A reference can be passed again, so an operation can run several times
/// with the same operands.
impl<'local, T: Reference> IntoObject<'local> for &T {
    fn into_object(self, env: &mut Env<'local>) -> jni::errors::Result<JObject<'local>> {
        // Safety: see `__into_object_ref!`.
        Ok(unsafe { JObject::from_raw(env, self.as_raw()) })
    }
}

/// [`IntoObject`] for a reference type.
#[doc(hidden)]
#[macro_export]
macro_rules! __into_object_ref {
    ($name:ident) => {
        impl<'local> $crate::IntoObject<'local> for $name<'_> {
            fn into_object(
                self,
                env: &mut $crate::Env<'local>,
            ) -> $crate::jni::errors::Result<$crate::jni::objects::JObject<'local>> {
                let raw = $crate::jni::refs::Reference::as_raw(&self);
                // Safety: the reference is valid for the current native
                // call (a local of this frame, or a global); the result is
                // only used to build the operand array.
                Ok(unsafe { $crate::jni::objects::JObject::from_raw(env, raw) })
            }
        }
    };
}

__into_object_ref!(JObject);
__into_object_ref!(JString);
__into_object_ref!(JClass);
__into_object_ref!(JThrowable);

/// The operands of an [`Operation`]: a tuple of [`IntoObject`] values.
pub trait Operands<'local> {
    fn into_array(self, env: &mut Env<'local>) -> jni::errors::Result<JObjectArray<'local>>;
}

macro_rules! operands {
    ($n:literal; $($t:ident $i:tt),*) => {
        impl<'local, $($t: IntoObject<'local>),*> Operands<'local> for ($($t,)*) {
            #[allow(unused_variables)]
            fn into_array(self, env: &mut Env<'local>) -> jni::errors::Result<JObjectArray<'local>> {
                let array = env.new_object_array($n, jni_str!("java/lang/Object"), JObject::null())?;
                $(
                    let v = self.$i.into_object(env)?;
                    array.set_element(env, $i, &v)?;
                )*
                Ok(array)
            }
        }
    };
}

operands!(0;);
operands!(1; A 0);
operands!(2; A 0, B 1);
operands!(3; A 0, B 1, C 2);
operands!(4; A 0, B 1, C 2, D 3);
operands!(5; A 0, B 1, C 2, D 3, E 4);
operands!(6; A 0, B 1, C 2, D 3, E 4, F 5);
operands!(7; A 0, B 1, C 2, D 3, E 4, F 5, G 6);
operands!(8; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
operands!(9; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
operands!(10; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);
operands!(11; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10);
operands!(12; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11);
operands!(13; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12);
operands!(14; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13);
operands!(15; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14);
operands!(16; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11, M 12, N 13, O 14, P 15);
