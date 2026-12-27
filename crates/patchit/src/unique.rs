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
//! **The side table** keys instances by JVMTI object tags, from a JVMTI
//! environment of its own (`SetTag`/`GetTag`, sharded maps; classes are
//! tagged too, for the field id cache). Values are dropped once the JVM
//! reports their instance collected (`ObjectFree`). Without JVMTI tagging
//! (or with `PATCHIT_UNIQUE_NO_TAGS` set) it falls back to
//! `System.identityHashCode` plus weak references, swept lazily; see
//! [`uses_object_tags`]. A reference value is held by a JNI global
//! reference either way, so a value that (directly or not) points back to
//! its own instance keeps that instance alive.

use std::any::TypeId;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use jni::Env;
use jni::JValue;
use jni::JValueOwned;
use jni::ids::{JFieldID, JStaticFieldID};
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
    /// A field of the class, not of each instance: the functions here then
    /// take the class object for the instance.
    pub is_static: bool,
}

impl UniqueSpec {
    fn key(&self) -> Key {
        (self.name, self.desc, self.is_static)
    }
}

/// Where a unique field of an instance lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Storage {
    /// A real field of the class.
    Field,
    /// The side table (the class was retransformed).
    SideTable,
}

type Key = (&'static str, &'static str, bool);

/// The id of a real field.
#[derive(Clone, Copy)]
enum FieldId {
    Instance(JFieldID),
    Static(JStaticFieldID),
}

/// Per field: the classes seen so far and their field id (`None`: no such
/// field, use the side table).
type Classes = Vec<(Weak<JClass<'static>>, Option<FieldId>)>;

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

/// The class whose field `spec` is.
fn class_of<'l>(env: &mut Env<'l>, obj: &JObject<'_>, spec: &UniqueSpec) -> Result<JClass<'l>> {
    if !spec.is_static {
        return Ok(env.get_object_class(obj)?);
    }
    let class = env.new_local_ref(obj)?;
    // Safety: for a static field, `obj` is a class.
    Ok(unsafe { JClass::from_raw(env, class.into_raw()) })
}

/// Where the unique field `spec` of `obj` lives (and its field id).
fn lookup(env: &mut Env<'_>, obj: &JObject<'_>, spec: &UniqueSpec) -> Result<Option<FieldId>> {
    if let Some(t) = tags(env) {
        return t.lookup(env, obj, spec);
    }
    let key = spec.key();
    let class = class_of(env, obj, spec)?;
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
            let id = field_id(env, &class, spec)?;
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
    let key = spec.key();
    let abi: T::Abi = match lookup(env, obj, spec)? {
        Some(id) => {
            // Safety: `id` is the field `spec` of `obj`'s class, whose type
            // is `spec.desc`.
            let v = match id {
                FieldId::Instance(id) => unsafe {
                    env.get_field_unchecked(obj, id, sig_type(spec.desc))?
                },
                FieldId::Static(id) => {
                    let class = class_of(env, obj, spec)?;
                    unsafe { env.get_static_field_unchecked(&class, id, sig_type(spec.desc))? }
                }
            };
            from_jvalue(v)
        }
        None => {
            if let Some(t) = tags(env) {
                match t.get::<T::Abi>(env, obj, key)? {
                    Some(a) => a,
                    None => {
                        // Outside the lock: the default may run Java code.
                        let a = default(env)?.into_abi();
                        let slot = to_slot(env, a)?;
                        t.put::<T::Abi>(env, obj, key, slot, true)?.unwrap_or(a)
                    }
                }
            } else {
                let hash = identity_hash(env, obj)?;
                match side_get::<T::Abi>(env, key, hash, obj)? {
                    Some(a) => a,
                    None => {
                        let a = default(env)?.into_abi();
                        let slot = to_slot(env, a)?;
                        side_put::<T::Abi>(env, key, hash, obj, slot, true)?.unwrap_or(a)
                    }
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
            match id {
                FieldId::Instance(id) => unsafe { env.set_field_unchecked(obj, id, v)? },
                FieldId::Static(id) => {
                    let class = class_of(env, obj, spec)?;
                    unsafe { env.set_static_field_unchecked(&class, id, v)? }
                }
            }
        }
        None => {
            let slot = to_slot(env, a)?;
            let key = spec.key();
            if let Some(t) = tags(env) {
                t.put::<T::Abi>(env, obj, key, slot, false)?;
            } else {
                let hash = identity_hash(env, obj)?;
                side_put::<T::Abi>(env, key, hash, obj, slot, false)?;
            }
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

// ---- JVMTI object tags ----
//
// The preferred side table: each instance (and each class, for the field
// id cache) gets a JVMTI tag from an environment of our own, which the JVM
// keeps with the object. A tag is a key into sharded Rust maps; `ObjectFree`
// reports collected tags, which are dropped on the next access (the event
// may not call JNI, and dropping a value deletes a global reference).

use crate::agent::sys::{Capabilities, EventCallbacks, JVMTI_EVENT_OBJECT_FREE, Jvmti, jvmtiEnv};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

const SHARDS: usize = 16;

/// What is known about a tagged object.
#[derive(Default)]
struct Record {
    /// Its unique fields kept in the side table.
    values: Vec<(Key, Slot)>,
    /// If it is a class: per unique field, the field id or `None` (side
    /// table).
    ids: Vec<(Key, Option<FieldId>)>,
}

struct Tags {
    jvmti: Jvmti,
    next: AtomicI64,
    /// Held while giving an object its tag, so two threads agree on one.
    assign: Mutex<()>,
    shards: [Mutex<HashMap<i64, Record>>; SHARDS],
}

/// Tags of collected objects, filled by `ObjectFree`. Never held while
/// calling JVMTI, so the event (which can run on a thread inside
/// `GetTag`/`SetTag`) cannot deadlock.
static FREED: Mutex<Vec<i64>> = Mutex::new(Vec::new());

unsafe extern "system" fn object_free(_: *mut jvmtiEnv, tag: jni::sys::jlong) {
    let _running = crate::agent::callback();
    if let Ok(mut f) = FREED.lock() {
        f.push(tag);
    }
}

enum TagState {
    /// Not needed so far.
    Unknown,
    /// The JVM offers no JVMTI tagging: the identity-hash table is used.
    Unsupported,
    On(Arc<Tags>),
}

static TAGS: RwLock<TagState> = RwLock::new(TagState::Unknown);

/// Set by `unhook`: the JVM must get no more callbacks into this library.
static DETACHED: AtomicBool = AtomicBool::new(false);

fn tags(env: &Env<'_>) -> Option<Arc<Tags>> {
    match &*TAGS.read().unwrap() {
        TagState::On(t) => return Some(t.clone()),
        TagState::Unsupported => return None,
        TagState::Unknown => {}
    }
    let mut state = TAGS.write().unwrap();
    if let TagState::Unknown = *state {
        if DETACHED.load(Ordering::SeqCst) {
            return None;
        }
        *state = match Tags::new(env) {
            Some(t) => TagState::On(Arc::new(t)),
            None => TagState::Unsupported,
        };
    }
    match &*state {
        TagState::On(t) => Some(t.clone()),
        _ => None,
    }
}

pub(crate) fn set_attached(attached: bool) {
    DETACHED.store(!attached, Ordering::SeqCst);
}

/// Forgets every value and stops the `ObjectFree` events, for `unhook`.
pub(crate) fn detach() {
    let old = {
        let mut state = TAGS.write().unwrap();
        // Under the lock: `tags` makes no new environment from here on.
        set_attached(false);
        std::mem::replace(&mut *state, TagState::Unknown)
    };
    if let TagState::On(t) = &old {
        // Not disposed of, see `Agent::remove`.
        let _ = t.jvmti.set_event_mode(false, JVMTI_EVENT_OBJECT_FREE);
        let _ = t.jvmti.set_event_callbacks(&EventCallbacks::none());
    }
    // Outside the locks: dropping values deletes global references.
    drop(old);
    let fields = FIELDS.lock().unwrap().take();
    let side = SIDE.lock().unwrap().take();
    let ignored = std::mem::take(&mut *IGNORED.lock().unwrap());
    drop((fields, side, ignored));
    FREED.lock().unwrap().clear();
}

/// Real fields that are not ours: (class, name, descriptor).
type Ignored = (Weak<JClass<'static>>, String, String);

static IGNORED: Mutex<Vec<Ignored>> = Mutex::new(Vec::new());

/// Keeps the unique field `name` of `class` in the side table, though the
/// class has a field with this name (from an agent that was unhooked).
pub(crate) fn ignore_field(
    env: &mut Env<'_>,
    class: &JClass<'_>,
    name: &str,
    desc: &str,
) -> Result<()> {
    let mut all = IGNORED.lock().unwrap();
    for (c, n, d) in all.iter() {
        if n == name && d == desc && env.is_same_object(c, class)? {
            return Ok(());
        }
    }
    let class = env.new_weak_ref(class)?;
    all.push((class, name.to_owned(), desc.to_owned()));
    Ok(())
}

fn is_ignored(env: &mut Env<'_>, class: &JClass<'_>, spec: &UniqueSpec) -> Result<bool> {
    let all = IGNORED.lock().unwrap();
    for (c, n, d) in all.iter() {
        if n == spec.name && d == spec.desc {
            let c = env.new_local_ref(c)?;
            // Also for a subclass, which inherits the field.
            if !c.is_null() && env.is_assignable_from(class, &c)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl Tags {
    fn new(env: &Env<'_>) -> Option<Tags> {
        if std::env::var_os("PATCHIT_UNIQUE_NO_TAGS").is_some() {
            return None;
        }
        let vm = env.get_java_vm().ok()?;
        // Safety: a valid JavaVM. A new environment of our own: its tags
        // and callbacks are independent of any agent's (ours included).
        let jvmti = unsafe { Jvmti::from_vm(vm.get_raw()) }.ok()?;
        let potential = jvmti.potential_capabilities().ok()?;
        let mut caps = Capabilities::default();
        caps.set(Capabilities::CAN_TAG_OBJECTS)
            .set(Capabilities::CAN_GENERATE_OBJECT_FREE_EVENTS);
        if !potential.has(Capabilities::CAN_TAG_OBJECTS)
            || !potential.has(Capabilities::CAN_GENERATE_OBJECT_FREE_EVENTS)
        {
            return None;
        }
        jvmti.add_capabilities(&caps).ok()?;
        let mut cb = EventCallbacks::default();
        cb.object_free(object_free);
        jvmti.set_event_callbacks(&cb).ok()?;
        jvmti.set_event_mode(true, JVMTI_EVENT_OBJECT_FREE).ok()?;
        Some(Tags {
            jvmti,
            next: AtomicI64::new(1),
            assign: Mutex::new(()),
            shards: std::array::from_fn(|_| Mutex::new(HashMap::new())),
        })
    }

    fn shard(&self, tag: i64) -> &Mutex<HashMap<i64, Record>> {
        &self.shards[(tag as u64 % SHARDS as u64) as usize]
    }

    /// Drops the records of collected objects.
    fn drain(&self) {
        let freed = std::mem::take(&mut *FREED.lock().unwrap());
        for t in freed {
            let r = self.shard(t).lock().unwrap().remove(&t);
            drop(r);
        }
    }

    /// The tag of `obj`; with `create`, a new one if it has none.
    fn tag(&self, obj: jni::sys::jobject, create: bool) -> Result<i64> {
        let t = self.jvmti.get_tag(obj).map_err(tag_err)?;
        if t != 0 || !create {
            return Ok(t);
        }
        let _g = self.assign.lock().unwrap();
        let t = self.jvmti.get_tag(obj).map_err(tag_err)?;
        if t != 0 {
            return Ok(t);
        }
        let t = self.next.fetch_add(1, Ordering::Relaxed);
        self.jvmti.set_tag(obj, t).map_err(tag_err)?;
        Ok(t)
    }

    fn lookup(
        &self,
        env: &mut Env<'_>,
        obj: &JObject<'_>,
        spec: &UniqueSpec,
    ) -> Result<Option<FieldId>> {
        self.drain();
        let key = spec.key();
        let class = class_of(env, obj, spec)?;
        let t = self.tag(class.as_raw(), true)?;
        let cached = self.shard(t).lock().unwrap().get(&t).and_then(|r| {
            let found = r.ids.iter().find(|(k, _)| *k == key);
            found.map(|(_, id)| *id)
        });
        let id = match cached {
            Some(id) => id,
            None => {
                // Outside the lock: GetFieldID may initialize the class.
                let id = field_id(env, &class, spec)?;
                let mut shard = self.shard(t).lock().unwrap();
                let list = &mut shard.entry(t).or_default().ids;
                if !list.iter().any(|(k, _)| *k == key) {
                    list.push((key, id));
                }
                id
            }
        };
        env.delete_local_ref(class);
        Ok(id)
    }

    fn get<A: Copy + 'static>(
        &self,
        env: &mut Env<'_>,
        obj: &JObject<'_>,
        key: Key,
    ) -> Result<Option<A>> {
        let t = self.tag(obj.as_raw(), false)?;
        if t == 0 {
            return Ok(None);
        }
        let shard = self.shard(t).lock().unwrap();
        let values = shard.get(&t).map_or(&[][..], |r| &r.values);
        match values.iter().find(|(k, _)| *k == key) {
            Some((_, s)) => from_slot(env, s).map(Some),
            None => Ok(None),
        }
    }

    /// As [`side_put`].
    fn put<A: Copy + 'static>(
        &self,
        env: &mut Env<'_>,
        obj: &JObject<'_>,
        key: Key,
        value: Slot,
        keep: bool,
    ) -> Result<Option<A>> {
        let t = self.tag(obj.as_raw(), true)?;
        let mut shard = self.shard(t).lock().unwrap();
        let list = &mut shard.entry(t).or_default().values;
        match list.iter_mut().find(|(k, _)| *k == key) {
            Some((_, s)) if keep => from_slot(env, s).map(Some),
            Some((_, s)) => {
                *s = value;
                Ok(None)
            }
            None => {
                list.push((key, value));
                Ok(None)
            }
        }
    }
}

fn tag_err(e: crate::agent::sys::JvmtiError) -> Error {
    Error::msg(format!("JVMTI tags: {e}"))
}

fn field_id(env: &mut Env<'_>, class: &JClass<'_>, spec: &UniqueSpec) -> Result<Option<FieldId>> {
    if is_ignored(env, class, spec)? {
        return Ok(None);
    }
    let sig = jni::signature::RuntimeFieldSignature::from_str(spec.desc)?;
    let name = JNIString::from(spec.name);
    let id = if spec.is_static {
        env.get_static_field_id(class, name, sig.field_signature())
            .map(FieldId::Static)
    } else {
        env.get_field_id(class, name, sig.field_signature())
            .map(FieldId::Instance)
    };
    match id {
        Ok(id) => Ok(Some(id)),
        Err(jni::errors::Error::FieldNotFound { .. }) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Which side table is in use: JVMTI object tags (`true`), or the
/// fallback keyed by `System.identityHashCode` (`false`, when the JVM
/// offers no tagging or `PATCHIT_UNIQUE_NO_TAGS` is set).
pub fn uses_object_tags(env: &Env<'_>) -> bool {
    tags(env).is_some()
}

/// Number of values in the side table (one per instance and field). Values
/// of collected instances are not counted, except, with object tags, ones
/// the JVM has not reported yet.
#[doc(hidden)]
pub fn side_table_len(env: &Env<'_>) -> usize {
    match tags(env) {
        Some(t) => {
            t.drain();
            t.shards
                .iter()
                .map(|s| {
                    s.lock()
                        .unwrap()
                        .values()
                        .map(|r| r.values.len())
                        .sum::<usize>()
                })
                .sum()
        }
        None => {
            let side = SIDE.lock().unwrap();
            side.as_ref()
                .map(|s| {
                    let mut objs = 0;
                    for per_hash in s.map.values() {
                        for list in per_hash.values() {
                            for e in list {
                                if !e.obj.is_garbage_collected(env).unwrap_or(true) {
                                    objs += 1;
                                }
                            }
                        }
                    }
                    objs
                })
                .unwrap_or(0)
        }
    }
}
