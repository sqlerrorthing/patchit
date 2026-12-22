//! `at = ...` expressions: the macro form of Mixin's `@At`.
//!
//! ```text
//! head | ctor_head | tail | return
//! invoke("Lcom/x/Hud;draw(I)V", ordinal = 1, shift = after)
//! invoke_assign("Lcom/x/Hud;width()I")      // after the call and the store of its result
//! field("Lcom/x/Player;speed:F", get)       // get | put | get_static | put_static
//! array_get("Lcom/x/Inv;slots") | array_set(type = "[I") | array_length   // both optional
//! new("com/x/Foo") | new("Lcom/x/Foo;<init>(I)V")
//! invokedynamic | invokedynamic("run()Ljava/lang/Runnable;")
//! lambda("java/lang/Runnable", method = "Lcom/x/Hud;draw")   // both optional
//! concat                                     // "a" + b, compiled for Java 9 or later
//! constant(int = 20)                         // int | long | float | double | string | class, or `null`
//! load(index = 3) | store(type = "I")
//! jump(opcode = ifeq) | opcode(opcode = athrow)
//! point("mymod:LOOP", target = "...", key = "value")   // any registered point
//! ```
//!
//! Common keys: `ordinal = N`, `shift = before | after | by(N)`,
//! `opcode = <lowercase opcode>`, `target = "..."`. Any other `key = value`
//! becomes an argument of the point (Mixin's `args`).

use proc_macro2::{Span, TokenStream};
use quote::{ToTokens, quote};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, ExprLit, Ident, Lit, LitStr, Token, parenthesized};

#[derive(Debug, Clone)]
pub struct AtExpr {
    pub name: Ident,
    pub args: Vec<AtArg>,
}

#[derive(Debug, Clone)]
pub enum AtArg {
    Str(LitStr),
    Flag(Ident),
    Kv(Ident, Expr),
}

impl Parse for AtArg {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.peek(LitStr) {
            return Ok(AtArg::Str(input.parse()?));
        }
        let key = Ident::parse_any(input)?;
        if input.peek(Token![=]) {
            input.parse::<Token![=]>()?;
            Ok(AtArg::Kv(key, input.parse()?))
        } else {
            Ok(AtArg::Flag(key))
        }
    }
}

impl Parse for AtExpr {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name = Ident::parse_any(input)?;
        let mut args = Vec::new();
        if input.peek(syn::token::Paren) {
            let content;
            parenthesized!(content in input);
            args = Punctuated::<AtArg, Token![,]>::parse_terminated(&content)?
                .into_iter()
                .collect();
        }
        Ok(AtExpr { name, args })
    }
}

/// `r#return` and `return` are both accepted.
fn unraw(id: &Ident) -> String {
    let s = id.to_string();
    s.strip_prefix("r#").map(str::to_owned).unwrap_or(s)
}

/// `getfield` -> `Getfield`, `get_static` -> `Getstatic`.
fn opcode_variant(id: &Ident) -> Ident {
    let s = unraw(id).replace('_', "");
    let mut c = s.chars();
    let v = match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => s,
    };
    Ident::new(&v, id.span())
}

/// The text of a literal value: strings unquoted, numbers as written
/// (without suffix), `-` kept.
fn value_text(e: &Expr) -> syn::Result<String> {
    match e {
        Expr::Lit(ExprLit { lit, .. }) => Ok(match lit {
            Lit::Str(s) => s.value(),
            Lit::Int(i) => i.base10_digits().to_owned(),
            Lit::Float(f) => f.base10_digits().to_owned(),
            Lit::Bool(b) => b.value.to_string(),
            Lit::Char(c) => (c.value() as u32).to_string(),
            other => other.to_token_stream().to_string(),
        }),
        Expr::Unary(syn::ExprUnary {
            op: syn::UnOp::Neg(_),
            expr,
            ..
        }) => Ok(format!("-{}", value_text(expr)?)),
        Expr::Path(p) if p.path.get_ident().is_some() => Ok(unraw(p.path.get_ident().unwrap())),
        other => Err(syn::Error::new_spanned(other, "expected a literal")),
    }
}

/// The built-in points (`PointRegistry::with_builtins`): their name, the
/// keys they take besides `ordinal` and `shift`, and the one they need.
const POINTS: &[(&str, &[&str], Option<&str>)] = &[
    ("head", &[], None),
    ("ctor_head", &[], None),
    ("tail", &[], None),
    ("return", &[], None),
    ("invoke", &["target", "opcode"], Some("target")),
    ("invoke_assign", &["target", "opcode"], Some("target")),
    ("field", &["target", "opcode"], Some("target")),
    ("array_get", &["target", "type"], None),
    ("array_set", &["target", "type"], None),
    ("array_length", &["target", "type"], None),
    ("new", &["target", "class"], None),
    ("invokedynamic", &["target"], None),
    ("lambda", &["target", "method"], None),
    ("concat", &[], None),
    ("constant", CONSTANTS, None),
    ("load", &["index", "type"], None),
    ("store", &["index", "type"], None),
    ("jump", &["opcode"], None),
    ("opcode", &["opcode"], Some("opcode")),
];

const CONSTANTS: &[&str] = &["int", "long", "float", "double", "string", "class"];

/// The candidate that `s` is probably a misspelling of.
fn similar<'a>(s: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .map(|c| (distance(s, c), c))
        .filter(|(d, c)| *d <= 2 && *d < c.len().max(2))
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Edit distance, a swap of neighbours counting as one edit.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            d[i][j] = if i == 0 || j == 0 {
                i + j
            } else {
                let change = usize::from(a[i - 1] != b[j - 1]);
                let mut v = (d[i - 1][j] + 1)
                    .min(d[i][j - 1] + 1)
                    .min(d[i - 1][j - 1] + change);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    v = v.min(d[i - 2][j - 2] + 1);
                }
                v
            };
        }
    }
    d[a.len()][b.len()]
}

impl AtExpr {
    /// Checks a built-in point's name and keys, so that a typo is a compile
    /// error. What a `point(..)` takes is known only when it is registered.
    fn check(&self) -> syn::Result<()> {
        let name = unraw(&self.name);
        if name == "point" {
            return Ok(());
        }
        let Some((_, keys, needs)) = POINTS.iter().find(|p| p.0 == name) else {
            let hint = match similar(&name, POINTS.iter().map(|p| p.0)) {
                Some(s) => format!("did you mean `{s}`?"),
                None => format!(
                    "the points are {}; a registered one is `point(\"{name}\")`",
                    POINTS.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")
                ),
            };
            return Err(syn::Error::new(
                self.name.span(),
                format!("unknown injection point `{name}`: {hint}"),
            ));
        };
        let mut given = Vec::new();
        for arg in &self.args {
            let (key, at) = match arg {
                AtArg::Str(s) => ("target".to_owned(), s.to_token_stream()),
                // Flags are checked where they are used.
                AtArg::Flag(_) => continue,
                AtArg::Kv(k, _) => (unraw(k), k.to_token_stream()),
            };
            let common = ["ordinal", "shift"];
            if !keys.contains(&key.as_str()) && !common.contains(&key.as_str()) {
                let all = || keys.iter().copied().chain(common);
                let hint = match similar(&key, all()) {
                    Some(s) => format!("did you mean `{s}`?"),
                    None => format!("it takes {}", all().collect::<Vec<_>>().join(", ")),
                };
                return Err(syn::Error::new_spanned(
                    at,
                    format!("`{name}` has no `{key}`: {hint}"),
                ));
            }
            given.push(key);
        }
        let missing = match needs {
            Some(n) if !given.iter().any(|g| g == n) => Some(match *n {
                "target" => format!("`{name}(\"..\")` needs its target"),
                n => format!("`{name}(..)` needs `{n} = ..`"),
            }),
            _ if name == "constant"
                && !given.iter().any(|g| CONSTANTS.contains(&g.as_str()))
                && !self.args.iter().any(|a| matches!(a, AtArg::Flag(_))) =>
            {
                Some(format!(
                    "`constant(..)` needs its value: one of {}, null",
                    CONSTANTS.join(", ")
                ))
            }
            _ => None,
        };
        match missing {
            Some(m) => Err(syn::Error::new(self.name.span(), m)),
            None => Ok(()),
        }
    }

    /// An expression of type `AtSpec`.
    pub fn to_spec(&self, p: &TokenStream) -> syn::Result<TokenStream> {
        self.check()?;
        let raw_name = unraw(&self.name);
        let (value, _) = match raw_name.as_str() {
            "point" => (None, false),
            n => (Some(n.to_ascii_uppercase()), true),
        };
        let mut value = value;
        let mut calls = Vec::new();
        for arg in &self.args {
            match arg {
                AtArg::Str(s) if value.is_none() => value = Some(s.value()),
                AtArg::Str(s) => {
                    let t = remap_target(&raw_name, &s.value(), s.span())?;
                    calls.push(quote!(.target(#t)));
                }
                AtArg::Flag(f) => {
                    let f_s = unraw(f);
                    match (raw_name.as_str(), f_s.as_str()) {
                        ("field", "get") => calls.push(quote!(.opcode(#p::Opcode::Getfield))),
                        ("field", "put") => calls.push(quote!(.opcode(#p::Opcode::Putfield))),
                        ("field", "get_static" | "getstatic") => {
                            calls.push(quote!(.opcode(#p::Opcode::Getstatic)))
                        }
                        ("field", "put_static" | "putstatic") => {
                            calls.push(quote!(.opcode(#p::Opcode::Putstatic)))
                        }
                        ("constant", "null") => calls.push(quote!(.arg("nullValue", "true"))),
                        _ => {
                            return Err(syn::Error::new_spanned(
                                f,
                                format!("unknown flag `{f_s}` in `{raw_name}(..)`"),
                            ));
                        }
                    }
                }
                AtArg::Kv(k, v) => {
                    let key = unraw(k);
                    match key.as_str() {
                        "ordinal" => {
                            let n: usize = value_text(v)?.parse().map_err(|_| {
                                syn::Error::new_spanned(v, "expected a non-negative integer")
                            })?;
                            calls.push(quote!(.ordinal(#n)));
                        }
                        "shift" => {
                            let s = shift(v, p)?;
                            calls.push(quote!(.shift(#s)));
                        }
                        "opcode" => {
                            let Expr::Path(path) = v else {
                                return Err(syn::Error::new_spanned(v, "expected an opcode"));
                            };
                            let id = path
                                .path
                                .get_ident()
                                .ok_or_else(|| syn::Error::new_spanned(v, "expected an opcode"))?;
                            let variant = opcode_variant(id);
                            calls.push(quote!(.opcode(#p::Opcode::#variant)));
                        }
                        "target" => {
                            let t = remap_target(&raw_name, &value_text(v)?, k.span())?;
                            calls.push(quote!(.target(#t)));
                        }
                        _ => {
                            let key = if raw_name == "constant" {
                                match key.as_str() {
                                    "int" | "long" | "float" | "double" | "string" | "class" => {
                                        format!("{key}Value")
                                    }
                                    _ => key,
                                }
                            } else {
                                key
                            };
                            let mut t = value_text(v)?;
                            if key == "classValue" {
                                t = crate::remap::class(&t)
                                    .map_err(|e| syn::Error::new_spanned(v, e))?;
                            }
                            if raw_name == "lambda" && key == "method" {
                                t = crate::remap::member_ref(&t)
                                    .map_err(|e| syn::Error::new_spanned(v, e))?;
                            }
                            if raw_name.starts_with("array_") && key == "type" {
                                t = crate::remap::desc(&t)
                                    .map_err(|e| syn::Error::new_spanned(v, e))?;
                            }
                            calls.push(quote!(.arg(#key, #t)));
                        }
                    }
                }
            }
        }
        let value = value.ok_or_else(|| {
            syn::Error::new(self.name.span(), "`point(..)` needs the point's name first")
        })?;
        Ok(quote!(#p::AtSpec::new(#value) #(#calls)*))
    }
}

/// The target of a point in runtime names: a class for `new(..)`, a
/// member reference otherwise.
fn remap_target(point: &str, text: &str, span: Span) -> syn::Result<String> {
    let r = match point {
        "new" | "lambda" => {
            // `com/x/Foo`, `Lcom/x/Foo;` or a constructor `Lcom/x/Foo;<init>(..)V`.
            if text.contains('(') || text.starts_with('L') && text.ends_with(';') {
                crate::remap::member_ref(text)
            } else {
                crate::remap::class(text)
            }
        }
        _ => crate::remap::member_ref(text),
    };
    r.map_err(|e| syn::Error::new(span, e))
}

fn shift(v: &Expr, p: &TokenStream) -> syn::Result<TokenStream> {
    match v {
        Expr::Path(path) => match path.path.get_ident().map(unraw).as_deref() {
            Some("before") => Ok(quote!(#p::Shift::Before)),
            Some("after") => Ok(quote!(#p::Shift::After)),
            Some("none") => Ok(quote!(#p::Shift::None)),
            _ => Err(syn::Error::new_spanned(
                v,
                "expected before, after or by(N)",
            )),
        },
        Expr::Call(call) => {
            let is_by = matches!(&*call.func, Expr::Path(f) if f.path.is_ident("by"));
            if !is_by || call.args.len() != 1 {
                return Err(syn::Error::new_spanned(
                    v,
                    "expected before, after or by(N)",
                ));
            }
            let n: i32 = value_text(&call.args[0])?
                .parse()
                .map_err(|_| syn::Error::new_spanned(&call.args[0], "expected an integer"))?;
            Ok(quote!(#p::Shift::By(#n)))
        }
        _ => Err(syn::Error::new_spanned(
            v,
            "expected before, after or by(N)",
        )),
    }
}

/// `head`, for injectors whose point defaults to it.
pub fn named(name: &str) -> AtExpr {
    AtExpr {
        name: Ident::new(name, Span::call_site()),
        args: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error(at: TokenStream) -> Option<String> {
        let at: AtExpr = syn::parse2(at).unwrap();
        at.to_spec(&quote!(p)).err().map(|e| e.to_string())
    }

    #[test]
    fn known_points() {
        for at in [
            quote!(head),
            quote!(return),
            quote!(invoke("a.B.c", ordinal = 1, shift = after)),
            quote!(field(target = "Lx/A;f:I", get)),
            quote!(new),
            quote!(new(class = "x/A")),
            quote!(invokedynamic),
            quote!(invokedynamic("run")),
            quote!(lambda("java/lang/Runnable", method = "m")),
            quote!(concat(ordinal = 1)),
            quote!(array_get),
            quote!(array_set("Lx/A;f", type = "[I", ordinal = 1)),
            quote!(constant(int = 1)),
            quote!(constant(null)),
            quote!(load(index = 2)),
            quote!(jump),
            quote!(opcode(opcode = athrow)),
            quote!(point("mymod:X", anything = 1)),
        ] {
            assert_eq!(error(at.clone()), None, "{at}");
        }
    }

    #[test]
    fn typos() {
        for (at, want) in [
            (
                quote!(haed),
                "unknown injection point `haed`: did you mean `head`?",
            ),
            (quote!(invok("a")), "did you mean `invoke`?"),
            (quote!(loop_start), "`point(\"loop_start\")`"),
            (quote!(load(indx = 1)), "did you mean `index`?"),
            (quote!(head("a")), "`head` has no `target`"),
            (quote!(invoke), "needs its target"),
            (quote!(opcode), "needs `opcode = ..`"),
            (quote!(constant(ordinal = 1)), "needs its value"),
        ] {
            let e = error(at.clone()).unwrap_or_default();
            assert!(e.contains(want), "{at}: {e}");
        }
    }
}
