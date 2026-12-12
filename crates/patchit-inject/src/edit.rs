//! Direct, hand-written patches: find points with [`At`] and emit code with
//! [`CodeBuilder`], without patches, handlers or a [`Transformer`].
//!
//! [`Transformer`](crate::Transformer) is the machinery for Mixin-style
//! patches written as data. When you just want to change a class in Rust —
//! a quick fix, a test, a tool — [`ClassEditor`] is shorter:
//!
//! ```
//! use patchit_classfile::{AccessFlags as A, ClassBuilder, Hierarchy};
//! use patchit_inject::{At, edit::ClassEditor};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let bytes = ClassBuilder::new("demo/Game")
//! #     .method(A::PUBLIC | A::STATIC, "score", "(I)I", |c| {
//! #         c.iload(0).invokestatic("java/lang/Math", "abs", "(I)I").ireturn();
//! #     })
//! #     .to_bytes(&Hierarchy::new())?;
//! let mut editor = ClassEditor::parse(&bytes)?;
//! editor
//!     .method("score(I)I")?
//!     // if (x == 42) return -1;
//!     .before(At::head(), |c| {
//!         let go_on = c.new_label();
//!         c.iload(0).iconst(42).if_icmpne(go_on).iconst(-1).ireturn().place(go_on);
//!     })?
//!     // Math.abs(x) -> Math.max(x, 0)
//!     .replace(At::invoke("Ljava/lang/Math;abs(I)I")?, |c, _call| {
//!         c.iconst(0).invokestatic("java/lang/Math", "max", "(II)I");
//!     })?
//!     // double the result before every return
//!     .before(At::return_(), |c| {
//!         c.iconst(2).imul();
//!     })?;
//! let patched: Vec<u8> = editor.finish(&Hierarchy::new())?;
//! # let _ = patched; Ok(()) }
//! ```
//!
//! Every edit resolves its point against the method as it is at that
//! moment, so later edits see the code inserted by earlier ones. Edits fail
//! with [`ErrorKind::NotEnoughTargets`] when the point matches nothing;
//! check with [`MethodEditor::find`] first if a match is optional.
//!
//! [`ClassEditor::finish`] recomputes frames and maxs only for the methods
//! that were edited or added, so untouched methods are written back as they
//! were and the class hierarchy is consulted only for the edited code.

use std::collections::BTreeSet;

use patchit_classfile::{
    AccessFlags, ClassHierarchy, ClassNode, Code, CodeBuilder, FieldNode, Insn, JStr, MethodNode,
    hierarchy::{Chain, Hierarchy},
};

use crate::error::{Error, ErrorKind, Location, Result};
use crate::member::MemberRef;
use crate::point::{At, PointContext};

/// A class being patched by hand. See the [module docs](self).
#[derive(Debug, Clone)]
pub struct ClassEditor<'a> {
    class: ClassNode<'a>,
    /// Indices of methods whose code changed.
    touched: BTreeSet<usize>,
    /// Members on creation, when new ones are forbidden.
    frozen: Option<BTreeSet<(Vec<u8>, Vec<u8>)>>,
}

fn members(class: &ClassNode<'_>) -> BTreeSet<(Vec<u8>, Vec<u8>)> {
    let f = class
        .fields
        .iter()
        .map(|f| (f.name.as_bytes().to_vec(), f.desc.as_bytes().to_vec()));
    let m = class
        .methods
        .iter()
        .map(|m| (m.name.as_bytes().to_vec(), m.desc.as_bytes().to_vec()));
    f.chain(m).collect()
}

impl<'a> ClassEditor<'a> {
    /// Parses a class file. Strings keep borrowing `bytes`.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        Ok(Self::new(ClassNode::parse(bytes)?))
    }

    pub fn new(class: ClassNode<'a>) -> Self {
        ClassEditor {
            class,
            touched: BTreeSet::new(),
            frozen: None,
        }
    }

    /// Forbids adding fields and methods: [`finish`](Self::finish) fails
    /// with [`ErrorKind::SchemaChange`] if any were added. Use it for
    /// classes that are already loaded (JVMTI `RetransformClasses` only
    /// allows changing method bodies).
    pub fn retransform(mut self) -> Self {
        self.frozen = Some(members(&self.class));
        self
    }

    /// The class being edited.
    pub fn class(&self) -> &ClassNode<'a> {
        &self.class
    }

    /// Direct access to the class. Code changed this way is not tracked:
    /// call [`touch`](Self::touch) for methods whose code you change.
    pub fn class_mut(&mut self) -> &mut ClassNode<'a> {
        &mut self.class
    }

    /// Marks a method (by index) as changed, so its frames get recomputed.
    pub fn touch(&mut self, method_index: usize) -> &mut Self {
        self.touched.insert(method_index);
        self
    }

    fn location(&self, method: Option<String>) -> Location {
        Location {
            class: self.class.name.to_string(),
            method,
            ..Default::default()
        }
    }

    /// The only method matching `target` (`"name"`, `"name(I)V"`,
    /// `"name(I)"` for any return type; see [`MemberRef`]).
    pub fn method(&mut self, target: &str) -> Result<MethodEditor<'_, 'a>> {
        let r = MemberRef::parse(target)?;
        let found: Vec<usize> = (0..self.class.methods.len())
            .filter(|&i| r.matches_method(&self.class.methods[i]))
            .collect();
        let loc = self.location(Some(target.to_owned()));
        match found[..] {
            [i] => Ok(MethodEditor {
                editor: self,
                index: i,
            }),
            [] => Err(Error::new(ErrorKind::NotEnoughTargets {
                required: 1,
                found: 0,
            })
            .fill(&loc)),
            _ => Err(Error::new(ErrorKind::TooManyTargets {
                allowed: 1,
                found: found.len(),
            })
            .fill(&loc)),
        }
    }

    /// Runs `f` on every method matching `target`; returns how many there
    /// were.
    pub fn methods(
        &mut self,
        target: &str,
        mut f: impl FnMut(&mut MethodEditor<'_, 'a>) -> Result<()>,
    ) -> Result<usize> {
        let r = MemberRef::parse(target)?;
        let found: Vec<usize> = (0..self.class.methods.len())
            .filter(|&i| r.matches_method(&self.class.methods[i]))
            .collect();
        for &i in &found {
            f(&mut MethodEditor {
                editor: self,
                index: i,
            })?;
        }
        Ok(found.len())
    }

    /// Adds a field.
    pub fn add_field(
        &mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
    ) -> &mut FieldNode<'a> {
        self.class.add_field(access, name, desc)
    }

    /// Adds a method whose body `body` emits; returns an editor for it.
    pub fn add_method(
        &mut self,
        access: AccessFlags,
        name: impl Into<JStr<'a>>,
        desc: impl Into<JStr<'a>>,
        body: impl FnOnce(&mut CodeBuilder<'_, 'a>),
    ) -> MethodEditor<'_, 'a> {
        self.class.add_method(access, name, desc, body);
        let index = self.class.methods.len() - 1;
        self.touched.insert(index);
        MethodEditor {
            editor: self,
            index,
        }
    }

    /// Computes frames and maxs of the edited methods and returns the tree.
    pub fn into_node(mut self, hierarchy: &dyn ClassHierarchy) -> Result<ClassNode<'a>> {
        let loc = self.location(None);
        if let Some(before) = &self.frozen {
            let after = members(&self.class);
            if let Some((name, desc)) = after.symmetric_difference(before).next() {
                return Err(Error::new(ErrorKind::SchemaChange(format!(
                    "{} {}",
                    JStr::from_mutf8(name),
                    JStr::from_mutf8(desc)
                )))
                .fill(&loc));
            }
        }
        let mut this = Hierarchy::new();
        this.add_node(&self.class);
        let h = Chain(&this, hierarchy);
        let name = self.class.name.clone();
        let old = self.class.major_version < 50;
        for &i in &self.touched {
            let m = &mut self.class.methods[i];
            let r = if old {
                m.compute_maxs()
            } else {
                m.compute_frames(&name, &h)
            };
            r.map_err(|e| {
                Error::from(e).fill(&Location {
                    method: Some(format!("{}{}", m.name, m.desc)),
                    ..loc.clone()
                })
            })?;
        }
        Ok(self.class)
    }

    /// Computes frames and maxs of the edited methods and writes the class.
    pub fn finish(self, hierarchy: &dyn ClassHierarchy) -> Result<Vec<u8>> {
        let loc = self.location(None);
        self.into_node(hierarchy)?
            .to_bytes()
            .map_err(|e| Error::from(e).fill(&loc))
    }
}

/// One method of a [`ClassEditor`].
#[derive(Debug)]
pub struct MethodEditor<'e, 'a> {
    editor: &'e mut ClassEditor<'a>,
    index: usize,
}

impl<'a> MethodEditor<'_, 'a> {
    /// The method.
    pub fn node(&self) -> &MethodNode<'a> {
        &self.editor.class.methods[self.index]
    }

    /// Index of the method in [`ClassNode::methods`].
    pub fn index(&self) -> usize {
        self.index
    }

    /// The method's code, for edits the other methods don't cover. The
    /// method counts as changed.
    pub fn code(&mut self) -> Result<&mut Code<'a>> {
        let loc = self.location();
        self.editor.touched.insert(self.index);
        self.editor.class.methods[self.index]
            .code
            .as_mut()
            .ok_or_else(|| {
                Error::new(ErrorKind::Unsupported("method has no code".into())).fill(&loc)
            })
    }

    fn location(&self) -> Location {
        let m = self.node();
        self.editor.location(Some(format!("{}{}", m.name, m.desc)))
    }

    /// Indices in [`Code::insns`] that `at` selects (possibly none).
    pub fn find(&self, at: &At) -> Result<Vec<usize>> {
        let class = &self.editor.class;
        let method = &class.methods[self.index];
        let Some(code) = &method.code else {
            return Ok(Vec::new());
        };
        at.resolve(&PointContext {
            class,
            method,
            code,
        })
        .map_err(|e| e.fill(&self.location()))
    }

    /// Like [`find`](Self::find), but at least one match is required.
    fn find_some(&self, at: &At) -> Result<Vec<usize>> {
        let found = self.find(at)?;
        if found.is_empty() {
            return Err(Error::new(ErrorKind::NotEnoughTargets {
                required: 1,
                found: 0,
            })
            .fill(&self.location()));
        }
        Ok(found)
    }

    /// Inserts code right before every instruction `at` selects. Jumps to
    /// that instruction run the inserted code too.
    pub fn before(
        &mut self,
        at: At,
        mut f: impl FnMut(&mut CodeBuilder<'_, 'a>),
    ) -> Result<&mut Self> {
        let found = self.find_some(&at)?;
        let code = self.code()?;
        for &i in found.iter().rev() {
            f(&mut code.builder_at(i));
        }
        Ok(self)
    }

    /// Inserts code right after every instruction `at` selects.
    pub fn after(
        &mut self,
        at: At,
        mut f: impl FnMut(&mut CodeBuilder<'_, 'a>),
    ) -> Result<&mut Self> {
        let found = self.find_some(&at)?;
        let code = self.code()?;
        for &i in found.iter().rev() {
            f(&mut code.builder_at(i + 1));
        }
        Ok(self)
    }

    /// Replaces every instruction `at` selects with the code `f` emits.
    /// `f` gets the removed instruction, so it can re-emit it to wrap the
    /// original, e.g. `c.emit(call)`. The replacement must leave the stack
    /// as the original did.
    pub fn replace(
        &mut self,
        at: At,
        mut f: impl FnMut(&mut CodeBuilder<'_, 'a>, Insn<'a>),
    ) -> Result<&mut Self> {
        let found = self.find_some(&at)?;
        let loc = self.location();
        let code = self.code()?;
        if let Some(&i) = found.iter().find(|&&i| code.insns[i].is_pseudo()) {
            return Err(Error::new(ErrorKind::UnsupportedTarget {
                injector: "replace".into(),
                insn: format!("{:?}", code.insns[i]),
            })
            .fill(&loc));
        }
        for &i in found.iter().rev() {
            let original = code.insns.remove(i);
            f(&mut code.builder_at(i), original);
        }
        Ok(self)
    }

    /// Removes every instruction `at` selects. The stack must stay
    /// balanced, so this is mostly useful for instructions without stack
    /// effect, or together with [`before`](Self::before).
    pub fn remove(&mut self, at: At) -> Result<&mut Self> {
        self.replace(at, |_, _| {})
    }

    /// Replaces the whole body (Mixin's `@Overwrite`).
    pub fn overwrite(&mut self, f: impl FnOnce(&mut CodeBuilder<'_, 'a>)) -> Result<&mut Self> {
        let m = &mut self.editor.class.methods[self.index];
        m.code = Some(Code::new());
        f(&mut m.builder());
        self.editor.touched.insert(self.index);
        Ok(self)
    }
}
