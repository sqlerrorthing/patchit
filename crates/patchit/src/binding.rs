//! What [`java_class!`](crate::java_class) bindings do at run time.
//!
//! Several classes of the same name can be loaded, each by its own class
//! loader; their member ids and static fields are not interchangeable. A
//! [`BoundClass`] keeps ids per loaded class and picks the class for each
//! access:
//!
//! * with an instance (methods, fields, casts): the class the instance
//!   belongs to;
//! * without one (constructors, static members): the class that the code
//!   of the patched class whose handler is running would see, i.e. the one
//!   found through its loader ([`enter`]). Outside of handlers, the class
//!   used first, or the one `jni` finds (context class loader, then
//!   `FindClass`).
//!
//! A bound class is held by a global reference, so its loader is never
//! collected.

use std::cell::Cell;
use std::ffi::c_void;
use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

use jni::Env;
use jni::errors::{Error, Result};
use jni::ids::{JFieldID, JMethodID, JStaticFieldID, JStaticMethodID};
use jni::objects::{
    Global, JClass, JClassLoader, JObject, JObjectArray, JValue, JValueOwned, Weak,
};
use jni::refs::{LoaderContext, Reference};
use jni::signature::{JavaType, RuntimeFieldSignature, RuntimeMethodSignature};
use jni::strings::JNIString;
use jni::sys::{jclass, jvalue};

/// An append-only list, read without locks. Items are never freed.
struct Chain<T: 'static>(OnceLock<&'static Link<T>>);

struct Link<T: 'static> {
    item: T,
    next: Chain<T>,
}

impl<T> Chain<T> {
    const fn new() -> Self {
        Chain(OnceLock::new())
    }

    fn iter(&self) -> impl Iterator<Item = &'static T> + use<T> {
        let mut at = self.0.get().copied();
        std::iter::from_fn(move || {
            let link = at?;
            at = link.next.0.get().copied();
            Some(&link.item)
        })
    }

    fn push(&self, item: T) -> &'static T {
        let link: &'static Link<T> = Box::leak(Box::new(Link {
            item,
            next: Chain::new(),
        }));
        let mut end = &self.0;
        while end.set(link).is_err() {
            end = &end.get().unwrap().next.0;
        }
        &link.item
    }
}

/// A class loader that classes using bindings were defined by; `None` is
/// the bootstrap loader.
struct Home(Option<Weak<JClassLoader<'static>>>);

static HOMES: Chain<Home> = Chain::new();

impl Home {
    fn of(env: &Env<'_>, class: &JClass<'_>) -> Result<&'static Home> {
        env.with_local_frame(4, |env| {
            let loader = class.get_class_loader(env)?;
            for h in HOMES.iter() {
                let same = match &h.0 {
                    None => loader.is_null(),
                    Some(w) => !loader.is_null() && env.is_same_object(w, &loader)?,
                };
                if same {
                    return Ok(h);
                }
            }
            Ok(HOMES.push(Home(if loader.is_null() {
                None
            } else {
                Some(env.new_weak_ref(&loader)?)
            })))
        })
    }
}

/// The classes a trampoline was called from, with their loaders. One
/// `static` per trampoline.
pub struct Callers(Chain<(Weak<JClass<'static>>, &'static Home)>);

impl Callers {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Callers(Chain::new())
    }
}

impl fmt::Debug for Callers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Callers")
    }
}

/// The handler running on this thread.
#[derive(Clone, Copy)]
struct Running {
    class: jclass,
    callers: &'static Callers,
    /// Found when first needed.
    home: Option<&'static Home>,
}

thread_local! {
    static RUNNING: Cell<Option<Running>> = const { Cell::new(None) };
}

/// Until dropped, bindings on this thread see classes as `class` does.
/// `class` is what the JVM passed to the trampoline: the patched class or
/// its bridge, which has the same loader.
#[inline]
pub fn enter(callers: &'static Callers, class: jclass) -> Entered {
    let running = Running {
        class,
        callers,
        home: None,
    };
    let previous = RUNNING.with(|r| {
        // `SeqCst`: seen before anything the handler does.
        active_for(r).fetch_add(1, Ordering::SeqCst);
        r.replace(Some(running))
    });
    Entered(previous)
}

/// Number of running handlers, spread so that threads seldom share a cache
/// line.
#[repr(align(128))]
struct Active(AtomicUsize);

static ACTIVE: [Active; 32] = [const { Active(AtomicUsize::new(0)) }; 32];

/// The counter of this thread, picked by the address of its variable.
#[inline]
fn active_for(r: &Cell<Option<Running>>) -> &'static AtomicUsize {
    let at = std::ptr::from_ref(r) as usize;
    &ACTIVE[(at >> 12 ^ at >> 17) % ACTIVE.len()].0
}

/// Whether a handler of this library runs on any thread.
pub(crate) fn any_active() -> bool {
    ACTIVE.iter().any(|a| a.0.load(Ordering::SeqCst) != 0)
}

/// Whether the caller is inside a handler.
pub(crate) fn in_handler() -> bool {
    RUNNING.get().is_some()
}

/// See [`enter`].
#[must_use]
pub struct Entered(Option<Running>);

impl fmt::Debug for Entered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Entered")
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        RUNNING.with(|r| {
            r.set(self.0);
            active_for(r).fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn running_home(env: &Env<'_>) -> Result<Option<&'static Home>> {
    let Some(mut r) = RUNNING.get() else {
        return Ok(None);
    };
    if r.home.is_none() {
        // Safety: the class reference of a native call that has not
        // returned; not owned by this wrapper (which has no `Drop`).
        let class = unsafe { JClass::from_raw(env, r.class) };
        for (w, home) in r.callers.0.iter() {
            if env.is_same_object(w, &class)? {
                r.home = Some(home);
                break;
            }
        }
        if r.home.is_none() {
            let home = Home::of(env, &class)?;
            r.callers.0.push((env.new_weak_ref(&class)?, home));
            r.home = Some(home);
        }
        RUNNING.set(Some(r));
    }
    Ok(r.home)
}

/// Runs `f` with a mutable `Env` for operations that create no local
/// reference in the caller's frame, so that accessors of primitives can
/// take `&Env`.
#[inline]
pub fn borrowed<T>(env: &Env<'_>, f: impl FnOnce(&mut Env<'_>) -> Result<T>) -> Result<T> {
    // Safety: the thread is attached (there is an `Env`), and the guard
    // stays on this stack frame.
    let mut guard = unsafe { jni::AttachGuard::from_unowned(env.get_raw()) };
    f(guard.borrow_env_mut())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    Constructor,
    Method,
    StaticMethod,
    Field,
    StaticField,
}

/// A member of a [`BoundClass`], in runtime names.
#[derive(Debug)]
pub struct Member {
    pub kind: MemberKind,
    pub name: &'static str,
    pub desc: &'static str,
    /// The field's type or the method's return type.
    pub ty: JavaType,
}

/// One loaded class with its member ids, looked up when first used.
struct Loaded {
    class: Global<JClass<'static>>,
    ids: Box<[AtomicPtr<c_void>]>,
}

/// The class behind a binding.
pub struct BoundClass {
    /// Internal name.
    name: &'static str,
    members: &'static [Member],
    /// `is_instance_of`, checked on each loaded class.
    supers: &'static [&'static str],
    loaded: Chain<Loaded>,
    /// What the name means to a loader.
    seen_by: Chain<(&'static Home, Option<&'static Loaded>)>,
}

impl fmt::Debug for BoundClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundClass")
            .field("name", &self.name)
            .field("loaded", &self.loaded.iter().count())
            .finish_non_exhaustive()
    }
}

fn is_instance(env: &Env<'_>, obj: &JObject<'_>, class: &JClass<'_>) -> bool {
    let raw = env.get_raw();
    // Safety: valid references; `IsInstanceOf` throws nothing.
    unsafe { ((**raw).v1_1.IsInstanceOf)(raw, obj.as_raw(), class.as_raw()) }
}

/// Nothing below may be called with an exception pending.
fn no_exception(env: &Env<'_>) -> Result<()> {
    if env.exception_check() {
        return Err(Error::JavaException);
    }
    Ok(())
}

/// `class` and its super classes and interfaces, until `f` returns true.
fn any_super(
    env: &mut Env<'_>,
    class: &JClass<'_>,
    f: &mut dyn FnMut(&mut Env<'_>, &JClass<'_>, &str) -> Result<bool>,
) -> Result<bool> {
    env.with_local_frame(8, |env| {
        let name = class.get_name(env)?.to_string();
        if f(env, class, &name)? {
            return Ok(true);
        }
        let interfaces = env
            .call_method(
                class,
                jni::jni_str!("getInterfaces"),
                jni::jni_sig!("()[Ljava/lang/Class;"),
                &[],
            )?
            .l()?;
        // Safety: a `Class[]`.
        let interfaces = unsafe { JObjectArray::<JClass>::from_raw(env, interfaces.into_raw()) };
        for i in 0..interfaces.len(env)? {
            let found = env.with_local_frame(4, |env| {
                let c = interfaces.get_element(env, i)?;
                any_super(env, &c, f)
            })?;
            if found {
                return Ok(true);
            }
        }
        match env.get_superclass(class)? {
            Some(c) => any_super(env, &c, f),
            None => Ok(false),
        }
    })
}

impl BoundClass {
    pub const fn new(
        name: &'static str,
        members: &'static [Member],
        supers: &'static [&'static str],
    ) -> Self {
        BoundClass {
            name,
            members,
            supers,
            loaded: Chain::new(),
            seen_by: Chain::new(),
        }
    }

    fn add(&'static self, env: &mut Env<'_>, class: &JClass<'_>) -> Result<&'static Loaded> {
        for l in self.loaded.iter() {
            if env.is_same_object(&l.class, class)? {
                return Ok(l);
            }
        }
        if !self.supers.is_empty() {
            let mut missing: Vec<String> =
                self.supers.iter().map(|s| s.replace('/', ".")).collect();
            // `getSuperclass` of an interface is null, but its instances
            // are objects.
            missing.retain(|m| m != "java.lang.Object");
            any_super(env, class, &mut |_, _, name| {
                missing.retain(|m| m != name);
                Ok(missing.is_empty())
            })?;
            assert!(
                missing.is_empty(),
                "the binding of {} declares is_instance_of = {}, which is not a super type of it",
                self.name,
                missing.join(", "),
            );
        }
        Ok(self.loaded.push(Loaded {
            class: env.new_global_ref(class)?,
            ids: self.members.iter().map(|_| AtomicPtr::default()).collect(),
        }))
    }

    /// The class `home` finds under the binding's name.
    fn seen_by(
        &'static self,
        env: &Env<'_>,
        home: &'static Home,
    ) -> Result<Option<&'static Loaded>> {
        for (h, l) in self.seen_by.iter() {
            if std::ptr::eq(*h, home) {
                return Ok(*l);
            }
        }
        env.with_local_frame(8, |env| {
            let loader = match &home.0 {
                None => JClassLoader::null(),
                Some(w) => match env.new_local_ref(w) {
                    Ok(l) if !l.is_null() => l,
                    // The loader is gone.
                    _ => return Ok(None),
                },
            };
            let name = JNIString::from(self.name.replace('/', "."));
            let found = match LoaderContext::Loader(&loader).load_class(env, &name, false) {
                Ok(c) => Some(self.add(env, &c)?),
                Err(Error::NoClassDefFound { .. }) => None,
                Err(e) => return Err(e),
            };
            self.seen_by.push((home, found));
            Ok(found)
        })
    }

    /// The class for uses without an instance.
    fn here(&'static self, env: &Env<'_>) -> Result<&'static Loaded> {
        if let Some(home) = running_home(env)? {
            if let Some(l) = self.seen_by(env, home)? {
                return Ok(l);
            }
        }
        match self.loaded.iter().next() {
            Some(l) => Ok(l),
            None => self.load(env, &LoaderContext::None),
        }
    }

    fn load(&'static self, env: &Env<'_>, cx: &LoaderContext<'_, '_>) -> Result<&'static Loaded> {
        env.with_local_frame(8, |env| {
            let name = JNIString::from(self.name.replace('/', "."));
            let class = cx.load_class(env, &name, false)?;
            self.add(env, &class)
        })
    }

    /// The class `obj` is an instance of, if it is one the binding stands
    /// for.
    fn of(&'static self, env: &Env<'_>, obj: &JObject<'_>) -> Result<Option<&'static Loaded>> {
        for l in self.loaded.iter() {
            if is_instance(env, obj, &l.class) {
                return Ok(Some(l));
            }
        }
        env.with_local_frame(4, |env| {
            let class = env.get_object_class(obj)?;
            let home = Home::of(env, &class)?;
            Ok(self
                .seen_by(env, home)?
                .filter(|l| is_instance(env, obj, &l.class)))
        })
    }

    /// Like [`of`](Self::of), for an object that must be an instance.
    fn of_instance(
        &'static self,
        env: &Env<'_>,
        obj: &JObject<'_>,
        member: &Member,
    ) -> Result<&'static Loaded> {
        if obj.is_null() {
            return Err(Error::NullPtr(member.name));
        }
        if let Some(l) = self.of(env, obj)? {
            return Ok(l);
        }
        // A super type that the loader of the object's class cannot find
        // by name.
        let mut found = None;
        env.with_local_frame(4, |env| {
            let class = env.get_object_class(obj)?;
            let binary = self.name.replace('/', ".");
            any_super(env, &class, &mut |env, c, name| {
                if name == binary {
                    found = Some(self.add(env, c)?);
                }
                Ok(found.is_some())
            })
        })?;
        found.ok_or(Error::WrongObjectType)
    }

    /// `Reference::lookup_class`.
    pub fn lookup(
        &'static self,
        env: &Env<'_>,
        cx: &LoaderContext<'_, '_>,
    ) -> Result<&'static Global<JClass<'static>>> {
        let loaded = match cx {
            LoaderContext::FromObject(obj) if !obj.is_null() => self.of(env, obj)?,
            LoaderContext::Loader(_) => Some(self.load(env, cx)?),
            _ => None,
        };
        Ok(match loaded {
            Some(l) => &l.class,
            None => &self.here(env)?.class,
        })
    }

    fn id(&self, env: &Env<'_>, l: &'static Loaded, member: usize) -> Result<*mut c_void> {
        let id = l.ids[member].load(Ordering::Relaxed);
        if !id.is_null() {
            return Ok(id);
        }
        let m = &self.members[member];
        let name = JNIString::from(m.name);
        let class: &JClass<'_> = &l.class;
        // In a frame of its own: errors hold local references.
        let id: *mut c_void = env.with_local_frame(4, |env| -> Result<_> {
            Ok(match m.kind {
                MemberKind::Constructor | MemberKind::Method => {
                    let sig = RuntimeMethodSignature::from_str(m.desc)?;
                    env.get_method_id(class, &name, sig.method_signature())?
                        .into_raw()
                        .cast()
                }
                MemberKind::StaticMethod => {
                    let sig = RuntimeMethodSignature::from_str(m.desc)?;
                    env.get_static_method_id(class, &name, sig.method_signature())?
                        .into_raw()
                        .cast()
                }
                MemberKind::Field => {
                    let sig = RuntimeFieldSignature::from_str(m.desc)?;
                    env.get_field_id(class, &name, sig.field_signature())?
                        .into_raw()
                        .cast()
                }
                MemberKind::StaticField => {
                    let sig = RuntimeFieldSignature::from_str(m.desc)?;
                    env.get_static_field_id(class, &name, sig.field_signature())?
                        .into_raw()
                        .cast()
                }
            })
        })?;
        l.ids[member].store(id, Ordering::Relaxed);
        Ok(id)
    }

    /// Creates an instance with the constructor `member`.
    ///
    /// # Safety
    ///
    /// Here and below: `member` is of the matching kind, and the arguments
    /// have the types of its descriptor.
    pub unsafe fn construct<'local>(
        &'static self,
        env: &mut Env<'local>,
        member: usize,
        args: &[jvalue],
    ) -> Result<JObject<'local>> {
        no_exception(env)?;
        let l = self.here(env)?;
        let id = self.id(env, l, member)?;
        let class: &JClass<'_> = &l.class;
        unsafe { env.new_object_unchecked(class, JMethodID::from_raw(id.cast()), args) }
    }

    /// # Safety
    ///
    /// See [`construct`](Self::construct).
    pub unsafe fn call<'local>(
        &'static self,
        env: &mut Env<'local>,
        this: &JObject<'_>,
        member: usize,
        args: &[jvalue],
    ) -> Result<JValueOwned<'local>> {
        no_exception(env)?;
        let m = &self.members[member];
        let l = self.of_instance(env, this, m)?;
        let id = self.id(env, l, member)?;
        unsafe { env.call_method_unchecked(this, JMethodID::from_raw(id.cast()), m.ty, args) }
    }

    /// # Safety
    ///
    /// See [`construct`](Self::construct).
    pub unsafe fn call_static<'local>(
        &'static self,
        env: &mut Env<'local>,
        member: usize,
        args: &[jvalue],
    ) -> Result<JValueOwned<'local>> {
        no_exception(env)?;
        let l = self.here(env)?;
        let id = self.id(env, l, member)?;
        let class: &JClass<'_> = &l.class;
        let ty = self.members[member].ty;
        unsafe {
            env.call_static_method_unchecked(class, JStaticMethodID::from_raw(id.cast()), ty, args)
        }
    }

    /// # Safety
    ///
    /// See [`construct`](Self::construct).
    pub unsafe fn get<'local>(
        &'static self,
        env: &mut Env<'local>,
        this: &JObject<'_>,
        member: usize,
    ) -> Result<JValueOwned<'local>> {
        no_exception(env)?;
        let m = &self.members[member];
        let l = self.of_instance(env, this, m)?;
        let id = self.id(env, l, member)?;
        unsafe { env.get_field_unchecked(this, JFieldID::from_raw(id.cast()), m.ty) }
    }

    /// # Safety
    ///
    /// See [`construct`](Self::construct).
    pub unsafe fn get_static<'local>(
        &'static self,
        env: &mut Env<'local>,
        member: usize,
    ) -> Result<JValueOwned<'local>> {
        no_exception(env)?;
        let l = self.here(env)?;
        let id = self.id(env, l, member)?;
        let class: &JClass<'_> = &l.class;
        let ty = self.members[member].ty;
        unsafe { env.get_static_field_unchecked(class, JStaticFieldID::from_raw(id.cast()), ty) }
    }

    /// # Safety
    ///
    /// See [`construct`](Self::construct).
    pub unsafe fn set(
        &'static self,
        env: &mut Env<'_>,
        this: &JObject<'_>,
        member: usize,
        value: JValue<'_>,
    ) -> Result<()> {
        no_exception(env)?;
        let l = self.of_instance(env, this, &self.members[member])?;
        let id = self.id(env, l, member)?;
        unsafe { env.set_field_unchecked(this, JFieldID::from_raw(id.cast()), value) }
    }

    /// # Safety
    ///
    /// See [`construct`](Self::construct).
    pub unsafe fn set_static(
        &'static self,
        env: &mut Env<'_>,
        member: usize,
        value: JValue<'_>,
    ) -> Result<()> {
        no_exception(env)?;
        let l = self.here(env)?;
        let id = self.id(env, l, member)?;
        let class: &JClass<'_> = &l.class;
        unsafe { env.set_static_field_unchecked(class, JStaticFieldID::from_raw(id.cast()), value) }
    }
}
