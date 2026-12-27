//! Turning classes into `java_class!` invocations.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use patchit_classfile::AccessFlags as A;
use patchit_mappings::Remapper;

use crate::input::{ClassInfo, Member};
use crate::naming::{module, snake, split_method_desc, type_name, type_suffix};

/// The module of default-package classes; its items are re-exported.
pub(crate) const ROOT_MODULE: &str = "__default_package";

/// Where a generated class lives in Rust.
#[derive(Debug, Clone)]
pub(crate) struct RustLoc {
    pub module: Vec<String>,
    pub ident: String,
}

impl RustLoc {
    /// The path from the module the bindings are included in.
    fn path(&self) -> String {
        if self.module == [ROOT_MODULE] {
            return self.ident.clone();
        }
        self.path_from(&[])
    }

    /// A path to this type from inside module `from`.
    fn path_from(&self, from: &[String]) -> String {
        if self.module == from {
            return self.ident.clone();
        }
        let mut s = "super::".repeat(from.len());
        for m in &self.module {
            s.push_str(m);
            s.push_str("::");
        }
        s.push_str(&self.ident);
        s
    }
}

/// The Rust names a class and its members got in the bindings. Members are
/// keyed by runtime name and descriptor; those without a binding are absent.
#[derive(Debug)]
pub(crate) struct RustNames {
    pub path: String,
    /// Name of the function (constructors included).
    pub methods: HashMap<(String, String), String>,
    /// Getter and setter.
    pub fields: HashMap<(String, String), (String, String)>,
}

pub(crate) struct Ctx<'a> {
    pub classes: &'a BTreeMap<String, ClassInfo>,
    /// Runtime name -> location, for every generated class.
    pub locs: HashMap<String, RustLoc>,
    /// Runtime -> named.
    pub to_named: &'a Remapper,
    pub private_members: bool,
}

/// `a/b$C` -> `"a.b$C"`, `a` -> `".a"` (the `jni_sig!` notation).
pub(crate) fn java_literal(internal: &str) -> String {
    if internal.contains('/') {
        format!("{:?}", internal.replace('/', "."))
    } else {
        format!("{:?}", format!(".{internal}"))
    }
}

/// Whether a class gets bindings at all: not synthetic, not anonymous
/// (`Foo$1`), not `module-info`/`package-info`.
pub(crate) fn bindable(c: &ClassInfo) -> bool {
    if c.access.contains(A::SYNTHETIC) || c.access.contains(A::MODULE) {
        return false;
    }
    let simple = c.name.rsplit('/').next().unwrap_or(&c.name);
    if simple == "module-info" || simple == "package-info" {
        return false;
    }
    !simple
        .split('$')
        .skip(1)
        .any(|seg| seg.is_empty() || seg.starts_with(|c: char| c.is_ascii_digit()))
}

/// Picks a Rust location for each class (named namespace), unique within
/// its module.
pub(crate) fn locate(named: &[(String, String)]) -> HashMap<String, RustLoc> {
    let mut used: HashSet<(Vec<String>, String)> = HashSet::new();
    let mut out = HashMap::new();
    for (runtime, named) in named {
        let (pkg, simple) = match named.rfind('/') {
            Some(i) => (&named[..i], &named[i + 1..]),
            None => ("", named.as_str()),
        };
        let mut module: Vec<String> = pkg
            .split('/')
            .filter(|s| !s.is_empty())
            .map(module)
            .collect();
        if module.is_empty() {
            // Default package: a module of its own (so lints can be
            // allowed on it), re-exported at the root.
            module.push(ROOT_MODULE.to_owned());
        }
        let base = type_name(simple);
        let mut name = base.clone();
        let mut k = 2;
        while !used.insert((module.clone(), name.clone())) {
            name = format!("{base}{k}");
            k += 1;
        }
        out.insert(
            runtime.clone(),
            RustLoc {
                module,
                ident: name,
            },
        );
    }
    out
}

/// One `jni_sig!` type for a runtime descriptor.
fn sig_type(
    desc: &str,
    from: &[String],
    ctx: &Ctx<'_>,
    type_map: &mut BTreeMap<String, String>,
) -> String {
    let dims = desc.bytes().take_while(|&b| b == b'[').count();
    let base = &desc[dims..];
    let mut s = match base.as_bytes().first() {
        Some(b'Z') => "jboolean".to_owned(),
        Some(b'B') => "jbyte".to_owned(),
        Some(b'C') => "jchar".to_owned(),
        Some(b'S') => "jshort".to_owned(),
        Some(b'I') => "jint".to_owned(),
        Some(b'J') => "jlong".to_owned(),
        Some(b'F') => "jfloat".to_owned(),
        Some(b'D') => "jdouble".to_owned(),
        Some(b'V') => "void".to_owned(),
        Some(b'L') => {
            let cls = &base[1..base.len() - 1];
            match cls {
                "java/lang/Object" => "JObject".to_owned(),
                "java/lang/String" => "JString".to_owned(),
                "java/lang/Class" => "JClass".to_owned(),
                "java/lang/Throwable" => "JThrowable".to_owned(),
                _ => match ctx.locs.get(cls) {
                    Some(loc) => {
                        let p = loc.path_from(from);
                        type_map.insert(p.clone(), java_literal(cls));
                        p
                    }
                    None => java_literal(cls),
                },
            }
        }
        _ => "JObject".to_owned(),
    };
    for _ in 0..dims {
        s.push_str("[]");
    }
    s
}

/// Names a group of overloads: the one without parameters (or the only
/// one) keeps the base name, others get their parameter types appended.
fn overload_names(base: &str, descs: &[&str], ctx: &Ctx<'_>) -> Vec<String> {
    if descs.len() == 1 {
        return vec![base.to_owned()];
    }
    descs
        .iter()
        .map(|d| {
            let (params, _) = split_method_desc(d).unwrap_or_default();
            if params.is_empty() {
                base.to_owned()
            } else {
                let parts: Vec<String> = params
                    .iter()
                    .map(|p| type_suffix(p, |c| ctx.to_named.class(c).into_owned()))
                    .collect();
                format!("{base}_{}", parts.join("_"))
            }
        })
        .collect()
}

fn unique(name: String, used: &mut HashSet<String>) -> String {
    if used.insert(name.clone()) {
        return name;
    }
    let mut k = 2;
    loop {
        let n = format!("{name}{k}");
        if used.insert(n.clone()) {
            return n;
        }
        k += 1;
    }
}

fn visible(m: &Member, private: bool) -> bool {
    !m.access.contains(A::SYNTHETIC)
        && !m.access.contains(A::BRIDGE)
        && (private || !m.access.contains(A::PRIVATE))
}

/// The `java_class!` invocation of one class, and the names in it.
pub(crate) fn class(c: &ClassInfo, ctx: &Ctx<'_>) -> (String, RustNames) {
    let loc = &ctx.locs[&c.name];
    let mut names = RustNames {
        path: loc.path(),
        methods: HashMap::new(),
        fields: HashMap::new(),
    };
    let from = &loc.module;
    let named_class = ctx.to_named.class(&c.name).into_owned();
    let mut type_map = BTreeMap::new();
    let mut members_table = Vec::new();
    let mut used: HashSet<String> = [
        "null",
        "cast_local",
        "into_raw",
        "from_raw",
        "as_raw",
        "as_ref",
        "get",
        "deref",
        "from",
        "into",
        "clone",
        "as_obj",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();

    // Constructors.
    let mut ctors = String::new();
    let concrete = !c.access.intersects(A::ABSTRACT | A::INTERFACE | A::ENUM);
    let ctor_list: Vec<&Member> = c
        .methods
        .iter()
        .filter(|m| concrete && m.name == "<init>" && visible(m, ctx.private_members))
        .collect();
    let descs: Vec<&str> = ctor_list.iter().map(|m| m.desc.as_str()).collect();
    for (m, name) in ctor_list.iter().zip(overload_names("new", &descs, ctx)) {
        let name = unique(name, &mut used);
        let Some((params, _)) = split_method_desc(&m.desc) else {
            continue;
        };
        let args: Vec<String> = params
            .iter()
            .enumerate()
            .map(|(i, p)| format!("arg{i}: {}", sig_type(p, from, ctx, &mut type_map)))
            .collect();
        let named_desc = ctx.to_named.desc(&m.desc);
        let _ = writeln!(ctors, "            /// `<init>{named_desc}`");
        let _ = writeln!(
            ctors,
            "            fn {name} {{ sig = ({}) }},",
            args.join(", ")
        );
        names.methods.insert((m.name.clone(), m.desc.clone()), name);
    }

    // Methods, grouped by Rust base name and staticness.
    let mut groups: BTreeMap<(bool, String), Vec<(&Member, String)>> = BTreeMap::new();
    for m in &c.methods {
        if m.name.starts_with('<') || !visible(m, ctx.private_members) {
            continue;
        }
        let named = ctx.to_named.method(&c.name, &m.name, &m.desc).into_owned();
        groups
            .entry((m.access.contains(A::STATIC), snake(&named)))
            .or_default()
            .push((m, named));
    }
    let mut methods = String::new();
    for ((is_static, base), ms) in &groups {
        let descs: Vec<&str> = ms.iter().map(|(m, _)| m.desc.as_str()).collect();
        for ((m, named), name) in ms.iter().zip(overload_names(base, &descs, ctx)) {
            let name = unique(name, &mut used);
            let Some((params, ret)) = split_method_desc(&m.desc) else {
                continue;
            };
            let args: Vec<String> = params
                .iter()
                .enumerate()
                .map(|(i, p)| format!("arg{i}: {}", sig_type(p, from, ctx, &mut type_map)))
                .collect();
            let ret = sig_type(ret, from, ctx, &mut type_map);
            let named_desc = ctx.to_named.desc(&m.desc);
            let _ = writeln!(
                methods,
                "            /// `{named}{named_desc}` (runtime `{}{}`)",
                m.name, m.desc
            );
            let _ = writeln!(
                methods,
                "            {}fn {name} {{ sig = ({}) -> {ret}, name = {:?} }},",
                if *is_static { "static " } else { "" },
                args.join(", "),
                m.name
            );
            members_table.push((named.clone(), m.desc.clone(), m.name.clone()));
            names.methods.insert((m.name.clone(), m.desc.clone()), name);
        }
    }

    // Fields.
    let mut fields = String::new();
    for f in &c.fields {
        if !visible(f, ctx.private_members) {
            continue;
        }
        let named = ctx
            .to_named
            .field(&c.name, &f.name, Some(&f.desc))
            .into_owned();
        let base = snake(&named);
        let getter = if used.contains(&base) {
            unique(format!("{base}_field"), &mut used)
        } else {
            unique(base.clone(), &mut used)
        };
        let ty = sig_type(&f.desc, from, ctx, &mut type_map);
        let is_static = f.access.contains(A::STATIC);
        // Final fields get a setter too: JNI writes them (see
        // `#[mixin(mutable = ..)]` for making that safe).
        let setter = unique(format!("set_{getter}"), &mut used);
        let final_note = if f.access.contains(A::FINAL) {
            if is_static {
                " (static final: compiled code may keep the old value; \
                 compile-time constants are inlined by javac)"
            } else {
                " (final)"
            }
        } else {
            ""
        };
        let named_desc = ctx.to_named.desc(&f.desc);
        let _ = writeln!(
            fields,
            "            /// `{named}:{named_desc}` (runtime `{}:{}`){final_note}",
            f.name, f.desc
        );
        let _ = writeln!(
            fields,
            "            {}{getter} {{ sig = {ty}, name = {:?}, get = {getter}, set = {setter} }},",
            if is_static { "static " } else { "" },
            f.name
        );
        members_table.push((named, f.desc.clone(), f.name.clone()));
        names
            .fields
            .insert((f.name.clone(), f.desc.clone()), (getter, setter));
    }

    // Super types that have bindings, transitively.
    let mut supers = BTreeSet::new();
    let mut stack = c.supers();
    let mut seen = HashSet::new();
    while let Some(s) = stack.pop() {
        if !seen.insert(s.clone()) {
            continue;
        }
        if let Some(l) = ctx.locs.get(&s) {
            supers.insert(l.path_from(from));
            type_map.insert(l.path_from(from), java_literal(&s));
        }
        if let Some(info) = ctx.classes.get(&s) {
            stack.extend(info.supers());
        }
    }

    let mut out = String::new();
    let kind = if c.access.contains(A::INTERFACE) {
        "interface"
    } else if c.access.contains(A::ENUM) {
        "enum"
    } else {
        "class"
    };
    let _ = writeln!(
        out,
        "    // Java {kind} `{}` (runtime `{}`).",
        named_class.replace('/', "."),
        c.name
    );
    let _ = writeln!(out, "    ::patchit::java_class! {{");
    let _ = write!(out, "        @mapped({:?}, {:?}, [", c.name, named_class);
    for (i, (n, d, r)) in members_table.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "({n:?}, {d:?}, {r:?})");
    }
    out.push_str("])\n");
    let _ = writeln!(
        out,
        "        pub {} => {},",
        loc.ident,
        java_literal(&c.name)
    );
    if !type_map.is_empty() {
        out.push_str("        type_map = {\n");
        for (rust, java) in &type_map {
            let _ = writeln!(out, "            {rust} => {java},");
        }
        out.push_str("        },\n");
    }
    if !supers.is_empty() {
        let list: Vec<_> = supers.into_iter().collect();
        let _ = writeln!(out, "        is_instance_of = {{ {} }},", list.join(", "));
    }
    // The nearest super class that has a binding: its methods can be called
    // directly.
    let mut parent = c.super_name.clone();
    while let Some(s) = parent {
        if let Some(l) = ctx.locs.get(&s) {
            let _ = writeln!(out, "        extends = {{ {} }},", l.path_from(from));
            break;
        }
        parent = ctx.classes.get(&s).and_then(|i| i.super_name.clone());
    }
    if !ctors.is_empty() {
        let _ = write!(out, "        constructors {{\n{ctors}        }},\n");
    }
    if !methods.is_empty() {
        let _ = write!(out, "        methods {{\n{methods}        }},\n");
    }
    if !fields.is_empty() {
        let _ = write!(out, "        fields {{\n{fields}        }},\n");
    }
    out.push_str("    }\n");
    (out, names)
}

/// Nests per-class code into `pub mod` blocks.
pub(crate) fn render(items: Vec<(Vec<String>, String)>) -> String {
    #[derive(Default)]
    struct Node {
        items: Vec<String>,
        children: BTreeMap<String, Node>,
    }
    let mut root = Node::default();
    for (path, code) in items {
        let mut n = &mut root;
        for seg in path {
            n = n.children.entry(seg).or_default();
        }
        n.items.push(code);
    }
    fn emit(n: &Node, depth: usize, out: &mut String) {
        let pad = "    ".repeat(depth);
        for item in &n.items {
            for line in item.lines() {
                if line.is_empty() {
                    out.push('\n');
                } else {
                    // Items are written for depth 1.
                    let _ = writeln!(out, "{}{}", "    ".repeat(depth.saturating_sub(1)), line);
                }
            }
        }
        for (name, child) in &n.children {
            if depth == 0 {
                let _ = writeln!(
                    out,
                    "#[allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]"
                );
            }
            let _ = writeln!(out, "{pad}pub mod {name} {{");
            emit(child, depth + 1, out);
            let _ = writeln!(out, "{pad}}}");
        }
    }
    let mut out = String::new();
    if root.children.contains_key(ROOT_MODULE) {
        let _ = writeln!(out, "pub use self::{ROOT_MODULE}::*;");
    }
    emit(&root, 0, &mut out);
    out
}
