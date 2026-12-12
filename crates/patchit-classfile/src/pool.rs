//! Zero-copy view of the constant pool.

use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::jstr::JStr;

/// Constant pool tags.
pub mod tag {
    pub const UTF8: u8 = 1;
    pub const INTEGER: u8 = 3;
    pub const FLOAT: u8 = 4;
    pub const LONG: u8 = 5;
    pub const DOUBLE: u8 = 6;
    pub const CLASS: u8 = 7;
    pub const STRING: u8 = 8;
    pub const FIELDREF: u8 = 9;
    pub const METHODREF: u8 = 10;
    pub const INTERFACE_METHODREF: u8 = 11;
    pub const NAME_AND_TYPE: u8 = 12;
    pub const METHOD_HANDLE: u8 = 15;
    pub const METHOD_TYPE: u8 = 16;
    pub const DYNAMIC: u8 = 17;
    pub const INVOKE_DYNAMIC: u8 = 18;
    pub const MODULE: u8 = 19;
    pub const PACKAGE: u8 = 20;
}

/// One constant pool entry, as stored in the file. References to other
/// entries are left as indices; `Utf8` borrows the input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PoolEntry<'a> {
    Utf8(&'a [u8]),
    Integer(i32),
    Float(f32),
    Long(i64),
    Double(f64),
    Class { name: u16 },
    String { string: u16 },
    FieldRef { class: u16, name_and_type: u16 },
    MethodRef { class: u16, name_and_type: u16 },
    InterfaceMethodRef { class: u16, name_and_type: u16 },
    NameAndType { name: u16, descriptor: u16 },
    MethodHandle { kind: u8, reference: u16 },
    MethodType { descriptor: u16 },
    Dynamic { bootstrap: u16, name_and_type: u16 },
    InvokeDynamic { bootstrap: u16, name_and_type: u16 },
    Module { name: u16 },
    Package { name: u16 },
}

/// A field or method reference resolved to strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberRef<'a> {
    pub owner: JStr<'a>,
    pub name: JStr<'a>,
    pub desc: JStr<'a>,
    /// `true` for `CONSTANT_InterfaceMethodref`.
    pub interface: bool,
    pub tag: u8,
}

/// The constant pool of a class file. Parsing only records the offset of
/// every entry; entries are decoded on access.
#[derive(Clone)]
pub struct ConstantPool<'a> {
    /// Raw bytes of all entries (without the leading count).
    bytes: &'a [u8],
    /// `offsets[i]` is the offset of entry `i`'s tag byte in `bytes`, or
    /// `u32::MAX` for index 0 and the unusable slot after `long`/`double`.
    offsets: Vec<u32>,
}

impl std::fmt::Debug for ConstantPool<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConstantPool")
            .field("count", &self.count())
            .finish()
    }
}

const INVALID: u32 = u32::MAX;

impl<'a> ConstantPool<'a> {
    /// Parses the pool starting at `cursor` (positioned at `constant_pool_count`).
    pub(crate) fn parse(cursor: &mut Cursor<'a>, data: &'a [u8]) -> Result<Self> {
        let count = cursor.u16()?;
        if count == 0 {
            return Err(Error::Malformed("constant_pool_count is 0"));
        }
        let start = cursor.pos();
        let mut offsets = Vec::with_capacity(count as usize);
        offsets.push(INVALID);
        let mut i = 1u16;
        while i < count {
            offsets.push((cursor.pos() - start) as u32);
            let t = cursor.u8()?;
            let len = match t {
                tag::UTF8 => cursor.u16()? as usize,
                tag::INTEGER | tag::FLOAT => 4,
                tag::LONG | tag::DOUBLE => 8,
                tag::CLASS | tag::STRING | tag::METHOD_TYPE | tag::MODULE | tag::PACKAGE => 2,
                tag::FIELDREF
                | tag::METHODREF
                | tag::INTERFACE_METHODREF
                | tag::NAME_AND_TYPE
                | tag::DYNAMIC
                | tag::INVOKE_DYNAMIC => 4,
                tag::METHOD_HANDLE => 3,
                _ => return Err(Error::BadConstantTag { index: i, tag: t }),
            };
            cursor.skip(len)?;
            if t == tag::LONG || t == tag::DOUBLE {
                i = i
                    .checked_add(1)
                    .ok_or(Error::Malformed("long/double at end of pool"))?;
                if i >= count {
                    return Err(Error::Malformed("long/double at end of pool"));
                }
                offsets.push(INVALID);
            }
            i += 1;
        }
        let bytes = &data[start..cursor.pos()];
        Ok(ConstantPool { bytes, offsets })
    }

    /// `constant_pool_count` as stored in the file (number of entries + 1).
    #[inline]
    pub fn count(&self) -> u16 {
        self.offsets.len() as u16
    }

    /// The raw encoded entries, exactly as they appear in the file after
    /// `constant_pool_count`. Used to copy the pool when rewriting a class.
    #[inline]
    pub fn raw_bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Iterates over `(index, entry)` pairs of all valid entries.
    pub fn iter(&self) -> impl Iterator<Item = (u16, PoolEntry<'a>)> + '_ {
        (1..self.count()).filter_map(|i| self.get(i).ok().map(|e| (i, e)))
    }

    /// Decodes entry `index`.
    pub fn get(&self, index: u16) -> Result<PoolEntry<'a>> {
        let off = *self
            .offsets
            .get(index as usize)
            .ok_or(Error::BadConstantIndex(index))?;
        if off == INVALID {
            return Err(Error::BadConstantIndex(index));
        }
        let mut c = Cursor::new(&self.bytes[off as usize..]);
        let t = c.u8()?;
        Ok(match t {
            tag::UTF8 => {
                let len = c.u16()? as usize;
                PoolEntry::Utf8(c.bytes(len)?)
            }
            tag::INTEGER => PoolEntry::Integer(c.i32()?),
            tag::FLOAT => PoolEntry::Float(f32::from_bits(c.u32()?)),
            tag::LONG => PoolEntry::Long(c.u64()? as i64),
            tag::DOUBLE => PoolEntry::Double(f64::from_bits(c.u64()?)),
            tag::CLASS => PoolEntry::Class { name: c.u16()? },
            tag::STRING => PoolEntry::String { string: c.u16()? },
            tag::FIELDREF => PoolEntry::FieldRef {
                class: c.u16()?,
                name_and_type: c.u16()?,
            },
            tag::METHODREF => PoolEntry::MethodRef {
                class: c.u16()?,
                name_and_type: c.u16()?,
            },
            tag::INTERFACE_METHODREF => PoolEntry::InterfaceMethodRef {
                class: c.u16()?,
                name_and_type: c.u16()?,
            },
            tag::NAME_AND_TYPE => PoolEntry::NameAndType {
                name: c.u16()?,
                descriptor: c.u16()?,
            },
            tag::METHOD_HANDLE => PoolEntry::MethodHandle {
                kind: c.u8()?,
                reference: c.u16()?,
            },
            tag::METHOD_TYPE => PoolEntry::MethodType {
                descriptor: c.u16()?,
            },
            tag::DYNAMIC => PoolEntry::Dynamic {
                bootstrap: c.u16()?,
                name_and_type: c.u16()?,
            },
            tag::INVOKE_DYNAMIC => PoolEntry::InvokeDynamic {
                bootstrap: c.u16()?,
                name_and_type: c.u16()?,
            },
            tag::MODULE => PoolEntry::Module { name: c.u16()? },
            tag::PACKAGE => PoolEntry::Package { name: c.u16()? },
            _ => return Err(Error::BadConstantTag { index, tag: t }),
        })
    }

    /// The tag byte of entry `index`.
    pub fn tag(&self, index: u16) -> Result<u8> {
        let off = *self
            .offsets
            .get(index as usize)
            .ok_or(Error::BadConstantIndex(index))?;
        if off == INVALID {
            return Err(Error::BadConstantIndex(index));
        }
        Ok(self.bytes[off as usize])
    }

    /// A `CONSTANT_Utf8` entry, borrowed from the input.
    pub fn utf8(&self, index: u16) -> Result<JStr<'a>> {
        self.utf8_bytes(index).map(JStr::from_mutf8)
    }

    /// The raw modified UTF-8 bytes of a `CONSTANT_Utf8` entry.
    pub fn utf8_bytes(&self, index: u16) -> Result<&'a [u8]> {
        match self.get(index)? {
            PoolEntry::Utf8(b) => Ok(b),
            _ => Err(Error::WrongConstantType {
                index,
                expected: "Utf8",
            }),
        }
    }

    /// The raw name bytes of a `CONSTANT_Class` entry.
    pub fn class_bytes(&self, index: u16) -> Result<&'a [u8]> {
        match self.get(index)? {
            PoolEntry::Class { name } => self.utf8_bytes(name),
            _ => Err(Error::WrongConstantType {
                index,
                expected: "Class",
            }),
        }
    }

    /// Like [`utf8`](Self::utf8), but index 0 means "absent".
    pub fn opt_utf8(&self, index: u16) -> Result<Option<JStr<'a>>> {
        if index == 0 {
            Ok(None)
        } else {
            self.utf8(index).map(Some)
        }
    }

    /// The name of a `CONSTANT_Class` entry (an internal name such as
    /// `java/lang/String` or an array descriptor).
    pub fn class(&self, index: u16) -> Result<JStr<'a>> {
        match self.get(index)? {
            PoolEntry::Class { name } => self.utf8(name),
            _ => Err(Error::WrongConstantType {
                index,
                expected: "Class",
            }),
        }
    }

    /// Like [`class`](Self::class), but index 0 means "absent".
    pub fn opt_class(&self, index: u16) -> Result<Option<JStr<'a>>> {
        if index == 0 {
            Ok(None)
        } else {
            self.class(index).map(Some)
        }
    }

    /// A `CONSTANT_Module` or `CONSTANT_Package` name.
    pub fn module_or_package(&self, index: u16) -> Result<JStr<'a>> {
        match self.get(index)? {
            PoolEntry::Module { name } | PoolEntry::Package { name } => self.utf8(name),
            _ => Err(Error::WrongConstantType {
                index,
                expected: "Module or Package",
            }),
        }
    }

    /// `(name, descriptor)` of a `CONSTANT_NameAndType`.
    pub fn name_and_type(&self, index: u16) -> Result<(JStr<'a>, JStr<'a>)> {
        match self.get(index)? {
            PoolEntry::NameAndType { name, descriptor } => {
                Ok((self.utf8(name)?, self.utf8(descriptor)?))
            }
            _ => Err(Error::WrongConstantType {
                index,
                expected: "NameAndType",
            }),
        }
    }

    /// A `Fieldref`, `Methodref` or `InterfaceMethodref`.
    pub fn member_ref(&self, index: u16) -> Result<MemberRef<'a>> {
        let (class, nat, interface, t) = match self.get(index)? {
            PoolEntry::FieldRef {
                class,
                name_and_type,
            } => (class, name_and_type, false, tag::FIELDREF),
            PoolEntry::MethodRef {
                class,
                name_and_type,
            } => (class, name_and_type, false, tag::METHODREF),
            PoolEntry::InterfaceMethodRef {
                class,
                name_and_type,
            } => (class, name_and_type, true, tag::INTERFACE_METHODREF),
            _ => {
                return Err(Error::WrongConstantType {
                    index,
                    expected: "member reference",
                });
            }
        };
        let owner = self.class(class)?;
        let (name, desc) = self.name_and_type(nat)?;
        Ok(MemberRef {
            owner,
            name,
            desc,
            interface,
            tag: t,
        })
    }
}
