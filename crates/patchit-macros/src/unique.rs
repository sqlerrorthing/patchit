//! `#[unique(default = ..)]` fields of a `#[mixin]` struct.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream};
use syn::{Expr, ExprLit, Ident, Lit, LitStr, Token, Type, UnOp, Visibility};

use crate::handler::{lower_camel, static_lifetimes};

/// What the default value is.
enum Default {
    Int(Expr),
    Float(Expr),
    Bool(bool),
    Str(LitStr),
    Null,
    /// `|env| ..` or `|env, this| ..`, returning a `Result`.
    Closure(Expr, usize),
    /// Any other expression: the value itself.
    Value(Expr),
}

struct UniqueArgs {
    default: Option<(Expr, Span)>,
    name: Option<LitStr>,
    public: bool,
    is_static: bool,
}

impl Parse for UniqueArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut args = UniqueArgs {
            default: None,
            name: None,
            public: false,
            is_static: false,
        };
        while !input.is_empty() {
            let key = Ident::parse_any(input)?;
            match key.to_string().as_str() {
                "public" => args.public = true,
                "static" => args.is_static = true,
                "default" => {
                    input.parse::<Token![=]>()?;
                    args.default = Some((input.parse()?, key.span()));
                }
                "name" => {
                    input.parse::<Token![=]>()?;
                    args.name = Some(input.parse()?);
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!("unknown key `{other}`; expected default, name, public or static"),
                    ));
                }
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(args)
    }
}

pub struct Field {
    pub rust: Ident,
    /// The `name = ".."` key.
    java: Option<String>,
    vis: Visibility,
    docs: Vec<syn::Attribute>,
    ty: Type,
    public: bool,
    pub is_static: bool,
    default: Default,
}

const PRIMITIVES: &[&str] = &[
    "bool", "i8", "u16", "i16", "i32", "i64", "f32", "f64", "jboolean", "jbyte", "jchar", "jshort",
    "jint", "jlong", "jfloat", "jdouble",
];

/// The field's type in the frame lifetime: `JString` -> `JString<'local>`,
/// primitives as written.
fn local_type(ty: &Type) -> Type {
    if let Type::Path(p) = ty {
        if p.qself.is_none() {
            if let Some(seg) = p.path.segments.last() {
                if seg.arguments.is_empty() && PRIMITIVES.contains(&seg.ident.to_string().as_str())
                {
                    return ty.clone();
                }
            }
        }
    }
    crate::with_local(ty)
}

fn classify(expr: Expr) -> syn::Result<Default> {
    Ok(match expr {
        Expr::Lit(ExprLit { lit, .. }) => match lit {
            Lit::Int(_) => Default::Int(syn::parse_quote!(#lit)),
            Lit::Float(_) => Default::Float(syn::parse_quote!(#lit)),
            Lit::Bool(b) => Default::Bool(b.value),
            Lit::Str(s) => Default::Str(s),
            other => {
                return Err(syn::Error::new_spanned(
                    other,
                    "a default is a number, `true`/`false`, a string, `null`, a closure \
                     `|env| ..` / `|env, this| ..` or an expression",
                ));
            }
        },
        Expr::Unary(u) if matches!(u.op, UnOp::Neg(_)) => match &*u.expr {
            Expr::Lit(ExprLit {
                lit: Lit::Int(_), ..
            }) => Default::Int(Expr::Unary(u)),
            Expr::Lit(ExprLit {
                lit: Lit::Float(_), ..
            }) => Default::Float(Expr::Unary(u)),
            _ => Default::Value(Expr::Unary(u)),
        },
        Expr::Path(p) if p.path.is_ident("null") => Default::Null,
        Expr::Closure(c) => {
            let n = c.inputs.len();
            if !(1..=2).contains(&n) {
                return Err(syn::Error::new_spanned(
                    &c.inputs,
                    "a default closure takes `|env|` or `|env, this|`",
                ));
            }
            Default::Closure(Expr::Closure(c), n)
        }
        other => Default::Value(other),
    })
}

/// Reads the `#[unique]` fields of a mixin struct.
pub fn parse_fields(fields: &syn::FieldsNamed) -> syn::Result<Vec<Field>> {
    let mut out = Vec::new();
    for f in &fields.named {
        let mut args = None;
        let mut docs = Vec::new();
        for a in &f.attrs {
            if a.path().is_ident("unique") {
                if args.is_some() {
                    return Err(syn::Error::new_spanned(a, "duplicate #[unique]"));
                }
                args = Some(match &a.meta {
                    syn::Meta::Path(_) => UniqueArgs {
                        default: None,
                        name: None,
                        public: false,
                        is_static: false,
                    },
                    _ => a.parse_args::<UniqueArgs>()?,
                });
            } else if a.path().is_ident("doc") {
                docs.push(a.clone());
            } else {
                return Err(syn::Error::new_spanned(
                    a,
                    "only #[unique] and doc comments go on mixin fields",
                ));
            }
        }
        let rust = f.ident.clone().unwrap();
        let Some(args) = args else {
            return Err(syn::Error::new_spanned(
                f,
                "a mixin field is a field added to the target: mark it \
                 #[unique(default = ..)]",
            ));
        };
        let Some((default, _)) = args.default else {
            return Err(syn::Error::new_spanned(
                f,
                "a #[unique] field needs a default value: #[unique(default = ..)] \
                 (a literal, `null`, a closure `|env| ..` or an expression)",
            ));
        };
        let default = classify(default)?;
        if let (Default::Closure(c, 2), true) = (&default, args.is_static) {
            return Err(syn::Error::new_spanned(
                c,
                "a static field has no instance: the default is `|env| ..`",
            ));
        }
        let java = args.name.as_ref().map(|n| n.value());
        out.push(Field {
            rust,
            java,
            vis: f.vis.clone(),
            docs,
            ty: f.ty.clone(),
            public: args.public,
            is_static: args.is_static,
            default,
        });
    }
    Ok(out)
}

/// Accessors, default functions and trampolines (in `impl<'local>
/// Name<'local>`), and the body of `MixinHeader::unique_fields`. `target` is
/// the internal name of the target class (the first one).
pub fn expand(name: &Ident, fields: &[Field], target: &TokenStream) -> (TokenStream, TokenStream) {
    let p = quote!(::patchit::__private);
    let mut items = Vec::new();
    let mut builds = Vec::new();
    for f in fields {
        let ty = local_type(&f.ty);
        let ty_static = static_lifetimes(&ty);
        let desc = quote!(<#ty_static as #p::JavaType>::DESC);
        let rust = &f.rust;
        let rust_str = rust.to_string();
        // The class or a subclass may well have a field with the plain name,
        // above all in obfuscated code.
        let java = &f
            .java
            .clone()
            .unwrap_or_else(|| format!("{name}${}", lower_camel(&rust_str)));
        let vis = &f.vis;
        let docs = &f.docs;
        let setter = format_ident!("set_{}", rust);
        let default_fn = format_ident!("__patchit_default_{}", rust);
        let tramp = format_ident!("__patchit_unique_{}", rust);
        let is_static = f.is_static;
        let spec = quote!(#p::UniqueSpec { name: #java, desc: #desc, is_static: #is_static });
        // Of an instance, or of the class.
        let (recv, holder, this) = if is_static {
            (
                quote!(),
                quote! {{
                    static __CLASS: #p::BoundClass = #p::BoundClass::new(#target, &[], &[]);
                    #p::class_object(&__CLASS, env)?
                }},
                quote!(),
            )
        } else {
            (
                quote!(&self,),
                quote!(::core::convert::AsRef::<
                    ::patchit::jni::objects::JObject<'local>,
                >::as_ref(self)),
                quote!(&__this,),
            )
        };
        let call_default = if is_static {
            quote!(Self::#default_fn(env))
        } else {
            quote!(self.#default_fn(env))
        };

        let (body, init) = match &f.default {
            Default::Int(e) => (
                quote!(::core::result::Result::Ok(#e)),
                quote!(#p::unique_int(__desc, (#e) as i64)),
            ),
            Default::Float(e) => (
                quote!(::core::result::Result::Ok(#e)),
                quote!(#p::unique_float(__desc, (#e) as f64)),
            ),
            Default::Bool(b) => (
                quote!(::core::result::Result::Ok(#b)),
                if *b {
                    quote!(#p::FieldInit::Constant(#p::Constant::Int(1)))
                } else {
                    quote!(#p::FieldInit::JvmDefault)
                },
            ),
            Default::Str(s) => (
                quote! {{
                    const {
                        ::core::assert!(
                            #p::holds_string(#desc),
                            "a string default needs a String (or Object, CharSequence) field",
                        )
                    };
                    #p::unique_string::<#ty>(env, #s)
                }},
                quote!(#p::FieldInit::Constant(#p::Constant::from(#s))),
            ),
            Default::Null => (
                quote! {{
                    const {
                        ::core::assert!(
                            #p::is_reference(#desc),
                            "`null` needs a reference field type",
                        )
                    };
                    #p::unique_null::<#ty>(env)
                }},
                quote!(#p::FieldInit::JvmDefault),
            ),
            Default::Closure(c, n) => {
                let call = if *n == 1 {
                    quote!(#p::unique_default1::<#ty, _, _>(#c, env))
                } else {
                    quote!(#p::unique_default2::<Self, #ty, _, _>(#c, env, self))
                };
                (call, native_init(&tramp, &ty_static))
            }
            Default::Value(e) => (
                quote!(::core::result::Result::Ok(#e)),
                native_init(&tramp, &ty_static),
            ),
        };
        let needs_native = matches!(f.default, Default::Closure(..) | Default::Value(_));
        let get_doc = format!(
            "Reads the unique field `{java}` (default on first access when the target \
             was retransformed)."
        );
        let set_doc = format!("Writes the unique field `{java}`.");
        items.push(quote! {
            #[doc(hidden)]
            #[allow(unused_variables, clippy::all)]
            fn #default_fn(#recv env: &mut ::patchit::Env<'local>) -> ::patchit::Result<#ty> {
                #body
            }

            #(#docs)*
            #[doc = ""]
            #[doc = #get_doc]
            #vis fn #rust(#recv env: &mut ::patchit::Env<'local>) -> ::patchit::Result<#ty> {
                ::patchit::unique::get(
                    env,
                    #holder,
                    &#spec,
                    |env| #call_default,
                )
            }

            #[doc = #set_doc]
            #vis fn #setter(#recv env: &mut ::patchit::Env<'local>, value: #ty) -> ::patchit::Result<()> {
                ::patchit::unique::set(
                    env,
                    #holder,
                    &#spec,
                    value,
                )
            }
        });
        if needs_native {
            items.push(quote! {
                #[doc(hidden)]
                #[allow(non_snake_case, unused_mut, clippy::all)]
                extern "system" fn #tramp<'__jni, __R: ::core::marker::Copy + ::core::default::Default + 'static>(
                    mut __unowned: #p::EnvUnowned<'__jni>,
                    __class: #p::jclass,
                    __this: #p::jobject,
                ) -> __R {
                    static __CALLERS: #p::Callers = #p::Callers::new();
                    let __entered = #p::enter(&__CALLERS, __class);
                    __unowned
                        .with_env(|__env| -> ::core::result::Result<__R, ::patchit::Error> {
                            let __this: #name<'_> = unsafe {
                                <#name<'_> as #p::FromJni<'_>>::from_abi(
                                    &*__env,
                                    ::patchit::RawRef::new(__this),
                                )
                            };
                            let __v = <#name<'_>>::#default_fn(#this __env)?;
                            ::core::result::Result::Ok(#p::cast(#p::IntoJni::into_abi(__v)))
                        })
                        .resolve::<#p::ThrowRuntimeExAndDefault>()
                }
            });
        }
        let access = if f.public {
            quote!(#p::AccessFlags::PUBLIC)
        } else {
            quote!(#p::AccessFlags::PRIVATE)
        };
        let access = if is_static {
            quote!(#access | #p::AccessFlags::STATIC)
        } else {
            access
        };
        builds.push(quote! {
            {
                let __desc: &'static str = #desc;
                let __id = ::std::format!(
                    "{}::{}$default",
                    <Self as ::patchit::MixinHeader>::NAME,
                    #rust_str,
                );
                let _ = &__id;
                let __init: #p::FieldInit = #init;
                __b.unique(#p::UniqueField::new(#java, __desc, __init).access(#access));
            }
        });
    }
    (quote!(#(#items)*), quote!(#(#builds)*))
}

/// The initializer that calls the default's trampoline.
fn native_init(tramp: &Ident, ty_static: &Type) -> TokenStream {
    let p = quote!(::patchit::__private);
    quote! {{
        // Safety: the trampoline implements `(Ljava/lang/Object;)T` for the
        // field's type `T`, instantiated with its C type.
        let __h = unsafe {
            __b.native(
                &__id,
                #p::FieldInit::handler_desc(__desc),
                <Self>::#tramp::<<#ty_static as #p::JavaType>::Abi>
                    as *mut ::core::ffi::c_void,
            )
        };
        #p::FieldInit::Handler(__h)
    }}
}
