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
//! `#[modify_constant]`, `#[overwrite]`, `#[wrap_operation]`,
//! `#[modify_expression_value]`, `#[wrap_with_condition]`,
//! `#[modify_receiver]`, `#[modify_variable]` or `#[modify_args]`). It keeps each method as written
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
//! * `#[local(..)] x: T`: a local variable of the target method;
//! * everything else: values, in order (the target method's arguments, the
//!   original value, the call's receiver and arguments, ... depending on the
//!   injector).

mod at;
mod bind;
mod handler;
mod remap;
mod unique;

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
    /// The type the mixin wraps, when it is not the single typed target.
    view: Option<Type>,
    /// Fields of the targets whose `final` is dropped.
    mutable: Vec<LitStr>,
}

impl Parse for MixinArgs {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut targets = Vec::new();
        let mut priority = None;
        let mut view = None;
        let mut mutable = Vec::new();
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
                "view" => view = Some(input.parse()?),
                "mutable" => {
                    if input.peek(syn::token::Bracket) {
                        let content;
                        syn::bracketed!(content in input);
                        mutable
                            .extend(Punctuated::<LitStr, Token![,]>::parse_terminated(&content)?);
                    } else {
                        mutable.push(input.parse()?);
                    }
                }
                other => {
                    return Err(syn::Error::new(
                        key.span(),
                        format!(
                            "unknown key `{other}`; expected target, targets, priority, view \
                             or mutable"
                        ),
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
        Ok(MixinArgs {
            targets,
            priority,
            view,
            mutable,
        })
    }
}

/// `Player` -> `Player<'local>` (the frame lifetime as first argument).
fn with_local(ty: &Type) -> Type {
    with_lifetime(ty, "'local")
}

fn with_lifetime(ty: &Type, lifetime: &str) -> Type {
    let mut ty = ty.clone();
    // `$t:ty` of a `macro_rules!` arrives in an invisible group.
    while let Type::Group(syn::TypeGroup { elem, .. }) | Type::Paren(syn::TypeParen { elem, .. }) =
        ty
    {
        ty = *elem;
    }
    if let Type::Path(p) = &mut ty {
        if let Some(seg) = p.path.segments.last_mut() {
            let lt = syn::Lifetime::new(lifetime, proc_macro2::Span::call_site());
            let lt: syn::GenericArgument = syn::parse_quote!(#lt);
            match &mut seg.arguments {
                syn::PathArguments::None => {
                    seg.arguments = syn::PathArguments::AngleBracketed(syn::parse_quote!(<#lt>));
                }
                syn::PathArguments::AngleBracketed(a) => {
                    let first_is_lt =
                        matches!(a.args.first(), Some(syn::GenericArgument::Lifetime(_)));
                    if first_is_lt {
                        a.args[0] = lt;
                    } else {
                        a.args.insert(0, lt);
                    }
                }
                syn::PathArguments::Parenthesized(_) => {}
            }
        }
    }
    ty
}

/// Declares a mixin: `#[mixin(target = Player)]`,
/// `#[mixin(targets = [Player, "com/x/Npc"], view = Entity, priority = 900)]`.
///
/// A target is a binding type (from `java_class!` or generated bindings) or
/// a class name (`com/x/Foo` or `com.x.Foo`).
///
/// The struct (a unit struct) becomes a typed view of the target instance:
/// `struct PlayerMixin<'local>(Player<'local>)`, a `jni` reference type
/// (`jni::refs::Reference`) that derefs to the target binding. Handlers
/// take it as `&self`. The wrapped type is the target binding for a single
/// typed target, `view = Type` if given (e.g. a common super class of
/// several targets), and `JObject` otherwise.
///
/// `mutable = ["hp", ..]` drops `final` from those fields of the targets
/// (Mixin's `@Mutable`) when the class is patched as it loads; names are
/// looked up in the targets' mappings.
///
/// Named fields marked `#[unique(default = .., name = "..", public)]` are
/// added to the target class, with an accessor (`self.hits(env)`) and a
/// setter (`self.set_hits(env, v)`) on the mixin type. In Java the field is
/// `<Mixin>$<field>` unless `name` says otherwise; such a name must be free
/// in the class and its subclasses. The default is a
/// literal, `null`, a closure `|env| ..` / `|env, this| ..` returning a
/// `Result`, or an expression. See `patchit::unique`.
#[proc_macro_attribute]
pub fn mixin(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as MixinArgs);
    let item = syn::parse_macro_input!(item as ItemStruct);
    match expand_mixin(args, item) {
        Ok(ts) => ts.into(),
        Err(e) => e.to_compile_error().into(),
    }
}

fn expand_mixin(args: MixinArgs, item: ItemStruct) -> syn::Result<TokenStream2> {
    let unique_fields = match &item.fields {
        syn::Fields::Unit => Vec::new(),
        syn::Fields::Named(n) => unique::parse_fields(n)?,
        syn::Fields::Unnamed(_) => {
            return Err(syn::Error::new_spanned(
                &item.fields,
                "a mixin is a unit struct (`struct PlayerMixin;`) or has named \
                 #[unique(default = ..)] fields: it stands for the target instance",
            ));
        }
    };
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "a mixin takes no generics; it gets the JNI frame lifetime `'local`",
        ));
    }
    let name = &item.ident;
    let vis = &item.vis;
    let attrs = &item.attrs;

    let view_raw: Type = match (&args.view, args.targets.as_slice()) {
        (Some(v), _) => v.clone(),
        (None, [Target::Ty(t)]) => (**t).clone(),
        _ => syn::parse_quote!(::patchit::jni::objects::JObject),
    };
    let view = with_local(&view_raw);
    let view_any = with_lifetime(&view_raw, "'any");
    let view_static = handler::static_lifetimes(&view);

    // Class names given as strings are named names: replace them with
    // runtime names now, and take their member tables from the mappings.
    let mut targets = Vec::new();
    let mut target_names = Vec::new();
    for t in &args.targets {
        match t {
            Target::Ty(ty) => {
                let ty = handler::static_lifetimes(&with_local(ty));
                targets.push(quote!(<#ty as ::patchit::JavaClass>::INTERNAL_NAME));
                target_names.push(quote!(::patchit::TargetNames {
                    internal: <#ty as ::patchit::JavaClass>::INTERNAL_NAME,
                    named: <#ty as ::patchit::JavaClass>::NAMED_NAME,
                    members: <#ty as ::patchit::JavaClass>::MEMBERS,
                }));
            }
            Target::Name(s) => {
                let named = s.value().replace('.', "/");
                let err = |e: String| syn::Error::new(s.span(), e);
                let (internal, members) = match remap::class_table(&named).map_err(err)? {
                    Some((rt, members)) => (rt, members),
                    None => (remap::class(&named).map_err(err)?, Vec::new()),
                };
                let members = members.iter().map(
                    |(n, d, r)| quote!(::patchit::MemberName { named: #n, desc: #d, runtime: #r }),
                );
                targets.push(quote!(#internal));
                target_names.push(quote!(::patchit::TargetNames {
                    internal: #internal,
                    named: #named,
                    members: &[#(#members),*],
                }));
            }
        }
    }
    let priority = match &args.priority {
        Some(p) => quote!(#p),
        None => quote!(::patchit::inject::DEFAULT_PRIORITY),
    };
    let jobject = quote!(::patchit::jni::objects::JObject);
    let jni = quote!(::patchit::jni);
    if targets.len() > 1 {
        if let Some(f) = unique_fields.iter().find(|f| f.is_static) {
            return Err(syn::Error::new(
                f.rust.span(),
                "a static #[unique] field needs a mixin with one target: each target would \
                 have a field of its own",
            ));
        }
    }
    let (unique_items, unique_builds) = unique::expand(name, &unique_fields, &targets[0]);
    let mutable = &args.mutable;
    let unique_fn = if unique_fields.is_empty() && mutable.is_empty() {
        quote!()
    } else {
        quote! {
            fn unique_fields(__b: &mut ::patchit::MixinBuilder<'_>) -> ::patchit::Result<()> {
                #unique_builds
                #(
                    for __n in ::patchit::__private::field_runtime_names(
                        <Self>::__PATCHIT_TARGETS,
                        #mutable,
                    ) {
                        __b.mutable(__n);
                    }
                )*
                ::core::result::Result::Ok(())
            }
        }
    };
    Ok(quote! {
        impl<'local> #name<'local> {
            #unique_items
        }

        #(#attrs)*
        #[repr(transparent)]
        #[derive(Default)]
        #vis struct #name<'local>(#view);

        impl<'local> ::core::fmt::Debug for #name<'local> {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_tuple(stringify!(#name))
                    .field(&#jni::refs::Reference::as_raw(&self.0))
                    .finish()
            }
        }

        impl<'local> ::core::ops::Deref for #name<'local> {
            type Target = #view;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl<'local> ::core::convert::AsRef<#name<'local>> for #name<'local> {
            fn as_ref(&self) -> &Self {
                self
            }
        }

        impl<'local> ::core::convert::AsRef<#jobject<'local>> for #name<'local> {
            fn as_ref(&self) -> &#jobject<'local> {
                ::core::convert::AsRef::<#jobject<'local>>::as_ref(&self.0)
            }
        }

        impl<'local> ::core::convert::From<#name<'local>> for #jobject<'local> {
            fn from(m: #name<'local>) -> Self {
                ::core::convert::Into::into(m.0)
            }
        }

        impl<'local> #name<'local> {
            /// The target instance as its binding type.
            pub fn target(&self) -> &#view {
                &self.0
            }

            /// Unwraps the target instance.
            pub fn into_target(self) -> #view {
                self.0
            }
        }

        // Safety: a transparent wrapper of a reference type without Drop.
        unsafe impl<'any> #jni::refs::Reference for #name<'any> {
            type Kind<'local> = #name<'local>;
            type GlobalKind = #name<'static>;

            fn as_raw(&self) -> #jni::sys::jobject {
                #jni::refs::Reference::as_raw(&self.0)
            }

            fn class_name() -> ::std::borrow::Cow<'static, #jni::strings::JNIStr> {
                <#view_static as #jni::refs::Reference>::class_name()
            }

            fn lookup_class<'caller>(
                env: &#jni::Env<'_>,
                loader_context: &#jni::refs::LoaderContext,
            ) -> #jni::errors::Result<
                impl ::core::ops::Deref<Target = #jni::objects::Global<#jni::objects::JClass<'static>>>
                    + 'caller,
            > {
                <#view_static as #jni::refs::Reference>::lookup_class(env, loader_context)
            }
        }

        unsafe impl ::patchit::JavaType for #name<'_> {
            const DESC: &'static str = <#view_static as ::patchit::JavaType>::DESC;
            type Abi = ::patchit::RawRef;
        }

        unsafe impl<'local> ::patchit::FromJni<'local> for #name<'local> {
            unsafe fn from_abi(env: &::patchit::Env<'local>, raw: ::patchit::RawRef) -> Self {
                #name(unsafe { <#view as ::patchit::FromJni<'local>>::from_abi(env, raw) })
            }
        }

        impl ::patchit::IntoJni for #name<'_> {
            fn into_abi(self) -> ::patchit::RawRef {
                ::patchit::IntoJni::into_abi(self.0)
            }
        }

        impl<'local> #name<'local> {
            /// Names of the targets, for resolving `method = ".."` at
            /// compile time.
            #[doc(hidden)]
            pub const __PATCHIT_TARGETS: &'static [::patchit::TargetNames] = &[#(#target_names),*];
        }

        impl<'local> ::patchit::MixinHeader for #name<'local> {
            const NAME: &'static str = concat!(module_path!(), "::", stringify!(#name));
            const PRIORITY: i32 = #priority;
            type View<'any> = #view_any;
            fn targets() -> ::std::vec::Vec<&'static str> {
                ::std::vec![#(#targets),*]
            }
            #unique_fn
        }
    })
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

/// The body of `patchit::java_class!`.
#[doc(hidden)]
#[proc_macro]
pub fn __bind_class(input: TokenStream) -> TokenStream {
    bind::expand(input.into()).into()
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
