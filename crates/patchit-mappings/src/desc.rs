//! Rewriting class names inside descriptors and signatures.

use std::borrow::Cow;

/// Replaces every class name in a field or method descriptor
/// (`I`, `[Lcom/x/Foo;`, `(ILcom/x/Foo;)V`, ...) with `map(name)`.
/// Text that is not a descriptor is copied as is.
pub fn map_desc<'d>(desc: &'d str, mut map: impl FnMut(&str) -> Cow<'_, str>) -> Cow<'d, str> {
    if !desc.contains('L') {
        return Cow::Borrowed(desc);
    }
    let mut out = String::with_capacity(desc.len());
    let mut rest = desc;
    let mut changed = false;
    while let Some(i) = rest.find('L') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(end) = after.find(';') else {
            out.push_str(&rest[i..]);
            rest = "";
            break;
        };
        let name = &after[..end];
        let mapped = map(name);
        changed |= mapped != name;
        out.push('L');
        out.push_str(&mapped);
        out.push(';');
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(desc)
    }
}

/// Calls `f` with each class name in a descriptor.
pub fn for_each_class_in_desc(desc: &str, mut f: impl FnMut(&str)) {
    let mut rest = desc;
    while let Some(i) = rest.find('L') {
        let after = &rest[i + 1..];
        let Some(end) = after.find(';') else { return };
        f(&after[..end]);
        rest = &after[end + 1..];
    }
}

/// Replaces class names in a generic signature (`Signature` attribute):
/// `<T:Lcom/x/Foo;>(TT;)Ljava/util/List<Lcom/x/Foo$Bar;>;`, including
/// inner classes of parameterized types (`Lcom/x/Outer<TT;>.Inner;`, where
/// the inner part is mapped as `com/x/Outer$Inner`). Malformed input is
/// copied as far as it could be read.
pub fn map_signature<'s>(sig: &'s str, mut map: impl FnMut(&str) -> Cow<'_, str>) -> Cow<'s, str> {
    if !sig.contains('L') {
        return Cow::Borrowed(sig);
    }
    let mut p = SigMapper {
        s: sig.as_bytes(),
        src: sig,
        i: 0,
        out: String::with_capacity(sig.len()),
        map: &mut map,
    };
    p.signature();
    let SigMapper { i, mut out, .. } = p;
    out.push_str(&sig[i..]);
    if out == sig {
        Cow::Borrowed(sig)
    } else {
        Cow::Owned(out)
    }
}

struct SigMapper<'s, 'm, F: FnMut(&str) -> Cow<'_, str>> {
    s: &'s [u8],
    src: &'s str,
    i: usize,
    out: String,
    map: &'m mut F,
}

impl<F: FnMut(&str) -> Cow<'_, str>> SigMapper<'_, '_, F> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn copy(&mut self, n: usize) {
        let end = (self.i + n).min(self.s.len());
        self.out.push_str(&self.src[self.i..end]);
        self.i = end;
    }

    fn signature(&mut self) {
        if self.peek() == Some(b'<') {
            // Formal type parameters: `Ident:[bound](:bound)*`.
            self.copy(1);
            while let Some(c) = self.peek() {
                if c == b'>' {
                    self.copy(1);
                    break;
                }
                let start = self.i;
                while self.peek().is_some_and(|c| c != b':') {
                    self.i += 1;
                }
                self.out.push_str(&self.src[start..self.i]);
                while self.peek() == Some(b':') {
                    self.copy(1);
                    if matches!(self.peek(), Some(b'L' | b'T' | b'[')) && !self.ty() {
                        return;
                    }
                }
            }
        }
        // The rest is a sequence of types and `(`, `)`, `^`.
        while let Some(c) = self.peek() {
            match c {
                b'(' | b')' | b'^' => self.copy(1),
                _ => {
                    if !self.ty() {
                        return;
                    }
                }
            }
        }
    }

    /// One type; false if it could not be read.
    fn ty(&mut self) -> bool {
        match self.peek() {
            Some(b'B' | b'C' | b'D' | b'F' | b'I' | b'J' | b'S' | b'Z' | b'V') => {
                self.copy(1);
                true
            }
            Some(b'[') => {
                self.copy(1);
                self.ty()
            }
            Some(b'T') => {
                let Some(end) = self.src[self.i..].find(';') else {
                    return false;
                };
                self.copy(end + 1);
                true
            }
            Some(b'L') => self.class_type(),
            _ => false,
        }
    }

    fn class_type(&mut self) -> bool {
        self.copy(1); // L
        let mut full = String::new();
        let mut mapped_prev = String::new();
        loop {
            let start = self.i;
            while self
                .peek()
                .is_some_and(|c| !matches!(c, b'<' | b'.' | b';'))
            {
                self.i += 1;
            }
            let seg = &self.src[start..self.i];
            if full.is_empty() {
                full.push_str(seg);
                let m = (self.map)(&full).into_owned();
                self.out.push_str(&m);
                mapped_prev = m;
            } else {
                full.push('$');
                full.push_str(seg);
                let m = (self.map)(&full).into_owned();
                let simple = m
                    .strip_prefix(mapped_prev.as_str())
                    .and_then(|s| s.strip_prefix('$'))
                    .map(str::to_owned)
                    .unwrap_or_else(|| m.rsplit(['$', '/']).next().unwrap_or(&m).to_owned());
                self.out.push_str(&simple);
                mapped_prev = m;
            }
            if self.peek() == Some(b'<') {
                self.copy(1);
                while let Some(c) = self.peek() {
                    match c {
                        b'>' => {
                            self.copy(1);
                            break;
                        }
                        b'*' => self.copy(1),
                        b'+' | b'-' => {
                            self.copy(1);
                            if !self.ty() {
                                return false;
                            }
                        }
                        _ => {
                            if !self.ty() {
                                return false;
                            }
                        }
                    }
                }
            }
            match self.peek() {
                Some(b'.') => self.copy(1),
                Some(b';') => {
                    self.copy(1);
                    return true;
                }
                _ => return false,
            }
        }
    }
}

/// A Java source type (`int`, `java.lang.String[]`, `a.b.C$D`) as a
/// descriptor; `None` for an empty string.
pub fn java_type_to_desc(ty: &str) -> Option<String> {
    let ty = ty.trim();
    if ty.is_empty() {
        return None;
    }
    let mut base = ty;
    let mut dims = 0;
    while let Some(b) = base.strip_suffix("[]") {
        base = b.trim_end();
        dims += 1;
    }
    let mut out = "[".repeat(dims);
    match base {
        "void" => out.push('V'),
        "boolean" => out.push('Z'),
        "byte" => out.push('B'),
        "char" => out.push('C'),
        "short" => out.push('S'),
        "int" => out.push('I'),
        "long" => out.push('J'),
        "float" => out.push('F'),
        "double" => out.push('D'),
        cls => {
            out.push('L');
            out.push_str(&cls.replace('.', "/"));
            out.push(';');
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(s: &str) -> Cow<'_, str> {
        match s {
            "a" => "com/x/Foo".into(),
            "a$b" => "com/x/Foo$Bar".into(),
            "c" => "com/x/Baz".into(),
            _ => s.into(),
        }
    }

    #[test]
    fn descs() {
        assert_eq!(
            map_desc("(ILa;[[La$b;)Lc;", up),
            "(ILcom/x/Foo;[[Lcom/x/Foo$Bar;)Lcom/x/Baz;"
        );
        assert_eq!(map_desc("J", up), "J");
        assert!(matches!(
            map_desc("(Ljava/lang/String;)V", up),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn signatures() {
        assert_eq!(
            map_signature("<T:La;>(TT;Ljava/util/List<+La$b;>;)Lc;", up),
            "<T:Lcom/x/Foo;>(TT;Ljava/util/List<+Lcom/x/Foo$Bar;>;)Lcom/x/Baz;"
        );
        // Inner class of a parameterized type.
        assert_eq!(map_signature("La<TT;>.b;", up), "Lcom/x/Foo<TT;>.Bar;");
        // A type parameter named L.
        assert_eq!(
            map_signature("<L:Ljava/lang/Object;>(TL;)La;", up),
            "<L:Ljava/lang/Object;>(TL;)Lcom/x/Foo;"
        );
        assert_eq!(
            map_signature("Ljava/util/Map<La;Lc;>;", up),
            "Ljava/util/Map<Lcom/x/Foo;Lcom/x/Baz;>;"
        );
    }

    #[test]
    fn java_types() {
        assert_eq!(java_type_to_desc("int").unwrap(), "I");
        assert_eq!(
            java_type_to_desc("java.lang.String[][]").unwrap(),
            "[[Ljava/lang/String;"
        );
        assert_eq!(java_type_to_desc("a.b$C").unwrap(), "La/b$C;");
    }
}
