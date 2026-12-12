//! Rust identifiers for Java names.

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen", "union",
];

/// Replaces characters that cannot be in an identifier with `_`, and
/// escapes keywords by appending `_`.
pub(crate) fn ident(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    if out == "_" {
        out.push('_');
    }
    if KEYWORDS.contains(&out.as_str()) {
        out.push('_');
    }
    out
}

/// `getUserName` -> `get_user_name`, `HTTPServer` -> `http_server`,
/// `MAX_HP` -> `max_hp`, `method_1234` -> `method_1234`.
pub(crate) fn snake(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(i + 1).copied();
            let boundary = match prev {
                None => false,
                Some('_') => false,
                Some(p) if p.is_lowercase() || p.is_ascii_digit() => true,
                Some(p) if p.is_uppercase() => next.is_some_and(char::is_lowercase),
                _ => false,
            };
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    ident(&out)
}

/// A module name for a package segment.
pub(crate) fn module(s: &str) -> String {
    ident(&s.to_lowercase().replace('$', "_"))
}

/// A type name for a class's simple name (`Outer$Inner` -> `Outer_Inner`).
pub(crate) fn type_name(simple: &str) -> String {
    let t = ident(&simple.replace('$', "_"));
    // Names the generated code itself uses.
    match t.as_str() {
        "Result" | "Option" | "Box" | "Vec" | "String" | "Ok" | "Err" | "Some" | "None"
        | "Self_" => {
            format!("{t}_")
        }
        _ => t,
    }
}

/// A short name for a descriptor's type, for telling overloads apart:
/// `I` -> `int`, `[Ljava/lang/String;` -> `string_array`.
pub(crate) fn type_suffix(desc: &str, class_name: impl Fn(&str) -> String) -> String {
    let dims = desc.bytes().take_while(|&b| b == b'[').count();
    let base = &desc[dims..];
    let mut s = match base.as_bytes().first() {
        Some(b'Z') => "bool".to_owned(),
        Some(b'B') => "byte".to_owned(),
        Some(b'C') => "char".to_owned(),
        Some(b'S') => "short".to_owned(),
        Some(b'I') => "int".to_owned(),
        Some(b'J') => "long".to_owned(),
        Some(b'F') => "float".to_owned(),
        Some(b'D') => "double".to_owned(),
        Some(b'L') => {
            let cls = &base[1..base.len() - 1];
            let named = class_name(cls);
            let simple = named.rsplit(['/', '$']).next().unwrap_or(&named);
            snake(simple)
        }
        _ => "x".to_owned(),
    };
    for _ in 0..dims {
        s.push_str("_array");
    }
    s.trim_end_matches('_').to_owned()
}

/// Splits a method descriptor into parameter descriptors and the return
/// descriptor.
pub(crate) fn split_method_desc(desc: &str) -> Option<(Vec<&str>, &str)> {
    let inner = desc.strip_prefix('(')?;
    let close = inner.find(')')?;
    let (params, ret) = (&inner[..close], &inner[close + 1..]);
    let mut out = Vec::new();
    let b = params.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        while b[i] == b'[' {
            i += 1;
        }
        if b[i] == b'L' {
            i += params[i..].find(';')? + 1;
        } else {
            i += 1;
        }
        out.push(&params[start..i]);
    }
    Some((out, ret))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(snake("getUserName"), "get_user_name");
        assert_eq!(snake("HTTPServer"), "http_server");
        assert_eq!(snake("MAX_HP"), "max_hp");
        assert_eq!(snake("method_1234"), "method_1234");
        assert_eq!(snake("isAlive"), "is_alive");
        assert_eq!(snake("type"), "type_");
        assert_eq!(snake("a"), "a");
        assert_eq!(ident("$$a"), "__a");
        assert_eq!(ident("1x"), "_1x");
        assert_eq!(type_name("Outer$Inner"), "Outer_Inner");
        assert_eq!(type_name("Result"), "Result_");
        assert_eq!(module("Self"), "self_");
        assert_eq!(
            split_method_desc("(I[[Ljava/lang/String;J)V").unwrap(),
            (vec!["I", "[[Ljava/lang/String;", "J"], "V")
        );
        assert_eq!(
            type_suffix("[Ljava/lang/String;", |s| s.to_owned()),
            "string_array"
        );
    }
}
