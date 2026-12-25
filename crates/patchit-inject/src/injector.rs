//! Injectors: *what* is done at the injection points (Mixin's `@Inject`,
//! `@Redirect`, ...).
//!
//! The transformer finds the points of an injection in a target method and
//! hands them to its [`Injector`] as [`InsnHandle`]s, together with an
//! [`InjectContext`] that gives access to the class, the method and the
//! helpers injectors share: inserting code around a point, replacing the
//! instruction at a point, calling a [`Handler`], and emitting extra
//! classes.

use std::collections::{HashMap, HashSet};
use std::fmt;

use patchit_classfile::descriptor::method_types;
use patchit_classfile::{
    AccessFlags, ClassHierarchy, ClassNode, Code, CodeBuilder, Insn, Label, MethodNode,
};

use crate::error::{ErrorKind, Location, Result};
use crate::foreign::Bound;
use crate::handler::{Callee, Handler, HandlerSink};
use crate::injectors::Replacement;
use crate::local::{CapturedLocal, LocalSelector, Slots};
use crate::transformer::GeneratedClass;

/// Modifies a target method at the instructions selected by the injection
/// points. Implement it to add a new kind of injection.
///
/// `inject` is called once per target method with all points found in it
/// (in code order); if the injection captures locals, once per group of
/// points where they are in the same slots. All points of all injections of one patch are found
/// before any of them injects, so injections of the same patch never see
/// each other's code; patches with lower priority see the code of patches
/// with higher priority, like in Mixin.
///
/// Injectors must leave the method valid: frames and `max_stack`/
/// `max_locals` are recomputed by the transformer, but the code must still
/// type-check.
pub trait Injector: fmt::Debug + Send + Sync {
    /// Short name used in error messages (`"inject"`, `"redirect"`, ...).
    fn name(&self) -> &str;

    fn inject<'a>(&self, cx: &mut InjectContext<'_, 'a>, targets: &[InsnHandle]) -> Result<()>;

    /// Whether the injected code loads the target instance. The transformer
    /// then rejects points of a constructor before its `super(...)` call,
    /// where the instance is uninitialized and the JVM would refuse to load
    /// the class.
    fn uses_this(&self) -> bool {
        false
    }

    /// Whether the injector works with the operands of its targets, so that
    /// each must be one instruction that takes them all.
    fn takes_operands(&self) -> bool {
        false
    }
}

/// A stable reference to a point in a method body.
///
/// It is a label placed right before the target instruction, so it stays
/// valid while code is inserted elsewhere. Code inserted with
/// [`InjectContext::before`] goes right before the label (in insertion
/// order), so later injections at the same point run after earlier ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InsnHandle(pub(crate) Label);

impl InsnHandle {
    /// The anchor label. It is placed in the code and may be used as a jump
    /// target ("right before the target instruction, after injected code").
    pub fn label(self) -> Label {
        self.0
    }
}

/// Per-method bookkeeping of anchor labels.
#[derive(Debug, Default)]
pub(crate) struct Anchors {
    pub labels: HashSet<Label>,
    pub replaced: HashSet<Label>,
    /// Anchor -> the label right after its target instruction, before
    /// which [`InjectContext::after`] inserts.
    pub after: HashMap<Label, Label>,
    /// Handlers that take the place of operations once all patches are
    /// applied, by the anchor of the operation.
    pub replacements: Vec<(Label, Replacement)>,
    /// Calls of other tools' handlers whose place original instructions have
    /// taken until all patches are applied.
    pub substitutes: Vec<(Label, Bound)>,
    /// Local variable slots from this one on were added by other tools.
    pub local_limit: Option<u16>,
    /// The body was replaced, nothing original is left.
    pub overwritten: bool,
}

impl Anchors {
    /// Index of the target element of `h`: the first after its anchor that
    /// is not an anchor itself.
    pub fn index(&self, code: &Code<'_>, h: InsnHandle) -> usize {
        let mut i = code
            .label_position(h.0)
            .expect("injection anchor was removed from the code")
            + 1;
        while let Some(Insn::Label(l)) = code.insns.get(i) {
            if !self.labels.contains(l) {
                break;
            }
            i += 1;
        }
        i
    }

    /// Anchors the element at `index`, reusing an anchor already there.
    pub fn anchor(&mut self, code: &mut Code<'_>, index: usize) -> InsnHandle {
        if let Some(Insn::Label(l)) = code.insns.get(index) {
            if self.labels.contains(l) {
                return InsnHandle(*l);
            }
        }
        if let Some(Insn::Label(l)) = index.checked_sub(1).and_then(|i| code.insns.get(i)) {
            if self.labels.contains(l) {
                return InsnHandle(*l);
            }
        }
        let l = code.new_label();
        code.insns.insert(index, Insn::Label(l));
        self.labels.insert(l);
        InsnHandle(l)
    }
}

/// Shared state of one class transformation.
#[derive(Debug)]
pub(crate) struct Shared {
    pub sink: HandlerSink,
    pub extra: Vec<GeneratedClass>,
    pub warnings: Vec<String>,
    pub can_add_members: bool,
    pub runtime: std::collections::BTreeSet<String>,
}

/// What an [`Injector`] works with. See the [module docs](self).
#[derive(Debug)]
pub struct InjectContext<'c, 'a> {
    pub(crate) class: &'c mut ClassNode<'a>,
    pub(crate) method: usize,
    pub(crate) anchors: &'c mut Anchors,
    pub(crate) shared: &'c mut Shared,
    pub(crate) location: &'c Location,
    pub(crate) this_type: Option<&'c str>,
    pub(crate) hierarchy: DynHierarchy<'c>,
    /// The captured locals, the same for all points of this call.
    pub(crate) locals: Vec<CapturedLocal>,
}

#[derive(Clone, Copy)]
pub(crate) struct DynHierarchy<'c>(pub &'c dyn ClassHierarchy);

impl fmt::Debug for DynHierarchy<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClassHierarchy")
    }
}

/// The slot `selector` picks at the anchor `h` of `method`, whose target is
/// at index `at`.
pub(crate) fn local_slot<'a>(
    class: &ClassNode<'a>,
    method: &MethodNode<'a>,
    hierarchy: &dyn ClassHierarchy,
    selector: &LocalSelector,
    (h, at): (InsnHandle, usize),
    limit: Option<u16>,
    read_only: bool,
) -> Result<u16> {
    let code = method.code.as_ref().expect("target method has code");
    // Methods the analysis cannot follow (`jsr`) only have the debug table.
    let slots = method
        .locals_at(h.0, &class.name, hierarchy)
        .ok()
        .flatten()
        .map(|types| Slots {
            types,
            hierarchy,
            limit,
        });
    selector.resolve_with(method, code, at, slots.as_ref(), read_only)
}

impl<'c, 'a> InjectContext<'c, 'a> {
    pub fn class(&self) -> &ClassNode<'a> {
        self.class
    }

    /// The whole class, e.g. to add members. Adding or changing fields and
    /// methods fails the transformation when
    /// [`can_add_members`](Self::can_add_members) is false. Do not remove
    /// methods.
    pub fn class_mut(&mut self) -> &mut ClassNode<'a> {
        self.class
    }

    pub fn method(&self) -> &MethodNode<'a> {
        &self.class.methods[self.method]
    }

    pub fn method_mut(&mut self) -> &mut MethodNode<'a> {
        &mut self.class.methods[self.method]
    }

    pub fn code(&self) -> &Code<'a> {
        self.method().code.as_ref().expect("target method has code")
    }

    pub fn code_mut(&mut self) -> &mut Code<'a> {
        self.method_mut()
            .code
            .as_mut()
            .expect("target method has code")
    }

    /// Whether new fields and methods may be added to the class (false
    /// when retransforming an already loaded class).
    pub fn can_add_members(&self) -> bool {
        self.shared.can_add_members
    }

    pub fn is_static(&self) -> bool {
        self.method().access.contains(AccessFlags::STATIC)
    }

    /// Parameter types and return type of the target method.
    pub fn signature(&self) -> Result<(Vec<String>, String)> {
        let desc = self.method().desc.to_string();
        let (params, ret) = method_types(desc.as_bytes())?;
        let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        Ok((params.into_iter().map(s).collect(), s(ret)))
    }

    /// The type handlers take the target instance as (`Lcom/x/Foo;`): the
    /// target class, or [`Patch::this_type`](crate::Patch::this_type).
    pub fn class_type(&self) -> String {
        match self.this_type {
            Some(t) => format!("L{t};"),
            None => format!("L{};", self.class.name),
        }
    }

    /// Where the current injection is applied, for error messages.
    pub fn location(&self) -> &Location {
        self.location
    }

    /// Records a warning that ends up in the transform report.
    pub fn warn(&mut self, message: impl fmt::Display) {
        let w = format!("{}: {message}", self.location);
        self.shared.warnings.push(w);
    }

    /// Adds a class to define together with the patched one (in the same
    /// class loader, before the patched code runs).
    pub fn define_class(&mut self, class: GeneratedClass) {
        self.shared.extra.push(class);
    }

    fn anchor_pos(&self, h: InsnHandle) -> usize {
        self.code()
            .label_position(h.0)
            .expect("injection anchor was removed from the code")
    }

    /// Records that the patched class uses a runtime class (see
    /// [`crate::runtime`]).
    pub fn require_runtime(&mut self, name: &str) {
        self.shared.runtime.insert(name.to_owned());
    }

    /// Replaces the whole method body with the code `body` emits: clears
    /// instructions, exception handlers, local variable debug info and raw
    /// `Code` attributes. Anchors of other injections into this method stay
    /// at the start of the new body, so run overwrites first (lower
    /// [`order`](crate::Injection::order)).
    pub fn replace_body(&mut self, body: impl FnOnce(&mut CodeBuilder<'_, 'a>)) {
        let anchors: Vec<Label> = self
            .anchors
            .labels
            .iter()
            .chain(self.anchors.after.values())
            .copied()
            .collect();
        self.anchors.replacements.clear();
        self.anchors.substitutes.clear();
        self.anchors.overwritten = true;
        let code = self.code_mut();
        code.insns
            .retain(|i| matches!(i, Insn::Label(l) if anchors.contains(l)));
        code.try_catch_blocks.clear();
        code.local_variables.clear();
        code.attributes.clear();
        let mut b = code.builder();
        body(&mut b);
    }

    /// Index in [`Code::insns`] of the target element of `h`.
    pub fn index(&self, h: InsnHandle) -> usize {
        self.anchors.index(self.code(), h)
    }

    /// The target element of `h` (`None` only if a handle points past the
    /// end of the code).
    pub fn insn(&self, h: InsnHandle) -> Option<&Insn<'a>> {
        self.code().insns.get(self.index(h))
    }

    /// A builder that inserts code right before the target of `h`, after
    /// code that earlier injections inserted there.
    pub fn before(&mut self, h: InsnHandle) -> CodeBuilder<'_, 'a> {
        let at = self.anchor_pos(h);
        self.code_mut().builder_at(at)
    }

    /// A builder that inserts code right after the target of `h`, after
    /// code that earlier injections inserted there (so values flow through
    /// them in order), and before any label that follows the target.
    pub fn after(&mut self, h: InsnHandle) -> CodeBuilder<'_, 'a> {
        let end = match self.anchors.after.get(&h.0) {
            Some(&l) => l,
            None => {
                let at = (self.index(h) + 1).min(self.code().insns.len());
                let code = self.code_mut();
                let l = code.new_label();
                code.insns.insert(at, Insn::Label(l));
                self.anchors.after.insert(h.0, l);
                l
            }
        };
        let at = self
            .code()
            .label_position(end)
            .expect("injection anchor was removed from the code");
        self.code_mut().builder_at(at)
    }

    /// A handle for the element at `index` of [`Code::insns`], e.g. an
    /// instruction an injector found by looking around its target. Reuses
    /// the anchor already there, if any.
    pub fn handle_at(&mut self, index: usize) -> InsnHandle {
        let m = self.method;
        let code = self.class.methods[m]
            .code
            .as_mut()
            .expect("target method has code");
        self.anchors.anchor(code, index)
    }

    /// Removes the target instruction of `h` and returns a builder in its
    /// place. Fails if another injection already replaced it.
    pub fn replace(&mut self, h: InsnHandle) -> Result<CodeBuilder<'_, 'a>> {
        if !self.anchors.replaced.insert(h.0) {
            return Err(ErrorKind::Conflict.into());
        }
        let at = self.index(h);
        let code = self.code_mut();
        if at < code.insns.len() {
            code.insns.remove(at);
        }
        Ok(code.builder_at(at))
    }

    /// Resolves a handler with the given descriptor to a static method to
    /// call, declaring a native method for it if needed.
    ///
    /// Captured locals ([`Injection::local`](crate::Injection::local)) are
    /// added to the descriptor here and loaded by [`Callee::emit`], so
    /// injectors need not care about them.
    pub fn handler(&mut self, handler: &Handler, desc: &str) -> Result<Callee> {
        if self.locals.is_empty() {
            return self.shared.sink.resolve(self.class, handler, desc);
        }
        let close = desc.find(')').unwrap_or(desc.len());
        let locals: String = self.locals.iter().map(CapturedLocal::param).collect();
        let desc = format!("{}{locals}{}", &desc[..close], &desc[close..]);
        let mut callee = self.shared.sink.resolve(self.class, handler, &desc)?;
        callee.locals.clone_from(&self.locals);
        Ok(callee)
    }

    /// Generates a static method for the injected code, in the class or,
    /// where that may not get members, in its bridge class. `name` is made
    /// unique. The body may only use what the bridge can access.
    pub(crate) fn helper(
        &mut self,
        name: &str,
        desc: &str,
        body: impl FnOnce(&mut CodeBuilder<'_, 'static>),
    ) -> Result<Callee> {
        self.shared.sink.helper(self.class, name, desc, body)
    }

    /// The slot of the local variable `selector` picks right before the
    /// target of `h`. Checks that it holds a value of the type there.
    pub fn local(&self, h: InsnHandle, selector: &LocalSelector) -> Result<u16> {
        local_slot(
            self.class,
            self.method(),
            self.hierarchy.0,
            selector,
            (h, self.index(h)),
            self.anchors.local_limit,
            false,
        )
    }

    /// Plans loads of `this` (if the method is not static and
    /// `with_this`) and, if `with_args`, of all parameters, in order. Emit
    /// them with [`Loads::emit`] into a builder from [`before`](Self::before)
    /// and friends.
    pub fn this_and_args(&self, with_this: bool, with_args: bool) -> Result<Loads> {
        let mut loads = Loads::default();
        let mut var = 0u16;
        if !self.is_static() {
            if with_this {
                loads.push(self.class_type(), 0);
            }
            var = 1;
        }
        if with_args {
            let (params, _) = self.signature()?;
            for p in params {
                let size = patchit_classfile::descriptor::type_size(p.as_bytes());
                loads.push(p, var);
                var += size;
            }
        }
        Ok(loads)
    }
}

/// A list of local variable loads, see [`InjectContext::this_and_args`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loads {
    /// Concatenated field types of the loaded values, e.g. `Lcom/x/Foo;IJ`:
    /// the parameter part of a handler descriptor.
    pub desc: String,
    /// `(type, local index)` of each load.
    pub vars: Vec<(String, u16)>,
}

impl Loads {
    pub fn push(&mut self, ty: String, var: u16) {
        self.desc.push_str(&ty);
        self.vars.push((ty, var));
    }

    pub fn emit(&self, b: &mut CodeBuilder<'_, '_>) {
        for (ty, var) in &self.vars {
            b.load(ty, *var);
        }
    }
}
