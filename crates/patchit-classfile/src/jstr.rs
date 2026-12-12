//! Java "modified UTF-8" strings.
//!
//! The JVM stores all names, descriptors and string constants in *modified
//! UTF-8* (MUTF-8): `\0` is encoded as `C0 80` and characters outside the
//! BMP are encoded as a pair of three-byte surrogates. [`JStr`] keeps the
//! raw MUTF-8 bytes, so strings read from a class file are always borrowed
//! from the input and are written back byte-for-byte, even when they contain
//! data that is not valid Unicode (as some obfuscators produce).

use std::borrow::Cow;
use std::fmt;

/// A string in Java's modified UTF-8 encoding, borrowed when possible.
///
/// Compare it with Rust strings directly (`name == "<init>"`), and use
/// [`JStr::to_str`] to get a `&str` (zero-copy for almost every real
/// string, because MUTF-8 without `\0` and supplementary characters is
/// plain UTF-8).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct JStr<'a>(Cow<'a, [u8]>);

impl<'a> JStr<'a> {
    /// Wraps bytes that are already modified UTF-8. No validation is done.
    #[inline]
    pub const fn from_mutf8(bytes: &'a [u8]) -> Self {
        JStr(Cow::Borrowed(bytes))
    }

    /// Wraps owned bytes that are already modified UTF-8.
    #[inline]
    pub fn from_mutf8_owned(bytes: Vec<u8>) -> JStr<'static> {
        JStr(Cow::Owned(bytes))
    }

    /// Encodes a Rust string. Borrows it when the encodings coincide
    /// (no `\0` and no characters above U+FFFF).
    pub fn new(s: &'a str) -> Self {
        if s.bytes().all(|b| b != 0 && b < 0xF0) {
            JStr(Cow::Borrowed(s.as_bytes()))
        } else {
            JStr(Cow::Owned(encode(s)))
        }
    }

    /// Encodes an owned Rust string.
    pub fn from_string(s: String) -> JStr<'static> {
        if s.bytes().all(|b| b != 0 && b < 0xF0) {
            JStr(Cow::Owned(s.into_bytes()))
        } else {
            JStr(Cow::Owned(encode(&s)))
        }
    }

    /// The raw modified UTF-8 bytes.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the string is borrowed from the class file.
    #[inline]
    pub fn is_borrowed(&self) -> bool {
        matches!(self.0, Cow::Borrowed(_))
    }

    /// Decodes into a Rust string. Borrowed unless the string contains `\0`
    /// or supplementary characters. Unpaired surrogates become U+FFFD.
    pub fn to_str(&self) -> Cow<'_, str> {
        match std::str::from_utf8(&self.0) {
            Ok(s) => Cow::Borrowed(s),
            Err(_) => Cow::Owned(decode(&self.0)),
        }
    }

    /// The string as `&str` when its bytes are valid UTF-8 (true for all
    /// strings without `\0` and supplementary characters).
    pub fn as_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.0).ok()
    }

    /// Detaches from the input buffer.
    pub fn into_owned(self) -> JStr<'static> {
        JStr(Cow::Owned(self.0.into_owned()))
    }

    /// A sub-slice of the bytes, borrowed from the same buffer when this
    /// string is borrowed.
    pub fn slice(&self, range: std::ops::Range<usize>) -> JStr<'a> {
        match &self.0 {
            Cow::Borrowed(b) => JStr(Cow::Borrowed(&b[range])),
            Cow::Owned(v) => JStr(Cow::Owned(v[range].to_vec())),
        }
    }

    /// Borrows without cloning owned data.
    pub fn borrowed(&self) -> JStr<'_> {
        JStr(Cow::Borrowed(&self.0))
    }
}

/// Encodes a Rust string as modified UTF-8.
pub fn encode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 2);
    for unit in s.encode_utf16() {
        let c = unit as u32;
        if c != 0 && c < 0x80 {
            out.push(c as u8);
        } else if c < 0x800 {
            out.push((0xC0 | (c >> 6)) as u8);
            out.push((0x80 | (c & 0x3F)) as u8);
        } else {
            out.push((0xE0 | (c >> 12)) as u8);
            out.push((0x80 | ((c >> 6) & 0x3F)) as u8);
            out.push((0x80 | (c & 0x3F)) as u8);
        }
    }
    out
}

/// Decodes modified UTF-8 into a Rust string, replacing invalid sequences
/// and unpaired surrogates with U+FFFD.
pub fn decode(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i] as u32;
        let cont = |j: usize| bytes.get(j).map(|&x| x as u32).filter(|x| x & 0xC0 == 0x80);
        if b < 0x80 {
            units.push(b as u16);
            i += 1;
        } else if b & 0xE0 == 0xC0 {
            match cont(i + 1) {
                Some(b1) => {
                    units.push((((b & 0x1F) << 6) | (b1 & 0x3F)) as u16);
                    i += 2;
                }
                None => {
                    units.push(0xFFFD);
                    i += 1;
                }
            }
        } else if b & 0xF0 == 0xE0 {
            match (cont(i + 1), cont(i + 2)) {
                (Some(b1), Some(b2)) => {
                    units.push((((b & 0x0F) << 12) | ((b1 & 0x3F) << 6) | (b2 & 0x3F)) as u16);
                    i += 3;
                }
                _ => {
                    units.push(0xFFFD);
                    i += 1;
                }
            }
        } else {
            units.push(0xFFFD);
            i += 1;
        }
    }
    String::from_utf16_lossy(&units)
}

impl fmt::Display for JStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_str())
    }
}

impl fmt::Debug for JStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.to_str(), f)
    }
}

impl<'a> From<&'a str> for JStr<'a> {
    fn from(s: &'a str) -> Self {
        JStr::new(s)
    }
}

impl From<String> for JStr<'static> {
    fn from(s: String) -> Self {
        JStr::from_string(s)
    }
}

impl std::borrow::Borrow<[u8]> for JStr<'_> {
    fn borrow(&self) -> &[u8] {
        &self.0
    }
}

impl PartialEq<str> for JStr<'_> {
    fn eq(&self, other: &str) -> bool {
        match std::str::from_utf8(&self.0) {
            Ok(s) => s == other,
            Err(_) => decode(&self.0) == other,
        }
    }
}

impl PartialEq<&str> for JStr<'_> {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl PartialEq<JStr<'_>> for str {
    fn eq(&self, other: &JStr<'_>) -> bool {
        other == self
    }
}

impl PartialEq<JStr<'_>> for &str {
    fn eq(&self, other: &JStr<'_>) -> bool {
        other == *self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_is_borrowed() {
        let s = JStr::new("java/lang/Object");
        assert!(s.is_borrowed());
        assert_eq!(s, "java/lang/Object");
        assert!(matches!(s.to_str(), Cow::Borrowed(_)));
    }

    #[test]
    fn nul_and_supplementary_round_trip() {
        let text = "a\0b\u{1F600}ж";
        let j = JStr::new(text);
        assert!(!j.is_borrowed());
        assert_eq!(&j.as_bytes()[1..3], &[0xC0, 0x80]);
        // U+1F600 is a surrogate pair: 2 * 3 bytes.
        assert_eq!(j.len(), 1 + 2 + 1 + 6 + 2);
        assert_eq!(j.to_str(), text);
        assert_eq!(j, text);
    }

    #[test]
    fn unpaired_surrogate_is_preserved_as_bytes() {
        let raw = [b'x', 0xED, 0xA0, 0x80];
        let j = JStr::from_mutf8(&raw);
        assert_eq!(j.as_bytes(), &raw);
        assert_eq!(j.to_str(), "x\u{FFFD}");
    }
}
