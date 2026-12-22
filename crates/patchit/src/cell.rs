//! `#[local] x: &mut T`: a local variable the handler may change. The
//! patched code passes it in an array with one element and stores the
//! element back when the handler returns.

use std::any::TypeId;

use jni::Env;
use jni::objects::{JObject, JObjectArray, JPrimitiveArray};

use crate::__private::cast;
use crate::error::Result;
use crate::types::{FromJni, IntoJni, RawRef};

macro_rules! primitives {
    ($id:expr, $t:ident => $body:block) => {
        primitives!(@ $id, $t, $body; bool i8 u16 i16 i32 i64 f32 f64)
    };
    (@ $id:expr, $t:ident, $body:block; $($p:ty)*) => {$(
        if $id == TypeId::of::<$p>() {
            type $t = $p;
            $body
        }
    )*};
}

/// Reads the variable from its array.
pub fn cell_get<'local, T: FromJni<'local>>(env: &mut Env<'local>, cell: RawRef) -> Result<T> {
    let abi: T::Abi = 'v: {
        primitives!(TypeId::of::<T::Abi>(), P => {
            // Safety: the array the patched code made for the type.
            let array = unsafe { JPrimitiveArray::<P>::from_raw(env, cell.as_raw() as _) };
            let mut v = [P::default()];
            array.get_region(env, 0, &mut v)?;
            break 'v cast(v[0]);
        });
        // Safety: as above.
        let array = unsafe { JObjectArray::<JObject>::from_raw(env, cell.as_raw() as _) };
        cast(RawRef::new(array.get_element(env, 0)?.into_raw()))
    };
    // Safety: a value of the variable's type, local to this frame.
    Ok(unsafe { T::from_abi(env, abi) })
}

/// Writes the variable back to its array. With an exception pending, the
/// patched code will not read it.
pub fn cell_set<T: IntoJni>(env: &mut Env<'_>, cell: RawRef, value: T) -> Result<()> {
    if env.exception_check() {
        return Ok(());
    }
    let abi = value.into_abi();
    primitives!(TypeId::of::<T::Abi>(), P => {
        // Safety: the array the patched code made for the type.
        let array = unsafe { JPrimitiveArray::<P>::from_raw(env, cell.as_raw() as _) };
        array.set_region(env, 0, &[cast::<T::Abi, P>(abi)])?;
        return Ok(());
    });
    let raw = cast::<T::Abi, RawRef>(abi);
    // Safety: as above; the value is a live reference.
    let (array, value) = unsafe {
        (
            JObjectArray::<JObject>::from_raw(env, cell.as_raw() as _),
            JObject::from_raw(env, raw.as_raw()),
        )
    };
    array.set_element(env, 0, &value)?;
    Ok(())
}

/// The descriptor of the array for a variable of type `ty`.
pub fn cell_desc(ty: &str) -> &'static str {
    patchit_inject::injectors::LocalSelector::cell_desc(ty)
}
