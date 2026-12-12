//! SRG, TSRG v1 and TSRG v2 (Forge / MCP).

use super::lines;
use crate::error::{Error, Result};
use crate::model::Mappings;

/// `owner/name` -> (`owner`, `name`).
fn split_member(s: &str) -> Option<(&str, &str)> {
    s.rsplit_once('/')
}

pub(crate) fn parse_srg(text: &str) -> Result<Mappings> {
    const F: &str = "srg";
    let mut m = Mappings::new(["official", "srg"])?;
    for (ln, line) in lines(text) {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = t.split_whitespace().collect();
        let bad = || Error::syntax(F, ln, "unexpected line");
        match cols[0] {
            "PK:" => {}
            "CL:" if cols.len() >= 3 => {
                m.add_class(&[cols[1], cols[2]]);
            }
            "FD:" if cols.len() >= 3 => {
                // FD: a/b c/d  or  FD: a/b I c/d I (XSRG)
                let (o, n) = split_member(cols[1]).ok_or_else(bad)?;
                let (desc, to) = if cols.len() >= 5 {
                    (Some(cols[2]), cols[3])
                } else {
                    (None, cols[2])
                };
                let (_, n2) = split_member(to).ok_or_else(bad)?;
                m.add_field(o, desc, &[n, n2]);
            }
            "MD:" if cols.len() >= 5 => {
                let (o, n) = split_member(cols[1]).ok_or_else(bad)?;
                let (_, n2) = split_member(cols[3]).ok_or_else(bad)?;
                m.add_method(o, cols[2], &[n, n2]);
            }
            _ => return Err(bad()),
        }
    }
    Ok(m)
}

pub(crate) fn parse_tsrg1(text: &str) -> Result<Mappings> {
    const F: &str = "tsrg";
    let mut m = Mappings::new(["official", "srg"])?;
    let mut class: Option<String> = None;
    for (ln, line) in lines(text) {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if !line.starts_with(char::is_whitespace) {
            if cols.len() != 2 {
                return Err(Error::syntax(F, ln, "expected `obf named`"));
            }
            m.add_class(&[cols[0], cols[1]]);
            class = Some(cols[0].to_owned());
            continue;
        }
        let owner = class
            .as_deref()
            .ok_or_else(|| Error::syntax(F, ln, "member outside a class"))?;
        match cols.as_slice() {
            [n, n2] => m.add_field(owner, None, &[n, n2]),
            [n, d, n2] if d.starts_with('(') => m.add_method(owner, d, &[n, n2]),
            [n, d, n2] => m.add_field(owner, Some(d), &[n, n2]),
            _ => return Err(Error::syntax(F, ln, "unexpected member line")),
        }
    }
    Ok(m)
}

pub(crate) fn parse_tsrg2(text: &str) -> Result<Mappings> {
    const F: &str = "tsrg2";
    let mut it = lines(text);
    let (_, header) = it.next().ok_or_else(|| Error::syntax(F, 1, "empty file"))?;
    let mut h = header.split_whitespace();
    h.next();
    let mut m = Mappings::new(h)?;
    let n = m.namespaces().len();
    let mut class: Option<String> = None;
    for (ln, line) in it {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let depth = line.bytes().take_while(|&b| b == b'\t').count();
        let cols: Vec<&str> = line.split_whitespace().collect();
        match depth {
            0 => {
                if cols.len() != n {
                    return Err(Error::syntax(F, ln, format!("expected {n} class names")));
                }
                m.add_class(&cols);
                class = Some(cols[0].to_owned());
            }
            1 => {
                let owner = class
                    .as_deref()
                    .ok_or_else(|| Error::syntax(F, ln, "member outside a class"))?;
                if cols.len() == n + 1 && cols[1].starts_with('(') {
                    let mut names = vec![cols[0]];
                    names.extend(&cols[2..]);
                    m.add_method(owner, cols[1], &names);
                } else if cols.len() == n + 1 {
                    let mut names = vec![cols[0]];
                    names.extend(&cols[2..]);
                    m.add_field(owner, Some(cols[1]), &names);
                } else if cols.len() == n {
                    m.add_field(owner, None, &cols);
                } else {
                    return Err(Error::syntax(F, ln, "unexpected member line"));
                }
            }
            // Parameters and `static` markers.
            _ => {}
        }
    }
    Ok(m)
}
