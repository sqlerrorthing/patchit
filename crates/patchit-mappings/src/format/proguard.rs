//! ProGuard / R8 `mapping.txt` (Mojang's official mappings).
//!
//! ```text
//! # comment
//! com.example.Game -> a:
//!     int hp -> b
//!     1:4:void tick(int) -> c
//!     com.example.Game copy():10:12 -> d
//! ```
//!
//! Parsed into namespaces `named` (left) and `official` (right).

use super::lines;
use crate::desc::java_type_to_desc;
use crate::error::{Error, Result};
use crate::model::Mappings;

const F: &str = "proguard";

pub(crate) fn parse(text: &str) -> Result<Mappings> {
    let mut m = Mappings::new(["named", "official"])?;
    let mut class: Option<String> = None;
    for (ln, line) in lines(text) {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let (left, right) = t
            .split_once(" -> ")
            .ok_or_else(|| Error::syntax(F, ln, "expected `->`"))?;
        if !line.starts_with(char::is_whitespace) {
            let obf = right
                .strip_suffix(':')
                .ok_or_else(|| Error::syntax(F, ln, "a class line ends with `:`"))?;
            let named = left.replace('.', "/");
            m.add_class(&[&named, &obf.replace('.', "/")]);
            class = Some(named);
            continue;
        }
        let owner = class
            .as_deref()
            .ok_or_else(|| Error::syntax(F, ln, "member outside a class"))?;
        let obf = right.trim();
        if let Some(open) = left.find('(') {
            // [a:b:]ret name(args)[:c:d]
            let close = left[open..]
                .find(')')
                .map(|c| open + c)
                .ok_or_else(|| Error::syntax(F, ln, "unclosed `(`"))?;
            let head = strip_line_numbers(&left[..open]);
            let (ret, name) = head
                .rsplit_once(' ')
                .ok_or_else(|| Error::syntax(F, ln, "expected `type name(...)`"))?;
            // `owner.method` entries describe inlined frames: not members.
            if name.contains('.') {
                continue;
            }
            let mut desc = String::from("(");
            for a in left[open + 1..close]
                .split(',')
                .filter(|a| !a.trim().is_empty())
            {
                desc.push_str(&java_type_to_desc(a).unwrap_or_default());
            }
            desc.push(')');
            desc.push_str(
                &java_type_to_desc(ret)
                    .ok_or_else(|| Error::syntax(F, ln, "missing return type"))?,
            );
            m.add_method(owner, &desc, &[name, obf]);
        } else {
            let (ty, name) = left
                .trim()
                .rsplit_once(' ')
                .ok_or_else(|| Error::syntax(F, ln, "expected `type name`"))?;
            let desc = java_type_to_desc(ty);
            m.add_field(owner, desc.as_deref(), &[name, obf]);
        }
    }
    Ok(m)
}

/// `1:4:void tick` -> `void tick`.
fn strip_line_numbers(s: &str) -> &str {
    let mut s = s.trim();
    for _ in 0..2 {
        if let Some((n, rest)) = s.split_once(':') {
            if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
                s = rest;
            }
        }
    }
    s
}
