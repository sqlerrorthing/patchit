//! Members a class keeps after its patches are gone.
//!
//! The JVM lets a loaded class change its method bodies only. A class
//! patched while it was loaded has members of its own from then on: natives
//! of the handlers, unique fields. Whoever redefines it, also after
//! [`unhook`](super::unhook), must hand the JVM a class file with exactly
//! these members.
//!
//! For each class, the list is kept in a system property, so that it
//! outlives the library: patchit started again later, usually from a new
//! build of the mod, can then patch the class again.

use jni::objects::{JObject, JString};
use jni::sys::jclass;
use jni::{Env, JValue, jni_sig, jni_str};
use patchit_classfile::{AccessFlags, ClassNode, FieldNode, JStr, MethodNode};

use super::sys::Jvmti;
use crate::error::{Error, Result};

/// A member the class file has to have, or an own field of the class with
/// other access flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Extra {
    pub field: bool,
    pub access: u16,
    pub name: String,
    pub desc: String,
}

impl Extra {
    pub fn same(&self, o: &Extra) -> bool {
        self.field == o.field && self.name == o.name && self.desc == o.desc
    }

    fn line(&self) -> String {
        let kind = if self.field { 'f' } else { 'm' };
        format!("{kind}\t{}\t{}\t{}", self.access, self.name, self.desc)
    }

    fn parse(line: &str) -> Option<Extra> {
        let (kind, rest) = line.split_once('\t')?;
        let (access, rest) = rest.split_once('\t')?;
        let (name, desc) = rest.split_once('\t')?;
        Some(Extra {
            field: kind == "f",
            access: access.parse().ok()?,
            name: name.to_owned(),
            desc: desc.to_owned(),
        })
    }
}

/// What the patched class file has and the original does not.
pub(super) fn diff(original: &[u8], patched: &[u8]) -> Result<Vec<Extra>> {
    let (old, new) = (parse(original)?, parse(patched)?);
    let mut out = Vec::new();
    for f in &new.fields {
        let own = old
            .fields
            .iter()
            .find(|g| g.name == f.name && g.desc == f.desc);
        if own.is_none_or(|g| g.access != f.access) {
            out.push(Extra {
                field: true,
                access: f.access.bits(),
                name: f.name.to_string(),
                desc: f.desc.to_string(),
            });
        }
    }
    for m in &new.methods {
        let own = old
            .methods
            .iter()
            .any(|n| n.name == m.name && n.desc == m.desc);
        if !own {
            out.push(Extra {
                field: false,
                access: m.access.bits(),
                name: m.name.to_string(),
                desc: m.desc.to_string(),
            });
        }
    }
    Ok(out)
}

fn parse(bytes: &[u8]) -> Result<ClassNode<'_>> {
    ClassNode::parse(bytes).map_err(|e| patchit_inject::Error::from(e).into())
}

/// Gives the class file `bytes` the members `extras`. Bodies of methods
/// come from `patched` if it is given: calls that are still running can
/// need them. `order` is the order of the loaded class's fields.
pub(super) fn keep(
    bytes: &[u8],
    extras: &[Extra],
    patched: Option<&[u8]>,
    order: &[(String, String)],
) -> Result<Vec<u8>> {
    let mut class = parse(bytes)?;
    let patched = patched.map(parse).transpose()?;
    if let Some(p) = &patched {
        class.access = p.access;
        class.interfaces = p.interfaces.clone();
    }
    for e in extras {
        let access = AccessFlags::from_bits_retain(e.access);
        if e.field {
            let own = class
                .fields
                .iter_mut()
                .find(|f| f.name == e.name.as_str() && f.desc == e.desc.as_str());
            match own {
                Some(f) => f.access = access,
                None => class.fields.push(FieldNode {
                    access,
                    name: JStr::from(e.name.clone()),
                    desc: JStr::from(e.desc.clone()),
                    signature: None,
                    constant_value: None,
                    attributes: Vec::new(),
                }),
            }
            continue;
        }
        if class.method(&e.name, &e.desc).is_some() {
            continue;
        }
        let mut m = MethodNode::new(
            access,
            JStr::from(e.name.clone()),
            JStr::from(e.desc.clone()),
        );
        if e.name == "<clinit>" {
            m.builder().return_();
        } else if !access.intersects(AccessFlags::NATIVE | AccessFlags::ABSTRACT) {
            match patched.as_ref().and_then(|p| p.method(&e.name, &e.desc)) {
                Some(p) => m.code = p.code.clone(),
                // Nothing calls it any more.
                None => {
                    m.builder().aconst_null().athrow();
                }
            }
            if let Some(code) = &mut m.code {
                // Raw attributes point into the other class's pool.
                code.attributes.clear();
            }
        }
        if m.code.as_ref().is_some_and(|c| c.max_stack == 0) {
            m.compute_maxs().map_err(patchit_inject::Error::from)?;
        }
        class.methods.push(m);
    }
    class.fields.sort_by_key(|f| {
        order
            .iter()
            .position(|(n, d)| f.name == n.as_str() && f.desc == d.as_str())
            .unwrap_or(usize::MAX)
    });
    class
        .to_bytes()
        .map_err(|e| patchit_inject::Error::from(e).into())
}

/// The system property for a class of a loader.
fn property(env: &mut Env<'_>, loader: &JObject<'_>, class: &str) -> Result<String> {
    let id = env
        .call_static_method(
            jni_str!("java/lang/System"),
            jni_str!("identityHashCode"),
            jni_sig!("(Ljava/lang/Object;)I"),
            &[JValue::Object(loader)],
        )?
        .i()?;
    Ok(format!("patchit.kept.{class}@{id:x}"))
}

fn get_property(env: &mut Env<'_>, key: &str) -> Result<Option<String>> {
    env.with_local_frame(4, |env| {
        let key = env.new_string(key)?;
        let v = env
            .call_static_method(
                jni_str!("java/lang/System"),
                jni_str!("getProperty"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[JValue::Object(&key)],
            )?
            .l()?;
        if v.is_null() {
            return Ok(None);
        }
        Ok(Some(env.cast_local::<JString>(v)?.to_string()))
    })
}

fn set_property(env: &mut Env<'_>, key: &str, value: &str) -> Result<()> {
    env.with_local_frame(4, |env| {
        let key = env.new_string(key)?;
        let v = env.new_string(value)?;
        env.call_static_method(
            jni_str!("java/lang/System"),
            jni_str!("setProperty"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;"),
            &[JValue::Object(&key), JValue::Object(&v)],
        )?;
        Ok(())
    })
}

const BRIDGES: &str = "patchit.bridges";

/// The highest number of a bridge class made by agents that are gone.
pub(super) fn bridges(env: &mut Env<'_>) -> Result<usize> {
    let n = get_property(env, BRIDGES)?;
    Ok(n.and_then(|n| n.parse().ok()).unwrap_or(0))
}

pub(super) fn set_bridges(env: &mut Env<'_>, n: usize) -> Result<()> {
    set_property(env, BRIDGES, &n.to_string())
}

fn get(env: &mut Env<'_>, key: &str) -> Result<Vec<Extra>> {
    let v = get_property(env, key)?.unwrap_or_default();
    Ok(v.lines().filter_map(Extra::parse).collect())
}

/// The members `class` still has from patches of agents that are gone.
pub(super) fn read(
    env: &mut Env<'_>,
    jvmti: &Jvmti,
    class: jclass,
    loader: &JObject<'_>,
    name: &str,
) -> Result<Vec<Extra>> {
    let key = property(env, loader, name)?;
    let mut extras = get(env, &key)?;
    if extras.is_empty() {
        return Ok(extras);
    }
    // An identity hash is not unique: check the class itself.
    let err = |e| Error::msg(format!("reading the members of {name}: {e}"));
    let fields = jvmti.class_fields(class).map_err(err)?;
    let methods = jvmti.class_methods(class).map_err(err)?;
    extras.retain(|e| {
        let members = if e.field { &fields } else { &methods };
        members.iter().any(|(n, d)| *n == e.name && *d == e.desc)
    });
    Ok(extras)
}

/// Records members for [`read`], in addition to earlier ones.
pub(super) fn write(
    env: &mut Env<'_>,
    loader: &JObject<'_>,
    name: &str,
    extras: &[Extra],
) -> Result<()> {
    if extras.is_empty() {
        return Ok(());
    }
    let key = property(env, loader, name)?;
    let mut all = get(env, &key)?;
    all.retain(|e| !extras.iter().any(|x| x.same(e)));
    all.extend(extras.iter().cloned());
    let text: Vec<String> = all.iter().map(Extra::line).collect();
    set_property(env, &key, &text.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use patchit_classfile::{ClassBuilder, Hierarchy};

    #[test]
    fn keeps_members_and_original_bodies() {
        let original = ClassBuilder::new("a/B")
            .field(AccessFlags::PRIVATE | AccessFlags::FINAL, "own", "I")
            .method(AccessFlags::PUBLIC | AccessFlags::STATIC, "f", "()I", |c| {
                c.iconst(1).ireturn();
            })
            .to_bytes(&Hierarchy::new())
            .unwrap();
        let mut p = ClassNode::parse(&original).unwrap();
        p.fields[0].access = AccessFlags::PRIVATE;
        p.fields.insert(
            0,
            FieldNode {
                access: AccessFlags::STATIC,
                name: "added".into(),
                desc: "J".into(),
                signature: None,
                constant_value: None,
                attributes: Vec::new(),
            },
        );
        p.method_mut("f", "()I").unwrap().code = None;
        p.method_mut("f", "()I")
            .unwrap()
            .builder()
            .iconst(2)
            .ireturn();
        let st = AccessFlags::STATIC;
        p.add_abstract_method(st | AccessFlags::NATIVE, "n", "()V");
        p.add_method(st, "helper", "()I", |c| {
            c.iconst(3).ireturn();
        });
        p.add_method(st, "<clinit>", "()V", |c| {
            c.invokestatic("a/B", "n", "()V").return_();
        });
        for m in &mut p.methods {
            m.compute_maxs().unwrap();
        }
        let patched = p.to_bytes().unwrap();

        let extras = diff(&original, &patched).unwrap();
        assert_eq!(extras.len(), 5);
        let lines: Vec<_> = extras.iter().map(Extra::line).collect();
        let back: Vec<_> = lines.iter().filter_map(|l| Extra::parse(l)).collect();
        assert_eq!(back, extras);

        let order = [
            ("added".to_owned(), "J".to_owned()),
            ("own".to_owned(), "I".to_owned()),
        ];
        let kept = keep(&original, &extras, Some(&patched), &order).unwrap();
        assert!(diff(&kept, &patched).unwrap().is_empty());
        let (k, o) = (parse(&kept).unwrap(), parse(&original).unwrap());
        assert_eq!(k.fields[0].name, "added");
        assert_eq!(k.method("f", "()I"), o.method("f", "()I"));
        assert_eq!(k.method("helper", "()I"), p.method("helper", "()I"));
        let clinit = k.method("<clinit>", "()V").unwrap().code.as_ref().unwrap();
        assert_eq!(clinit.real_insns().count(), 1);
        // Without the patched class.
        keep(&original, &extras, None, &order).unwrap();
    }
}
