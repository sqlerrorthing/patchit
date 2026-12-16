//! `at = ...` expressions: the macro form of Mixin's `@At`.
//!
//! ```text
//! head | ctor_head | tail | return
//! invoke("Lcom/x/Hud;draw(I)V", ordinal = 1, shift = after)
//! invoke_assign("Lcom/x/Hud;width()I")      // after the call and the store of its result
//! field("Lcom/x/Player;speed:F", get)       // get | put | get_static | put_static
//! new("com/x/Foo") | new("Lcom/x/Foo;<init>(I)V")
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

impl AtExpr {
    /// An expression of type `AtSpec`.
    pub fn to_spec(&self, p: &TokenStream) -> syn::Result<TokenStream> {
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
        "new" => {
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
