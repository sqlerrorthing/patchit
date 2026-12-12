//! Serializing a [`ClassNode`] back into a class file.

use std::collections::HashMap;

use crate::cursor::Cursor;
use crate::descriptor::method_sizes;
use crate::error::{Error, Result};
use crate::hierarchy::ClassHierarchy;
use crate::jstr::JStr;
use crate::opcode::Opcode;
use crate::pool::{ConstantPool, PoolEntry, tag};
use crate::read::initial_locals;
use crate::tree::*;

/// Options for [`ClassNode::to_bytes_with`].
#[derive(Clone, Copy, Default)]
pub struct WriteOptions<'h> {
    /// Recompute `max_stack` and `max_locals` of every method instead of
    /// using the values stored in [`Code`].
    pub compute_maxs: bool,
    /// Recompute stack map frames and maxs of every method from scratch
    /// (ASM's `COMPUTE_FRAMES`), using this class hierarchy to merge
    /// reference types. The node itself is not modified; see
    /// [`ClassNode::compute_frames`] for the in-place variant.
    pub compute_frames: Option<&'h dyn ClassHierarchy>,
}

impl<'h> WriteOptions<'h> {
    /// Recompute `max_stack` and `max_locals` only.
    pub fn maxs() -> Self {
        WriteOptions {
            compute_maxs: true,
            compute_frames: None,
        }
    }

    /// Recompute frames, `max_stack` and `max_locals`.
    pub fn frames(hierarchy: &'h dyn ClassHierarchy) -> Self {
        WriteOptions {
            compute_maxs: true,
            compute_frames: Some(hierarchy),
        }
    }
}

impl std::fmt::Debug for WriteOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WriteOptions")
            .field("compute_maxs", &self.compute_maxs)
            .field("compute_frames", &self.compute_frames.is_some())
            .finish()
    }
}

impl ClassNode<'_> {
    /// Serializes the class with default options.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes_with(WriteOptions::default())
    }

    /// Serializes the class.
    pub fn to_bytes_with(&self, options: WriteOptions<'_>) -> Result<Vec<u8>> {
        if let Some(h) = options.compute_frames {
            let mut copy = self.clone();
            copy.compute_frames(h)?;
            return ClassWriter::new(&copy, WriteOptions::default())?.write();
        }
        ClassWriter::new(self, options)?.write()
    }
}

/// Whether a raw attribute is known not to contain constant pool indices.
pub(crate) fn attribute_is_pool_free(a: &Attribute<'_>) -> bool {
    matches!(
        a.name.as_bytes(),
        b"Deprecated" | b"Synthetic" | b"SourceDebugExtension"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'n> {
    Utf8(&'n [u8]),
    Int(i32),
    Float(u32),
    Long(i64),
    Double(u64),
    /// Class, String, MethodType, Module, Package.
    One(u8, u16),
    /// Field/Method/InterfaceMethod refs, NameAndType, Dynamic, InvokeDynamic.
    Two(u8, u16, u16),
    Handle(u8, u16),
}

fn key_of(e: PoolEntry<'_>) -> Key<'_> {
    match e {
        PoolEntry::Utf8(b) => Key::Utf8(b),
        PoolEntry::Integer(v) => Key::Int(v),
        PoolEntry::Float(v) => Key::Float(v.to_bits()),
        PoolEntry::Long(v) => Key::Long(v),
        PoolEntry::Double(v) => Key::Double(v.to_bits()),
        PoolEntry::Class { name } => Key::One(tag::CLASS, name),
        PoolEntry::String { string } => Key::One(tag::STRING, string),
        PoolEntry::MethodType { descriptor } => Key::One(tag::METHOD_TYPE, descriptor),
        PoolEntry::Module { name } => Key::One(tag::MODULE, name),
        PoolEntry::Package { name } => Key::One(tag::PACKAGE, name),
        PoolEntry::FieldRef {
            class,
            name_and_type,
        } => Key::Two(tag::FIELDREF, class, name_and_type),
        PoolEntry::MethodRef {
            class,
            name_and_type,
        } => Key::Two(tag::METHODREF, class, name_and_type),
        PoolEntry::InterfaceMethodRef {
            class,
            name_and_type,
        } => Key::Two(tag::INTERFACE_METHODREF, class, name_and_type),
        PoolEntry::NameAndType { name, descriptor } => {
            Key::Two(tag::NAME_AND_TYPE, name, descriptor)
        }
        PoolEntry::Dynamic {
            bootstrap,
            name_and_type,
        } => Key::Two(tag::DYNAMIC, bootstrap, name_and_type),
        PoolEntry::InvokeDynamic {
            bootstrap,
            name_and_type,
        } => Key::Two(tag::INVOKE_DYNAMIC, bootstrap, name_and_type),
        PoolEntry::MethodHandle { kind, reference } => Key::Handle(kind, reference),
    }
}

/// Constant pool under construction.
struct PoolBuilder<'n> {
    bytes: Vec<u8>,
    /// Next free index.
    next: u32,
    map: HashMap<Key<'n>, u16>,
}

impl<'n> PoolBuilder<'n> {
    fn new(original: Option<&'n ConstantPool<'_>>) -> Self {
        let mut pb = PoolBuilder {
            bytes: Vec::new(),
            next: 1,
            map: HashMap::new(),
        };
        if let Some(pool) = original {
            pb.bytes.extend_from_slice(pool.raw_bytes());
            pb.next = pool.count() as u32;
            pb.map.reserve(pool.count() as usize);
            for (i, e) in pool.iter() {
                pb.map.entry(key_of(e)).or_insert(i);
            }
        }
        pb
    }

    fn add(&mut self, key: Key<'n>) -> Result<u16> {
        if let Some(&i) = self.map.get(&key) {
            return Ok(i);
        }
        let index = self.next;
        let slots = if matches!(key, Key::Long(_) | Key::Double(_)) {
            2
        } else {
            1
        };
        if index + slots > 65535 {
            return Err(Error::TooManyConstants);
        }
        let b = &mut self.bytes;
        match key {
            Key::Utf8(s) => {
                let len = u16::try_from(s.len())
                    .map_err(|_| Error::Malformed("string constant longer than 65535 bytes"))?;
                b.push(tag::UTF8);
                b.extend_from_slice(&len.to_be_bytes());
                b.extend_from_slice(s);
            }
            Key::Int(v) => {
                b.push(tag::INTEGER);
                b.extend_from_slice(&v.to_be_bytes());
            }
            Key::Float(v) => {
                b.push(tag::FLOAT);
                b.extend_from_slice(&v.to_be_bytes());
            }
            Key::Long(v) => {
                b.push(tag::LONG);
                b.extend_from_slice(&v.to_be_bytes());
            }
            Key::Double(v) => {
                b.push(tag::DOUBLE);
                b.extend_from_slice(&v.to_be_bytes());
            }
            Key::One(t, a) => {
                b.push(t);
                b.extend_from_slice(&a.to_be_bytes());
            }
            Key::Two(t, x, y) => {
                b.push(t);
                b.extend_from_slice(&x.to_be_bytes());
                b.extend_from_slice(&y.to_be_bytes());
            }
            Key::Handle(k, r) => {
                b.push(tag::METHOD_HANDLE);
                b.push(k);
                b.extend_from_slice(&r.to_be_bytes());
            }
        }
        self.next += slots;
        self.map.insert(key, index as u16);
        Ok(index as u16)
    }

    fn utf8(&mut self, s: &'n JStr<'_>) -> Result<u16> {
        self.add(Key::Utf8(s.as_bytes()))
    }

    fn utf8_static(&mut self, s: &'static [u8]) -> Result<u16> {
        self.add(Key::Utf8(s))
    }

    fn one(&mut self, t: u8, s: &'n JStr<'_>) -> Result<u16> {
        let i = self.utf8(s)?;
        self.add(Key::One(t, i))
    }

    fn class(&mut self, s: &'n JStr<'_>) -> Result<u16> {
        self.one(tag::CLASS, s)
    }

    fn opt_class(&mut self, s: &'n Option<JStr<'_>>) -> Result<u16> {
        s.as_ref().map_or(Ok(0), |s| self.class(s))
    }

    fn name_and_type(&mut self, name: &'n JStr<'_>, desc: &'n JStr<'_>) -> Result<u16> {
        let n = self.utf8(name)?;
        let d = self.utf8(desc)?;
        self.add(Key::Two(tag::NAME_AND_TYPE, n, d))
    }

    fn member(
        &mut self,
        t: u8,
        owner: &'n JStr<'_>,
        name: &'n JStr<'_>,
        desc: &'n JStr<'_>,
    ) -> Result<u16> {
        let c = self.class(owner)?;
        let nat = self.name_and_type(name, desc)?;
        self.add(Key::Two(t, c, nat))
    }
}

/// `BootstrapMethods` under construction.
struct BootstrapBuilder {
    bytes: Vec<u8>,
    count: u16,
    map: HashMap<Vec<u16>, u16>,
}

impl BootstrapBuilder {
    fn new(original: Option<&[u8]>) -> Result<Self> {
        let mut bb = BootstrapBuilder {
            bytes: Vec::new(),
            count: 0,
            map: HashMap::new(),
        };
        if let Some(data) = original {
            let mut c = Cursor::new(data);
            let n = c.u16()?;
            for i in 0..n {
                let mut key = vec![c.u16()?];
                let argc = c.u16()?;
                for _ in 0..argc {
                    key.push(c.u16()?);
                }
                bb.map.entry(key).or_insert(i);
            }
            bb.bytes.extend_from_slice(&data[2..c.pos()]);
            bb.count = n;
        }
        Ok(bb)
    }

    /// `key` is the handle index followed by argument indices.
    fn add(&mut self, key: Vec<u16>) -> Result<u16> {
        if let Some(&i) = self.map.get(&key) {
            return Ok(i);
        }
        let i = self.count;
        self.count = self.count.checked_add(1).ok_or(Error::TooManyConstants)?;
        self.bytes.extend_from_slice(&key[0].to_be_bytes());
        self.bytes
            .extend_from_slice(&((key.len() - 1) as u16).to_be_bytes());
        for a in &key[1..] {
            self.bytes.extend_from_slice(&a.to_be_bytes());
        }
        self.map.insert(key, i);
        Ok(i)
    }
}

struct ClassWriter<'n, 'a> {
    node: &'n ClassNode<'a>,
    options: WriteOptions<'static>,
    pool: PoolBuilder<'n>,
    bsm: BootstrapBuilder,
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn patch_u16(out: &mut [u8], at: usize, v: u16) {
    out[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

/// Writes a `u2` count placeholder; returns its position.
fn begin_count(out: &mut Vec<u8>) -> usize {
    let p = out.len();
    put_u16(out, 0);
    p
}

fn len_u16(n: usize) -> Result<u16> {
    u16::try_from(n).map_err(|_| Error::Malformed("table has more than 65535 entries"))
}

impl<'n, 'a> ClassWriter<'n, 'a> {
    fn new(node: &'n ClassNode<'a>, options: WriteOptions<'_>) -> Result<Self> {
        let options = WriteOptions {
            compute_maxs: options.compute_maxs,
            compute_frames: None,
        };
        Ok(ClassWriter {
            node,
            options,
            pool: PoolBuilder::new(node.origin.pool.as_ref()),
            bsm: BootstrapBuilder::new(node.origin.bootstrap_methods)?,
        })
    }

    /// Writes an attribute header, calls `body`, and patches the length.
    fn attribute(
        &mut self,
        out: &mut Vec<u8>,
        name: &'static [u8],
        body: impl FnOnce(&mut Self, &mut Vec<u8>) -> Result<()>,
    ) -> Result<()> {
        let n = self.pool.utf8_static(name)?;
        put_u16(out, n);
        let len_at = out.len();
        put_u32(out, 0);
        body(self, out)?;
        let len = (out.len() - len_at - 4) as u32;
        out[len_at..len_at + 4].copy_from_slice(&len.to_be_bytes());
        Ok(())
    }

    fn raw_attributes(&mut self, out: &mut Vec<u8>, attrs: &'n [Attribute<'a>]) -> Result<u16> {
        for a in attrs {
            put_u16(out, self.pool.utf8(&a.name)?);
            let len =
                u32::try_from(a.data.len()).map_err(|_| Error::Malformed("attribute too large"))?;
            put_u32(out, len);
            out.extend_from_slice(&a.data);
        }
        len_u16(attrs.len())
    }

    fn u16_attribute(&mut self, out: &mut Vec<u8>, name: &'static [u8], index: u16) -> Result<()> {
        self.attribute(out, name, |_, o| {
            put_u16(o, index);
            Ok(())
        })
    }

    fn class_list_attribute(
        &mut self,
        out: &mut Vec<u8>,
        name: &'static [u8],
        list: &'n [JStr<'a>],
    ) -> Result<()> {
        self.attribute(out, name, |w, o| {
            put_u16(o, len_u16(list.len())?);
            for c in list {
                put_u16(o, w.pool.class(c)?);
            }
            Ok(())
        })
    }

    fn handle(&mut self, h: &'n Handle<'a>) -> Result<u16> {
        let t = if h.kind.is_field() {
            tag::FIELDREF
        } else if h.interface {
            tag::INTERFACE_METHODREF
        } else {
            tag::METHODREF
        };
        let r = self.pool.member(t, &h.owner, &h.name, &h.desc)?;
        self.pool.add(Key::Handle(h.kind as u8, r))
    }

    fn bootstrap(&mut self, h: &'n Handle<'a>, args: &'n [Constant<'a>]) -> Result<u16> {
        let mut key = Vec::with_capacity(args.len() + 1);
        key.push(self.handle(h)?);
        for a in args {
            key.push(self.constant(a)?);
        }
        self.bsm.add(key)
    }

    fn constant(&mut self, c: &'n Constant<'a>) -> Result<u16> {
        match c {
            Constant::Int(v) => self.pool.add(Key::Int(*v)),
            Constant::Float(v) => self.pool.add(Key::Float(v.to_bits())),
            Constant::Long(v) => self.pool.add(Key::Long(*v)),
            Constant::Double(v) => self.pool.add(Key::Double(v.to_bits())),
            Constant::String(s) => self.pool.one(tag::STRING, s),
            Constant::Class(s) => self.pool.class(s),
            Constant::MethodType(s) => self.pool.one(tag::METHOD_TYPE, s),
            Constant::MethodHandle(h) => self.handle(h),
            Constant::Dynamic(d) => {
                let b = self.bootstrap(&d.bootstrap, &d.args)?;
                let nat = self.pool.name_and_type(&d.name, &d.desc)?;
                self.pool.add(Key::Two(tag::DYNAMIC, b, nat))
            }
        }
    }

    fn write(mut self) -> Result<Vec<u8>> {
        let node = self.node;
        let mut body = Vec::with_capacity(4096);
        put_u16(&mut body, node.access.bits());
        put_u16(&mut body, self.pool.class(&node.name)?);
        put_u16(&mut body, self.pool.opt_class(&node.super_name)?);
        put_u16(&mut body, len_u16(node.interfaces.len())?);
        for i in &node.interfaces {
            put_u16(&mut body, self.pool.class(i)?);
        }

        put_u16(&mut body, len_u16(node.fields.len())?);
        for f in &node.fields {
            self.field(&mut body, f)?;
        }
        put_u16(&mut body, len_u16(node.methods.len())?);
        for m in &node.methods {
            self.method(&mut body, m)?;
        }

        let count_at = begin_count(&mut body);
        let mut n = 0u16;
        if let Some(s) = &node.source_file {
            let i = self.pool.utf8(s)?;
            self.u16_attribute(&mut body, b"SourceFile", i)?;
            n += 1;
        }
        if let Some(s) = &node.signature {
            let i = self.pool.utf8(s)?;
            self.u16_attribute(&mut body, b"Signature", i)?;
            n += 1;
        }
        if let Some(em) = &node.enclosing_method {
            self.attribute(&mut body, b"EnclosingMethod", |w, o| {
                put_u16(o, w.pool.class(&em.owner)?);
                let m = match &em.method {
                    Some((name, desc)) => w.pool.name_and_type(name, desc)?,
                    None => 0,
                };
                put_u16(o, m);
                Ok(())
            })?;
            n += 1;
        }
        if let Some(h) = &node.nest_host {
            let i = self.pool.class(h)?;
            self.u16_attribute(&mut body, b"NestHost", i)?;
            n += 1;
        }
        if !node.nest_members.is_empty() {
            self.class_list_attribute(&mut body, b"NestMembers", &node.nest_members)?;
            n += 1;
        }
        if !node.permitted_subclasses.is_empty() {
            self.class_list_attribute(
                &mut body,
                b"PermittedSubclasses",
                &node.permitted_subclasses,
            )?;
            n += 1;
        }
        if !node.inner_classes.is_empty() {
            self.attribute(&mut body, b"InnerClasses", |w, o| {
                put_u16(o, len_u16(node.inner_classes.len())?);
                for ic in &node.inner_classes {
                    put_u16(o, w.pool.class(&ic.name)?);
                    put_u16(o, w.pool.opt_class(&ic.outer_name)?);
                    put_u16(o, ic.inner_name.as_ref().map_or(Ok(0), |s| w.pool.utf8(s))?);
                    put_u16(o, ic.access.bits());
                }
                Ok(())
            })?;
            n += 1;
        }
        n += self.raw_attributes(&mut body, &node.attributes)?;
        // Raw attributes (e.g. annotations) cannot add bootstrap methods, so
        // the table is complete now.
        if self.bsm.count > 0 {
            let bsm = std::mem::take(&mut self.bsm.bytes);
            let count = self.bsm.count;
            self.attribute(&mut body, b"BootstrapMethods", |_, o| {
                put_u16(o, count);
                o.extend_from_slice(&bsm);
                Ok(())
            })?;
            n += 1;
        }
        patch_u16(&mut body, count_at, n);

        let mut out = Vec::with_capacity(10 + self.pool.bytes.len() + body.len());
        put_u32(&mut out, 0xCAFE_BABE);
        put_u16(&mut out, node.minor_version);
        put_u16(&mut out, node.major_version);
        put_u16(&mut out, self.pool.next as u16);
        out.extend_from_slice(&self.pool.bytes);
        out.extend_from_slice(&body);
        Ok(out)
    }

    fn field(&mut self, out: &mut Vec<u8>, f: &'n FieldNode<'a>) -> Result<()> {
        put_u16(out, f.access.bits());
        put_u16(out, self.pool.utf8(&f.name)?);
        put_u16(out, self.pool.utf8(&f.desc)?);
        let count_at = begin_count(out);
        let mut n = 0;
        if let Some(c) = &f.constant_value {
            let i = self.constant(c)?;
            self.u16_attribute(out, b"ConstantValue", i)?;
            n += 1;
        }
        if let Some(s) = &f.signature {
            let i = self.pool.utf8(s)?;
            self.u16_attribute(out, b"Signature", i)?;
            n += 1;
        }
        n += self.raw_attributes(out, &f.attributes)?;
        patch_u16(out, count_at, n);
        Ok(())
    }

    fn method(&mut self, out: &mut Vec<u8>, m: &'n MethodNode<'a>) -> Result<()> {
        put_u16(out, m.access.bits());
        put_u16(out, self.pool.utf8(&m.name)?);
        put_u16(out, self.pool.utf8(&m.desc)?);
        let count_at = begin_count(out);
        let mut n = 0;
        if let Some(code) = &m.code {
            self.attribute(out, b"Code", |w, o| w.code(o, m, code))?;
            n += 1;
        }
        if !m.exceptions.is_empty() {
            self.class_list_attribute(out, b"Exceptions", &m.exceptions)?;
            n += 1;
        }
        if let Some(s) = &m.signature {
            let i = self.pool.utf8(s)?;
            self.u16_attribute(out, b"Signature", i)?;
            n += 1;
        }
        n += self.raw_attributes(out, &m.attributes)?;
        patch_u16(out, count_at, n);
        Ok(())
    }

    /// Resolves the constant pool operand of an instruction (0 if none).
    fn operand(&mut self, insn: &'n Insn<'a>) -> Result<u16> {
        Ok(match insn {
            Insn::Type(_, t) => self.pool.class(t)?,
            Insn::MultiANewArray { desc, .. } => self.pool.class(desc)?,
            Insn::Field {
                owner, name, desc, ..
            } => self.pool.member(tag::FIELDREF, owner, name, desc)?,
            Insn::Method {
                owner,
                name,
                desc,
                interface,
                ..
            } => {
                let t = if *interface {
                    tag::INTERFACE_METHODREF
                } else {
                    tag::METHODREF
                };
                self.pool.member(t, owner, name, desc)?
            }
            Insn::InvokeDynamic {
                name,
                desc,
                bootstrap,
                args,
            } => {
                let b = self.bootstrap(bootstrap, args)?;
                let nat = self.pool.name_and_type(name, desc)?;
                self.pool.add(Key::Two(tag::INVOKE_DYNAMIC, b, nat))?
            }
            Insn::Ldc(c) => self.constant(c)?,
            _ => 0,
        })
    }

    fn code(&mut self, out: &mut Vec<u8>, m: &'n MethodNode<'a>, code: &'n Code<'a>) -> Result<()> {
        let insns = &code.insns;
        let operands = insns
            .iter()
            .map(|i| self.operand(i))
            .collect::<Result<Vec<u16>>>()?;
        let has_frames = insns.iter().any(|i| matches!(i, Insn::Frame(_)));
        let layout = Layout::compute(insns, &operands, has_frames)?;

        let (max_stack, max_locals) = if self.options.compute_maxs {
            crate::maxs::compute_maxs(code, m.access, m.desc.as_bytes())?
        } else {
            (code.max_stack, code.max_locals)
        };
        put_u16(out, max_stack);
        put_u16(out, max_locals);
        put_u32(out, layout.code_len());
        let start = out.len();
        for (i, insn) in insns.iter().enumerate() {
            emit(
                out,
                insn,
                operands[i],
                layout.wide[i],
                layout.offsets[i],
                &layout,
            )?;
            debug_assert_eq!(
                out.len() - start,
                layout.offsets[i + 1] as usize,
                "{insn:?}"
            );
        }

        put_u16(out, len_u16(code.try_catch_blocks.len())?);
        for t in &code.try_catch_blocks {
            put_u16(out, layout.pc(&t.start)? as u16);
            put_u16(out, layout.pc(&t.end)? as u16);
            put_u16(out, layout.pc(&t.handler)? as u16);
            put_u16(out, self.pool.opt_class(&t.catch_type)?);
        }

        let count_at = begin_count(out);
        let mut n = self.line_number_table(out, insns, &layout)?;
        n += self.local_variable_tables(out, &code.local_variables, &layout)?;
        if has_frames {
            self.stack_map_table(out, m, insns, &layout)?;
            n += 1;
        }
        n += self.raw_attributes(out, &code.attributes)?;
        patch_u16(out, count_at, n);
        Ok(())
    }

    /// Writes `LineNumberTable` if there are line numbers; returns the
    /// number of attributes written.
    fn line_number_table(
        &mut self,
        out: &mut Vec<u8>,
        insns: &[Insn<'_>],
        layout: &Layout,
    ) -> Result<u16> {
        let lines = insns
            .iter()
            .filter_map(|i| match i {
                Insn::LineNumber { line, start } => {
                    Some(layout.pc(start).map(|pc| (pc as u16, *line)))
                }
                _ => None,
            })
            .collect::<Result<Vec<_>>>()?;
        if lines.is_empty() {
            return Ok(0);
        }
        self.attribute(out, b"LineNumberTable", |_, o| {
            put_u16(o, len_u16(lines.len())?);
            for (pc, line) in lines {
                put_u16(o, pc);
                put_u16(o, line);
            }
            Ok(())
        })?;
        Ok(1)
    }

    /// Writes `LocalVariableTable` and `LocalVariableTypeTable`; returns the
    /// number of attributes written.
    fn local_variable_tables(
        &mut self,
        out: &mut Vec<u8>,
        vars: &'n [LocalVariable<'a>],
        layout: &Layout,
    ) -> Result<u16> {
        let mut n = 0;
        for typed in [false, true] {
            let entries: Vec<(&LocalVariable<'_>, &JStr<'_>)> = vars
                .iter()
                .filter_map(|v| match typed {
                    false => Some(&v.desc).filter(|d| !d.is_empty()).map(|d| (v, d)),
                    true => v.signature.as_ref().map(|s| (v, s)),
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            let name: &'static [u8] = if typed {
                b"LocalVariableTypeTable"
            } else {
                b"LocalVariableTable"
            };
            self.attribute(out, name, |w, o| {
                put_u16(o, len_u16(entries.len())?);
                for (v, ty) in entries {
                    let start = layout.pc(&v.start)?;
                    let end = layout.pc(&v.end)?;
                    put_u16(o, start as u16);
                    put_u16(o, end.saturating_sub(start) as u16);
                    put_u16(o, w.pool.utf8(&v.name)?);
                    put_u16(o, w.pool.utf8(ty)?);
                    put_u16(o, v.index);
                }
                Ok(())
            })?;
            n += 1;
        }
        Ok(n)
    }

    fn vtype(&mut self, o: &mut Vec<u8>, v: &'n VType<'a>, layout: &Layout) -> Result<()> {
        match v {
            VType::Top => o.push(0),
            VType::Integer => o.push(1),
            VType::Float => o.push(2),
            VType::Double => o.push(3),
            VType::Long => o.push(4),
            VType::Null => o.push(5),
            VType::UninitializedThis => o.push(6),
            VType::Object(c) => {
                o.push(7);
                put_u16(o, self.pool.class(c)?);
            }
            VType::Uninitialized(l) => {
                o.push(8);
                put_u16(o, layout.pc(l)? as u16);
            }
        }
        Ok(())
    }

    /// Writes `StackMapTable`, compressing the expanded frames against the
    /// previous one. If several frames share an offset, the last one wins.
    fn stack_map_table(
        &mut self,
        out: &mut Vec<u8>,
        m: &MethodNode<'_>,
        insns: &'n [Insn<'a>],
        layout: &Layout,
    ) -> Result<()> {
        let mut frames: Vec<(u32, &Frame<'_>)> = Vec::new();
        for (i, insn) in insns.iter().enumerate() {
            if let Insn::Frame(f) = insn {
                let pc = layout.offsets[i];
                match frames.last_mut() {
                    Some(last) if last.0 == pc => last.1 = f,
                    _ => frames.push((pc, f)),
                }
            }
        }
        let initial = initial_locals(
            self.node.name.as_bytes(),
            m.access,
            m.name.as_bytes(),
            m.desc.as_bytes(),
        )?;
        self.attribute(out, b"StackMapTable", |w, o| {
            w.frames(o, &frames, &initial, layout)
        })
    }

    fn frames(
        &mut self,
        o: &mut Vec<u8>,
        frames: &[(u32, &'n Frame<'a>)],
        initial: &[VType<'_>],
        layout: &Layout,
    ) -> Result<()> {
        put_u16(o, len_u16(frames.len())?);
        let mut prev_pc: i64 = -1;
        let mut prev = initial;
        for &(pc, f) in frames {
            let delta = (pc as i64 - prev_pc - 1) as u16;
            prev_pc = pc as i64;
            let locals = &f.locals[..];
            let same_locals = locals == prev;
            if f.stack.is_empty() && same_locals {
                if delta < 64 {
                    o.push(delta as u8);
                } else {
                    o.push(251);
                    put_u16(o, delta);
                }
            } else if f.stack.len() == 1 && same_locals {
                if delta < 64 {
                    o.push(64 + delta as u8);
                } else {
                    o.push(247);
                    put_u16(o, delta);
                }
                self.vtype(o, &f.stack[0], layout)?;
            } else if f.stack.is_empty()
                && locals.len() < prev.len()
                && prev.len() - locals.len() <= 3
                && prev.starts_with(locals)
            {
                o.push((251 - (prev.len() - locals.len())) as u8);
                put_u16(o, delta);
            } else if f.stack.is_empty()
                && locals.len() > prev.len()
                && locals.len() - prev.len() <= 3
                && locals.starts_with(prev)
            {
                o.push((251 + (locals.len() - prev.len())) as u8);
                put_u16(o, delta);
                for v in &locals[prev.len()..] {
                    self.vtype(o, v, layout)?;
                }
            } else {
                o.push(255);
                put_u16(o, delta);
                put_u16(o, len_u16(locals.len())?);
                for v in locals {
                    self.vtype(o, v, layout)?;
                }
                put_u16(o, len_u16(f.stack.len())?);
                for v in &f.stack {
                    self.vtype(o, v, layout)?;
                }
            }
            prev = locals;
        }
        Ok(())
    }
}

/// Bytecode offsets of every element of an instruction list.
struct Layout {
    /// `offsets[i]` is the offset of element `i`; the last entry is the code length.
    offsets: Vec<u32>,
    /// Whether jump `i` needs the 32-bit (`goto_w`) form.
    wide: Vec<bool>,
    /// Index of the element that places each label.
    labels: HashMap<Label, usize>,
}

impl Layout {
    /// Assigns offsets, widening jumps that don't fit in 16 bits until the
    /// layout is stable (widening only grows code, so this terminates).
    fn compute(insns: &[Insn<'_>], operands: &[u16], has_frames: bool) -> Result<Self> {
        let labels = insns
            .iter()
            .enumerate()
            .filter_map(|(i, insn)| match insn {
                Insn::Label(l) => Some((*l, i)),
                _ => None,
            })
            .collect();
        let mut layout = Layout {
            offsets: vec![0; insns.len() + 1],
            wide: vec![false; insns.len()],
            labels,
        };
        loop {
            let mut pc = 0u32;
            for (i, insn) in insns.iter().enumerate() {
                layout.offsets[i] = pc;
                pc += insn_size(insn, operands[i], layout.wide[i], pc)?;
            }
            layout.offsets[insns.len()] = pc;
            if pc > 65535 {
                return Err(Error::CodeTooLarge);
            }
            let mut changed = false;
            for (i, insn) in insns.iter().enumerate() {
                let Insn::Jump(op, target) = insn else {
                    continue;
                };
                if layout.wide[i] {
                    continue;
                }
                let delta = layout.pc(target)? as i64 - layout.offsets[i] as i64;
                if i16::try_from(delta).is_err() {
                    if has_frames && op.is_conditional_jump() {
                        return Err(Error::JumpTooFar);
                    }
                    layout.wide[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if layout.code_len() == 0 {
            return Err(Error::InvalidInstruction("empty method body"));
        }
        Ok(layout)
    }

    fn code_len(&self) -> u32 {
        *self.offsets.last().unwrap()
    }

    /// Offset of a placed label.
    fn pc(&self, l: &Label) -> Result<u32> {
        self.labels
            .get(l)
            .map(|&i| self.offsets[i])
            .ok_or(Error::UnplacedLabel(l.0))
    }
}

/// Maps a load/store/ret opcode to its normalized form.
fn var_opcode(op: Opcode) -> Result<Opcode> {
    let b = op as u8;
    Ok(match b {
        21..=25 | 54..=58 | 169 => op,
        26..=45 => Opcode::from_u8(21 + (b - 26) / 4).unwrap(),
        59..=78 => Opcode::from_u8(54 + (b - 59) / 4).unwrap(),
        _ => {
            return Err(Error::InvalidInstruction(
                "Insn::Var with a non-variable opcode",
            ));
        }
    })
}

fn jump_opcode(op: Opcode) -> Result<Opcode> {
    Ok(match op {
        Opcode::GotoW => Opcode::Goto,
        Opcode::JsrW => Opcode::Jsr,
        op if op.is_jump() => op,
        _ => {
            return Err(Error::InvalidInstruction(
                "Insn::Jump with a non-jump opcode",
            ));
        }
    })
}

fn switch_padding(pc: u32) -> u32 {
    (4 - (pc + 1) % 4) % 4
}

pub(crate) fn insn_size(insn: &Insn<'_>, operand: u16, wide: bool, pc: u32) -> Result<u32> {
    Ok(match insn {
        Insn::Label(_) | Insn::LineNumber { .. } | Insn::Frame(_) => 0,
        Insn::Simple(_) => 1,
        Insn::Int(op, _) => match op {
            Opcode::Sipush => 3,
            _ => 2,
        },
        Insn::Var(op, var) => {
            let op = var_opcode(*op)?;
            if op != Opcode::Ret && *var <= 3 {
                1
            } else if *var <= 255 {
                2
            } else {
                4
            }
        }
        Insn::Type(..) | Insn::Field { .. } => 3,
        Insn::Method { op, .. } => {
            if *op == Opcode::Invokeinterface {
                5
            } else {
                3
            }
        }
        Insn::InvokeDynamic { .. } => 5,
        Insn::Jump(op, _) => {
            if !wide {
                3
            } else if jump_opcode(*op)?.is_conditional_jump() {
                8
            } else {
                5
            }
        }
        Insn::Ldc(c) => {
            if c.is_wide() || operand > 255 {
                3
            } else {
                2
            }
        }
        Insn::Iinc { var, incr } => {
            if *var <= 255 && i8::try_from(*incr).is_ok() {
                3
            } else {
                6
            }
        }
        Insn::TableSwitch { targets, .. } => 1 + switch_padding(pc) + 12 + 4 * targets.len() as u32,
        Insn::LookupSwitch { pairs, .. } => 1 + switch_padding(pc) + 8 + 8 * pairs.len() as u32,
        Insn::MultiANewArray { .. } => 4,
    })
}

fn emit(
    out: &mut Vec<u8>,
    insn: &Insn<'_>,
    operand: u16,
    wide: bool,
    pc: u32,
    layout: &Layout,
) -> Result<()> {
    let rel = |l: &Label| -> Result<i32> { Ok(layout.pc(l)? as i32 - pc as i32) };
    match insn {
        Insn::Label(_) | Insn::LineNumber { .. } | Insn::Frame(_) => {}
        Insn::Simple(op) => {
            if !op.is_simple() {
                return Err(Error::InvalidInstruction(
                    "Insn::Simple with an opcode that has operands",
                ));
            }
            out.push(*op as u8);
        }
        Insn::Int(op, v) => {
            out.push(*op as u8);
            match op {
                Opcode::Bipush => out.push(*v as i8 as u8),
                Opcode::Sipush => put_u16(out, *v as i16 as u16),
                Opcode::Newarray => out.push(*v as u8),
                _ => return Err(Error::InvalidInstruction("Insn::Int with a wrong opcode")),
            }
        }
        Insn::Var(op, var) => {
            let op = var_opcode(*op)?;
            let b = op as u8;
            if op != Opcode::Ret && *var <= 3 {
                let base = if b <= 25 {
                    26 + (b - 21) * 4
                } else {
                    59 + (b - 54) * 4
                };
                out.push(base + *var as u8);
            } else if *var <= 255 {
                out.push(b);
                out.push(*var as u8);
            } else {
                out.push(Opcode::Wide as u8);
                out.push(b);
                put_u16(out, *var);
            }
        }
        Insn::Type(op, _) => {
            if !matches!(
                op,
                Opcode::New | Opcode::Anewarray | Opcode::Checkcast | Opcode::Instanceof
            ) {
                return Err(Error::InvalidInstruction("Insn::Type with a wrong opcode"));
            }
            out.push(*op as u8);
            put_u16(out, operand);
        }
        Insn::Field { op, .. } => {
            if !matches!(
                op,
                Opcode::Getstatic | Opcode::Putstatic | Opcode::Getfield | Opcode::Putfield
            ) {
                return Err(Error::InvalidInstruction("Insn::Field with a wrong opcode"));
            }
            out.push(*op as u8);
            put_u16(out, operand);
        }
        Insn::Method { op, desc, .. } => {
            out.push(*op as u8);
            put_u16(out, operand);
            match op {
                Opcode::Invokeinterface => {
                    let (args, _) = method_sizes(desc.as_bytes())?;
                    out.push((args + 1) as u8);
                    out.push(0);
                }
                Opcode::Invokevirtual | Opcode::Invokespecial | Opcode::Invokestatic => {}
                _ => {
                    return Err(Error::InvalidInstruction(
                        "Insn::Method with a wrong opcode",
                    ));
                }
            }
        }
        Insn::InvokeDynamic { .. } => {
            out.push(Opcode::Invokedynamic as u8);
            put_u16(out, operand);
            put_u16(out, 0);
        }
        Insn::Jump(op, target) => {
            let op = jump_opcode(*op)?;
            let delta = rel(target)?;
            if !wide {
                out.push(op as u8);
                put_u16(out, delta as i16 as u16);
            } else if op.is_conditional_jump() {
                // if!cond +8; goto_w target
                out.push(op.invert_condition().unwrap() as u8);
                put_u16(out, 8);
                out.push(Opcode::GotoW as u8);
                put_u32(out, (delta - 3) as u32);
            } else {
                out.push(if op == Opcode::Jsr {
                    Opcode::JsrW
                } else {
                    Opcode::GotoW
                } as u8);
                put_u32(out, delta as u32);
            }
        }
        Insn::Ldc(c) => {
            if c.is_wide() {
                out.push(Opcode::Ldc2W as u8);
                put_u16(out, operand);
            } else if operand <= 255 {
                out.push(Opcode::Ldc as u8);
                out.push(operand as u8);
            } else {
                out.push(Opcode::LdcW as u8);
                put_u16(out, operand);
            }
        }
        Insn::Iinc { var, incr } => {
            if *var <= 255 && i8::try_from(*incr).is_ok() {
                out.push(Opcode::Iinc as u8);
                out.push(*var as u8);
                out.push(*incr as i8 as u8);
            } else {
                out.push(Opcode::Wide as u8);
                out.push(Opcode::Iinc as u8);
                put_u16(out, *var);
                put_u16(out, *incr as u16);
            }
        }
        Insn::TableSwitch {
            low,
            high,
            default,
            targets,
        } => {
            if (*high as i64 - *low as i64 + 1) != targets.len() as i64 {
                return Err(Error::InvalidInstruction(
                    "tableswitch target count does not match its range",
                ));
            }
            out.push(Opcode::Tableswitch as u8);
            out.extend(std::iter::repeat_n(0, switch_padding(pc) as usize));
            put_u32(out, rel(default)? as u32);
            put_u32(out, *low as u32);
            put_u32(out, *high as u32);
            for t in targets {
                put_u32(out, rel(t)? as u32);
            }
        }
        Insn::LookupSwitch { default, pairs } => {
            out.push(Opcode::Lookupswitch as u8);
            out.extend(std::iter::repeat_n(0, switch_padding(pc) as usize));
            put_u32(out, rel(default)? as u32);
            put_u32(out, pairs.len() as u32);
            let mut sorted: Vec<&(i32, Label)> = pairs.iter().collect();
            sorted.sort_by_key(|(k, _)| *k);
            for (k, l) in sorted {
                put_u32(out, *k as u32);
                put_u32(out, rel(l)? as u32);
            }
        }
        Insn::MultiANewArray { dims, .. } => {
            out.push(Opcode::Multianewarray as u8);
            put_u16(out, operand);
            out.push(*dims);
        }
    }
    Ok(())
}
