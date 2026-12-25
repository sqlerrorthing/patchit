//! Super class information from a running JVM, for frame computation
//! during `ClassFileLoadHook`.
//!
//! Classes are never loaded to answer a question (that could recurse into
//! the class being defined): the class file is read as a resource of the
//! defining loader (`getResourceAsStream("a/B.class")`) and only its header
//! is parsed. Answers are cached per loader.

use std::cell::RefCell;
use std::collections::HashMap;

use jni::objects::{JByteArray, JObject, JValue};
use jni::{Env, jni_sig, jni_str};
use patchit_classfile::hierarchy::ClassInfo;
use patchit_classfile::{AccessFlags, ClassFile, ClassHierarchy, JStr};

type Info = Option<(Option<JStr<'static>>, bool)>;

pub(crate) struct JvmHierarchy<'a, 'local> {
    env: RefCell<&'a mut Env<'local>>,
    loader: &'a JObject<'local>,
    cache: RefCell<HashMap<Vec<u8>, Info>>,
}

pub(crate) fn header(bytes: &[u8]) -> Info {
    let cf = ClassFile::parse(bytes).ok()?;
    let sup = cf.super_name().ok()?.map(JStr::into_owned);
    Some((sup, cf.access.contains(AccessFlags::INTERFACE)))
}

impl<'a, 'local> JvmHierarchy<'a, 'local> {
    pub(crate) fn new(env: &'a mut Env<'local>, loader: &'a JObject<'local>) -> Self {
        JvmHierarchy {
            env: RefCell::new(env),
            loader,
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// Records a class whose bytes are at hand (the one being transformed).
    pub(crate) fn add(&self, bytes: &[u8]) {
        if let Ok(cf) = ClassFile::parse(bytes) {
            if let Ok(name) = cf.name() {
                self.cache
                    .borrow_mut()
                    .insert(name.as_bytes().to_vec(), header(bytes));
            }
        }
    }

    /// Whether the loader finds the class file of `name`.
    pub(crate) fn exists(&self, name: &str) -> bool {
        self.read(name).is_some()
    }

    /// The class file of `name` as the loader has it, before any
    /// transformation.
    pub(crate) fn read(&self, name: &str) -> Option<Vec<u8>> {
        let mut env = self.env.borrow_mut();
        let env: &mut Env<'local> = &mut env;
        let r = env.with_local_frame(8, |env| -> jni::errors::Result<Option<Vec<u8>>> {
            let path = env.new_string(format!("{name}.class"))?;
            let stream = if self.loader.is_null() {
                let cl = env.find_class(jni_str!("java/lang/ClassLoader"))?;
                env.call_static_method(
                    cl,
                    jni_str!("getSystemResourceAsStream"),
                    jni_sig!("(Ljava/lang/String;)Ljava/io/InputStream;"),
                    &[JValue::Object(&path)],
                )?
                .l()?
            } else {
                env.call_method(
                    self.loader,
                    jni_str!("getResourceAsStream"),
                    jni_sig!("(Ljava/lang/String;)Ljava/io/InputStream;"),
                    &[JValue::Object(&path)],
                )?
                .l()?
            };
            if stream.is_null() {
                return Ok(None);
            }
            let bytes = env
                .call_method(&stream, jni_str!("readAllBytes"), jni_sig!("()[B"), &[])?
                .l()?;
            let _ = env.call_method(&stream, jni_str!("close"), jni_sig!("()V"), &[]);
            let bytes = env.cast_local::<JByteArray>(bytes)?;
            Ok(Some(env.convert_byte_array(&bytes)?))
        });
        match r {
            Ok(b) => b,
            Err(_) => {
                env.exception_clear();
                None
            }
        }
    }
}

impl ClassHierarchy for JvmHierarchy<'_, '_> {
    fn class_info(&self, name: &JStr<'_>) -> Option<ClassInfo<'_>> {
        let key = name.as_bytes();
        let cached = self.cache.borrow().get(key).cloned();
        let info = match cached {
            Some(i) => i,
            None => {
                let i = self.read(&name.to_string()).and_then(|b| header(&b));
                self.cache.borrow_mut().insert(key.to_vec(), i.clone());
                i
            }
        };
        let (super_name, is_interface) = info?;
        Some(ClassInfo {
            super_name,
            is_interface,
        })
    }
}
