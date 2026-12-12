//! Access and property flags.

bitflags::bitflags! {
    /// Access flags of a class, field, method or inner class.
    ///
    /// Several bits mean different things depending on where they are used
    /// (`0x0020` is `ACC_SUPER` on classes and `ACC_SYNCHRONIZED` on
    /// methods). Each bit has one flag here; the other names are aliases
    /// (see the associated constants below). Unknown bits are kept as is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct AccessFlags: u16 {
        const PUBLIC = 0x0001;
        const PRIVATE = 0x0002;
        const PROTECTED = 0x0004;
        const STATIC = 0x0008;
        const FINAL = 0x0010;
        /// Classes: `ACC_SUPER`; methods: `ACC_SYNCHRONIZED`.
        const SUPER = 0x0020;
        /// Fields: `ACC_VOLATILE`; methods: `ACC_BRIDGE`.
        const VOLATILE = 0x0040;
        /// Fields: `ACC_TRANSIENT`; methods: `ACC_VARARGS`.
        const TRANSIENT = 0x0080;
        const NATIVE = 0x0100;
        const INTERFACE = 0x0200;
        const ABSTRACT = 0x0400;
        const STRICT = 0x0800;
        const SYNTHETIC = 0x1000;
        const ANNOTATION = 0x2000;
        const ENUM = 0x4000;
        /// Classes: `ACC_MODULE`; parameters and module items: `ACC_MANDATED`.
        const MODULE = 0x8000;

        const _ = !0;
    }
}

impl AccessFlags {
    pub const SYNCHRONIZED: Self = Self::SUPER;
    pub const OPEN: Self = Self::SUPER;
    pub const TRANSITIVE: Self = Self::SUPER;
    pub const BRIDGE: Self = Self::VOLATILE;
    pub const STATIC_PHASE: Self = Self::VOLATILE;
    pub const VARARGS: Self = Self::TRANSIENT;
    pub const MANDATED: Self = Self::MODULE;
}
