//! Building a [`ClassNode`] from a [`ClassFile`].

use std::borrow::Cow;

use crate::access::AccessFlags;
use crate::cursor::Cursor;
use crate::descriptor;
use crate::error::{Error, Result};
use crate::jstr::JStr;
use crate::opcode::Opcode;
use crate::pool::{ConstantPool, PoolEntry, tag};
use crate::raw::{ClassFile, RawAttribute, RawMember, parse_attributes};
use crate::tree::*;

/// Options for [`ClassNode::parse_with`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ParseOptions {
    /// Drop `SourceFile`, `SourceDebugExtension`, `LineNumberTable`,
    /// `LocalVariableTable` and `LocalVariableTypeTable`.
    pub skip_debug: bool,
    /// Drop `StackMapTable` frames (they must then be recomputed before the
    /// class can be loaded with verification enabled).
    pub skip_frames: bool,
}

/// Limit on nesting of dynamic constants in bootstrap arguments.
const MAX_DYNAMIC_DEPTH: u32 = 32;

impl<'a> ClassNode<'a> {
    /// Parses a class file into a tree. Strings borrow `bytes`.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        Self::parse_with(bytes, ParseOptions::default())
    }

    /// Parses a class file into a tree with options.
    pub fn parse_with(bytes: &'a [u8], options: ParseOptions) -> Result<Self> {
        Self::from_class_file(&ClassFile::parse(bytes)?, options)
    }

    /// Decodes a [`ClassFile`] into a tree.
    pub fn from_class_file(cf: &ClassFile<'a>, options: ParseOptions) -> Result<Self> {
        let pool = &cf.pool;
        let mut bootstrap_raw = None;
        for a in &cf.attributes {
            if pool.utf8_bytes(a.name_index)? == b"BootstrapMethods" {
                bootstrap_raw = Some(a.data);
            }
        }
        let rd = Reader {
            pool,
            bootstrap: parse_bootstrap_index(bootstrap_raw)?,
            class_name: pool.class_bytes(cf.this_class)?,
            options,
        };

        let mut node = ClassNode::new(pool.class(cf.this_class)?, pool.opt_class(cf.super_class)?);
        node.minor_version = cf.minor_version;
        node.major_version = cf.major_version;
        node.access = cf.access;
        node.interfaces = cf.interfaces().collect::<Result<_>>()?;
        node.origin = Origin {
            pool: Some(pool.clone()),
            bootstrap_methods: bootstrap_raw,
        };

        for a in &cf.attributes {
            let name = pool.utf8_bytes(a.name_index)?;
            let mut c = Cursor::with_base(a.data, a.offset);
            match name {
                b"BootstrapMethods" => {}
                b"SourceFile" => {
                    if !options.skip_debug {
                        node.source_file = Some(pool.utf8(c.u16()?)?);
                    }
                }
                b"SourceDebugExtension" if options.skip_debug => {}
                b"Signature" => node.signature = Some(pool.utf8(c.u16()?)?),
                b"InnerClasses" => {
                    let n = c.u16()?;
                    for _ in 0..n {
                        node.inner_classes.push(InnerClass {
                            name: pool.class(c.u16()?)?,
                            outer_name: pool.opt_class(c.u16()?)?,
                            inner_name: pool.opt_utf8(c.u16()?)?,
                            access: AccessFlags(c.u16()?),
                        });
                    }
                }
                b"EnclosingMethod" => {
                    let owner = pool.class(c.u16()?)?;
                    let m = c.u16()?;
                    let method = if m == 0 {
                        None
                    } else {
                        Some(pool.name_and_type(m)?)
                    };
                    node.enclosing_method = Some(EnclosingMethod { owner, method });
                }
                b"NestHost" => node.nest_host = Some(pool.class(c.u16()?)?),
                b"NestMembers" => node.nest_members = class_list(pool, &mut c)?,
                b"PermittedSubclasses" => node.permitted_subclasses = class_list(pool, &mut c)?,
                _ => node.attributes.push(raw(pool, a)?),
            }
        }

        node.fields.reserve_exact(cf.fields.len());
        for f in &cf.fields {
            node.fields.push(rd.field(f)?);
        }
        node.methods.reserve_exact(cf.methods.len());
        for m in &cf.methods {
            node.methods.push(rd.method(m)?);
        }
        Ok(node)
    }
}

fn raw<'a>(pool: &ConstantPool<'a>, a: &RawAttribute<'a>) -> Result<Attribute<'a>> {
    Ok(Attribute {
        name: pool.utf8(a.name_index)?,
        data: Cow::Borrowed(a.data),
    })
}

fn class_list<'a>(pool: &ConstantPool<'a>, c: &mut Cursor<'a>) -> Result<Vec<JStr<'a>>> {
    let n = c.u16()?;
    (0..n).map(|_| pool.class(c.u16()?)).collect()
}

/// `(bootstrap method handle index, raw u2 argument indices)` for each entry.
type BootstrapEntry<'a> = (u16, &'a [u8]);

fn parse_bootstrap_index(data: Option<&[u8]>) -> Result<Vec<BootstrapEntry<'_>>> {
    let Some(data) = data else {
        return Ok(Vec::new());
    };
    let mut c = Cursor::new(data);
    let n = c.u16()?;
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let handle = c.u16()?;
        let argc = c.u16()? as usize;
        out.push((handle, c.bytes(argc * 2)?));
    }
    Ok(out)
}

struct Reader<'a, 'c> {
    pool: &'c ConstantPool<'a>,
    bootstrap: Vec<BootstrapEntry<'a>>,
    class_name: &'a [u8],
    options: ParseOptions,
}

impl<'a> Reader<'a, '_> {
    fn constant(&self, index: u16, depth: u32) -> Result<Constant<'a>> {
        let p = self.pool;
        Ok(match p.get(index)? {
            PoolEntry::Integer(v) => Constant::Int(v),
            PoolEntry::Float(v) => Constant::Float(v),
            PoolEntry::Long(v) => Constant::Long(v),
            PoolEntry::Double(v) => Constant::Double(v),
            PoolEntry::String { string } => Constant::String(p.utf8(string)?),
            PoolEntry::Class { name } => Constant::Class(p.utf8(name)?),
            PoolEntry::MethodType { descriptor } => Constant::MethodType(p.utf8(descriptor)?),
            PoolEntry::MethodHandle { .. } => Constant::MethodHandle(self.handle(index)?),
            PoolEntry::Dynamic {
                bootstrap,
                name_and_type,
            } => {
                if depth > MAX_DYNAMIC_DEPTH {
                    return Err(Error::Malformed("dynamic constants nested too deeply"));
                }
                let (name, desc) = p.name_and_type(name_and_type)?;
                let (bootstrap, args) = self.bootstrap(bootstrap, depth + 1)?;
                Constant::Dynamic(Box::new(ConstantDynamic {
                    name,
                    desc,
                    bootstrap,
                    args,
                }))
            }
            _ => {
                return Err(Error::WrongConstantType {
                    index,
                    expected: "loadable constant",
                });
            }
        })
    }

    fn handle(&self, index: u16) -> Result<Handle<'a>> {
        match self.pool.get(index)? {
            PoolEntry::MethodHandle { kind, reference } => {
                let kind =
                    HandleKind::from_u8(kind).ok_or(Error::Malformed("bad method handle kind"))?;
                let r = self.pool.member_ref(reference)?;
                Ok(Handle {
                    kind,
                    owner: r.owner,
                    name: r.name,
                    desc: r.desc,
                    interface: r.interface,
                })
            }
            _ => Err(Error::WrongConstantType {
                index,
                expected: "MethodHandle",
            }),
        }
    }

    fn bootstrap(&self, index: u16, depth: u32) -> Result<(Handle<'a>, Vec<Constant<'a>>)> {
        let (handle, args) = *self
            .bootstrap
            .get(index as usize)
            .ok_or(Error::BadAttribute {
                name: "BootstrapMethods",
            })?;
        let handle = self.handle(handle)?;
        let args = args
            .chunks_exact(2)
            .map(|b| self.constant(u16::from_be_bytes([b[0], b[1]]), depth))
            .collect::<Result<_>>()?;
        Ok((handle, args))
    }

    fn field(&self, f: &RawMember<'a>) -> Result<FieldNode<'a>> {
        let p = self.pool;
        let mut node = FieldNode {
            access: f.access,
            name: p.utf8(f.name_index)?,
            desc: p.utf8(f.descriptor_index)?,
            signature: None,
            constant_value: None,
            attributes: Vec::new(),
        };
        for a in &f.attributes {
            let mut c = Cursor::with_base(a.data, a.offset);
            match p.utf8_bytes(a.name_index)? {
                b"ConstantValue" => {
                    let i = c.u16()?;
                    match p.tag(i)? {
                        tag::INTEGER | tag::FLOAT | tag::LONG | tag::DOUBLE | tag::STRING => {}
                        _ => {
                            return Err(Error::BadAttribute {
                                name: "ConstantValue",
                            });
                        }
                    }
                    node.constant_value = Some(self.constant(i, 0)?);
                }
                b"Signature" => node.signature = Some(p.utf8(c.u16()?)?),
                _ => node.attributes.push(raw(p, a)?),
            }
        }
        Ok(node)
    }

    fn method(&self, m: &RawMember<'a>) -> Result<MethodNode<'a>> {
        let p = self.pool;
        let desc_bytes = p.utf8_bytes(m.descriptor_index)?;
        let name_bytes = p.utf8_bytes(m.name_index)?;
        let mut node = MethodNode {
            access: m.access,
            name: JStr::from_mutf8(name_bytes),
            desc: JStr::from_mutf8(desc_bytes),
            signature: None,
            exceptions: Vec::new(),
            code: None,
            attributes: Vec::new(),
        };
        for a in &m.attributes {
            let mut c = Cursor::with_base(a.data, a.offset);
            match p.utf8_bytes(a.name_index)? {
                b"Code" => {
                    node.code = Some(self.code(a, m.access, name_bytes, desc_bytes)?);
                }
                b"Exceptions" => node.exceptions = class_list(p, &mut c)?,
                b"Signature" => node.signature = Some(p.utf8(c.u16()?)?),
                _ => node.attributes.push(raw(p, a)?),
            }
        }
        Ok(node)
    }

    fn code(
        &self,
        attr: &RawAttribute<'a>,
        access: AccessFlags,
        name: &'a [u8],
        desc: &'a [u8],
    ) -> Result<Code<'a>> {
        let p = self.pool;
        let mut c = Cursor::with_base(attr.data, attr.offset);
        let max_stack = c.u16()?;
        let max_locals = c.u16()?;
        let code_len = c.u32()? as usize;
        if code_len == 0 || code_len > 65535 {
            return Err(Error::BadAttribute { name: "Code" });
        }
        let bytecode = c.bytes(code_len)?;
        let n_handlers = c.u16()?;
        let mut try_catch_blocks = Vec::with_capacity(n_handlers as usize);
        for _ in 0..n_handlers {
            try_catch_blocks.push(TryCatchBlock {
                start: Label(c.u16()? as u32),
                end: Label(c.u16()? as u32),
                handler: Label(c.u16()? as u32),
                catch_type: p.opt_class(c.u16()?)?,
            });
        }
        let attrs = parse_attributes(&mut c)?;

        // Pass 1: decode instructions with labels holding raw offsets.
        let mut is_start = vec![false; code_len + 1];
        is_start[code_len] = true;
        let mut decoded: Vec<(u32, Insn<'a>)> = Vec::with_capacity(code_len / 2);
        let mut bc = Cursor::new(bytecode);
        while !bc.is_empty() {
            let off = bc.pos();
            is_start[off] = true;
            let insn = self.decode_insn(&mut bc, off as u32, code_len)?;
            decoded.push((off as u32, insn));
        }

        let mut lines: Vec<(u32, u16)> = Vec::new();
        let mut local_variables: Vec<LocalVariable<'a>> = Vec::new();
        let mut frames: Vec<(u32, Frame<'a>)> = Vec::new();
        let mut attributes = Vec::new();
        for a in &attrs {
            let mut ac = Cursor::with_base(a.data, a.offset);
            match p.utf8_bytes(a.name_index)? {
                b"LineNumberTable" if self.options.skip_debug => {}
                b"LineNumberTable" => {
                    let n = ac.u16()?;
                    lines.reserve(n as usize);
                    for _ in 0..n {
                        lines.push((ac.u16()? as u32, ac.u16()?));
                    }
                }
                b"LocalVariableTable" | b"LocalVariableTypeTable" if self.options.skip_debug => {}
                b"LocalVariableTable" => {
                    let n = ac.u16()?;
                    for _ in 0..n {
                        let start = ac.u16()? as u32;
                        let len = ac.u16()? as u32;
                        local_variables.push(LocalVariable {
                            start: Label(start),
                            end: Label(start + len),
                            name: p.utf8(ac.u16()?)?,
                            desc: p.utf8(ac.u16()?)?,
                            signature: None,
                            index: ac.u16()?,
                        });
                    }
                }
                b"LocalVariableTypeTable" => {
                    let n = ac.u16()?;
                    for _ in 0..n {
                        let start = ac.u16()? as u32;
                        let len = ac.u16()? as u32;
                        let name = p.utf8(ac.u16()?)?;
                        let signature = p.utf8(ac.u16()?)?;
                        let index = ac.u16()?;
                        let matching = local_variables.iter_mut().find(|v| {
                            v.start.0 == start
                                && v.end.0 == start + len
                                && v.index == index
                                && v.name == name
                                && v.signature.is_none()
                        });
                        match matching {
                            Some(v) => v.signature = Some(signature),
                            None => local_variables.push(LocalVariable {
                                start: Label(start),
                                end: Label(start + len),
                                name,
                                desc: JStr::default(),
                                signature: Some(signature),
                                index,
                            }),
                        }
                    }
                }
                b"StackMapTable" if self.options.skip_frames => {}
                b"StackMapTable" => {
                    let initial = initial_locals(self.class_name, access, name, desc)?;
                    frames = self.stack_map_table(&mut ac, initial)?;
                }
                _ => attributes.push(raw(p, a)?),
            }
        }

        // Pass 2: collect every referenced offset and assign label ids in
        // offset order.
        let mut target = vec![false; code_len + 1];
        let mut mark = |l: Label| -> Result<()> {
            let o = l.0 as usize;
            if o > code_len || !is_start[o] {
                return Err(Error::BadCodeOffset { offset: l.0 });
            }
            target[o] = true;
            Ok(())
        };
        let mut err = Ok(());
        let mut mark_ok = |l: Label| {
            if err.is_ok() {
                err = mark(l);
            }
        };
        for (_, insn) in &decoded {
            insn.labels(&mut mark_ok);
        }
        for t in &try_catch_blocks {
            mark_ok(t.start);
            mark_ok(t.end);
            mark_ok(t.handler);
        }
        for v in &local_variables {
            mark_ok(v.start);
            mark_ok(v.end);
        }
        for &(pc, _) in &lines {
            mark_ok(Label(pc));
        }
        for (off, f) in &frames {
            if *off as usize >= code_len || !is_start[*off as usize] {
                return Err(Error::BadCodeOffset { offset: *off });
            }
            Insn::Frame(f.clone()).labels(&mut mark_ok);
        }
        err?;

        let mut ids = vec![u32::MAX; code_len + 1];
        let mut next_label = 0u32;
        for (o, &t) in target.iter().enumerate() {
            if t {
                ids[o] = next_label;
                next_label += 1;
            }
        }
        let relabel = |l: &mut Label| l.0 = ids[l.0 as usize];
        for t in &mut try_catch_blocks {
            relabel(&mut t.start);
            relabel(&mut t.end);
            relabel(&mut t.handler);
        }
        for v in &mut local_variables {
            relabel(&mut v.start);
            relabel(&mut v.end);
        }

        // Pass 3: merge instructions with labels, line numbers and frames.
        lines.sort_by_key(|&(pc, _)| pc);
        let mut lines = lines.into_iter().peekable();
        let mut frames = frames.into_iter().peekable();
        let mut insns = Vec::with_capacity(decoded.len() + next_label as usize + 8);
        let mut emit_pseudo = |off: u32, insns: &mut Vec<Insn<'a>>| {
            let id = ids[off as usize];
            if id != u32::MAX {
                insns.push(Insn::Label(Label(id)));
            }
            while let Some(&(pc, line)) = lines.peek() {
                if pc != off {
                    break;
                }
                insns.push(Insn::LineNumber {
                    line,
                    start: Label(id),
                });
                lines.next();
            }
            while let Some((pc, _)) = frames.peek() {
                if *pc != off {
                    break;
                }
                let (_, mut f) = frames.next().unwrap();
                for v in f.locals.iter_mut().chain(f.stack.iter_mut()) {
                    if let VType::Uninitialized(l) = v {
                        relabel(l);
                    }
                }
                insns.push(Insn::Frame(f));
            }
        };
        for (off, mut insn) in decoded {
            emit_pseudo(off, &mut insns);
            insn.labels_mut(relabel);
            insns.push(insn);
        }
        emit_pseudo(code_len as u32, &mut insns);

        Ok(Code {
            max_stack,
            max_locals,
            insns,
            try_catch_blocks,
            local_variables,
            attributes,
            next_label,
        })
    }

    fn decode_insn(&self, c: &mut Cursor<'a>, off: u32, code_len: usize) -> Result<Insn<'a>> {
        let p = self.pool;
        let b = c.u8()?;
        let op = Opcode::from_u8(b).ok_or(Error::BadOpcode {
            offset: off,
            opcode: b,
        })?;
        let target = |rel: i32| -> Result<Label> {
            let t = off as i64 + rel as i64;
            if t < 0 || t >= code_len as i64 {
                return Err(Error::BadCodeOffset {
                    offset: t.max(0) as u32,
                });
            }
            Ok(Label(t as u32))
        };
        Ok(match b {
            _ if op.is_simple() => Insn::Simple(op),
            16 => Insn::Int(op, c.i8()? as i32),
            17 => Insn::Int(op, c.i16()? as i32),
            188 => Insn::Int(op, c.u8()? as i32),
            18 => Insn::Ldc(self.constant(c.u8()? as u16, 0)?),
            19 | 20 => Insn::Ldc(self.constant(c.u16()?, 0)?),
            21..=25 | 54..=58 | 169 => Insn::Var(op, c.u8()? as u16),
            26..=45 => Insn::Var(
                Opcode::from_u8(21 + (b - 26) / 4).unwrap(),
                ((b - 26) % 4) as u16,
            ),
            59..=78 => Insn::Var(
                Opcode::from_u8(54 + (b - 59) / 4).unwrap(),
                ((b - 59) % 4) as u16,
            ),
            132 => Insn::Iinc {
                var: c.u8()? as u16,
                incr: c.i8()? as i16,
            },
            153..=168 | 198 | 199 => Insn::Jump(op, target(c.i16()? as i32)?),
            200 => Insn::Jump(Opcode::Goto, target(c.i32()?)?),
            201 => Insn::Jump(Opcode::Jsr, target(c.i32()?)?),
            170 => {
                c.skip((4 - (off as usize + 1) % 4) % 4)?;
                let default = target(c.i32()?)?;
                let low = c.i32()?;
                let high = c.i32()?;
                if high < low || (high as i64 - low as i64) >= code_len as i64 {
                    return Err(Error::BadOpcode {
                        offset: off,
                        opcode: b,
                    });
                }
                let targets = (low..=high)
                    .map(|_| target(c.i32()?))
                    .collect::<Result<Vec<_>>>()?;
                Insn::TableSwitch {
                    low,
                    high,
                    default,
                    targets,
                }
            }
            171 => {
                c.skip((4 - (off as usize + 1) % 4) % 4)?;
                let default = target(c.i32()?)?;
                let n = c.i32()?;
                if n < 0 || n as usize > code_len {
                    return Err(Error::BadOpcode {
                        offset: off,
                        opcode: b,
                    });
                }
                let pairs = (0..n)
                    .map(|_| Ok((c.i32()?, target(c.i32()?)?)))
                    .collect::<Result<Vec<_>>>()?;
                Insn::LookupSwitch { default, pairs }
            }
            178..=181 => {
                let i = c.u16()?;
                let r = p.member_ref(i)?;
                if r.tag != tag::FIELDREF {
                    return Err(Error::WrongConstantType {
                        index: i,
                        expected: "Fieldref",
                    });
                }
                Insn::Field {
                    op,
                    owner: r.owner,
                    name: r.name,
                    desc: r.desc,
                }
            }
            182..=185 => {
                let i = c.u16()?;
                let r = p.member_ref(i)?;
                if r.tag == tag::FIELDREF {
                    return Err(Error::WrongConstantType {
                        index: i,
                        expected: "Methodref",
                    });
                }
                if b == 185 {
                    c.skip(2)?;
                }
                Insn::Method {
                    op,
                    owner: r.owner,
                    name: r.name,
                    desc: r.desc,
                    interface: r.interface,
                }
            }
            186 => {
                let i = c.u16()?;
                c.skip(2)?;
                match p.get(i)? {
                    PoolEntry::InvokeDynamic {
                        bootstrap,
                        name_and_type,
                    } => {
                        let (name, desc) = p.name_and_type(name_and_type)?;
                        let (bootstrap, args) = self.bootstrap(bootstrap, 0)?;
                        Insn::InvokeDynamic {
                            name,
                            desc,
                            bootstrap,
                            args,
                        }
                    }
                    _ => {
                        return Err(Error::WrongConstantType {
                            index: i,
                            expected: "InvokeDynamic",
                        });
                    }
                }
            }
            187 | 189 | 192 | 193 => Insn::Type(op, p.class(c.u16()?)?),
            197 => Insn::MultiANewArray {
                desc: p.class(c.u16()?)?,
                dims: c.u8()?,
            },
            196 => {
                let wb = c.u8()?;
                match wb {
                    132 => Insn::Iinc {
                        var: c.u16()?,
                        incr: c.i16()?,
                    },
                    21..=25 | 54..=58 | 169 => Insn::Var(Opcode::from_u8(wb).unwrap(), c.u16()?),
                    _ => {
                        return Err(Error::BadOpcode {
                            offset: off + 1,
                            opcode: wb,
                        });
                    }
                }
            }
            _ => {
                return Err(Error::BadOpcode {
                    offset: off,
                    opcode: b,
                });
            }
        })
    }

    fn stack_map_table(
        &self,
        c: &mut Cursor<'a>,
        mut locals: Vec<VType<'a>>,
    ) -> Result<Vec<(u32, Frame<'a>)>> {
        const BAD: Error = Error::BadAttribute {
            name: "StackMapTable",
        };
        let n = c.u16()?;
        let mut out = Vec::with_capacity(n as usize);
        let mut prev: i64 = -1;
        for _ in 0..n {
            let ft = c.u8()?;
            let (delta, stack) = match ft {
                0..=63 => (ft as u16, Vec::new()),
                64..=127 => (ft as u16 - 64, vec![self.vtype(c)?]),
                247 => (c.u16()?, vec![self.vtype(c)?]),
                248..=250 => {
                    let delta = c.u16()?;
                    let k = (251 - ft) as usize;
                    if k > locals.len() {
                        return Err(BAD);
                    }
                    locals.truncate(locals.len() - k);
                    (delta, Vec::new())
                }
                251 => (c.u16()?, Vec::new()),
                252..=254 => {
                    let delta = c.u16()?;
                    for _ in 0..(ft - 251) {
                        locals.push(self.vtype(c)?);
                    }
                    (delta, Vec::new())
                }
                255 => {
                    let delta = c.u16()?;
                    let nl = c.u16()?;
                    locals = (0..nl).map(|_| self.vtype(c)).collect::<Result<_>>()?;
                    let ns = c.u16()?;
                    (
                        delta,
                        (0..ns).map(|_| self.vtype(c)).collect::<Result<_>>()?,
                    )
                }
                _ => return Err(BAD),
            };
            prev += delta as i64 + 1;
            if prev > u16::MAX as i64 {
                return Err(BAD);
            }
            out.push((
                prev as u32,
                Frame {
                    locals: locals.clone(),
                    stack,
                },
            ));
        }
        Ok(out)
    }

    fn vtype(&self, c: &mut Cursor<'a>) -> Result<VType<'a>> {
        Ok(match c.u8()? {
            0 => VType::Top,
            1 => VType::Integer,
            2 => VType::Float,
            3 => VType::Double,
            4 => VType::Long,
            5 => VType::Null,
            6 => VType::UninitializedThis,
            7 => VType::Object(self.pool.class(c.u16()?)?),
            8 => VType::Uninitialized(Label(c.u16()? as u32)),
            _ => {
                return Err(Error::BadAttribute {
                    name: "StackMapTable",
                });
            }
        })
    }
}

/// Locals of the implicit first frame of a method, derived from its descriptor.
pub(crate) fn initial_locals<'x>(
    class_name: &'x [u8],
    access: AccessFlags,
    name: &[u8],
    desc: &'x [u8],
) -> Result<Vec<VType<'x>>> {
    let mut locals = Vec::new();
    if !access.contains(AccessFlags::STATIC) {
        if name == b"<init>" && class_name != b"java/lang/Object" {
            locals.push(VType::UninitializedThis);
        } else {
            locals.push(VType::Object(JStr::from_mutf8(class_name)));
        }
    }
    let (params, _) = descriptor::method_types(desc)?;
    for p in params {
        locals.push(vtype_of_descriptor(p));
    }
    Ok(locals)
}

/// The verification type of a value with the given field descriptor.
pub(crate) fn vtype_of_descriptor(desc: &[u8]) -> VType<'_> {
    match desc[0] {
        b'B' | b'C' | b'I' | b'S' | b'Z' => VType::Integer,
        b'F' => VType::Float,
        b'J' => VType::Long,
        b'D' => VType::Double,
        b'L' => VType::Object(JStr::from_mutf8(&desc[1..desc.len() - 1])),
        _ => VType::Object(JStr::from_mutf8(desc)),
    }
}
