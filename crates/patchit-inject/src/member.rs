//! References to fields and methods, as written in injection specs.

use std::fmt;

use patchit_classfile::{AccessFlags, ClassNode, JStr, MethodNode};

use crate::error::{ErrorKind, Result};
use crate::handler::desc_stands_for;

/// A possibly partial reference to a field or a method, used both to pick
/// target methods and to match `invoke*`/field instructions.
///
/// Parsed from the same notation as Mixin's target selectors:
///
/// | Text                         | Owner        | Name     | Descriptor |
/// |------------------------------|--------------|----------|------------|
/// | `tick`                       | any          | `tick`   | any        |
/// | `tick()V`                    | any          | `tick`   | `()V`      |
/// | `damage(F)`                  | any          | `damage` | params `(F)`, any return |
/// | `Lcom/x/Hud;draw(I)V`        | `com/x/Hud`  | `draw`   | `(I)V`     |
/// | `com.x.Hud.draw(I)V`         | `com/x/Hud`  | `draw`   | `(I)V`     |
/// | `Lcom/x/Player;speed:F`      | `com/x/Player` | `speed` | `F`       |
/// | `*`, `*()V`                  | any          | any      | ...        |
///
/// All names are JVM internal names; dotted class names are converted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct MemberRef {
    pub owner: Option<String>,
    pub name: Option<String>,
    /// A full descriptor, or `(params)` to match any return type.
    pub desc: Option<String>,
    /// The descriptor comes from a handler's signature: where no target
    /// method has it, `Object` in it stands for any class and `Object[]`
    /// for any array of objects.
    pub loose: bool,
}

impl MemberRef {
    /// Matches every member.
    pub fn any() -> Self {
        Self::default()
    }

    /// A member with the given name and descriptor, any owner.
    pub fn new(name: &str, desc: Option<&str>) -> Self {
        MemberRef {
            owner: None,
            name: Some(name.to_owned()),
            desc: desc.map(str::to_owned),
            loose: false,
        }
    }

    /// A fully qualified member.
    pub fn qualified(owner: &str, name: &str, desc: &str) -> Self {
        MemberRef {
            owner: Some(owner.replace('.', "/")),
            name: Some(name.to_owned()),
            desc: Some(desc.to_owned()),
            loose: false,
        }
    }

    /// Parses the notation described in the type docs.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || ErrorKind::BadReference(text.to_owned());
        let text = text.trim();
        if text.is_empty() {
            return Err(bad().into());
        }
        // Split owner.
        let (owner, rest) = if let Some(r) = text.strip_prefix('L') {
            if let Some(end) = r.find(';') {
                (Some(r[..end].to_owned()), &r[end + 1..])
            } else {
                (None, text)
            }
        } else {
            (None, text)
        };
        let (owner, rest) = match owner {
            Some(o) => (Some(o), rest),
            None => {
                // `com.x.Hud.draw(I)V` / `com/x/Hud.draw`
                let head_end = rest.find(['(', ':']).unwrap_or(rest.len());
                match rest[..head_end].rfind('.') {
                    Some(dot) => (Some(rest[..dot].replace('.', "/")), &rest[dot + 1..]),
                    None => (None, rest),
                }
            }
        };
        let (name, desc) = match rest.find(['(', ':']) {
            Some(i) if rest.as_bytes()[i] == b':' => (&rest[..i], Some(&rest[i + 1..])),
            Some(i) => (&rest[..i], Some(&rest[i..])),
            None => (rest, None),
        };
        if owner.as_deref().is_some_and(str::is_empty)
            || desc.is_some_and(str::is_empty)
            || name.contains(['/', ';', '[', '<'].as_slice())
                && !(name == "<init>" || name == "<clinit>")
        {
            return Err(bad().into());
        }
        if let Some(d) = desc {
            if d.starts_with('(') && !d.contains(')') {
                return Err(bad().into());
            }
        }
        Ok(MemberRef {
            owner,
            name: (!name.is_empty() && name != "*").then(|| name.to_owned()),
            desc: desc.map(str::to_owned),
            loose: false,
        })
    }

    /// Sets [`loose`](Self::loose).
    pub fn loose(mut self) -> Self {
        self.loose = true;
        self
    }

    /// Whether a member with this owner, name and descriptor matches.
    pub fn matches(&self, owner: &JStr<'_>, name: &JStr<'_>, desc: &JStr<'_>) -> bool {
        if let Some(o) = &self.owner {
            if *owner != **o {
                return false;
            }
        }
        if let Some(n) = &self.name {
            if *name != **n {
                return false;
            }
        }
        match &self.desc {
            None => true,
            Some(d) if d.ends_with(')') => desc.as_bytes().starts_with(d.as_bytes()),
            Some(d) => *desc == **d,
        }
    }

    /// Whether a method of the class being transformed matches (the owner,
    /// if given, is ignored).
    pub fn matches_method(&self, method: &MethodNode<'_>) -> bool {
        MemberRef {
            owner: None,
            ..self.clone()
        }
        .matches(&JStr::new(""), &method.name, &method.desc)
    }

    /// See [`loose`](Self::loose).
    fn matches_loosely(&self, method: &MethodNode<'_>) -> bool {
        let Some(given) = &self.desc else {
            return false;
        };
        let actual = method.desc.to_string();
        // Without a return type, any will do.
        let ret = match given.ends_with(')') {
            true => &actual[actual.find(')').map_or(0, |i| i + 1)..],
            false => "",
        };
        self.name.as_ref().is_none_or(|n| method.name == **n)
            && desc_stands_for(&format!("{given}{ret}"), &actual)
    }
}

/// Indices of the methods of `class` that `target` selects. A compiler
/// generated bridge (`Object get()` next to `String get()`) only forwards to
/// the real method, so it is left out when a method that is not a bridge
/// matches too; a descriptor that names the bridge still selects it.
pub(crate) fn select_methods(class: &ClassNode<'_>, target: &MemberRef) -> Vec<usize> {
    let is_bridge = |i: usize| class.methods[i].access.contains(AccessFlags::BRIDGE);
    let mut found: Vec<usize> = (0..class.methods.len())
        .filter(|&i| target.matches_method(&class.methods[i]))
        .collect();
    if target.loose && found.iter().all(|&i| is_bridge(i)) {
        let loose = (0..class.methods.len())
            .filter(|&i| !is_bridge(i) && target.matches_loosely(&class.methods[i]));
        let mut loose = loose.peekable();
        if loose.peek().is_some() {
            found = loose.collect();
        }
    }
    if found.iter().any(|&i| !is_bridge(i)) {
        found.retain(|&i| !is_bridge(i));
    }
    found
}

impl fmt::Display for MemberRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(o) = &self.owner {
            write!(f, "L{o};")?;
        }
        f.write_str(self.name.as_deref().unwrap_or("*"))?;
        match &self.desc {
            Some(d) if d.starts_with('(') => f.write_str(d),
            Some(d) => write!(f, ":{d}"),
            None => Ok(()),
        }
    }
}

impl std::str::FromStr for MemberRef {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self> {
        MemberRef::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> MemberRef {
        MemberRef::parse(s).unwrap()
    }

    #[test]
    fn parse_forms() {
        assert_eq!(p("tick"), MemberRef::new("tick", None));
        assert_eq!(p("tick()V"), MemberRef::new("tick", Some("()V")));
        assert_eq!(
            p("Lcom/x/Hud;draw(I)V"),
            MemberRef::qualified("com/x/Hud", "draw", "(I)V")
        );
        assert_eq!(
            p("com.x.Hud.draw(I)V"),
            MemberRef::qualified("com/x/Hud", "draw", "(I)V")
        );
        assert_eq!(
            p("Lcom/x/Player;speed:F"),
            MemberRef::qualified("com/x/Player", "speed", "F")
        );
        assert_eq!(p("<init>(I)V"), MemberRef::new("<init>", Some("(I)V")));
        assert_eq!(p("*"), MemberRef::any());
        assert!(MemberRef::parse("").is_err());
        assert!(MemberRef::parse("foo(I").is_err());
        assert!(MemberRef::parse("L;foo").is_err());
    }

    #[test]
    fn matching() {
        let o = JStr::new("com/x/Hud");
        let n = JStr::new("draw");
        let d = JStr::new("(I)V");
        assert!(p("draw").matches(&o, &n, &d));
        assert!(p("draw(I)").matches(&o, &n, &d));
        assert!(p("Lcom/x/Hud;draw(I)V").matches(&o, &n, &d));
        assert!(!p("Lcom/x/Other;draw(I)V").matches(&o, &n, &d));
        assert!(!p("draw(J)V").matches(&o, &n, &d));
        assert!(p("*(I)V").matches(&o, &n, &d));
        assert_eq!(p("Lcom/x/Hud;draw(I)V").to_string(), "Lcom/x/Hud;draw(I)V");
        assert_eq!(p("Lcom/x/P;speed:F").to_string(), "Lcom/x/P;speed:F");
    }
}
