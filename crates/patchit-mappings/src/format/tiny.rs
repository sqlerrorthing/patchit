//! Tiny v1 and v2 (Fabric).

use super::lines;
use crate::error::{Error, Result};
use crate::model::Mappings;

pub(crate) fn parse_v1(text: &str) -> Result<Mappings> {
    const F: &str = "tiny v1";
    let mut it = lines(text);
    let (_, header) = it.next().ok_or_else(|| Error::syntax(F, 1, "empty file"))?;
    let mut h = header.split('\t');
    if h.next() != Some("v1") {
        return Err(Error::syntax(F, 1, "expected `v1` header"));
    }
    let mut m = Mappings::new(h)?;
    let n = m.namespaces().len();
    for (ln, line) in it {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        match cols[0] {
            "CLASS" if cols.len() > 1 => {
                m.add_class(&cols[1..]);
            }
            "FIELD" if cols.len() >= 4 => {
                m.add_field(cols[1], Some(cols[2]), &cols[3..]);
            }
            "METHOD" if cols.len() >= 4 => {
                m.add_method(cols[1], cols[2], &cols[3..]);
            }
            _ => {
                return Err(Error::syntax(
                    F,
                    ln,
                    format!("unexpected line ({n} namespaces)"),
                ));
            }
        }
    }
    Ok(m)
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('0') => out.push('\0'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn parse_v2(text: &str) -> Result<Mappings> {
    const F: &str = "tiny v2";
    let mut it = lines(text).peekable();
    let (_, header) = it.next().ok_or_else(|| Error::syntax(F, 1, "empty file"))?;
    let h: Vec<&str> = header.split('\t').collect();
    if h.len() < 4 || h[0] != "tiny" || h[1] != "2" {
        return Err(Error::syntax(
            F,
            1,
            "expected `tiny\\t2\\t<minor>\\t<namespaces>`",
        ));
    }
    let mut m = Mappings::new(h[3..].iter().copied())?;
    let mut escaped = false;
    // Properties.
    while let Some((_, l)) = it.peek() {
        let Some(p) = l.strip_prefix('\t') else { break };
        if p.starts_with('\t') {
            break;
        }
        if p.split('\t').next() == Some("escaped-names") {
            escaped = true;
        }
        it.next();
    }
    let un = |s: &str| if escaped { unescape(s) } else { s.to_owned() };
    let mut class: Option<String> = None;
    let mut in_member = false;
    for (ln, line) in it {
        if line.trim().is_empty() {
            continue;
        }
        let depth = line.bytes().take_while(|&b| b == b'\t').count();
        let cols: Vec<String> = line[depth..].split('\t').map(un).collect();
        let cols: Vec<&str> = cols.iter().map(String::as_str).collect();
        match (depth, cols[0]) {
            (0, "c") if cols.len() > 1 => {
                let c = m.add_class(&cols[1..]);
                class = Some(c.names[0].clone());
                in_member = false;
            }
            (1, "f" | "m") if cols.len() >= 3 => {
                let owner = class
                    .as_deref()
                    .ok_or_else(|| Error::syntax(F, ln, "member outside a class"))?;
                if cols[0] == "f" {
                    m.add_field(owner, Some(cols[1]), &cols[2..]);
                } else {
                    m.add_method(owner, cols[1], &cols[2..]);
                }
                in_member = true;
            }
            (1, "c") => {}
            (2, "p" | "v" | "c") if in_member || cols[0] == "c" => {}
            (3, "c") => {}
            _ => return Err(Error::syntax(F, ln, "unexpected line")),
        }
    }
    Ok(m)
}

pub(crate) fn write_v2(m: &Mappings) -> String {
    let mut out = format!("tiny\t2\t0\t{}\n", m.namespaces().join("\t"));
    let needs_escape = m.classes().iter().any(|c| {
        let bad = |s: &String| s.contains(['\\', '\n', '\r', '\t', '\0']);
        c.names.iter().any(bad)
            || c.fields
                .iter()
                .chain(&c.methods)
                .any(|x| x.names.iter().any(bad))
    });
    let e = |s: &str| {
        if needs_escape {
            escape(s)
        } else {
            s.to_owned()
        }
    };
    if needs_escape {
        out.push_str("\tescaped-names\n");
    }
    for c in m.classes() {
        out.push('c');
        for n in &c.names {
            out.push('\t');
            out.push_str(&e(n));
        }
        out.push('\n');
        for (tag, members) in [("f", &c.fields), ("m", &c.methods)] {
            for x in members {
                out.push('\t');
                out.push_str(tag);
                out.push('\t');
                out.push_str(&e(x.desc.as_deref().unwrap_or("")));
                for n in &x.names {
                    out.push('\t');
                    out.push_str(&e(n));
                }
                out.push('\n');
            }
        }
    }
    out
}
