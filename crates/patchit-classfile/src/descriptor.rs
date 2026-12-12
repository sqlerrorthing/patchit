//! Helpers for field and method descriptors.

use crate::error::{Error, Result};

/// Splits one field type off the front of `desc`, returning it and the rest.
pub fn split_field_type(desc: &[u8]) -> Result<(&[u8], &[u8])> {
    let mut i = 0;
    while desc.get(i) == Some(&b'[') {
        i += 1;
    }
    match desc.get(i) {
        Some(b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z') => Ok(desc.split_at(i + 1)),
        Some(b'L') => {
            let end = desc[i..]
                .iter()
                .position(|&b| b == b';')
                .ok_or(Error::BadDescriptor)?;
            Ok(desc.split_at(i + end + 1))
        }
        _ => Err(Error::BadDescriptor),
    }
}

/// Parameter types of a method descriptor, and its return type.
pub fn method_types(desc: &[u8]) -> Result<(Vec<&[u8]>, &[u8])> {
    let mut rest = desc.strip_prefix(b"(").ok_or(Error::BadDescriptor)?;
    let mut params = Vec::new();
    while rest.first() != Some(&b')') {
        let (p, r) = split_field_type(rest)?;
        params.push(p);
        rest = r;
    }
    let ret = &rest[1..];
    if ret != b"V" {
        let (_, tail) = split_field_type(ret)?;
        if !tail.is_empty() {
            return Err(Error::BadDescriptor);
        }
    }
    Ok((params, ret))
}

/// Number of slots taken by a value of this type (0 for `V`).
pub fn type_size(desc: &[u8]) -> u16 {
    match desc.first() {
        Some(b'J' | b'D') => 2,
        Some(b'V') => 0,
        _ => 1,
    }
}

/// `(argument slots, return slots)` of a method descriptor, without `this`.
pub fn method_sizes(desc: &[u8]) -> Result<(u16, u16)> {
    let (params, ret) = method_types(desc)?;
    Ok((params.iter().map(|p| type_size(p)).sum(), type_size(ret)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(method_sizes(b"()V").unwrap(), (0, 0));
        assert_eq!(
            method_sizes(b"(IJ[JLjava/lang/String;D)J").unwrap(),
            (1 + 2 + 1 + 1 + 2, 2)
        );
        assert!(method_sizes(b"(I").is_err());
        assert!(method_sizes(b"(Ljava/lang)V").is_err());
    }
}
