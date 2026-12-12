//! Low-level, zero-copy view of a class file.
//!
//! [`ClassFile::parse`] only walks the structure: it records where every
//! constant pool entry, member and attribute is, without decoding names or
//! bytecode. Use it when you need to look at a class cheaply (for example
//! to decide in a class-load hook whether a class needs patching at all),
//! and convert it into a [`ClassNode`](crate::ClassNode) when you need to
//! change it.

use crate::access::AccessFlags;
use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::jstr::JStr;
use crate::pool::ConstantPool;

/// An attribute whose contents are left undecoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawAttribute<'a> {
    /// Index of the attribute name in the constant pool.
    pub name_index: u16,
    /// The attribute body (after `attribute_length`).
    pub data: &'a [u8],
    /// Offset of `data` in the class file, for error reporting.
    pub offset: usize,
}

/// A field or method, with undecoded attributes.
#[derive(Debug, Clone)]
pub struct RawMember<'a> {
    pub access: AccessFlags,
    pub name_index: u16,
    pub descriptor_index: u16,
    pub attributes: Vec<RawAttribute<'a>>,
}

/// A parsed but undecoded class file that borrows its input.
#[derive(Debug, Clone)]
pub struct ClassFile<'a> {
    pub bytes: &'a [u8],
    pub minor_version: u16,
    pub major_version: u16,
    pub pool: ConstantPool<'a>,
    pub access: AccessFlags,
    pub this_class: u16,
    pub super_class: u16,
    interfaces: &'a [u8],
    pub fields: Vec<RawMember<'a>>,
    pub methods: Vec<RawMember<'a>>,
    pub attributes: Vec<RawAttribute<'a>>,
}

impl<'a> ClassFile<'a> {
    /// Parses the class file structure.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        let mut c = Cursor::new(bytes);
        let magic = c.u32()?;
        if magic != 0xCAFE_BABE {
            return Err(Error::BadMagic(magic));
        }
        let minor_version = c.u16()?;
        let major_version = c.u16()?;
        let pool = ConstantPool::parse(&mut c, bytes)?;
        let access = AccessFlags::from_bits_retain(c.u16()?);
        let this_class = c.u16()?;
        let super_class = c.u16()?;
        let n = c.u16()? as usize;
        let interfaces = c.bytes(n * 2)?;
        let fields = parse_members(&mut c)?;
        let methods = parse_members(&mut c)?;
        let attributes = parse_attributes(&mut c)?;
        if !c.is_empty() {
            return Err(Error::Malformed("trailing data after class file"));
        }
        Ok(ClassFile {
            bytes,
            minor_version,
            major_version,
            pool,
            access,
            this_class,
            super_class,
            interfaces,
            fields,
            methods,
            attributes,
        })
    }

    /// Internal name of this class, e.g. `java/lang/String`.
    pub fn name(&self) -> Result<JStr<'a>> {
        self.pool.class(self.this_class)
    }

    /// Internal name of the super class; `None` only for `java/lang/Object`
    /// and `module-info`.
    pub fn super_name(&self) -> Result<Option<JStr<'a>>> {
        self.pool.opt_class(self.super_class)
    }

    /// Constant pool indices of the direct superinterfaces.
    pub fn interface_indices(&self) -> impl ExactSizeIterator<Item = u16> + 'a {
        self.interfaces
            .chunks_exact(2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    /// Internal names of the direct superinterfaces.
    pub fn interfaces(&self) -> impl Iterator<Item = Result<JStr<'a>>> + '_ {
        self.interface_indices().map(|i| self.pool.class(i))
    }

    /// Name of an attribute.
    pub fn attribute_name(&self, attr: &RawAttribute<'a>) -> Result<JStr<'a>> {
        self.pool.utf8(attr.name_index)
    }

    /// Finds a class-level attribute by name.
    pub fn find_attribute(&self, name: &str) -> Option<RawAttribute<'a>> {
        find(&self.pool, &self.attributes, name)
    }
}

pub(crate) fn find<'a>(
    pool: &ConstantPool<'a>,
    attrs: &[RawAttribute<'a>],
    name: &str,
) -> Option<RawAttribute<'a>> {
    attrs
        .iter()
        .copied()
        .find(|a| pool.utf8(a.name_index).is_ok_and(|n| n == name))
}

fn parse_members<'a>(c: &mut Cursor<'a>) -> Result<Vec<RawMember<'a>>> {
    let n = c.u16()? as usize;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let access = AccessFlags::from_bits_retain(c.u16()?);
        let name_index = c.u16()?;
        let descriptor_index = c.u16()?;
        let attributes = parse_attributes(c)?;
        out.push(RawMember {
            access,
            name_index,
            descriptor_index,
            attributes,
        });
    }
    Ok(out)
}

pub(crate) fn parse_attributes<'a>(c: &mut Cursor<'a>) -> Result<Vec<RawAttribute<'a>>> {
    let n = c.u16()? as usize;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let name_index = c.u16()?;
        let len = c.u32()? as usize;
        let offset = c.offset();
        let data = c.bytes(len)?;
        out.push(RawAttribute {
            name_index,
            data,
            offset,
        });
    }
    Ok(out)
}
