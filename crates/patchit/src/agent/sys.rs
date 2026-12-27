//! The part of JVMTI the agent uses, declared by hand from `jvmti.h`
//! (JVMTI 1.2+, unchanged since; function and event numbers are fixed by
//! the specification).

#![allow(non_snake_case, non_camel_case_types)]

use std::ffi::{c_char, c_int, c_uchar, c_void};
use std::fmt;

use jni::sys::{jclass, jfieldID, jint, jlong, jmethodID, jobject};

/// `jvmtiEnv`: a pointer to the function table.
pub type jvmtiEnv = *const Interface;
pub type jvmtiError = c_int;

pub const JVMTI_VERSION_1_2: jint = 0x3001_0200;
pub const JNI_OK: jint = 0;

pub const JVMTI_ENABLE: c_int = 1;
pub const JVMTI_PHASE_LIVE: c_int = 4;

pub const JVMTI_EVENT_VM_INIT: c_int = 50;
pub const JVMTI_EVENT_VM_DEATH: c_int = 51;
pub const JVMTI_EVENT_CLASS_FILE_LOAD_HOOK: c_int = 54;
pub const JVMTI_EVENT_CLASS_PREPARE: c_int = 56;
pub const JVMTI_EVENT_OBJECT_FREE: c_int = 83;
const FIRST_EVENT: c_int = 50;
const LAST_EVENT: c_int = 88;

/// The function table. `f[n - 1]` is function number `n` of the
/// specification.
#[repr(C)]
#[derive(Debug)]
pub struct Interface {
    f: [*const c_void; 156],
}

/// `jvmtiCapabilities`: 128 one-bit fields, in declaration order.
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    bits: [u32; 4],
}

impl Capabilities {
    pub const CAN_TAG_OBJECTS: usize = 0;
    pub const CAN_GENERATE_OBJECT_FREE_EVENTS: usize = 32;
    pub const CAN_RETRANSFORM_CLASSES: usize = 37;

    pub fn set(&mut self, bit: usize) -> &mut Self {
        self.bits[bit / 32] |= 1 << (bit % 32);
        self
    }

    pub fn has(&self, bit: usize) -> bool {
        self.bits[bit / 32] & (1 << (bit % 32)) != 0
    }
}

impl fmt::Debug for Capabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Capabilities({:08x?})", self.bits)
    }
}

pub type ClassFileLoadHook = unsafe extern "system" fn(
    jvmti: *mut jvmtiEnv,
    jni: *mut jni::sys::JNIEnv,
    class_being_redefined: jclass,
    loader: jobject,
    name: *const c_char,
    protection_domain: jobject,
    class_data_len: jint,
    class_data: *const c_uchar,
    new_class_data_len: *mut jint,
    new_class_data: *mut *mut c_uchar,
);
pub type ClassPrepare = unsafe extern "system" fn(
    jvmti: *mut jvmtiEnv,
    jni: *mut jni::sys::JNIEnv,
    thread: jobject,
    klass: jclass,
);
pub type ObjectFree = unsafe extern "system" fn(jvmti: *mut jvmtiEnv, tag: jlong);
pub type VmInit =
    unsafe extern "system" fn(jvmti: *mut jvmtiEnv, jni: *mut jni::sys::JNIEnv, thread: jobject);

pub type VmDeath = unsafe extern "system" fn(jvmti: *mut jvmtiEnv, jni: *mut jni::sys::JNIEnv);

/// `jvmtiEventCallbacks`: one pointer per event, from `VMInit` (50) on.
#[repr(C)]
#[derive(Debug)]
pub struct EventCallbacks {
    cb: [*const c_void; (LAST_EVENT - FIRST_EVENT + 1) as usize],
}

impl Default for EventCallbacks {
    fn default() -> Self {
        EventCallbacks {
            cb: [std::ptr::null(); (LAST_EVENT - FIRST_EVENT + 1) as usize],
        }
    }
}

impl EventCallbacks {
    /// No callbacks at all.
    pub fn none() -> Self {
        Self::default()
    }
    pub fn vm_init(&mut self, f: VmInit) -> &mut Self {
        self.cb[(JVMTI_EVENT_VM_INIT - FIRST_EVENT) as usize] = f as *const c_void;
        self
    }
    pub fn vm_death(&mut self, f: VmDeath) -> &mut Self {
        self.cb[(JVMTI_EVENT_VM_DEATH - FIRST_EVENT) as usize] = f as *const c_void;
        self
    }
    pub fn class_file_load_hook(&mut self, f: ClassFileLoadHook) -> &mut Self {
        self.cb[(JVMTI_EVENT_CLASS_FILE_LOAD_HOOK - FIRST_EVENT) as usize] = f as *const c_void;
        self
    }
    pub fn object_free(&mut self, f: ObjectFree) -> &mut Self {
        self.cb[(JVMTI_EVENT_OBJECT_FREE - FIRST_EVENT) as usize] = f as *const c_void;
        self
    }
    pub fn class_prepare(&mut self, f: ClassPrepare) -> &mut Self {
        self.cb[(JVMTI_EVENT_CLASS_PREPARE - FIRST_EVENT) as usize] = f as *const c_void;
        self
    }
}

/// A JVMTI error code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct JvmtiError(pub jvmtiError);

impl JvmtiError {
    fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            10 => "INVALID_THREAD",
            21 => "INVALID_CLASS",
            22 => "CLASS_NOT_PREPARED",
            60 => "INVALID_CLASS_FORMAT",
            61 => "CIRCULAR_CLASS_DEFINITION",
            62 => "FAILS_VERIFICATION",
            63 => "UNSUPPORTED_REDEFINITION_METHOD_ADDED",
            64 => "UNSUPPORTED_REDEFINITION_SCHEMA_CHANGED",
            66 => "UNSUPPORTED_REDEFINITION_HIERARCHY_CHANGED",
            67 => "UNSUPPORTED_REDEFINITION_METHOD_DELETED",
            68 => "UNSUPPORTED_VERSION",
            69 => "NAMES_DONT_MATCH",
            70 => "UNSUPPORTED_REDEFINITION_CLASS_MODIFIERS_CHANGED",
            71 => "UNSUPPORTED_REDEFINITION_METHOD_MODIFIERS_CHANGED",
            72 => "UNSUPPORTED_REDEFINITION_CLASS_ATTRIBUTE_CHANGED",
            79 => "UNMODIFIABLE_CLASS",
            98 => "NOT_AVAILABLE",
            99 => "MUST_POSSESS_CAPABILITY",
            100 => "NULL_POINTER",
            103 => "ILLEGAL_ARGUMENT",
            110 => "OUT_OF_MEMORY",
            112 => "WRONG_PHASE",
            113 => "INTERNAL",
            115 => "UNATTACHED_THREAD",
            116 => "INVALID_ENVIRONMENT",
            _ => return None,
        })
    }
}

impl fmt::Debug for JvmtiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(n) => write!(f, "JVMTI_ERROR_{n} ({})", self.0),
            None => write!(f, "JVMTI error {}", self.0),
        }
    }
}

impl fmt::Display for JvmtiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for JvmtiError {}

pub type Result<T> = std::result::Result<T, JvmtiError>;

fn check(e: jvmtiError) -> Result<()> {
    if e == 0 { Ok(()) } else { Err(JvmtiError(e)) }
}

#[repr(C)]
struct FrameInfo {
    method: jmethodID,
    location: jlong,
}

#[repr(C)]
struct StackInfo {
    thread: jobject,
    state: jint,
    frames: *const FrameInfo,
    frame_count: jint,
}

/// A JVMTI environment. Valid for the lifetime of the JVM; its functions
/// may be called from any thread.
#[derive(Clone, Copy)]
pub struct Jvmti(*mut jvmtiEnv);

unsafe impl Send for Jvmti {}
unsafe impl Sync for Jvmti {}

impl fmt::Debug for Jvmti {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Jvmti({:p})", self.0)
    }
}

macro_rules! func {
    ($self:ident, $n:literal, fn($($t:ty),*)) => {{
        // Safety: function number $n of the specification has this type.
        let f: unsafe extern "system" fn(*mut jvmtiEnv $(, $t)*) -> jvmtiError =
            unsafe { std::mem::transmute((**$self.0).f[$n - 1]) };
        f
    }};
}

impl Jvmti {
    /// Gets a JVMTI 1.2 environment from the JVM.
    ///
    /// # Safety
    ///
    /// `vm` must be a valid `JavaVM`.
    pub unsafe fn from_vm(vm: *mut jni::sys::JavaVM) -> std::result::Result<Self, jint> {
        let mut env: *mut c_void = std::ptr::null_mut();
        let r = unsafe { ((**vm).v1_2.GetEnv)(vm, &mut env, JVMTI_VERSION_1_2) };
        if r != JNI_OK || env.is_null() {
            return Err(r);
        }
        Ok(Jvmti(env.cast()))
    }

    /// Function 2. `SetEventNotificationMode` is variadic in C.
    pub fn set_event_mode(&self, enable: bool, event: c_int) -> Result<()> {
        let f: unsafe extern "C" fn(*mut jvmtiEnv, c_int, c_int, jobject, ...) -> jvmtiError =
            unsafe { std::mem::transmute((**self.0).f[1]) };
        let mode = if enable { JVMTI_ENABLE } else { 0 };
        check(unsafe { f(self.0, mode, event, std::ptr::null_mut()) })
    }

    /// Function 45.
    pub fn is_modifiable_class(&self, class: jclass) -> Result<bool> {
        let mut b: c_uchar = 0;
        let f = func!(self, 45, fn(jclass, *mut c_uchar));
        check(unsafe { f(self.0, class, &mut b) })?;
        Ok(b != 0)
    }

    /// Function 46. Memory the JVM frees (e.g. new class data).
    pub fn allocate(&self, size: usize) -> Result<*mut c_uchar> {
        let mut p: *mut c_uchar = std::ptr::null_mut();
        let f = func!(self, 46, fn(jlong, *mut *mut c_uchar));
        check(unsafe { f(self.0, size as jlong, &mut p) })?;
        Ok(p)
    }

    /// Function 47.
    pub fn deallocate(&self, p: *mut c_uchar) {
        let f = func!(self, 47, fn(*mut c_uchar));
        unsafe { f(self.0, p) };
    }

    /// Function 48: the type signature, e.g. `Ljava/lang/String;`.
    pub fn class_signature(&self, class: jclass) -> Result<String> {
        let mut sig: *mut c_char = std::ptr::null_mut();
        let f = func!(self, 48, fn(jclass, *mut *mut c_char, *mut *mut c_char));
        check(unsafe { f(self.0, class, &mut sig, std::ptr::null_mut()) })?;
        let s = unsafe { std::ffi::CStr::from_ptr(sig) }
            .to_string_lossy()
            .into_owned();
        self.deallocate(sig.cast());
        Ok(s)
    }

    /// Takes a C string allocated by JVMTI.
    unsafe fn take_string(&self, p: *mut c_char) -> String {
        // Safety: NUL terminated, allocated by JVMTI.
        let s = unsafe { std::ffi::CStr::from_ptr(p) }
            .to_string_lossy()
            .into_owned();
        self.deallocate(p.cast());
        s
    }

    /// Functions 53 and 60: name and descriptor of the fields a class
    /// declares, in class file order.
    pub fn class_fields(&self, class: jclass) -> Result<Vec<(String, String)>> {
        let mut n: jint = 0;
        let mut p: *mut jfieldID = std::ptr::null_mut();
        let f = func!(self, 53, fn(jclass, *mut jint, *mut *mut jfieldID));
        check(unsafe { f(self.0, class, &mut n, &mut p) })?;
        let ids = unsafe { std::slice::from_raw_parts(p, n as usize) }.to_vec();
        self.deallocate(p.cast());
        let f = func!(
            self,
            60,
            fn(jclass, jfieldID, *mut *mut c_char, *mut *mut c_char, *mut *mut c_char)
        );
        ids.into_iter()
            .map(|id| {
                let (mut name, mut sig) = (std::ptr::null_mut(), std::ptr::null_mut());
                let none = std::ptr::null_mut();
                check(unsafe { f(self.0, class, id, &mut name, &mut sig, none) })?;
                Ok(unsafe { (self.take_string(name), self.take_string(sig)) })
            })
            .collect()
    }

    /// Function 52: the methods a class declares.
    pub fn class_methods(&self, class: jclass) -> Result<Vec<(String, String)>> {
        let mut n: jint = 0;
        let mut p: *mut jmethodID = std::ptr::null_mut();
        let f = func!(self, 52, fn(jclass, *mut jint, *mut *mut jmethodID));
        check(unsafe { f(self.0, class, &mut n, &mut p) })?;
        let ids = unsafe { std::slice::from_raw_parts(p, n as usize) }.to_vec();
        self.deallocate(p.cast());
        ids.into_iter().map(|id| self.method_name(id)).collect()
    }

    /// Function 64: name and descriptor.
    pub fn method_name(&self, method: jmethodID) -> Result<(String, String)> {
        let (mut name, mut sig) = (std::ptr::null_mut(), std::ptr::null_mut());
        let f = func!(
            self,
            64,
            fn(jmethodID, *mut *mut c_char, *mut *mut c_char, *mut *mut c_char)
        );
        check(unsafe { f(self.0, method, &mut name, &mut sig, std::ptr::null_mut()) })?;
        Ok(unsafe { (self.take_string(name), self.take_string(sig)) })
    }

    /// Function 65: a local reference.
    pub fn method_class(&self, method: jmethodID) -> Result<jclass> {
        let mut c: jclass = std::ptr::null_mut();
        let f = func!(self, 65, fn(jmethodID, *mut jclass));
        check(unsafe { f(self.0, method, &mut c) })?;
        Ok(c)
    }

    /// Function 91: whether this is a version of a method that a
    /// redefinition replaced (threads that were in it go on running it).
    pub fn is_method_obsolete(&self, method: jmethodID) -> Result<bool> {
        let mut b: c_uchar = 0;
        let f = func!(self, 91, fn(jmethodID, *mut c_uchar));
        check(unsafe { f(self.0, method, &mut b) })?;
        Ok(b != 0)
    }

    /// Function 100: the threads (local references) with the methods on
    /// their stacks, all at one moment. Whole stacks, however deep.
    pub fn all_stacks(&self) -> Result<Vec<(jobject, Vec<jmethodID>)>> {
        let f = func!(self, 100, fn(jint, *mut *mut StackInfo, *mut jint));
        let mut max: jint = 1024;
        loop {
            let mut p: *mut StackInfo = std::ptr::null_mut();
            let mut n: jint = 0;
            check(unsafe { f(self.0, max, &mut p, &mut n) })?;
            // Safety: `n` entries, whose frames are in the same allocation.
            let threads: Vec<_> = unsafe { std::slice::from_raw_parts(p, n as usize) }
                .iter()
                .map(|t| {
                    let frames = if t.frame_count <= 0 {
                        &[][..]
                    } else {
                        unsafe { std::slice::from_raw_parts(t.frames, t.frame_count as usize) }
                    };
                    (t.thread, frames.iter().map(|f| f.method).collect())
                })
                .collect();
            self.deallocate(p.cast());
            let cut = threads
                .iter()
                .any(|(_, f): &(jobject, Vec<jmethodID>)| f.len() >= max as usize);
            if !cut || max >= 1 << 24 {
                return Ok(threads);
            }
            max *= 4;
        }
    }

    /// Function 57: a local reference to the class's loader, null for the
    /// bootstrap loader.
    pub fn class_loader(&self, class: jclass) -> Result<jobject> {
        let mut l: jobject = std::ptr::null_mut();
        let f = func!(self, 57, fn(jclass, *mut jobject));
        check(unsafe { f(self.0, class, &mut l) })?;
        Ok(l)
    }

    /// Function 78: local references to every loaded class.
    pub fn loaded_classes(&self) -> Result<Vec<jclass>> {
        let mut n: jint = 0;
        let mut p: *mut jclass = std::ptr::null_mut();
        let f = func!(self, 78, fn(*mut jint, *mut *mut jclass));
        check(unsafe { f(self.0, &mut n, &mut p) })?;
        let v = unsafe { std::slice::from_raw_parts(p, n as usize) }.to_vec();
        self.deallocate(p.cast());
        Ok(v)
    }

    /// Function 106: the tag of an object (0: none).
    pub fn get_tag(&self, object: jobject) -> Result<jlong> {
        let mut t: jlong = 0;
        let f = func!(self, 106, fn(jobject, *mut jlong));
        check(unsafe { f(self.0, object, &mut t) })?;
        Ok(t)
    }

    /// Function 107.
    pub fn set_tag(&self, object: jobject, tag: jlong) -> Result<()> {
        let f = func!(self, 107, fn(jobject, jlong));
        check(unsafe { f(self.0, object, tag) })
    }

    /// Function 122.
    pub fn set_event_callbacks(&self, cb: &EventCallbacks) -> Result<()> {
        let f = func!(self, 122, fn(*const EventCallbacks, jint));
        check(unsafe { f(self.0, cb, size_of::<EventCallbacks>() as jint) })
    }

    /// Function 133.
    pub fn phase(&self) -> Result<c_int> {
        let mut p: c_int = 0;
        let f = func!(self, 133, fn(*mut c_int));
        check(unsafe { f(self.0, &mut p) })?;
        Ok(p)
    }

    /// Function 140.
    pub fn potential_capabilities(&self) -> Result<Capabilities> {
        let mut c = Capabilities::default();
        let f = func!(self, 140, fn(*mut Capabilities));
        check(unsafe { f(self.0, &mut c) })?;
        Ok(c)
    }

    /// Function 142.
    pub fn add_capabilities(&self, caps: &Capabilities) -> Result<()> {
        let f = func!(self, 142, fn(*const Capabilities));
        check(unsafe { f(self.0, caps) })
    }

    /// Function 152.
    pub fn retransform_classes(&self, classes: &[jclass]) -> Result<()> {
        let f = func!(self, 152, fn(jint, *const jclass));
        check(unsafe { f(self.0, classes.len() as jint, classes.as_ptr()) })
    }
}
