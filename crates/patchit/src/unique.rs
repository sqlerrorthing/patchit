//! Unique fields at run time: reading and writing the fields a mixin adds
//! to its target (`#[unique]` fields of a [`#[mixin]`](crate::mixin)).
//!
//! Where the value lives depends on how the target was patched:
//!
//! * **A real field** of the class, when the class was patched while being
//!   loaded (the agent's `ClassFileLoadHook`, a patched jar). It is
//!   initialized in the constructors, right after `super(...)`.
//! * **A side table**, when the class was already loaded and could only be
//!   retransformed (JVMTI forbids adding fields then). The value of an
//!   instance is created from the default on first access and kept, keyed
//!   by the instance's identity, until the instance is garbage collected.
//!
//! The accessors the macro generates (`self.kills(env)`,
//! `self.set_kills(env, 5)`) pick the right one by themselves: for each
//! class they look the field up once (`GetFieldID`) and remember the answer,
//! so code works the same whichever way the class was patched.
//!
//! **Side table caveats.** A reference value kept there is held by a JNI
//! global reference, so a value that (directly or not) points back to its
//! own instance keeps that instance alive. Values of collected instances
//! are dropped lazily (on later inserts). Lookups take a lock and call
//! `System.identityHashCode`, so they are slower than a field access.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use jni::Env;
use jni::JValue;
use jni::JValueOwned;
use jni::ids::JFieldID;
use jni::objects::{Global, JClass, JObject, Weak};
use jni::signature::{JavaType as SigType, Primitive};
use jni::strings::JNIString;

use crate::__private::cast;
use crate::error::{Error, Result};
use crate::types::{FromJni, IntoJni, RawRef};

/// A unique field, as the accessors know it: the Java name and descriptor
/// of the field in the target class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UniqueSpec {
    pub name: &'static str,
    pub desc: &'static str,
}

/// Where a unique field of an instance lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// A real field of the class.
    Field,
    /// The side table (the class was retransformed).
    SideTable,
}

type Key = (&'static str, &'static str);

/// Per field: the classes seen so far and their field id (`None`: no such
/// field, use the side table).
type Classes = Vec<(Weak<JClass<'static>>, Option<JFieldID>)>;

static FIELDS: Mutex<Option<HashMap<Key, Classes>>> = Mutex::new(None);

struct Entry {
    obj: Weak<JObject<'static>>,
    value: Slot,
}

#[derive(Default)]
struct Side {
    /// Per field, per identity hash code.
    map: HashMap<Key, HashMap<i32, Vec<Entry>>>,
    inserts: usize,
}

static SIDE: Mutex<Option<Side>> = Mutex::new(None);

/// Every this many inserts the whole side table drops entries of collected
/// instances.
const SWEEP_EVERY: usize = 1024;

/// A value in the side table.
enum Slot {
    Z(bool),
    B(i8),
    C(u16),
    S(i16),
    I(i32),
    J(i64),
    F(f32),
    D(f64),
    L(Option<Global<JObject<'static>>>),
}

fn sig_type(desc: &str) -> SigType {
    match desc.as_bytes().first() {
        Some(b'Z') => SigType::Primitive(Primitive::Boolean),
        Some(b'B') => SigType::Primitive(Primitive::Byte),
        Some(b'C') => SigType::Primitive(Primitive::Char),
        Some(b'S') => SigType::Primitive(Primitive::Short),
        Some(b'I') => SigType::Primitive(Primitive::Int),
        Some(b'J') => SigType::Primitive(Primitive::Long),
        Some(b'F') => SigType::Primitive(Primitive::Float),
        Some(b'D') => SigType::Primitive(Primitive::Double),
        Some(b'[') => SigType::Array,
        _ => SigType::Object,
    }
}

/// A JNI value of type `A` (one of the `JavaType::Abi` types) to a slot.
fn to_slot<A: Copy + 'static>(env: &Env<'_>, a: A) -> Result<Slot> {
    let id = TypeId::of::<A>();
    macro_rules! prim {
        ($($t:ty => $v:ident),*) => {$(
            if id == TypeId::of::<$t>() {
                return Ok(Slot::$v(cast::<A, $t>(a)));
            }
        )*};
    }
    prim!(bool => Z, i8 => B, u16 => C, i16 => S, i32 => I, i64 => J, f32 => F, f64 => D);
    if id == TypeId::of::<RawRef>() {
        let raw = cast::<A, RawRef>(a);
        if raw.as_raw().is_null() {
            return Ok(Slot::L(None));
        }
        // Safety: a live reference of the caller's frame.
        let obj = unsafe { JObject::from_raw(env, raw.as_raw()) };
        return Ok(Slot::L(Some(env.new_global_ref(&obj)?)));
    }
    Err(Error::msg("unique fields cannot have type void"))
}

/// A slot back to a JNI value; references become local references of
/// `env`'s frame.
fn from_slot<A: Copy + 'static>(env: &mut Env<'_>, s: &Slot) -> Result<A> {
    Ok(match s {
        Slot::Z(v) => cast(*v),
        Slot::B(v) => cast(*v),
        Slot::C(v) => cast(*v),
        Slot::S(v) => cast(*v),
        Slot::I(v) => cast(*v),
        Slot::J(v) => cast(*v),
        Slot::F(v) => cast(*v),
        Slot::D(v) => cast(*v),
        Slot::L(None) => cast(RawRef::null()),
        Slot::L(Some(g)) => {
            let local = env.new_local_ref(g)?;
            cast(RawRef::new(local.into_raw()))
        }
    })
}

fn from_jvalue<A: Copy + 'static>(v: JValueOwned<'_>) -> A {
    match v {
        JValueOwned::Bool(v) => cast(v),
        JValueOwned::Byte(v) => cast(v),
        JValueOwned::Char(v) => cast(v),
        JValueOwned::Short(v) => cast(v),
        JValueOwned::Int(v) => cast(v),
        JValueOwned::Long(v) => cast(v),
        JValueOwned::Float(v) => cast(v),
        JValueOwned::Double(v) => cast(v),
        JValueOwned::Object(o) => cast(RawRef::new(o.into_raw())),
        JValueOwned::Void => cast(()),
    }
}

/// Where the unique field `spec` of `obj` lives (and its field id).
fn lookup(env: &mut Env<'_>, obj: &JObject<'_>, spec: &UniqueSpec) -> Result<Option<JFieldID>> {
    let key = (spec.name, spec.desc);
    let class = env.get_object_class(obj)?;
    let found = {
        let mut fields = FIELDS.lock().unwrap();
        let list = fields
            .get_or_insert_with(HashMap::new)
            .entry(key)
            .or_default();
        let mut found = None;
        list.retain(|(w, id)| {
            if found.is_none() && env.is_same_object(w, &class).unwrap_or(false) {
                found = Some(*id);
            }
            !w.is_garbage_collected(env).unwrap_or(true)
        });
        found
    };
    let id = match found {
        Some(id) => id,
        None => {
            let sig = jni::signature::RuntimeFieldSignature::from_str(spec.desc)?;
            let id =
                match env.get_field_id(&class, JNIString::from(spec.name), sig.field_signature()) {
                    Ok(id) => Some(id),
                    Err(jni::errors::Error::FieldNotFound { .. }) => None,
                    Err(e) => return Err(e.into()),
                };
            let weak = env.new_weak_ref(&class)?;
            FIELDS
                .lock()
                .unwrap()
                .get_or_insert_with(HashMap::new)
                .entry(key)
                .or_default()
                .push((weak, id));
            id
        }
    };
    env.delete_local_ref(class);
    Ok(id)
}

static SYSTEM: OnceLock<Global<JClass<'static>>> = OnceLock::new();

fn identity_hash(env: &mut Env<'_>, obj: &JObject<'_>) -> Result<i32> {
    let system = match SYSTEM.get() {
        Some(s) => s,
        None => {
            let c = env.find_class(jni::jni_str!("java/lang/System"))?;
            let g = env.new_global_ref(&c)?;
            env.delete_local_ref(c);
            SYSTEM.get_or_init(|| g)
        }
    };
    Ok(env
        .call_static_method(
            system,
            jni::jni_str!("identityHashCode"),
            jni::jni_sig!("(Ljava/lang/Object;)I"),
            &[JValue::Object(obj)],
        )?
        .i()?)
}

/// Reads `f(slot)` of `obj`'s entry, if there is one.
fn side_get<A: Copy + 'static>(
    env: &mut Env<'_>,
    key: Key,
    hash: i32,
    obj: &JObject<'_>,
) -> Result<Option<A>> {
    let side = SIDE.lock().unwrap();
    let Some(list) = side
        .as_ref()
        .and_then(|s| s.map.get(&key))
        .and_then(|m| m.get(&hash))
    else {
        return Ok(None);
    };
    for e in list {
        if env.is_same_object(&e.obj, obj)? {
            return from_slot(env, &e.value).map(Some);
        }
    }
    Ok(None)
}

/// Stores `value` for `obj`. With `keep`, an existing value wins and is
/// returned instead.
fn side_put<A: Copy + 'static>(
    env: &mut Env<'_>,
    key: Key,
    hash: i32,
    obj: &JObject<'_>,
    value: Slot,
    keep: bool,
) -> Result<Option<A>> {
    let mut guard = SIDE.lock().unwrap();
    let side = guard.get_or_insert_with(Side::default);
    let list = side.map.entry(key).or_default().entry(hash).or_default();
    for e in list.iter_mut() {
        if env.is_same_object(&e.obj, obj)? {
            if keep {
                return from_slot(env, &e.value).map(Some);
            }
            e.value = value;
            return Ok(None);
        }
    }
    list.retain(|e| !e.obj.is_garbage_collected(env).unwrap_or(true));
    list.push(Entry {
        obj: env.new_weak_ref(obj)?,
        value,
    });
    side.inserts += 1;
    if side.inserts % SWEEP_EVERY == 0 {
        for per_hash in side.map.values_mut() {
            per_hash.retain(|_, list| {
                list.retain(|e| !e.obj.is_garbage_collected(env).unwrap_or(true));
                !list.is_empty()
            });
        }
    }
    Ok(None)
}

fn non_null(obj: &JObject<'_>, spec: &UniqueSpec) -> Result<()> {
    if obj.is_null() {
        return Err(Error::msg(format!(
            "unique field {}: the instance is null",
            spec.name
        )));
    }
    Ok(())
}

/// Where the unique field `spec` of `obj` lives.
pub fn storage(env: &mut Env<'_>, obj: &JObject<'_>, spec: &UniqueSpec) -> Result<Storage> {
    non_null(obj, spec)?;
    Ok(match lookup(env, obj, spec)? {
        Some(_) => Storage::Field,
        None => Storage::SideTable,
    })
}

/// Reads the unique field `spec` of `obj`. In the side table, an instance
/// without a value gets `default()` first (and keeps it).
///
/// `T` must be the field's type (`T::DESC == spec.desc`); the accessors
/// generated by `#[mixin]` guarantee it.
pub fn get<'local, T>(
    env: &mut Env<'local>,
    obj: &JObject<'_>,
    spec: &UniqueSpec,
    default: impl FnOnce(&mut Env<'local>) -> Result<T>,
) -> Result<T>
where
    T: FromJni<'local> + IntoJni,
{
    check_type::<T>(spec)?;
    non_null(obj, spec)?;
    let key = (spec.name, spec.desc);
    let abi: T::Abi = match lookup(env, obj, spec)? {
        Some(id) => {
            // Safety: `id` is the field `spec` of `obj`'s class, whose type
            // is `spec.desc`.
            let v = unsafe { env.get_field_unchecked(obj, id, sig_type(spec.desc))? };
            from_jvalue(v)
        }
        None => {
            let hash = identity_hash(env, obj)?;
            match side_get::<T::Abi>(env, key, hash, obj)? {
                Some(a) => a,
                None => {
                    // Outside the lock: the default may run Java code.
                    let a = default(env)?.into_abi();
                    let slot = to_slot(env, a)?;
                    side_put::<T::Abi>(env, key, hash, obj, slot, true)?.unwrap_or(a)
                }
            }
        }
    };
    // Safety: a value of the field's type; references are local
    // references of `env`'s frame.
    Ok(unsafe { T::from_abi(env, abi) })
}

/// Writes the unique field `spec` of `obj`.
pub fn set<T: IntoJni>(
    env: &mut Env<'_>,
    obj: &JObject<'_>,
    spec: &UniqueSpec,
    value: T,
) -> Result<()> {
    check_type::<T>(spec)?;
    non_null(obj, spec)?;
    let a = value.into_abi();
    match lookup(env, obj, spec)? {
        Some(id) => {
            let slot = to_slot(env, a)?;
            let local;
            let v = match &slot {
                Slot::Z(v) => JValue::Bool(*v),
                Slot::B(v) => JValue::Byte(*v),
                Slot::C(v) => JValue::Char(*v),
                Slot::S(v) => JValue::Short(*v),
                Slot::I(v) => JValue::Int(*v),
                Slot::J(v) => JValue::Long(*v),
                Slot::F(v) => JValue::Float(*v),
                Slot::D(v) => JValue::Double(*v),
                Slot::L(None) => {
                    local = JObject::null();
                    JValue::Object(&local)
                }
                Slot::L(Some(g)) => JValue::Object(g.as_obj()),
            };
            // Safety: `id` is the field `spec` of `obj`'s class and `v` has
            // its type.
            unsafe { env.set_field_unchecked(obj, id, v)? };
        }
        None => {
            let hash = identity_hash(env, obj)?;
            let slot = to_slot(env, a)?;
            side_put::<T::Abi>(env, (spec.name, spec.desc), hash, obj, slot, false)?;
        }
    }
    Ok(())
}

fn check_type<T: crate::JavaType>(spec: &UniqueSpec) -> Result<()> {
    if T::DESC != spec.desc {
        return Err(Error::msg(format!(
            "unique field {}: type {} does not match {}",
            spec.name,
            T::DESC,
            spec.desc
        )));
    }
    Ok(())
}
