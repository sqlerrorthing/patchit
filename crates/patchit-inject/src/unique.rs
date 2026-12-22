//! Unique fields: fields a patch adds to its target class (Mixin's
//! `@Unique` on a field).
//!
//! A [`UniqueField`] has a name, a type and a mandatory initial value
//! ([`FieldInit`]). When the class may get new members
//! ([`TransformEnv::can_add_members`](crate::TransformEnv)), the transformer
//! adds the field and initializes it in every constructor that calls
//! `super(...)` — right after that call, before the rest of the
//! constructor and before code injected at `CTOR_HEAD`. Constructors that
//! delegate to `this(...)` are left alone: the constructor they call does
//! it. A `static` field gets its value when the class is initialized, before
//! the class's own static initializers run.
//!
//! An already loaded class cannot get fields (`RetransformClasses` only
//! changes method bodies). Then the field is *not* added and its name is
//! listed in [`TransformOutput::skipped_fields`](crate::TransformOutput);
//! the rest of the patch is applied as usual. Whoever reads the field must
//! then keep the value elsewhere — the `patchit` runtime keeps such values
//! in a side table keyed by the instance and computes the initial value on
//! first access.
//!
//! ```
//! use patchit_classfile::{AccessFlags as A, ClassBuilder, Hierarchy};
//! use patchit_inject::{FieldInit, Patch, TransformEnv, Transformer, UniqueField};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let original = ClassBuilder::new("demo/Game")
//!     .default_constructor()
//!     .to_bytes(&Hierarchy::new())?;
//! let mut t = Transformer::new();
//! t.add(Patch::new("mymod::GameMixin").target("demo/Game").unique(
//!     UniqueField::new("kills", "I", FieldInit::constant(3)),
//! ));
//! let out = t.transform(&original, &TransformEnv::define(&Hierarchy::new()))?.unwrap();
//! assert_eq!(out.added_fields, ["kills:I"]);
//!
//! let out = t.transform(&original, &TransformEnv::retransform(&Hierarchy::new()))?.unwrap();
//! assert_eq!(out.skipped_fields, ["kills:I"]);
//! # Ok(()) }
//! ```

use patchit_classfile::{AccessFlags, ClassNode, Constant, FieldNode, Insn, JStr, Opcode};

use crate::error::{ErrorKind, Result};
use crate::handler::{Handler, HandlerSink};

/// How a unique field gets its initial value.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldInit {
    /// The JVM's default (`0`, `false`, `null`): no code is added.
    JvmDefault,
    /// A constant: `Int` for `int`, `short`, `byte`, `char` and `boolean`
    /// fields, `Long`, `Float`, `Double`, or `String` for a `String` (or
    /// `Object`, `CharSequence`) field.
    Constant(Constant<'static>),
    /// The value returned by a static method `(Ljava/lang/Object;)T`,
    /// called with the new instance (already past `super(...)`) or, for a
    /// static field, `null`, where `T` is the field's descriptor. A [`Handler::Native`] gets a `static
    /// native` method like any other handler.
    Handler(Handler),
}

impl FieldInit {
    /// A constant from a Rust number or string (`3`, `2.5f64`, `"text"`).
    pub fn constant(c: impl Into<Constant<'static>>) -> Self {
        FieldInit::Constant(c.into())
    }

    /// The descriptor of an initializer method for a field of type `desc`.
    pub fn handler_desc(desc: &str) -> String {
        format!("(Ljava/lang/Object;){desc}")
    }
}

/// A field added to the target class. See the [module docs](self).
#[derive(Debug, Clone, PartialEq)]
pub struct UniqueField {
    pub name: String,
    /// Field descriptor (`I`, `Ljava/lang/String;`, ...).
    pub desc: String,
    /// Default: `private`.
    pub access: AccessFlags,
    pub init: FieldInit,
}

impl UniqueField {
    pub fn new(name: impl Into<String>, desc: impl Into<String>, init: FieldInit) -> Self {
        UniqueField {
            name: name.into(),
            desc: desc.into(),
            access: AccessFlags::PRIVATE,
            init,
        }
    }

    pub fn access(mut self, access: AccessFlags) -> Self {
        self.access = access;
        self
    }

    /// `name:desc`, as used in diagnostics and in
    /// [`TransformOutput`](crate::TransformOutput).
    pub fn key(&self) -> String {
        format!("{}:{}", self.name, self.desc)
    }

    fn check(&self) -> Result<()> {
        let d = self.desc.as_bytes();
        let ok = match d.first() {
            Some(b'Z' | b'B' | b'C' | b'S' | b'I' | b'J' | b'F' | b'D') => d.len() == 1,
            Some(b'L') => d.len() > 2 && d.ends_with(b";"),
            Some(b'[') => d.len() > 1,
            _ => false,
        };
        if !ok {
            return Err(ErrorKind::Unsupported(format!(
                "unique field {}: bad descriptor {:?}",
                self.name, self.desc
            ))
            .into());
        }
        if let FieldInit::Constant(c) = &self.init {
            let fits = matches!(
                (c, d[0]),
                (Constant::Int(_), b'Z' | b'B' | b'C' | b'S' | b'I')
                    | (Constant::Long(_), b'J')
                    | (Constant::Float(_), b'F')
                    | (Constant::Double(_), b'D')
            ) || matches!(c, Constant::String(_))
                && matches!(
                    self.desc.as_str(),
                    "Ljava/lang/String;" | "Ljava/lang/Object;" | "Ljava/lang/CharSequence;"
                );
            if !fits {
                return Err(ErrorKind::Unsupported(format!(
                    "unique field {}: constant {c:?} does not fit type {}",
                    self.name, self.desc
                ))
                .into());
            }
        }
        Ok(())
    }
}

/// Checks the fields of all patches against the class: valid types and
/// constants, no clash with an existing field. Done in both modes, so that
/// a field kept elsewhere on retransformation never aliases a field the
/// class has.
pub(crate) fn check_fields(class: &ClassNode<'_>, fields: &[&UniqueField]) -> Result<()> {
    if fields.is_empty() {
        return Ok(());
    }
    if class.access.contains(AccessFlags::INTERFACE) {
        return Err(ErrorKind::Unsupported("an interface cannot get unique fields".into()).into());
    }
    for (i, f) in fields.iter().enumerate() {
        f.check()?;
        if class.fields.iter().any(|g| g.name == f.name.as_str())
            || fields[..i].iter().any(|g| g.name == f.name)
        {
            return Err(ErrorKind::Unsupported(format!(
                "unique field {}: the class already has a field with this name \
                 (choose another name)",
                f.name
            ))
            .into());
        }
    }
    Ok(())
}

/// Adds the fields of all patches to `class` and initializes them in the
/// constructors. Returns the indices of the methods it changed.
pub(crate) fn add_fields(
    class: &mut ClassNode<'_>,
    fields: &[&UniqueField],
    sink: &mut HandlerSink,
) -> Result<Vec<usize>> {
    check_fields(class, fields)?;
    if fields.is_empty() {
        return Ok(Vec::new());
    }

    // The code that sets the instance fields, emitted once per constructor,
    // and the static ones.
    let owner = class.name.to_string();
    let mut init: Vec<Insn<'static>> = Vec::new();
    let mut static_init: Vec<Insn<'static>> = Vec::new();
    for f in fields {
        let is_static = f.access.contains(AccessFlags::STATIC);
        let value: Vec<Insn<'static>> = match &f.init {
            FieldInit::JvmDefault => continue,
            FieldInit::Constant(c) => vec![push_constant(c)],
            FieldInit::Handler(h) => {
                let desc = FieldInit::handler_desc(&f.desc);
                let callee = sink.resolve(class, h, &desc)?;
                vec![
                    if is_static {
                        Insn::Simple(Opcode::AconstNull)
                    } else {
                        Insn::Var(Opcode::Aload, 0)
                    },
                    Insn::Method {
                        op: Opcode::Invokestatic,
                        owner: JStr::from(callee.owner),
                        name: JStr::from(callee.name),
                        desc: JStr::from(callee.desc),
                        interface: callee.interface,
                    },
                ]
            }
        };
        let (init, op) = if is_static {
            (&mut static_init, Opcode::Putstatic)
        } else {
            init.push(Insn::Var(Opcode::Aload, 0));
            (&mut init, Opcode::Putfield)
        };
        init.extend(value);
        init.push(Insn::Field {
            op,
            owner: JStr::from(owner.clone()),
            name: JStr::from(f.name.clone()),
            desc: JStr::from(f.desc.clone()),
        });
    }

    for f in fields {
        class.fields.push(FieldNode {
            access: f.access,
            name: JStr::from(f.name.clone()),
            desc: JStr::from(f.desc.clone()),
            signature: None,
            constant_value: None,
            attributes: Vec::new(),
        });
    }

    let mut touched = Vec::new();
    if !static_init.is_empty() {
        let clinit = class.methods.iter().position(|m| m.name == "<clinit>");
        let mi = clinit.unwrap_or_else(|| {
            class.add_method(AccessFlags::STATIC, "<clinit>", "()V", |c| {
                c.return_();
            });
            class.methods.len() - 1
        });
        if let Some(code) = class.methods[mi].code.as_mut() {
            code.insns.splice(0..0, static_init);
            touched.push(mi);
        }
    }
    if init.is_empty() {
        return Ok(touched);
    }
    for (mi, m) in class.methods.iter_mut().enumerate() {
        if m.name != "<init>" {
            continue;
        }
        let Some(code) = m.code.as_mut() else {
            continue;
        };
        let Some((at, delegates)) = super_call(code, &owner) else {
            return Err(ErrorKind::Unsupported(format!(
                "constructor {}{} calls no super or this constructor",
                m.name, m.desc
            ))
            .into());
        };
        if delegates {
            continue;
        }
        code.insns.splice(at..at, init.iter().cloned());
        touched.push(mi);
    }
    Ok(touched)
}

/// The index right after the constructor's `super(...)` / `this(...)`
/// call, and whether it is `this(...)`.
fn super_call(code: &patchit_classfile::Code<'_>, owner: &str) -> Option<(usize, bool)> {
    let mut pending_new = 0usize;
    for (i, insn) in code.real_insns() {
        match insn {
            Insn::Type(Opcode::New, _) => pending_new += 1,
            Insn::Method {
                op: Opcode::Invokespecial,
                name,
                owner: o,
                ..
            } if *name == "<init>" => {
                if pending_new == 0 {
                    return Some((i + 1, *o == owner));
                }
                pending_new -= 1;
            }
            _ => {}
        }
    }
    None
}

fn push_constant(c: &Constant<'static>) -> Insn<'static> {
    match *c {
        Constant::Int(v) => match v {
            -1..=5 => Insn::Simple(Opcode::from_u8((Opcode::Iconst0 as i32 + v) as u8).unwrap()),
            -128..=127 => Insn::Int(Opcode::Bipush, v),
            -32768..=32767 => Insn::Int(Opcode::Sipush, v),
            _ => Insn::Ldc(Constant::Int(v)),
        },
        Constant::Long(0) => Insn::Simple(Opcode::Lconst0),
        Constant::Long(1) => Insn::Simple(Opcode::Lconst1),
        _ => Insn::Ldc(c.clone()),
    }
}
