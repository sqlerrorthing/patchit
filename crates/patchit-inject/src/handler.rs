//! Handlers: the code an injector calls from the patched method.
//!
//! An injector usually inserts a call to a *handler* — the body of a mixin
//! method. Where that handler lives depends on the setup, not on the
//! injector, so injectors only say *what* they want to call
//! ([`Handler`] + descriptor) and get back a [`Callee`] to `invokestatic`:
//!
//! * [`Handler::Native`] — Rust code. The transformer declares a `static
//!   native` method for it and reports it in
//!   [`TransformOutput::natives`](crate::TransformOutput); whoever loads the
//!   class binds it with JNI `RegisterNatives`. Where the native method is
//!   declared is decided by [`NativePlacement`]:
//!   * in the target class itself, when members may be added (the class is
//!     being loaded for the first time, or a jar is patched);
//!   * in a generated *bridge class* (`<target>$patchit$Bridge`) when the
//!     class is already loaded and retransformation can only change method
//!     bodies. The bridge is returned in
//!     [`TransformOutput::extra_classes`](crate::TransformOutput) and must be
//!     defined in the target's class loader before the patched code runs.
//! * [`Handler::Static`] — an existing static method (Java code, a helper
//!   in a runtime library, a method another injector generated).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use patchit_classfile::descriptor::method_types;
use patchit_classfile::opcode::array_type;
use patchit_classfile::{AccessFlags, ClassNode, CodeBuilder, Insn, JStr, MethodNode, Opcode};

use crate::error::{ErrorKind, Result};
use crate::local::CapturedLocal;
use crate::runtime::boxing;
use crate::transformer::GeneratedClass;

/// Identifies a Rust handler. The runtime maps ids to function pointers;
/// the jar patcher writes them into its native registration table. Any
/// string unique within the program works, e.g. `"mymod::Hud::on_render"`.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HandlerId(Arc<str>);

impl HandlerId {
    pub fn new(id: impl AsRef<str>) -> Self {
        HandlerId(Arc::from(id.as_ref()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for HandlerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl fmt::Display for HandlerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for HandlerId {
    fn from(s: &str) -> Self {
        HandlerId::new(s)
    }
}

/// What an injector calls. See the [module docs](self).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Handler {
    /// Rust code behind a generated `static native` method.
    Native(HandlerId),
    /// An existing static method. Its descriptor must equal the one the
    /// injector requires.
    Static {
        owner: String,
        name: String,
        desc: String,
        /// Whether `owner` is an interface.
        interface: bool,
    },
}

impl Handler {
    pub fn native(id: impl AsRef<str>) -> Self {
        Handler::Native(HandlerId::new(id))
    }

    pub fn static_method(owner: &str, name: &str, desc: &str) -> Self {
        Handler::Static {
            owner: owner.replace('.', "/"),
            name: name.to_owned(),
            desc: desc.to_owned(),
            interface: false,
        }
    }
}

/// A resolved static method to call.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Callee {
    pub owner: String,
    pub name: String,
    pub desc: String,
    /// The type the injector needs as the result, if the method returns a
    /// wider one: the result is cast.
    pub cast: Option<String>,
    pub interface: bool,
    /// The locals passed as last arguments
    /// ([`Injection::local`](crate::Injection::local)).
    pub locals: Vec<CapturedLocal>,
}

impl Callee {
    /// Emits loads of [`locals`](Self::locals), then `invokestatic` of this
    /// method, then stores of the locals the handler may change. The other
    /// arguments must be on the stack; the result is left there.
    pub fn emit(&self, b: &mut CodeBuilder<'_, '_>) {
        let mut cells = Cells::default();
        cells.create(b, &self.locals);
        for l in &self.locals {
            cells.load(b, l);
        }
        self.invoke(b);
        cells.store(b);
    }

    /// Only the `invokestatic` and the cast of its result.
    pub(crate) fn invoke(&self, b: &mut CodeBuilder<'_, '_>) {
        b.emit(Insn::Method {
            op: Opcode::Invokestatic,
            owner: JStr::from(self.owner.clone()),
            name: JStr::from(self.name.clone()),
            desc: JStr::from(self.desc.clone()),
            interface: self.interface,
        });
        if let Some(ty) = &self.cast {
            boxing::unbox_value(b, ty);
        }
    }

    /// The descriptor with the result the injector needs.
    pub(crate) fn cast_desc(&self) -> Option<String> {
        let end = self.desc.find(')')?;
        Some(format!("{}{}", &self.desc[..=end], self.cast.as_ref()?))
    }
}

/// Whether a handler written with the type `given` can take or return a
/// value of type `actual`: the same type, or `Object` (or `Object[]`) for a
/// class (or an array of objects) without a binding.
pub(crate) fn stands_for(given: &[u8], actual: &[u8]) -> bool {
    const OBJECT: &[u8] = b"Ljava/lang/Object;";
    let reference = |t: &[u8]| matches!(t.first(), Some(b'L' | b'['));
    given == actual
        || given == OBJECT && reference(actual)
        || given.strip_prefix(b"[") == Some(OBJECT)
            && actual.strip_prefix(b"[").is_some_and(reference)
}

/// [`stands_for`], for each parameter and the result.
pub(crate) fn desc_stands_for(given: &str, actual: &str) -> bool {
    let (Ok((p, r)), Ok((q, s))) = (
        method_types(given.as_bytes()),
        method_types(actual.as_bytes()),
    ) else {
        return false;
    };
    p.len() == q.len() && p.iter().zip(&q).all(|(p, q)| stands_for(p, q)) && stands_for(r, s)
}

/// The cast that a result of a method `given` needs where one of `actual`
/// is wanted.
fn result_cast(given: &str, actual: &str) -> Option<String> {
    let ret = |d: &str| d[d.find(')').map_or(0, |i| i + 1)..].to_owned();
    Some(ret(actual)).filter(|r| *r != ret(given))
}

/// The arrays of one element in which handlers get the locals they may
/// change.
#[derive(Debug, Default)]
pub(crate) struct Cells(Vec<(CapturedLocal, u16)>);

impl Cells {
    fn find(&self, l: &CapturedLocal) -> Option<u16> {
        let (_, cell) = self.0.iter().find(|(c, _)| c == l)?;
        Some(*cell)
    }

    /// Emits the creation of the cells of `locals` that do not exist yet.
    pub fn create(&mut self, b: &mut CodeBuilder<'_, '_>, locals: &[CapturedLocal]) {
        for l in locals {
            if !l.mutable || self.find(l).is_some() {
                continue;
            }
            // T[] cell = {local};
            let (new, _, store) = element_insns(&l.ty);
            let cell = b.new_local(l.param());
            b.iconst(1).emit(new).astore(cell);
            b.aload(cell).iconst(0).load(&l.ty, l.slot);
            b.emit(Insn::Simple(store));
            self.0.push((l.clone(), cell));
        }
    }

    /// Pushes what a handler gets for `l`: its cell or its value.
    pub fn load(&self, b: &mut CodeBuilder<'_, '_>, l: &CapturedLocal) {
        match self.find(l) {
            Some(cell) => b.aload(cell),
            None => b.load(&l.ty, l.slot),
        };
    }

    /// Emits stores of the cells into their locals.
    pub fn store(&self, b: &mut CodeBuilder<'_, '_>) {
        for (l, cell) in &self.0 {
            // local = (T) cell[0];
            let (_, load, _) = element_insns(&l.ty);
            b.aload(*cell).iconst(0).emit(Insn::Simple(load));
            if load == Opcode::Aaload {
                boxing::unbox_value(b, &l.ty);
            }
            b.store(&l.ty, l.slot);
        }
    }
}

/// How to create an array for elements of type `ty` (`Object[]` for
/// references), and to load and store them.
fn element_insns(ty: &str) -> (Insn<'static>, Opcode, Opcode) {
    use Opcode::*;
    let (kind, load, store) = match ty {
        "Z" => (array_type::BOOLEAN, Baload, Bastore),
        "B" => (array_type::BYTE, Baload, Bastore),
        "C" => (array_type::CHAR, Caload, Castore),
        "S" => (array_type::SHORT, Saload, Sastore),
        "I" => (array_type::INT, Iaload, Iastore),
        "J" => (array_type::LONG, Laload, Lastore),
        "F" => (array_type::FLOAT, Faload, Fastore),
        "D" => (array_type::DOUBLE, Daload, Dastore),
        _ => {
            let new = Insn::Type(Anewarray, "java/lang/Object".into());
            return (new, Aaload, Aastore);
        }
    };
    (Insn::Int(Newarray, kind), load, store)
}

/// Where native methods for [`Handler::Native`] are declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativePlacement {
    /// In the target class when members may be added and the target is not
    /// an interface, in the bridge class otherwise.
    #[default]
    Auto,
    /// Always in the target class (fails when members may not be added).
    Target,
    /// Always in the bridge class.
    Bridge,
}

/// A native method the loader of the class must bind (JNI
/// `RegisterNatives`) to the Rust function behind `handler`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativeMethod {
    /// Internal name of the declaring class (the target or its bridge).
    pub class: String,
    pub name: String,
    pub desc: String,
    pub handler: HandlerId,
}

/// Collects native methods while one class is transformed.
#[derive(Debug)]
pub(crate) struct HandlerSink {
    target: String,
    in_target: bool,
    bridge_name: String,
    natives: Vec<NativeMethod>,
    /// Generated methods for the bridge class.
    helpers: Vec<MethodNode<'static>>,
    by_key: HashMap<(HandlerId, String), usize>,
    used_names: HashSet<String>,
    /// Declared descriptors of the handlers ([`crate::Patch::native`]).
    pub expected: HashMap<HandlerId, String>,
}

impl HandlerSink {
    pub fn new(
        class: &ClassNode<'_>,
        placement: NativePlacement,
        can_add_members: bool,
        bridge_suffix: &str,
    ) -> Self {
        let is_interface = class.access.contains(AccessFlags::INTERFACE);
        let in_target = match placement {
            NativePlacement::Auto => can_add_members && !is_interface,
            NativePlacement::Target => true,
            NativePlacement::Bridge => false,
        };
        HandlerSink {
            target: class.name.to_string(),
            in_target,
            bridge_name: format!("{}{}", class.name, bridge_suffix),
            natives: Vec::new(),
            helpers: Vec::new(),
            by_key: HashMap::new(),
            used_names: class.methods.iter().map(|m| m.name.to_string()).collect(),
            expected: HashMap::new(),
        }
    }

    pub fn resolve(
        &mut self,
        class: &mut ClassNode<'_>,
        handler: &Handler,
        desc: &str,
    ) -> Result<Callee> {
        match handler {
            Handler::Static {
                owner,
                name,
                desc: hdesc,
                interface,
            } => {
                if !desc_stands_for(hdesc, desc) {
                    return Err(ErrorKind::Unsupported(format!(
                        "handler {owner}.{name}{hdesc} must have descriptor {desc}"
                    ))
                    .into());
                }
                Ok(Callee {
                    owner: owner.clone(),
                    name: name.clone(),
                    desc: hdesc.clone(),
                    cast: result_cast(hdesc, desc),
                    interface: *interface,
                    locals: Vec::new(),
                })
            }
            Handler::Native(id) => {
                // The method is declared as the handler is written.
                let declared = self.expected.get(id).map_or(desc, |d| d).to_owned();
                if !desc_stands_for(&declared, desc) {
                    return Err(ErrorKind::HandlerMismatch {
                        handler: id.to_string(),
                        found: declared,
                        required: desc.to_owned(),
                    }
                    .into());
                }
                let cast = result_cast(&declared, desc);
                let key = (id.clone(), declared.clone());
                if let Some(&i) = self.by_key.get(&key) {
                    return Ok(Callee {
                        cast,
                        ..self.callee(i)
                    });
                }
                let name = self.unique_name(&format!("patchit${id}"));
                let owner = if self.in_target {
                    class.methods.push(MethodNode::new(
                        AccessFlags::PRIVATE
                            | AccessFlags::STATIC
                            | AccessFlags::NATIVE
                            | AccessFlags::SYNTHETIC,
                        JStr::from(name.clone()),
                        JStr::from(declared.clone()),
                    ));
                    self.target.clone()
                } else {
                    self.bridge_name.clone()
                };
                self.natives.push(NativeMethod {
                    class: owner,
                    name,
                    desc: declared,
                    handler: id.clone(),
                });
                self.by_key.insert(key, self.natives.len() - 1);
                Ok(Callee {
                    cast,
                    ..self.callee(self.natives.len() - 1)
                })
            }
        }
    }

    fn callee(&self, i: usize) -> Callee {
        let n = &self.natives[i];
        Callee {
            owner: n.class.clone(),
            name: n.name.clone(),
            desc: n.desc.clone(),
            cast: None,
            interface: false,
            locals: Vec::new(),
        }
    }

    /// See [`InjectContext::helper`](crate::InjectContext).
    pub fn helper(
        &mut self,
        class: &mut ClassNode<'_>,
        name: &str,
        desc: &str,
        body: impl FnOnce(&mut CodeBuilder<'_, 'static>),
    ) -> Result<Callee> {
        let name = self.unique_name(name);
        let (owner, access) = if self.in_target {
            (&self.target, AccessFlags::PRIVATE)
        } else {
            (&self.bridge_name, AccessFlags::PUBLIC)
        };
        let mut m = MethodNode::new(
            access | AccessFlags::STATIC | AccessFlags::SYNTHETIC,
            JStr::from(name.clone()),
            JStr::from(desc.to_owned()),
        );
        body(&mut m.builder());
        m.compute_maxs()?;
        let owner = owner.clone();
        if self.in_target {
            class.methods.push(m);
        } else {
            self.helpers.push(m);
        }
        Ok(Callee {
            owner,
            name,
            desc: desc.to_owned(),
            cast: None,
            interface: false,
            locals: Vec::new(),
        })
    }

    fn unique_name(&mut self, wanted: &str) -> String {
        let base: String = wanted
            .chars()
            .map(|c| match c {
                '_' | '$' => c,
                c if c.is_ascii_alphanumeric() => c,
                _ => '_',
            })
            .collect();
        let mut name = base.clone();
        let mut n = 1;
        while !self.used_names.insert(name.clone()) {
            name = format!("{base}${n}");
            n += 1;
        }
        name
    }

    /// The natives and, if any method went there, the bridge class.
    pub fn finish(self, major_version: u16) -> Result<(Vec<NativeMethod>, Option<GeneratedClass>)> {
        let in_bridge: Vec<_> = self
            .natives
            .iter()
            .filter(|n| n.class == self.bridge_name)
            .collect();
        let bridge = if in_bridge.is_empty() && self.helpers.is_empty() {
            None
        } else {
            let mut node = ClassNode::new(
                JStr::from(self.bridge_name.clone()),
                Some("java/lang/Object".into()),
            );
            node.major_version = major_version.max(49);
            node.access = AccessFlags::PUBLIC
                | AccessFlags::FINAL
                | AccessFlags::SUPER
                | AccessFlags::SYNTHETIC;
            for n in in_bridge {
                node.add_abstract_method(
                    AccessFlags::PUBLIC
                        | AccessFlags::STATIC
                        | AccessFlags::NATIVE
                        | AccessFlags::SYNTHETIC,
                    JStr::from(n.name.clone()),
                    JStr::from(n.desc.clone()),
                );
            }
            node.methods.extend(self.helpers);
            Some(GeneratedClass {
                name: self.bridge_name.clone(),
                bytes: node.to_bytes()?,
            })
        };
        Ok((self.natives, bridge))
    }
}
