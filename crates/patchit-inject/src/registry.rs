//! Injection points by name, for specs that come as data.
//!
//! The Rust API builds [`At`]s directly. But specs may also arrive as data:
//! from attribute macros (`at = invoke("...")`), from a config file, or
//! serialized into a mod library and read back by the agent or the jar
//! patcher. [`AtSpec`] is that data form of Mixin's `@At(value, target,
//! args, ordinal, opcode, shift)`, and a [`PointRegistry`] turns it into an
//! [`At`] by looking up a factory for `value`.
//!
//! Register custom points under a namespaced name, e.g. `"mymod:LOOP"`:
//!
//! ```
//! use std::sync::Arc;
//! use patchit_inject::{AtSpec, PointRegistry, point};
//!
//! let mut reg = PointRegistry::with_builtins();
//! reg.register("mymod:FIRST_LINE", |_spec| {
//!     Ok(Arc::new(point::from_fn("first_line", |cx, out| {
//!         out.extend(cx.code.real_insns().next().map(|(i, _)| i));
//!         Ok(())
//!     })))
//! });
//! let at = reg.resolve(&AtSpec::new("mymod:FIRST_LINE")).unwrap();
//! # let _ = at;
//! ```

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::Arc;

use patchit_classfile::Opcode;

use crate::error::{ErrorKind, Result};
use crate::member::MemberRef;
use crate::point::*;

/// The data form of [`At`] (Mixin's `@At`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AtSpec {
    /// Name of the point (`HEAD`, `INVOKE`, `mymod:LOOP`, ...). Case
    /// insensitive.
    pub value: String,
    /// Member or class the point looks for, if any.
    pub target: Option<String>,
    /// Extra named arguments (Mixin's `args = {"key=value"}`).
    pub args: BTreeMap<String, String>,
    pub opcode: Option<Opcode>,
    pub ordinal: Option<usize>,
    pub shift: Shift,
    pub slice_from: Option<Box<AtSpec>>,
    pub slice_to: Option<Box<AtSpec>>,
}

impl AtSpec {
    pub fn new(value: impl Into<String>) -> Self {
        AtSpec {
            value: value.into(),
            ..Default::default()
        }
    }

    pub fn target(mut self, target: impl Into<String>) -> Self {
        self.target = Some(target.into());
        self
    }

    pub fn arg(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.args.insert(key.into(), value.into());
        self
    }

    pub fn opcode(mut self, op: Opcode) -> Self {
        self.opcode = Some(op);
        self
    }

    pub fn ordinal(mut self, n: usize) -> Self {
        self.ordinal = Some(n);
        self
    }

    pub fn shift(mut self, shift: Shift) -> Self {
        self.shift = shift;
        self
    }

    pub fn slice(mut self, from: Option<AtSpec>, to: Option<AtSpec>) -> Self {
        self.slice_from = from.map(Box::new);
        self.slice_to = to.map(Box::new);
        self
    }

    fn bad(&self, reason: impl Into<String>) -> crate::Error {
        ErrorKind::BadPointArgs {
            point: self.value.clone(),
            reason: reason.into(),
        }
        .into()
    }

    /// The `target`, parsed as a member reference; an error if missing.
    pub fn member(&self) -> Result<MemberRef> {
        let t = self
            .target
            .as_deref()
            .ok_or_else(|| self.bad("`target` is required"))?;
        MemberRef::parse(t)
    }

    /// A named argument parsed with `FromStr`.
    pub fn parsed_arg<T: std::str::FromStr>(&self, key: &str) -> Result<Option<T>> {
        self.args
            .get(key)
            .map(|v| {
                v.parse()
                    .map_err(|_| self.bad(format!("cannot parse {key}={v:?}")))
            })
            .transpose()
    }
}

/// The internal name in `com.x.Foo`, `com/x/Foo` or `Lcom/x/Foo;`.
fn class_of(t: &str) -> String {
    let t = t
        .strip_prefix('L')
        .and_then(|t| t.strip_suffix(';'))
        .unwrap_or(t);
    t.replace('.', "/")
}

/// Builds an injection point from its spec.
pub type PointFactory = dyn Fn(&AtSpec) -> Result<Arc<dyn InjectionPoint>> + Send + Sync;

/// Maps point names to factories. See the [module docs](self).
#[derive(Clone, Default)]
pub struct PointRegistry {
    factories: HashMap<String, Arc<PointFactory>>,
}

impl fmt::Debug for PointRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names: Vec<_> = self.factories.keys().collect();
        names.sort();
        f.debug_struct("PointRegistry")
            .field("points", &names)
            .finish()
    }
}

impl PointRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry with the built-in points: `HEAD`, `CTOR_HEAD`, `RETURN`,
    /// `TAIL`, `INVOKE`, `INVOKE_ASSIGN`, `FIELD`, `NEW` (target: a class,
    /// or a constructor `Lcom/x/Foo;<init>(I)V`; or arg `class`),
    /// `ARRAY_GET`, `ARRAY_SET`, `ARRAY_LENGTH` (target: the field that
    /// holds the array; arg `type`: the array's type; both optional),
    /// `INVOKEDYNAMIC` (target optional), `LAMBDA` (target: the functional
    /// interface; arg `method`: what it calls), `CONCAT`,
    /// `CONSTANT`, `LOAD`, `STORE` (args `index`, `type`), `JUMP` and
    /// `OPCODE`.
    pub fn with_builtins() -> Self {
        let mut r = Self::new();
        r.register("HEAD", |_| Ok(Arc::new(Head)));
        r.register("CTOR_HEAD", |_| Ok(Arc::new(CtorHead)));
        r.register("RETURN", |_| Ok(Arc::new(Return)));
        r.register("TAIL", |_| Ok(Arc::new(Tail)));
        r.register("INVOKE", |s| {
            Ok(Arc::new(Invoke {
                target: s.member()?,
                opcode: s.opcode,
            }))
        });
        r.register("INVOKE_ASSIGN", |s| {
            Ok(Arc::new(InvokeAssign(Invoke {
                target: s.member()?,
                opcode: s.opcode,
            })))
        });
        r.register("FIELD", |s| {
            Ok(Arc::new(FieldAccess {
                target: s.member()?,
                opcode: s.opcode,
            }))
        });
        for (name, op) in [
            ("ARRAY_GET", ArrayOp::Get),
            ("ARRAY_SET", ArrayOp::Set),
            ("ARRAY_LENGTH", ArrayOp::Length),
        ] {
            r.register(name, move |s| {
                Ok(Arc::new(ArrayAccess {
                    op,
                    field: s.target.as_ref().map(|_| s.member()).transpose()?,
                    ty: s.args.get("type").cloned(),
                }))
            });
        }
        r.register("NEW", |s| {
            let (class, desc) = match s
                .target
                .as_deref()
                .or(s.args.get("class").map(|c| c.as_str()))
            {
                // A constructor: `Lcom/x/Foo;<init>(I)V` or `Lcom/x/Foo;(I)V`.
                Some(t) if t.contains('(') => {
                    let open = t.find('(').unwrap();
                    let head = t[..open]
                        .trim_end_matches("<init>")
                        .trim_end_matches(['.', '/']);
                    let class = (!head.is_empty()).then(|| class_of(head));
                    (class, Some(t[open..].to_owned()))
                }
                Some(t) => (Some(class_of(t)), None),
                None => (None, None),
            };
            Ok(Arc::new(New { class, desc }))
        });
        r.register("INVOKEDYNAMIC", |s| {
            let target = match s.target {
                Some(_) => s.member()?,
                None => MemberRef::any(),
            };
            Ok(Arc::new(InvokeDynamic { target }))
        });
        r.register("LAMBDA", |s| {
            Ok(Arc::new(Lambda {
                interface: s.target.as_deref().map(class_of),
                method: s
                    .args
                    .get("method")
                    .map(|m| MemberRef::parse(m))
                    .transpose()?,
            }))
        });
        r.register("CONCAT", |_| Ok(Arc::new(Concat)));
        r.register("CONSTANT", |s| {
            let v = if let Some(v) = s.parsed_arg::<i32>("intValue")? {
                ConstValue::Int(v)
            } else if let Some(v) = s.parsed_arg::<i64>("longValue")? {
                ConstValue::Long(v)
            } else if let Some(v) = s.parsed_arg::<f32>("floatValue")? {
                ConstValue::Float(v)
            } else if let Some(v) = s.parsed_arg::<f64>("doubleValue")? {
                ConstValue::Double(v)
            } else if let Some(v) = s.args.get("stringValue") {
                ConstValue::String(v.clone())
            } else if let Some(v) = s.args.get("classValue") {
                ConstValue::Class(v.replace('.', "/"))
            } else if s.parsed_arg::<bool>("nullValue")? == Some(true) {
                ConstValue::Null
            } else {
                return Err(s.bad("one of intValue, longValue, floatValue, doubleValue, stringValue, classValue, nullValue=true is required"));
            };
            Ok(Arc::new(ConstantPoint(v)))
        });
        for (name, op) in [("LOAD", VarOp::Load), ("STORE", VarOp::Store)] {
            r.register(name, move |s| {
                Ok(Arc::new(VarAccess {
                    op,
                    index: s.parsed_arg("index")?,
                    ty: s.args.get("type").cloned(),
                }))
            });
        }
        r.register("JUMP", |s| Ok(Arc::new(jump(s.opcode)?)));
        r.register("OPCODE", |s| {
            let op = s.opcode.ok_or_else(|| s.bad("`opcode` is required"))?;
            Ok(Arc::new(OpcodePoint(vec![op])))
        });
        r
    }

    /// Registers (or replaces) a point factory under `name`.
    pub fn register<F>(&mut self, name: &str, factory: F) -> &mut Self
    where
        F: Fn(&AtSpec) -> Result<Arc<dyn InjectionPoint>> + Send + Sync + 'static,
    {
        self.factories
            .insert(name.to_ascii_uppercase(), Arc::new(factory));
        self
    }

    pub fn contains(&self, name: &str) -> bool {
        self.factories.contains_key(&name.to_ascii_uppercase())
    }

    /// Builds the [`At`] described by `spec`.
    pub fn resolve(&self, spec: &AtSpec) -> Result<At> {
        let f = self
            .factories
            .get(&spec.value.to_ascii_uppercase())
            .ok_or_else(|| ErrorKind::UnknownPoint(spec.value.clone()))?;
        let mut at = At::from_arc(f(spec)?);
        at.shift = spec.shift;
        at.ordinal = spec.ordinal;
        if spec.slice_from.is_some() || spec.slice_to.is_some() {
            at.slice = Some(Box::new(Slice {
                from: spec
                    .slice_from
                    .as_deref()
                    .map(|s| self.resolve(s))
                    .transpose()?,
                to: spec
                    .slice_to
                    .as_deref()
                    .map(|s| self.resolve(s))
                    .transpose()?,
            }));
        }
        Ok(at)
    }
}
