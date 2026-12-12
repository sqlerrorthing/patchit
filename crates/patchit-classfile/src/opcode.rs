//! JVM opcodes.

macro_rules! opcodes {
    ($($name:ident = $value:literal, $mnemonic:literal;)*) => {
        /// A JVM opcode.
        ///
        /// The tree API ([`Insn`](crate::Insn)) uses only the *normalized*
        /// opcodes: short forms such as `iload_0`, `ldc_w`, `goto_w` and the
        /// `wide` prefix are folded into their general form when reading and
        /// chosen automatically when writing.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u8)]
        pub enum Opcode {
            $(#[doc = $mnemonic] $name = $value,)*
        }

        impl Opcode {
            /// Converts a raw byte into an opcode. Returns `None` for
            /// reserved/unused values (`0xCA..=0xFF`).
            pub const fn from_u8(b: u8) -> Option<Opcode> {
                match b {
                    $($value => Some(Opcode::$name),)*
                    _ => None,
                }
            }

            /// The mnemonic as written by `javap`.
            pub const fn mnemonic(self) -> &'static str {
                match self {
                    $(Opcode::$name => $mnemonic,)*
                }
            }
        }
    };
}

opcodes! {
    Nop = 0, "nop";
    AconstNull = 1, "aconst_null";
    IconstM1 = 2, "iconst_m1";
    Iconst0 = 3, "iconst_0";
    Iconst1 = 4, "iconst_1";
    Iconst2 = 5, "iconst_2";
    Iconst3 = 6, "iconst_3";
    Iconst4 = 7, "iconst_4";
    Iconst5 = 8, "iconst_5";
    Lconst0 = 9, "lconst_0";
    Lconst1 = 10, "lconst_1";
    Fconst0 = 11, "fconst_0";
    Fconst1 = 12, "fconst_1";
    Fconst2 = 13, "fconst_2";
    Dconst0 = 14, "dconst_0";
    Dconst1 = 15, "dconst_1";
    Bipush = 16, "bipush";
    Sipush = 17, "sipush";
    Ldc = 18, "ldc";
    LdcW = 19, "ldc_w";
    Ldc2W = 20, "ldc2_w";
    Iload = 21, "iload";
    Lload = 22, "lload";
    Fload = 23, "fload";
    Dload = 24, "dload";
    Aload = 25, "aload";
    Iload0 = 26, "iload_0";
    Iload1 = 27, "iload_1";
    Iload2 = 28, "iload_2";
    Iload3 = 29, "iload_3";
    Lload0 = 30, "lload_0";
    Lload1 = 31, "lload_1";
    Lload2 = 32, "lload_2";
    Lload3 = 33, "lload_3";
    Fload0 = 34, "fload_0";
    Fload1 = 35, "fload_1";
    Fload2 = 36, "fload_2";
    Fload3 = 37, "fload_3";
    Dload0 = 38, "dload_0";
    Dload1 = 39, "dload_1";
    Dload2 = 40, "dload_2";
    Dload3 = 41, "dload_3";
    Aload0 = 42, "aload_0";
    Aload1 = 43, "aload_1";
    Aload2 = 44, "aload_2";
    Aload3 = 45, "aload_3";
    Iaload = 46, "iaload";
    Laload = 47, "laload";
    Faload = 48, "faload";
    Daload = 49, "daload";
    Aaload = 50, "aaload";
    Baload = 51, "baload";
    Caload = 52, "caload";
    Saload = 53, "saload";
    Istore = 54, "istore";
    Lstore = 55, "lstore";
    Fstore = 56, "fstore";
    Dstore = 57, "dstore";
    Astore = 58, "astore";
    Istore0 = 59, "istore_0";
    Istore1 = 60, "istore_1";
    Istore2 = 61, "istore_2";
    Istore3 = 62, "istore_3";
    Lstore0 = 63, "lstore_0";
    Lstore1 = 64, "lstore_1";
    Lstore2 = 65, "lstore_2";
    Lstore3 = 66, "lstore_3";
    Fstore0 = 67, "fstore_0";
    Fstore1 = 68, "fstore_1";
    Fstore2 = 69, "fstore_2";
    Fstore3 = 70, "fstore_3";
    Dstore0 = 71, "dstore_0";
    Dstore1 = 72, "dstore_1";
    Dstore2 = 73, "dstore_2";
    Dstore3 = 74, "dstore_3";
    Astore0 = 75, "astore_0";
    Astore1 = 76, "astore_1";
    Astore2 = 77, "astore_2";
    Astore3 = 78, "astore_3";
    Iastore = 79, "iastore";
    Lastore = 80, "lastore";
    Fastore = 81, "fastore";
    Dastore = 82, "dastore";
    Aastore = 83, "aastore";
    Bastore = 84, "bastore";
    Castore = 85, "castore";
    Sastore = 86, "sastore";
    Pop = 87, "pop";
    Pop2 = 88, "pop2";
    Dup = 89, "dup";
    DupX1 = 90, "dup_x1";
    DupX2 = 91, "dup_x2";
    Dup2 = 92, "dup2";
    Dup2X1 = 93, "dup2_x1";
    Dup2X2 = 94, "dup2_x2";
    Swap = 95, "swap";
    Iadd = 96, "iadd";
    Ladd = 97, "ladd";
    Fadd = 98, "fadd";
    Dadd = 99, "dadd";
    Isub = 100, "isub";
    Lsub = 101, "lsub";
    Fsub = 102, "fsub";
    Dsub = 103, "dsub";
    Imul = 104, "imul";
    Lmul = 105, "lmul";
    Fmul = 106, "fmul";
    Dmul = 107, "dmul";
    Idiv = 108, "idiv";
    Ldiv = 109, "ldiv";
    Fdiv = 110, "fdiv";
    Ddiv = 111, "ddiv";
    Irem = 112, "irem";
    Lrem = 113, "lrem";
    Frem = 114, "frem";
    Drem = 115, "drem";
    Ineg = 116, "ineg";
    Lneg = 117, "lneg";
    Fneg = 118, "fneg";
    Dneg = 119, "dneg";
    Ishl = 120, "ishl";
    Lshl = 121, "lshl";
    Ishr = 122, "ishr";
    Lshr = 123, "lshr";
    Iushr = 124, "iushr";
    Lushr = 125, "lushr";
    Iand = 126, "iand";
    Land = 127, "land";
    Ior = 128, "ior";
    Lor = 129, "lor";
    Ixor = 130, "ixor";
    Lxor = 131, "lxor";
    Iinc = 132, "iinc";
    I2l = 133, "i2l";
    I2f = 134, "i2f";
    I2d = 135, "i2d";
    L2i = 136, "l2i";
    L2f = 137, "l2f";
    L2d = 138, "l2d";
    F2i = 139, "f2i";
    F2l = 140, "f2l";
    F2d = 141, "f2d";
    D2i = 142, "d2i";
    D2l = 143, "d2l";
    D2f = 144, "d2f";
    I2b = 145, "i2b";
    I2c = 146, "i2c";
    I2s = 147, "i2s";
    Lcmp = 148, "lcmp";
    Fcmpl = 149, "fcmpl";
    Fcmpg = 150, "fcmpg";
    Dcmpl = 151, "dcmpl";
    Dcmpg = 152, "dcmpg";
    Ifeq = 153, "ifeq";
    Ifne = 154, "ifne";
    Iflt = 155, "iflt";
    Ifge = 156, "ifge";
    Ifgt = 157, "ifgt";
    Ifle = 158, "ifle";
    IfIcmpeq = 159, "if_icmpeq";
    IfIcmpne = 160, "if_icmpne";
    IfIcmplt = 161, "if_icmplt";
    IfIcmpge = 162, "if_icmpge";
    IfIcmpgt = 163, "if_icmpgt";
    IfIcmple = 164, "if_icmple";
    IfAcmpeq = 165, "if_acmpeq";
    IfAcmpne = 166, "if_acmpne";
    Goto = 167, "goto";
    Jsr = 168, "jsr";
    Ret = 169, "ret";
    Tableswitch = 170, "tableswitch";
    Lookupswitch = 171, "lookupswitch";
    Ireturn = 172, "ireturn";
    Lreturn = 173, "lreturn";
    Freturn = 174, "freturn";
    Dreturn = 175, "dreturn";
    Areturn = 176, "areturn";
    Return = 177, "return";
    Getstatic = 178, "getstatic";
    Putstatic = 179, "putstatic";
    Getfield = 180, "getfield";
    Putfield = 181, "putfield";
    Invokevirtual = 182, "invokevirtual";
    Invokespecial = 183, "invokespecial";
    Invokestatic = 184, "invokestatic";
    Invokeinterface = 185, "invokeinterface";
    Invokedynamic = 186, "invokedynamic";
    New = 187, "new";
    Newarray = 188, "newarray";
    Anewarray = 189, "anewarray";
    Arraylength = 190, "arraylength";
    Athrow = 191, "athrow";
    Checkcast = 192, "checkcast";
    Instanceof = 193, "instanceof";
    Monitorenter = 194, "monitorenter";
    Monitorexit = 195, "monitorexit";
    Wide = 196, "wide";
    Multianewarray = 197, "multianewarray";
    Ifnull = 198, "ifnull";
    Ifnonnull = 199, "ifnonnull";
    GotoW = 200, "goto_w";
    JsrW = 201, "jsr_w";
}

impl Opcode {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Whether this opcode takes no operands (ASM's `InsnNode`).
    pub const fn is_simple(self) -> bool {
        matches!(self as u8, 0..=15 | 46..=53 | 79..=131 | 133..=152 | 172..=177 | 190 | 191 | 194 | 195)
    }

    /// `iload`..`aload`, `istore`..`astore` and `ret` (normalized forms).
    pub const fn is_var(self) -> bool {
        matches!(self as u8, 21..=25 | 54..=58 | 169)
    }

    /// Conditional and unconditional jumps, including `jsr`.
    pub const fn is_jump(self) -> bool {
        matches!(self as u8, 153..=168 | 198 | 199 | 200 | 201)
    }

    /// Conditional jumps only.
    pub const fn is_conditional_jump(self) -> bool {
        matches!(self as u8, 153..=166 | 198 | 199)
    }

    /// `xreturn`, `return`, `athrow`, `goto`, `ret` and switches: control
    /// never falls through to the next instruction.
    pub const fn ends_block(self) -> bool {
        matches!(self as u8, 167 | 169 | 170 | 171 | 172..=177 | 191 | 200)
    }

    /// The opposite condition of a conditional jump (`ifeq` <-> `ifne`).
    pub const fn invert_condition(self) -> Option<Opcode> {
        let b = self as u8;
        match b {
            153..=166 => {
                // Pairs (153,154), (155,156) ... (165,166).
                let inv = if (b - 153) % 2 == 0 { b + 1 } else { b - 1 };
                Opcode::from_u8(inv)
            }
            198 => Some(Opcode::Ifnonnull),
            199 => Some(Opcode::Ifnull),
            _ => None,
        }
    }
}

impl std::fmt::Display for Opcode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.mnemonic())
    }
}

/// Array element types for `newarray`.
pub mod array_type {
    pub const BOOLEAN: i32 = 4;
    pub const CHAR: i32 = 5;
    pub const FLOAT: i32 = 6;
    pub const DOUBLE: i32 = 7;
    pub const BYTE: i32 = 8;
    pub const SHORT: i32 = 9;
    pub const INT: i32 = 10;
    pub const LONG: i32 = 11;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_assigned_opcodes_round_trip() {
        for b in 0..=201u8 {
            let op = Opcode::from_u8(b).unwrap();
            assert_eq!(op.as_u8(), b);
        }
        assert!(Opcode::from_u8(202).is_none());
    }

    #[test]
    fn inversion() {
        assert_eq!(Opcode::Ifeq.invert_condition(), Some(Opcode::Ifne));
        assert_eq!(Opcode::Ifne.invert_condition(), Some(Opcode::Ifeq));
        assert_eq!(Opcode::IfIcmplt.invert_condition(), Some(Opcode::IfIcmpge));
        assert_eq!(Opcode::IfAcmpne.invert_condition(), Some(Opcode::IfAcmpeq));
        assert_eq!(Opcode::Ifnull.invert_condition(), Some(Opcode::Ifnonnull));
        assert_eq!(Opcode::Goto.invert_condition(), None);
    }
}
