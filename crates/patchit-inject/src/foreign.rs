//! Methods that other tools have already changed, above all the original
//! Mixin with MixinExtras.
//!
//! Such a tool patches a class before the JVM defines it, so patches made
//! here see its result: calls may be replaced by calls of its handlers, and
//! code for its `CallbackInfo` adds returns, constants and jumps that shift
//! ordinals. A [`Reference`] finds points in the method as it was before,
//! and tells where its instructions are now.
//!
//! The original comes from [`TransformEnv::original`](crate::TransformEnv).
//! Without it, only the code around a `CallbackInfo` is told apart.

use std::collections::{HashMap, HashSet};

use patchit_classfile::descriptor::method_types;
use patchit_classfile::{
    AccessFlags, ClassNode, Code, CodeBuilder, Insn, JStr, Label, MethodNode, Opcode,
};

use crate::error::Result;
use crate::injector::{Anchors, InsnHandle};
use crate::injectors::{Operation, constructor_call, operation, push_method_handle};
use crate::point::{ArrayOp, At, PointContext, Shift};
use crate::runtime::{OPERATION, boxing};

const MERGED: &str = "Lorg/spongepowered/asm/mixin/transformer/meta/MixinMerged;";
const CALLBACKS: [&str; 4] = [
    "org/spongepowered/asm/mixin/injection/callback/CallbackInfo",
    "org/spongepowered/asm/mixin/injection/callback/CallbackInfoReturnable",
    crate::runtime::CALLBACK_INFO,
    crate::runtime::CALLBACK_INFO_RETURNABLE,
];
/// What MixinExtras' `@WrapMethod` names the method it moves the body to.
const WRAPPED: &str = "$mixinextras$wrapped";
/// Methods that differ in more than this many instructions are not compared.
const MAX_EDITS: usize = 4000;

fn is_callback(owner: &JStr<'_>) -> bool {
    CALLBACKS.iter().any(|c| *owner == **c)
}

/// The mixin that `MixinMerged` names on a method, if it is there.
fn merged_by(class: &ClassNode<'_>, method: &MethodNode<'_>) -> Option<String> {
    let pool = class.original_pool()?;
    let a = method
        .attributes
        .iter()
        .find(|a| a.name == "RuntimeVisibleAnnotations")?;
    let mut r = Bytes(&a.data);
    for _ in 0..r.u16()? {
        let merged = pool.utf8(r.u16()?).ok()? == MERGED;
        let mut mixin = None;
        for _ in 0..r.u16()? {
            let name = pool.utf8(r.u16()?).ok()?;
            let value = r.value()?;
            if name == "mixin" {
                mixin = value.and_then(|i| pool.utf8(i).ok());
            }
        }
        if merged {
            return Some(mixin.map_or_else(|| "a mixin".to_owned(), |m| m.to_string()));
        }
    }
    None
}

/// Reads annotations.
struct Bytes<'d>(&'d [u8]);

impl Bytes<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    /// Skips an element value; the index of the constant if it is one.
    fn value(&mut self) -> Option<Option<u16>> {
        match self.u8()? {
            b'e' => {
                self.u16()?;
                self.u16()?;
            }
            b'@' => {
                self.u16()?;
                for _ in 0..self.u16()? {
                    self.u16()?;
                    self.value()?;
                }
            }
            b'[' => {
                for _ in 0..self.u16()? {
                    self.value()?;
                }
            }
            _ => return Some(Some(self.u16()?)),
        }
        Some(None)
    }
}

/// What is known about a class changed by others.
pub(crate) struct Foreign<'o> {
    original: Option<ClassNode<'o>>,
    /// Methods others added or replaced, by name and descriptor, and the
    /// mixin they come from if known.
    methods: HashMap<(String, String), Option<String>>,
}

fn key(m: &MethodNode<'_>) -> (String, String) {
    (m.name.to_string(), m.desc.to_string())
}

impl<'o> Foreign<'o> {
    /// `original`: the class file before others changed it.
    pub fn new(class: &ClassNode<'_>, original: Option<&'o [u8]>) -> Self {
        let original = original
            .and_then(|b| ClassNode::parse(b).ok())
            .filter(|o| o.name == class.name);
        let known: Option<HashSet<_>> = original
            .as_ref()
            .map(|o| o.methods.iter().map(key).collect());
        let methods = class
            .methods
            .iter()
            .filter_map(|m| {
                let k = key(m);
                let mixin = merged_by(class, m);
                let added = known.as_ref().is_some_and(|o| !o.contains(&k));
                (added || mixin.is_some()).then_some((k, mixin))
            })
            .collect();
        Foreign { original, methods }
    }

    fn added(&self, m: &MethodNode<'_>) -> bool {
        match &self.original {
            Some(o) => !o
                .methods
                .iter()
                .any(|x| x.name == m.name && x.desc == m.desc),
            None => self.methods.contains_key(&key(m)),
        }
    }

    /// Leaves out of the methods a selector found those that others added,
    /// unless it found nothing else, and follows bodies that were moved.
    pub fn select(&self, class: &ClassNode<'_>, mut found: Vec<usize>) -> Vec<usize> {
        if self.methods.is_empty() {
            return found;
        }
        if found.iter().any(|&i| !self.added(&class.methods[i])) {
            found.retain(|&i| !self.added(&class.methods[i]));
        }
        for i in &mut found {
            *i = self.body_of(class, *i);
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The method that has the original body of the method `index`: another
    /// one if MixinExtras wrapped the whole method.
    fn body_of(&self, class: &ClassNode<'_>, index: usize) -> usize {
        let m = &class.methods[index];
        let prefix = format!("{}{WRAPPED}", m.name);
        let moved = class.methods.iter().enumerate().filter(|(_, x)| {
            x.desc == m.desc
                && x.name.as_bytes().starts_with(prefix.as_bytes())
                && x.access.contains(AccessFlags::STATIC) == m.access.contains(AccessFlags::STATIC)
        });
        // Wrapped twice, the inner wrapper was moved too.
        let is_wrapper = |x: &MethodNode<'_>| {
            x.code.as_ref().is_some_and(|c| {
                c.insns.iter().any(|i| {
                    matches!(i, Insn::Method { name, .. }
                        if name.as_bytes().starts_with(b"wrapMethod$"))
                })
            })
        };
        moved
            .min_by_key(|(_, x)| is_wrapper(x))
            .map_or(index, |(i, _)| i)
    }

    /// Compares the method `index` with the original. `None` if nobody
    /// changed it. Puts labels into the code, which become `anchors`.
    pub fn reference(
        &self,
        class: &mut ClassNode<'_>,
        index: usize,
        anchors: &mut Anchors,
        warnings: &mut Vec<String>,
    ) -> Option<Reference<'o>> {
        let m = &class.methods[index];
        let code = m.code.as_ref()?;
        let (name, desc) = key(m);
        let name = name.split(WRAPPED).next().unwrap_or_default();
        let glue = self.glue(&class.name, code);
        let original = self
            .original
            .as_ref()
            .and_then(|o| o.method(name, &desc))
            .filter(|o| o.code.is_some());

        let Some(original) = original else {
            return self.without_original(class, index, glue, anchors);
        };
        if let Some(mixin) = self.methods.get(&key(m)).filter(|_| !self.added(m)) {
            warnings.push(format!(
                "{}.{name}{desc} was overwritten by {}: points are looked up in the new code",
                class.name,
                mixin.as_deref().unwrap_or("someone else")
            ));
            return None;
        }

        let old: Vec<(usize, &Insn<'o>)> = original.code.as_ref()?.real_insns().collect();
        let new: Vec<(usize, &Insn<'_>)> = code.real_insns().collect();
        if old.len() == new.len() && old.iter().zip(&new).all(|(a, b)| same(a.1, b.1)) {
            return None;
        }
        let candidates: Vec<(usize, &Insn<'_>)> = new
            .iter()
            .filter(|(i, _)| !glue.contains(i))
            .copied()
            .collect();
        let places = self.places(&class.name, original, &old, &candidates);
        let kept = places.iter().filter(|p| p.is_some()).count();
        if kept * 2 < old.len() {
            warnings.push(format!(
                "{}.{name}{desc} was rewritten by someone else: points are looked up in the new \
                 code",
                class.name
            ));
            return None;
        }

        let mut method = original.clone();
        let code = method.code.as_mut()?;
        let limit = code.max_locals;
        // An element of its own for the very start.
        let start = code.new_label();
        code.insns.insert(0, Insn::Label(start));
        let mut spots: Vec<Option<Place>> = vec![None; code.insns.len()];
        for ((i, _), p) in old.iter().zip(places) {
            spots[i + 1] = p;
        }
        let mixins = self.callers(class, index);
        let m = &mut class.methods[index];
        Some(Reference::new(
            method,
            spots,
            glue,
            Some(limit),
            mixins,
            m.code.as_mut()?,
            anchors,
        ))
    }

    /// The code without what belongs to a `CallbackInfo` stands for the
    /// original.
    fn without_original(
        &self,
        class: &mut ClassNode<'_>,
        index: usize,
        glue: HashSet<usize>,
        anchors: &mut Anchors,
    ) -> Option<Reference<'o>> {
        if glue.is_empty() {
            return None;
        }
        let m = &class.methods[index];
        let mut method = MethodNode::new(
            m.access,
            m.name.clone().into_owned(),
            m.desc.clone().into_owned(),
        );
        let mut code = m.code.clone()?.into_owned();
        let start = code.new_label();
        let mut insns = vec![Insn::Label(start)];
        let mut spots = vec![None];
        for (index, insn) in std::mem::take(&mut code.insns).into_iter().enumerate() {
            if glue.contains(&index) {
                continue;
            }
            spots.push((!insn.is_pseudo()).then_some(Place {
                index,
                substitute: None,
            }));
            insns.push(insn);
        }
        code.insns = insns;
        method.code = Some(code);
        let mixins = self.callers(class, index);
        Some(Reference::new(
            method,
            spots,
            glue,
            None,
            mixins,
            class.methods[index].code.as_mut()?,
            anchors,
        ))
    }

    /// The mixins whose handlers the method calls.
    fn callers(&self, class: &ClassNode<'_>, index: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let code = class.methods[index].code.iter();
        for insn in code.flat_map(|c| &c.insns) {
            if let Some(Some(mixin)) = self.callee(&class.name, insn) {
                if !out.contains(mixin) {
                    out.push(mixin.clone());
                }
            }
        }
        out
    }

    /// Whether `insn` calls a method others added to the class; the mixin
    /// it is from.
    fn callee(&self, class: &JStr<'_>, insn: &Insn<'_>) -> Option<&Option<String>> {
        let Insn::Method {
            owner, name, desc, ..
        } = insn
        else {
            return None;
        };
        if self.methods.is_empty() || *owner != *class {
            return None;
        }
        self.methods.get(&(name.to_string(), desc.to_string()))
    }

    /// Indices of the instructions that create a `CallbackInfo`, pass it to
    /// a handler and return if it was cancelled.
    fn glue(&self, class: &JStr<'_>, code: &Code<'_>) -> HashSet<usize> {
        let real: Vec<(usize, &Insn<'_>)> = code.real_insns().collect();
        let mut glue = vec![false; real.len()];
        let position = |l: Label| {
            let at = code.label_position(l)?;
            Some(real.partition_point(|(i, _)| *i < at))
        };
        // `ifeq L; ..return; L:` at `k`: the end.
        let early_return = |k: usize| {
            let Some((_, Insn::Jump(Opcode::Ifeq, l))) = real.get(k) else {
                return None;
            };
            let end = position(*l).filter(|&e| e > k + 1 && e <= k + 6)?;
            crate::point::is_return(real[end - 1].1).then_some(end)
        };
        for k in 0..real.len() {
            match real[k].1 {
                Insn::Type(Opcode::New, t) if is_callback(t) => {
                    let Some(end) = (k..real.len().min(k + 12)).find(|&j| {
                        matches!(real[j].1, Insn::Method { owner, name, .. }
                            if *name == "<init>" && is_callback(owner))
                    }) else {
                        continue;
                    };
                    glue[k..=end].fill(true);
                    if let Some((_, Insn::Var(Opcode::Astore, _))) = real.get(end + 1) {
                        glue[end + 1] = true;
                    }
                    // dup; store: a copy of the value being returned.
                    let with_value = matches!(real[end].1, Insn::Method { desc, .. }
                        if *desc != "(Ljava/lang/String;Z)V");
                    if with_value
                        && k >= 2
                        && matches!(real[k - 1].1, Insn::Var(..))
                        && matches!(real[k - 2].1, Insn::Simple(Opcode::Dup | Opcode::Dup2))
                    {
                        glue[k - 2..k].fill(true);
                    }
                }
                Insn::Method { owner, name, .. }
                    if *name == "isCancelled" && is_callback(owner) && k > 0 =>
                {
                    if let Some(end) = early_return(k + 1) {
                        glue[k - 1..end].fill(true);
                    }
                }
                insn @ Insn::Method {
                    op,
                    owner,
                    name,
                    desc,
                    ..
                } => {
                    let bridge = owner.to_string().contains(crate::DEFAULT_BRIDGE_SUFFIX);
                    if self.callee(class, insn).is_none() && !bridge {
                        continue;
                    }
                    let d = desc.to_string();
                    if d.ends_with(")Z") && bridge {
                        if let Some(end) = early_return(k + 1) {
                            glue[k..end].fill(true);
                        }
                    }
                    if !CALLBACKS.iter().any(|c| d.contains(&format!("L{c};"))) {
                        continue;
                    }
                    // MixinExtras' `@Cancellable`: a handler of something
                    // else gets a `CallbackInfo` too.
                    let name = name.as_bytes();
                    if !d.ends_with(")V")
                        || name.starts_with(b"redirect$")
                        || name.starts_with(b"wrapOperation$")
                    {
                        continue;
                    }
                    // The handler of an `@Inject`: its arguments are plain
                    // loads, or the `CallbackInfo` created in place.
                    glue[k] = true;
                    let mut left = method_types(d.as_bytes()).map_or(0, |(p, _)| p.len())
                        + (*op != Opcode::Invokestatic) as usize;
                    let mut j = k;
                    while left > 0 && j > 0 {
                        j -= 1;
                        if glue[j] && matches!(real[j].1, Insn::Method { .. }) {
                            while j > 0 && !matches!(real[j].1, Insn::Type(Opcode::New, _)) {
                                j -= 1;
                            }
                        } else if !is_load(real[j].1) {
                            break;
                        }
                        glue[j] = true;
                        left -= 1;
                    }
                }
                _ => {}
            }
        }
        real.iter()
            .zip(glue)
            .filter_map(|((i, _), g)| g.then_some(*i))
            .collect()
    }

    /// Where each of the instructions `old` of the method `original` is among
    /// `new`.
    fn places(
        &self,
        class: &JStr<'_>,
        original: &MethodNode<'_>,
        old: &[(usize, &Insn<'_>)],
        new: &[(usize, &Insn<'_>)],
    ) -> Vec<Option<Place>> {
        // Calls of handlers that take the place of an operation, by the
        // positions of both. An object creation is where its constructor is
        // called: the arguments come before.
        let mut substitutes: HashMap<(usize, usize), (usize, Substitute)> = HashMap::new();
        let calls: Vec<(usize, &Insn<'_>)> = new
            .iter()
            .enumerate()
            .filter(|(_, (_, i))| self.callee(class, i).is_some())
            .map(|(j, (_, i))| (j, *i))
            .collect();
        for (k, (index, _)) in old.iter().enumerate() {
            if calls.is_empty() {
                break;
            }
            let Some((op, r)) = replaced(original, *index, class) else {
                continue;
            };
            let at = match r.init {
                Some(init) => old.partition_point(|(n, _)| *n < init),
                None => k,
            };
            for (j, call) in &calls {
                if let Some(s) = substitute(call, &op, &r.insn) {
                    substitutes.insert((at, *j), (k, s));
                }
            }
        }
        let pairs = align(old.len(), new.len(), |i, j| {
            same(old[i].1, new[j].1) || substitutes.contains_key(&(i, j))
        });
        let mut out = vec![None; old.len()];
        for (i, j) in pairs.into_iter().enumerate() {
            let Some(j) = j else { continue };
            let index = new[j].0;
            match substitutes.remove(&(i, j)) {
                Some((k, s)) => {
                    out[k] = Some(Place {
                        index,
                        substitute: Some(s),
                    });
                }
                None => {
                    out[i] = Some(Place {
                        index,
                        substitute: None,
                    });
                }
            }
        }
        out
    }
}

/// An instruction someone replaced.
struct Replaced {
    insn: Insn<'static>,
    /// Index of the constructor call for an object creation.
    init: Option<usize>,
}

/// The operation at `index` of an original method, and an instruction that
/// stands for it.
fn replaced(
    method: &MethodNode<'_>,
    index: usize,
    class: &JStr<'_>,
) -> Option<(Operation, Replaced)> {
    let code = method.code.as_ref()?;
    let insn = &code.insns[index];
    let simple = |operands: Vec<&str>, result: &str| Operation {
        operands: operands.into_iter().map(str::to_owned).collect(),
        result: result.to_owned(),
        has_receiver: false,
    };
    let mut init = None;
    let op = match insn {
        Insn::Type(Opcode::New, t) => {
            let i = constructor_call(code, index)?;
            let Insn::Method { desc, .. } = &code.insns[i] else {
                return None;
            };
            init = Some(i);
            let desc = desc.to_string();
            let (params, _) = method_types(desc.as_bytes()).ok()?;
            let op = Operation {
                operands: params
                    .into_iter()
                    .map(|p| String::from_utf8_lossy(p).into_owned())
                    .collect(),
                result: format!("L{t};"),
                has_receiver: false,
            };
            let insn = Insn::Method {
                op: Opcode::Invokestatic,
                owner: class.clone().into_owned(),
                name: "patchit$$new".into(),
                desc: format!("({}){}", op.operands.concat(), op.result).into(),
                interface: false,
            };
            return Some((op, Replaced { insn, init }));
        }
        Insn::Type(Opcode::Instanceof, _) => simple(vec!["Ljava/lang/Object;"], "Z"),
        // The type of the array is whatever the handler takes.
        Insn::Simple(a) if ArrayOp::of(*a).is_some() => return None,
        _ => operation(insn)?,
    };
    Some((
        op,
        Replaced {
            insn: insn.clone().into_owned(),
            init,
        },
    ))
}

/// How the call `insn` of a handler does `op`: the handler takes its
/// operands, after the instance it is called on and before anything else it
/// asked for.
fn substitute(insn: &Insn<'_>, op: &Operation, original: &Insn<'static>) -> Option<Substitute> {
    let Insn::Method {
        op: call,
        name,
        desc,
        owner,
        ..
    } = insn
    else {
        return None;
    };
    // Handlers that only change a value on the way.
    let name = name.to_string();
    let other = [
        "modify",
        "handler$",
        "localvar$",
        "constant$",
        "args$",
        "wrapWithCondition$",
        "wrapMethod$",
    ];
    if other.iter().any(|p| name.starts_with(p)) {
        return None;
    }
    let desc = desc.to_string();
    let (params, ret) = method_types(desc.as_bytes()).ok()?;
    let same_kind =
        |a: &str, b: &str| a == b || a.starts_with(['L', '[']) && b.starts_with(['L', '[']);
    let ret = String::from_utf8_lossy(ret).into_owned();
    let params: Vec<String> = params
        .into_iter()
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    let n = op.operands.len();
    if params.len() < n
        || !same_kind(&ret, &op.result)
        || !op
            .operands
            .iter()
            .zip(&params)
            .all(|(a, b)| same_kind(a, b))
    {
        return None;
    }
    Some(Substitute {
        original: original.clone(),
        call: insn.clone().into_owned(),
        instance: (*call != Opcode::Invokestatic).then(|| format!("L{owner};")),
        operands: params[..n].to_vec(),
        extra: params[n..].to_vec(),
        cast: (ret != op.result).then(|| op.result.clone()),
    })
}

/// A call of someone's handler that does what an original instruction did.
#[derive(Debug, Clone)]
pub(crate) struct Substitute {
    /// Stands for the call while patches are applied, so that they work with
    /// the operation they were written for.
    original: Insn<'static>,
    call: Insn<'static>,
    /// What the handler is called on.
    instance: Option<String>,
    /// The types it takes the operands as.
    operands: Vec<String>,
    extra: Vec<String>,
    cast: Option<String>,
}

/// A [`Substitute`] whose place the original instruction has taken, and the
/// variables with the values its call needs besides the operands.
#[derive(Debug, Clone)]
pub(crate) struct Bound {
    substitute: Substitute,
    instance: Option<u16>,
    extra: Vec<u16>,
}

impl Bound {
    /// Puts the original instruction in the place of the call at `h`, with
    /// only its operands on the stack.
    fn put(code: &mut Code<'_>, anchors: &Anchors, h: InsnHandle, s: Substitute) -> Bound {
        let at = anchors.index(code, h);
        code.insns[at] = s.original.clone();
        let before = code
            .label_position(h.label())
            .expect("injection anchor was removed from the code");
        let mut b = code.builder_at(before);
        let store = |b: &mut CodeBuilder<'_, '_>, types: &[String]| {
            let vars: Vec<u16> = types.iter().map(|t| b.new_local(t)).collect();
            for (t, v) in types.iter().zip(&vars).rev() {
                b.store(t, *v);
            }
            vars
        };
        let extra = store(&mut b, &s.extra);
        let instance = s.instance.as_ref().map(|t| {
            let operands = store(&mut b, &s.operands);
            let v = b.new_local(t);
            b.store(t, v);
            for (t, v) in s.operands.iter().zip(&operands) {
                b.load(t, *v);
            }
            v
        });
        Bound {
            substitute: s,
            instance,
            extra,
        }
    }

    /// Emits the call; the operands are on the stack.
    pub fn call(&self, b: &mut CodeBuilder<'_, '_>) {
        let s = &self.substitute;
        if let (Some(t), Some(v)) = (&s.instance, self.instance) {
            let vars: Vec<u16> = s.operands.iter().map(|t| b.new_local(t)).collect();
            for (t, v) in s.operands.iter().zip(&vars).rev() {
                b.store(t, *v);
            }
            b.load(t, v);
            for (t, v) in s.operands.iter().zip(&vars) {
                b.load(t, *v);
            }
        }
        for (t, v) in s.extra.iter().zip(&self.extra) {
            b.load(t, *v);
        }
        b.emit(s.call.clone());
        if let Some(t) = &s.cast {
            boxing::unbox_value(b, t);
        }
    }

    /// Pushes the `Operation` that makes the call.
    pub fn push_operation(&self, b: &mut CodeBuilder<'_, '_>) {
        let s = &self.substitute;
        push_method_handle(b, &s.call);
        if let (Some(t), Some(v)) = (&s.instance, self.instance) {
            b.load(t, v).invokevirtual(
                "java/lang/invoke/MethodHandle",
                "bindTo",
                "(Ljava/lang/Object;)Ljava/lang/invoke/MethodHandle;",
            );
        }
        b.iconst(s.extra.len() as i32).anewarray("java/lang/Object");
        for (i, (t, v)) in s.extra.iter().zip(&self.extra).enumerate() {
            b.dup().iconst(i as i32).load(t, *v);
            boxing::box_value(b, t);
            b.aastore();
        }
        b.invokestatic(
            OPERATION,
            "bind",
            "(Ljava/lang/invoke/MethodHandle;[Ljava/lang/Object;)Lpatchit/runtime/Operation;",
        );
    }
}

/// Where an original instruction is in the changed code.
#[derive(Debug, Clone)]
struct Place {
    index: usize,
    /// The call there does what the instruction did.
    substitute: Option<Substitute>,
}

#[derive(Debug)]
struct Spot {
    label: Label,
    /// Taken when the call gives way to the original instruction.
    substitute: Option<Substitute>,
}

/// A method before others changed it.
#[derive(Debug)]
pub(crate) struct Reference<'o> {
    method: MethodNode<'o>,
    /// Where the elements of the code of `method` are now. Element 0 is a
    /// label of its own.
    spots: Vec<Option<Spot>>,
    /// Anchors of the original instructions.
    kept: HashSet<Label>,
    /// Anchors of the instructions that belong to a `CallbackInfo`.
    glue: HashSet<Label>,
    /// Number of the original local variable slots, if known.
    pub limit: Option<u16>,
    /// The mixins that changed the method.
    mixins: Vec<String>,
}

/// The points found for an [`At`].
#[derive(Debug, Default)]
pub(crate) struct Points {
    pub handles: Vec<InsnHandle>,
    /// Descriptions of original instructions that are gone.
    pub lost: Vec<String>,
}

impl<'o> Reference<'o> {
    fn new(
        method: MethodNode<'o>,
        places: Vec<Option<Place>>,
        glue: HashSet<usize>,
        limit: Option<u16>,
        mixins: Vec<String>,
        code: &mut Code<'_>,
        anchors: &mut Anchors,
    ) -> Self {
        // One label before each instruction that matters.
        let mut labels: HashMap<usize, Label> = HashMap::new();
        let used: HashSet<usize> = places.iter().flatten().map(|p| p.index).collect();
        let mut insns = Vec::with_capacity(code.insns.len() * 2);
        for (i, insn) in std::mem::take(&mut code.insns).into_iter().enumerate() {
            if used.contains(&i) || glue.contains(&i) {
                let l = code.new_label();
                insns.push(Insn::Label(l));
                labels.insert(i, l);
            }
            insns.push(insn);
        }
        code.insns = insns;
        anchors.labels.extend(labels.values().copied());
        Reference {
            method,
            spots: places
                .into_iter()
                .map(|p| {
                    p.map(|p| Spot {
                        label: labels[&p.index],
                        substitute: p.substitute,
                    })
                })
                .collect(),
            kept: used.iter().map(|i| labels[i]).collect(),
            glue: glue.iter().map(|i| labels[i]).collect(),
            limit,
            mixins,
        }
    }

    pub fn mixins(&self) -> String {
        match self.mixins.is_empty() {
            true => "someone else".into(),
            false => self.mixins.join(", "),
        }
    }

    /// The points of `at` in the method `index` of `class`.
    ///
    /// Slices, ordinals and shifts count original instructions only. A plain
    /// point also matches exits and operations others added, but not their
    /// constants, jumps and variables.
    pub fn resolve(
        &mut self,
        at: &At,
        foreign: &Foreign<'o>,
        class: &mut ClassNode<'_>,
        index: usize,
        anchors: &mut Anchors,
    ) -> Result<Points> {
        let mut out = Points::default();
        // `After` is relative to what is there now, not to what was.
        let after = at.shift == Shift::After;
        let plain = at.slice.is_none() && at.ordinal.is_none() && at.shift == Shift::None;
        let old_at = At {
            shift: if after { Shift::None } else { at.shift },
            ..at.clone()
        };
        let find = |at: &At| -> Result<Vec<usize>> {
            let code = self.method.code.as_ref().expect("the original has code");
            match &foreign.original {
                Some(class) => at.resolve(&PointContext {
                    class,
                    method: &self.method,
                    code,
                }),
                None => at.resolve(&PointContext {
                    class: &*class,
                    method: &self.method,
                    code,
                }),
            }
        };
        let old = find(&old_at)?;
        let none = old.is_empty() && (plain || find(&At::from_arc(at.point.clone()))?.is_empty());

        // First what is in the code now, as its indices change.
        if plain || none {
            let m = &class.methods[index];
            let code = m.code.as_ref().expect("target method has code");
            let mut now = at.resolve(&PointContext {
                class: &*class,
                method: m,
                code,
            })?;
            if !none {
                now.retain(|&i| self.counts(code, i));
            }
            let code = class.methods[index].code.as_mut().expect("checked above");
            let found: Vec<_> = now.iter().rev().map(|&i| anchors.anchor(code, i)).collect();
            out.handles.extend(found);
        }
        let code = class.methods[index].code.as_mut().expect("checked above");
        for i in old {
            match self.locate(code, anchors, i, after) {
                Some(h) => out.handles.push(h),
                None => {
                    let old = &self.method.code.as_ref().expect("checked above").insns[i];
                    out.lost.push(describe(old));
                }
            }
        }
        Ok(out)
    }

    /// Whether an instruction that is not an original one is a point.
    fn counts(&self, code: &Code<'_>, i: usize) -> bool {
        let mut glue = false;
        for l in code.insns[..i].iter().rev() {
            let Insn::Label(l) = l else { break };
            if self.kept.contains(l) {
                return false;
            }
            glue |= self.glue.contains(l);
        }
        match &code.insns[i] {
            i if crate::point::is_return(i) => true,
            Insn::Method { .. } | Insn::Field { .. } | Insn::InvokeDynamic { .. } => !glue,
            _ => false,
        }
    }

    /// The point for element `i` of the original code, or right after it.
    fn locate(
        &mut self,
        code: &mut Code<'_>,
        anchors: &mut Anchors,
        i: usize,
        after: bool,
    ) -> Option<InsnHandle> {
        let old = self.method.code.as_ref()?;
        if !old.insns[i].is_pseudo() {
            let h = self.settle(code, anchors, i)?;
            return Some(if after { next(code, anchors, h) } else { h });
        }
        // Between instructions: right after the one before, where jumps to
        // what follows do not pass.
        match (0..i).rev().find(|&k| !old.insns[k].is_pseudo()) {
            Some(k) => {
                let h = self.settle(code, anchors, k)?;
                Some(next(code, anchors, h))
            }
            None => Some(anchors.anchor(code, 0)),
        }
    }

    /// The anchor of the original instruction `i`. If a handler took its
    /// place, the instruction gets it back until all patches are applied.
    fn settle(
        &mut self,
        code: &mut Code<'_>,
        anchors: &mut Anchors,
        i: usize,
    ) -> Option<InsnHandle> {
        let spot = self.spots[i].as_mut()?;
        let h = InsnHandle(spot.label);
        if let Some(s) = spot.substitute.take() {
            let bound = Bound::put(code, anchors, h, s);
            anchors.substitutes.push((spot.label, bound));
        }
        Some(h)
    }
}

fn next(code: &mut Code<'_>, anchors: &mut Anchors, h: InsnHandle) -> InsnHandle {
    let i = anchors.index(code, h) + 1;
    anchors.anchor(code, i)
}

fn is_load(insn: &Insn<'_>) -> bool {
    use Opcode::*;
    matches!(
        insn,
        Insn::Var(Iload | Lload | Fload | Dload | Aload, _) | Insn::Simple(AconstNull)
    )
}

fn describe(insn: &Insn<'_>) -> String {
    match insn {
        Insn::Method {
            owner, name, desc, ..
        } => format!("the call of {owner}.{name}{desc}"),
        Insn::Field {
            owner, name, desc, ..
        } => format!("the access of {owner}.{name}:{desc}"),
        Insn::Type(op, t) => format!("{} {t}", op.mnemonic()),
        _ => match insn.opcode() {
            Some(op) => format!("an instruction ({})", op.mnemonic()),
            None => "an instruction".into(),
        },
    }
}

/// Whether two instructions of different versions of a method are the same,
/// wherever they jump to.
fn same(a: &Insn<'_>, b: &Insn<'_>) -> bool {
    use Opcode::{Invokespecial, Invokevirtual};
    match (a, b) {
        (
            Insn::Method {
                op: o1,
                owner: c1,
                name: n1,
                desc: d1,
                ..
            },
            Insn::Method {
                op: o2,
                owner: c2,
                name: n2,
                desc: d2,
                ..
            },
        ) => {
            // Private methods made public are called with `invokevirtual`.
            let special = |o| matches!(o, Invokespecial | Invokevirtual);
            (o1 == o2 || special(*o1) && special(*o2)) && c1 == c2 && n1 == n2 && d1 == d2
        }
        (Insn::Jump(a, _), Insn::Jump(b, _)) => a == b,
        (
            Insn::TableSwitch {
                low: l1, high: h1, ..
            },
            Insn::TableSwitch {
                low: l2, high: h2, ..
            },
        ) => l1 == l2 && h1 == h2,
        (Insn::LookupSwitch { pairs: a, .. }, Insn::LookupSwitch { pairs: b, .. }) => {
            a.iter().map(|p| p.0).eq(b.iter().map(|p| p.0))
        }
        _ => a == b,
    }
}

/// For each of `n` elements, which of `m` others it is paired with: a longest
/// common subsequence (Myers), where `eq` tells whether two are equal.
fn align(n: usize, m: usize, eq: impl Fn(usize, usize) -> bool) -> Vec<Option<usize>> {
    let mut out = vec![None; n];
    let (all_n, all_m) = (n, m);
    let mut end = 0;
    while end < all_n.min(all_m) && eq(all_n - 1 - end, all_m - 1 - end) {
        end += 1;
        out[all_n - end] = Some(all_m - end);
    }
    let (n, m) = (all_n - end, all_m - end);
    let (ni, mi) = (n as isize, m as isize);
    // `v[k + d]`: how far diagonal `k` gets with `d` edits.
    let mut trace: Vec<Vec<usize>> = Vec::new();
    let mut done = false;
    for d in 0..=(n + m).min(MAX_EDITS) as isize {
        let mut v = vec![0usize; 2 * d as usize + 1];
        for k in (-d..=d).step_by(2) {
            let last = |k: isize| trace[d as usize - 1][(k + d - 1) as usize];
            let mut x = if d == 0 {
                0
            } else if k == -d || k != d && last(k - 1) < last(k + 1) {
                last(k + 1)
            } else {
                last(k - 1) + 1
            };
            while x < n && ((x as isize - k) as usize) < m && x as isize >= k {
                if !eq(x, (x as isize - k) as usize) {
                    break;
                }
                x += 1;
            }
            v[(k + d) as usize] = x;
            if k == ni - mi && x as isize >= ni {
                done = true;
                break;
            }
        }
        trace.push(v);
        if done {
            break;
        }
    }
    if !done {
        return out;
    }
    let (mut x, mut y) = (ni, mi);
    for d in (0..trace.len() as isize).rev() {
        let (px, py) = if d == 0 {
            (0, 0)
        } else {
            let k = x - y;
            let last = |k: isize| trace[d as usize - 1][(k + d - 1) as usize] as isize;
            let from = if k == -d || k != d && last(k - 1) < last(k + 1) {
                k + 1
            } else {
                k - 1
            };
            (last(from), last(from) - from)
        };
        while x > px && y > py {
            x -= 1;
            y -= 1;
            out[x as usize] = Some(y as usize);
        }
        (x, y) = (px, py);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Length of the longest common subsequence, the slow way.
    fn lcs(a: &[i32], b: &[i32]) -> usize {
        let mut t = vec![vec![0; b.len() + 1]; a.len() + 1];
        for i in 0..a.len() {
            for j in 0..b.len() {
                t[i + 1][j + 1] = if a[i] == b[j] {
                    t[i][j] + 1
                } else {
                    t[i][j + 1].max(t[i + 1][j])
                };
            }
        }
        t[a.len()][b.len()]
    }

    #[test]
    fn align_finds_a_longest_common_subsequence() {
        let mut seed = 1u32;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 16) % n
        };
        for _ in 0..3000 {
            let mut list =
                |max: u32| -> Vec<i32> { (0..next(max)).map(|_| next(4) as i32).collect() };
            let (a, b) = (list(14), list(20));
            let pairs = align(a.len(), b.len(), |i, j| a[i] == b[j]);
            let found: Vec<(usize, usize)> = pairs
                .iter()
                .enumerate()
                .filter_map(|(i, j)| Some((i, (*j)?)))
                .collect();
            assert_eq!(found.len(), lcs(&a, &b), "{a:?} {b:?}");
            assert!(found.iter().all(|&(i, j)| a[i] == b[j]));
            assert!(found.windows(2).all(|w| w[0].1 < w[1].1));
        }
    }
}
