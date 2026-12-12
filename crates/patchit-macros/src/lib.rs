//! Attribute macros of [patchit](https://docs.rs/patchit). Use them through
//! the `patchit` crate, which documents them.
//!
//! # Lowering
//!
//! `#[mixin]` on a struct implements `patchit::MixinHeader` (name, targets,
//! priority).
//!
//! `#[mixin_impl]` on an impl block looks for handler methods (methods with
//! `#[inject]`, `#[modify_return_value]`, `#[redirect]`, `#[modify_arg]`,
//! `#[modify_constant]` or `#[overwrite]`). It keeps each method as written
//! and adds:
//!
//! * a trampoline, `extern "system" fn __patchit_<name>`: the static native
//!   method the transformer declares. Its parameters are the raw JNI values
//!   in the order the injector passes them; it converts them to the
//!   handler's parameter types (`FromJni`), calls the handler in the order
//!   the *handler* declares its parameters, and converts the result
//!   (`IntoJni`). Panics and `Err` become Java exceptions.
//! * `impl patchit::Mixin`, whose `build` registers each trampoline with its
//!   descriptor (computed from `JavaType::DESC` of the parameter types) and
//!   adds an `Injection` for it.
//!
//! Handler parameters are classified by name and type, so the order in Rust
//! is free:
//!
//! * `this` / `_this`: the target instance;
//! * `&mut Env`: the JNI environment;
//! * `&mut CallbackInfo` / `&mut CallbackInfoReturnable<T>` (`#[inject]`);
//! * everything else: values, in order (the target method's arguments, the
//!   original value, the call's receiver and arguments, ... depending on the
//!   injector).

mod at;
mod handler;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, Ident, ItemImpl, ItemStruct, LitInt, LitStr, Token, Type};

/// Path to `patchit::__private` (the crate can be renamed).
fn private() -> TokenStream2 {
    quote!(::patchit::__private)
}

enum Target {
    Ty(Box<Type>),
    Name(LitStr),
}

impl Parse for Target {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.peek(LitStr) {
            Ok(Target::Name(input.parse()?))
        } else {
            Ok(Target::Ty(input.parse()?))
        }
    }
}

struct MixinArgs {
    targets: Vec<Target>,
    priority: Option<LitInt>,
}

impl Parse for MixinArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut targets = Vec::new();
        let mut priority = None;
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            match key.to_string().as_str() {
                "target" => targets.push(input.parse()?),
                "targets" => {
                    let content;
                    syn::bracketed!(content in input);
                    targets.extend(Punctuated::<Target, Token![,]>::parse_terminated(&content)?);
                }
                "priority" => priority = Some(input.parse()?),
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}`; expected target, targets or priority"),
                    ));
                }
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        if targets.is_empty() {
            return Err(input.error("a mixin needs `target = Class` or `targets = [..]`"));
        }
        Ok(MixinArgs { targets, priority })
    }
}

/// Declares a mixin: `#[mixin(target = Player)]`,
/// `#[mixin(targets = [Player, "com/x/Npc"], priority = 900)]`.
///
/// A target is a binding type (from `java_class!` or generated bindings) or
/// a class name (`com/x/Foo` or `com.x.Foo`).
#[proc_macro_attribute]
pub fn mixin(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as MixinArgs);
    let item = syn::parse_macro_input!(item as ItemStruct);
    let name = &item.ident;
    let (impl_g, ty_g, where_g) = item.generics.split_for_impl();
    let targets = args.targets.iter().map(|t| match t {
        Target::Ty(ty) => {
            let ty = handler::infer_lifetimes(ty);
            quote!(<#ty as ::patchit::JavaClass>::INTERNAL_NAME)
        }
        Target::Name(s) => quote!(#s),
    });
    let priority = match &args.priority {
        Some(p) => quote!(#p),
        None => quote!(::patchit::inject::DEFAULT_PRIORITY),
    };
    quote! {
        #item

        impl #impl_g ::patchit::MixinHeader for #name #ty_g #where_g {
            const NAME: &'static str = concat!(module_path!(), "::", stringify!(#name));
            const PRIORITY: i32 = #priority;
            fn targets() -> ::std::vec::Vec<&'static str> {
                ::std::vec![#(#targets),*]
            }
        }
    }
    .into()
}

/// Turns the handler methods of a mixin's impl block into injections and
/// JNI trampolines. See the crate docs.
#[proc_macro_attribute]
pub fn mixin_impl(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        let attr: TokenStream2 = attr.into();
        return syn::Error::new_spanned(attr, "#[mixin_impl] takes no arguments")
            .to_compile_error()
            .into();
    }
    let item = syn::parse_macro_input!(item as ItemImpl);
    match handler::expand_impl(item) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

/// `key = value` or a bare flag inside a handler attribute.
pub(crate) enum HArg {
    Flag(Ident),
    Kv(Ident, HValue),
}

pub(crate) enum HValue {
    At(at::AtExpr),
    Strs(Vec<LitStr>),
    Slice(Option<at::AtExpr>, Option<at::AtExpr>),
    /// `constant = int(20)`, `constant = null`.
    Const(Ident, Option<Expr>),
    Expr(Expr),
}

impl Parse for HArg {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let key: Ident = input.parse()?;
        let k = key.to_string();
        if k == "slice" {
            // slice(from = .., to = ..)
            let content;
            syn::parenthesized!(content in input);
            let mut from = None;
            let mut to = None;
            while !content.is_empty() {
                let which: Ident = content.parse()?;
                content.parse::<Token![=]>()?;
                let at: at::AtExpr = content.parse()?;
                match which.to_string().as_str() {
                    "from" => from = Some(at),
                    "to" => to = Some(at),
                    _ => return Err(syn::Error::new(which.span(), "expected `from` or `to`")),
                }
                if !content.is_empty() {
                    content.parse::<Token![,]>()?;
                }
            }
            return Ok(HArg::Kv(key, HValue::Slice(from, to)));
        }
        if !input.peek(Token![=]) {
            return Ok(HArg::Flag(key));
        }
        input.parse::<Token![=]>()?;
        let value = match k.as_str() {
            "at" => HValue::At(input.parse()?),
            "constant" => {
                let kind = <Ident as syn::ext::IdentExt>::parse_any(input)?;
                let mut value = None;
                if input.peek(syn::token::Paren) {
                    let content;
                    syn::parenthesized!(content in input);
                    value = Some(content.parse()?);
                }
                HValue::Const(kind, value)
            }
            "method" => {
                if input.peek(syn::token::Bracket) {
                    let content;
                    syn::bracketed!(content in input);
                    HValue::Strs(
                        Punctuated::<LitStr, Token![,]>::parse_terminated(&content)?
                            .into_iter()
                            .collect(),
                    )
                } else {
                    HValue::Strs(vec![input.parse()?])
                }
            }
            _ => HValue::Expr(input.parse()?),
        };
        Ok(HArg::Kv(key, value))
    }
}
