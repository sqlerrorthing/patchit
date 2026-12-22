//! `java_class!` bodies: the binding type and its members.
//!
//! The grammar is that of `jni::bind_java_type!`. The difference is in the
//! code behind the accessors: `bind_java_type!` keeps one class and one set
//! of member ids per process, so it cannot tell apart classes of the same
//! name from different class loaders. Here every access goes through a
//! `patchit::__private::BoundClass`, which keeps one set per loaded class.
//!
//! What this module does not know (`native_methods`, `hooks`, `unsafe` type
//! mappings, mistakes) goes to `bind_java_type!` as it is, which also gives
//! its error messages.

use proc_macro2::{Span, TokenStream, TokenTree};
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::parse::{ParseStream, Parser};
use syn::{Attribute, Ident, LitBool, LitStr, Token, Visibility, braced, bracketed, parenthesized};

pub fn expand(input: TokenStream) -> TokenStream {
    match Binding::parse.parse2(input.clone()) {
        Ok(b) => b.generate(),
        // `bind_java_type!` has no such section.
        Err(e) if has_extends(&input) => e.into_compile_error(),
        Err(_) => quote! {
            ::patchit::jni::bind_java_type! { jni = ::patchit::jni, #input }
        },
    }
}

fn has_extends(input: &TokenStream) -> bool {
    let is_key = |t: TokenTree| matches!(t, TokenTree::Ident(i) if i == "extends");
    input.clone().into_iter().any(is_key)
}

/// (name, `JValue` variant, accessor of `JValueOwned`, descriptor)
const PRIMITIVES: &[(&[&str], &str, &str, char)] = &[
    (&["jboolean", "bool", "boolean"], "Bool", "z", 'Z'),
    (&["jbyte", "i8", "byte"], "Byte", "b", 'B'),
    (&["jchar", "char"], "Char", "c", 'C'),
    (&["jshort", "i16", "short"], "Short", "s", 'S'),
    (&["jint", "i32", "int"], "Int", "i", 'I'),
    (&["jlong", "i64", "long"], "Long", "j", 'J'),
    (&["jfloat", "f32", "float"], "Float", "f", 'F'),
    (&["jdouble", "f64", "double"], "Double", "d", 'D'),
];

/// Reference types of the `jni` crate. The first four cannot be remapped.
const REFERENCES: &[(&str, &str)] = &[
    ("JObject", "java/lang/Object"),
    ("JString", "java/lang/String"),
    ("JClass", "java/lang/Class"),
    ("JThrowable", "java/lang/Throwable"),
    ("JByteBuffer", "java/nio/ByteBuffer"),
    ("JCharSequence", "java/lang/CharSequence"),
    ("JClassLoader", "java/lang/ClassLoader"),
    ("JCollection", "java/util/Collection"),
    ("JIterator", "java/util/Iterator"),
    ("JList", "java/util/List"),
    ("JMap", "java/util/Map"),
    ("JMapEntry", "java/util/Map$Entry"),
    ("JSet", "java/util/Set"),
    ("JStackTraceElement", "java/lang/StackTraceElement"),
    ("JThread", "java/lang/Thread"),
];
const CORE: usize = 4;

#[derive(Clone)]
enum Ty {
    Void,
    /// An index into [`PRIMITIVES`].
    Prim(usize),
    /// The Rust type (without its lifetime) and the internal class name.
    Ref(TokenStream, String),
    Array(Box<Ty>, usize),
}

impl Ty {
    fn desc(&self) -> String {
        match self {
            Ty::Void => "V".into(),
            Ty::Prim(i) => PRIMITIVES[*i].3.into(),
            Ty::Ref(_, c) => format!("L{c};"),
            Ty::Array(e, n) => "[".repeat(*n) + &e.desc(),
        }
    }

    fn is_ref(&self) -> bool {
        matches!(self, Ty::Ref(..) | Ty::Array(..))
    }

    fn rust(&self, lt: &TokenStream) -> TokenStream {
        let jni = quote!(::patchit::jni);
        match self {
            Ty::Void => quote!(()),
            Ty::Prim(i) => {
                let id = format_ident!("{}", PRIMITIVES[*i].0[0]);
                quote!(#jni::sys::#id)
            }
            Ty::Ref(p, _) => quote!(#p<#lt>),
            Ty::Array(e, n) => {
                let elem = e.rust(lt);
                let mut t = if e.is_ref() {
                    quote!(#jni::objects::JObjectArray<#lt, #elem>)
                } else {
                    quote!(#jni::objects::JPrimitiveArray<#lt, #elem>)
                };
                for _ in 1..*n {
                    t = quote!(#jni::objects::JObjectArray<#lt, #t>);
                }
                t
            }
        }
    }

    /// The `jni::signature::JavaType`.
    fn kind(&self) -> TokenStream {
        let s = quote!(::patchit::jni::signature);
        let prim = match self {
            Ty::Void => "Void",
            Ty::Prim(i) => match PRIMITIVES[*i].1 {
                "Bool" => "Boolean",
                v => v,
            },
            Ty::Ref(..) => return quote!(#s::JavaType::Object),
            Ty::Array(..) => return quote!(#s::JavaType::Array),
        };
        let prim = format_ident!("{}", prim);
        quote!(#s::JavaType::Primitive(#s::Primitive::#prim))
    }

    /// `x` as a `JValue`.
    fn to_jvalue(&self, x: &Ident) -> TokenStream {
        let v = quote!(::patchit::jni::objects::JValue);
        match self {
            Ty::Prim(i) => {
                let var = format_ident!("{}", PRIMITIVES[*i].1);
                quote!(#v::#var(#x))
            }
            _ => quote!(#v::Object(#x.as_ref())),
        }
    }

    /// A parameter type.
    fn param(&self, lt: &TokenStream) -> TokenStream {
        let t = self.rust(lt);
        if self.is_ref() {
            quote!(impl ::core::convert::AsRef<#t>)
        } else {
            t
        }
    }
}

/// The names types can have in signatures.
struct Types {
    /// (Rust path as text, Rust path, internal class name)
    mapped: Vec<(String, TokenStream, String)>,
}

fn path_text(p: &syn::Path) -> String {
    quote!(#p).to_string().replace(' ', "")
}

fn builtin(i: usize) -> Ty {
    let id = format_ident!("{}", REFERENCES[i].0);
    Ty::Ref(
        quote!(::patchit::jni::objects::#id),
        REFERENCES[i].1.to_owned(),
    )
}

impl Types {
    fn by_name(&self, path: &syn::Path) -> syn::Result<Ty> {
        let text = path_text(path);
        if let Some((_, p, c)) = self.mapped.iter().find(|m| m.0 == text) {
            return Ok(Ty::Ref(p.clone(), c.clone()));
        }
        let t = text.trim_start_matches("::");
        let t = t.strip_prefix("patchit::").unwrap_or(t);
        let t = t
            .strip_prefix("jni::objects::")
            .or_else(|| t.strip_prefix("jni::sys::"))
            .unwrap_or(t);
        if t == "void" {
            return Ok(Ty::Void);
        }
        if let Some(i) = PRIMITIVES.iter().position(|p| p.0.contains(&t)) {
            return Ok(Ty::Prim(i));
        }
        if let Some(i) = REFERENCES.iter().position(|r| r.0 == t) {
            return Ok(builtin(i));
        }
        Err(syn::Error::new_spanned(path, "unknown type"))
    }

    fn by_class(&self, class: String) -> Ty {
        let known = REFERENCES.iter().position(|r| r.1 == class);
        if let Some(i) = known.filter(|&i| i < CORE) {
            return builtin(i);
        }
        if let Some((_, p, _)) = self.mapped.iter().rev().find(|m| m.2 == class) {
            return Ty::Ref(p.clone(), class);
        }
        match known {
            Some(i) => builtin(i),
            None => Ty::Ref(quote!(::patchit::jni::objects::JObject), class),
        }
    }

    fn parse(&self, input: ParseStream) -> syn::Result<Ty> {
        if input.peek(Token![&]) {
            input.parse::<Token![&]>()?;
        }
        if input.peek(syn::token::Paren) {
            let unit;
            parenthesized!(unit in input);
            return if unit.is_empty() {
                Ok(Ty::Void)
            } else {
                Err(unit.error("expected `()`"))
            };
        }
        let mut dims = 0;
        let base = if input.peek(syn::token::Bracket) {
            let elem;
            bracketed!(elem in input);
            dims = 1;
            self.parse(&elem)?
        } else if is_class(input) {
            self.by_class(parse_class(input)?)
        } else {
            self.by_name(&input.call(syn::Path::parse_mod_style)?)?
        };
        while input.peek(syn::token::Bracket) {
            let empty;
            bracketed!(empty in input);
            if !empty.is_empty() {
                return Err(empty.error("expected `[]`"));
            }
            dims += 1;
        }
        Ok(match base {
            t if dims == 0 => t,
            Ty::Void => return Err(input.error("an array of void")),
            Ty::Array(e, n) => Ty::Array(e, n + dims),
            t => Ty::Array(Box::new(t), dims),
        })
    }
}

/// Whether a Java class name follows, not a Rust path.
fn is_class(input: ParseStream) -> bool {
    input.peek(LitStr) || input.peek(Token![.]) || input.peek(Ident) && input.peek2(Token![.])
}

/// `com.x.Outer::Inner`, `.Name` (default package) or a string literal, as
/// an internal name.
fn parse_class(input: ParseStream) -> syn::Result<String> {
    if input.peek(LitStr) {
        let lit: LitStr = input.parse()?;
        let s = lit.value();
        if !s.contains('.') {
            return Err(syn::Error::new(lit.span(), "expected a class name"));
        }
        return Ok(s.trim_start_matches('.').replace('.', "/"));
    }
    let ident = |input: ParseStream| -> syn::Result<String> {
        Ok(input.call(Ident::parse_any)?.unraw().to_string())
    };
    let mut out = String::new();
    if !input.peek(Token![.]) {
        out = ident(input)?;
    }
    while input.peek(Token![.]) {
        input.parse::<Token![.]>()?;
        if !out.is_empty() {
            out.push('/');
        }
        out += &ident(input)?;
    }
    while input.peek(Token![::]) {
        input.parse::<Token![::]>()?;
        out.push('$');
        out += &ident(input)?;
    }
    Ok(out)
}

/// `snake_case` to `lowerCamelCase` by the rules of `bind_java_type!`:
/// names with upper case letters stay, one leading underscore goes.
fn java_name(id: &Ident) -> String {
    let s = id.unraw().to_string();
    let core = s.trim_matches('_');
    if core.is_empty() || s.chars().any(char::is_uppercase) {
        return s;
    }
    let lead = s.len() - s.trim_start_matches('_').len();
    let trail = s.len() - s.trim_end_matches('_').len();
    let mut out = "_".repeat(lead.saturating_sub(1));
    let mut up = false;
    for c in core.chars() {
        if c == '_' {
            up = true;
        } else if up && !c.is_ascii_digit() {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out + &"_".repeat(trail)
}

/// `pub`, `pub(..)`, `priv` or nothing.
fn parse_vis(input: ParseStream) -> syn::Result<Option<TokenStream>> {
    if input.peek(Token![priv]) {
        input.parse::<Token![priv]>()?;
        return Ok(Some(quote!()));
    }
    Ok(match input.parse::<Visibility>()? {
        Visibility::Inherited => None,
        v => Some(quote!(#v)),
    })
}

/// Consumes `kw` if it is next.
fn eat(input: ParseStream, kw: &str) -> bool {
    let next = input.fork().call(Ident::parse_any).is_ok_and(|id| id == kw);
    next && input.call(Ident::parse_any).is_ok()
}

struct Method {
    attrs: Vec<Attribute>,
    vis: TokenStream,
    is_static: bool,
    non_null: bool,
    rust: Ident,
    java: String,
    params: Vec<(Ident, Ty)>,
    ret: Ty,
}

struct Accessor {
    attrs: Vec<Attribute>,
    vis: TokenStream,
    name: Ident,
}

struct Field {
    is_static: bool,
    non_null: bool,
    java: String,
    ty: Ty,
    get: Option<Accessor>,
    set: Option<Accessor>,
}

/// `(a: T, U) -> R`
fn parse_sig(input: ParseStream, types: &Types) -> syn::Result<(Vec<(Ident, Ty)>, Ty)> {
    let list;
    parenthesized!(list in input);
    let mut params = Vec::new();
    while !list.is_empty() {
        let name = if list.peek(Ident) && list.peek2(Token![:]) && !list.peek2(Token![::]) {
            let id = list.parse()?;
            list.parse::<Token![:]>()?;
            id
        } else {
            Ident::new(&format!("arg{}", params.len()), Span::call_site())
        };
        let ty = types.parse(&list)?;
        if matches!(ty, Ty::Void) {
            return Err(list.error("a void parameter"));
        }
        params.push((name, ty));
        comma(&list)?;
    }
    let ret = if input.peek(Token![->]) {
        input.parse::<Token![->]>()?;
        types.parse(input)?
    } else {
        Ty::Void
    };
    Ok((params, ret))
}

fn comma(input: ParseStream) -> syn::Result<()> {
    if !input.is_empty() {
        input.parse::<Token![,]>()?;
    }
    Ok(())
}

/// The name in `name = "x"` or `name = x`.
fn parse_name(input: ParseStream) -> syn::Result<String> {
    Ok(if input.peek(LitStr) {
        input.parse::<LitStr>()?.value()
    } else {
        input.parse::<Ident>()?.to_string()
    })
}

fn parse_method(input: ParseStream, types: &Types, ctor: bool) -> syn::Result<Method> {
    let attrs = input.call(Attribute::parse_outer)?;
    let vis = parse_vis(input)?.unwrap_or_else(|| quote!(pub));
    let (mut is_static, mut non_null) = (false, false);
    while !input.peek(Token![fn]) {
        if eat(input, "static") {
            is_static = true;
        } else if eat(input, "non_null") {
            non_null = true;
        } else {
            return Err(input.error("expected `fn`"));
        }
    }
    input.parse::<Token![fn]>()?;
    let rust: Ident = input.parse()?;
    let mut java = None;
    let mut sig = None;
    if input.peek(syn::token::Paren) {
        sig = Some(parse_sig(input, types)?);
    } else {
        if input.peek(Token![=]) {
            input.parse::<Token![=]>()?;
        }
        let body;
        braced!(body in input);
        while !body.is_empty() {
            let key = body.call(Ident::parse_any)?;
            body.parse::<Token![=]>()?;
            match key.to_string().as_str() {
                "sig" => sig = Some(parse_sig(&body, types)?),
                "name" => java = Some(parse_name(&body)?),
                "static" => is_static = body.parse::<LitBool>()?.value,
                "non_null" => non_null = body.parse::<LitBool>()?.value,
                _ => return Err(syn::Error::new(key.span(), "unknown property")),
            }
            comma(&body)?;
        }
    }
    let (params, ret) = sig.ok_or_else(|| input.error("a method needs `sig`"))?;
    let bad_ctor = ctor && (java.is_some() || is_static || !matches!(ret, Ty::Void));
    if bad_ctor || non_null && !ret.is_ref() {
        return Err(syn::Error::new(rust.span(), "invalid combination"));
    }
    let java = java.unwrap_or_else(|| {
        if ctor {
            "<init>".into()
        } else {
            java_name(&rust)
        }
    });
    Ok(Method {
        attrs,
        vis,
        is_static,
        non_null,
        rust,
        java,
        params,
        ret,
    })
}

fn parse_field(input: ParseStream, types: &Types) -> syn::Result<Field> {
    let attrs = input.call(Attribute::parse_outer)?;
    let cfgs: Vec<Attribute> = attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg"))
        .cloned()
        .collect();
    let no_docs: Vec<Attribute> = attrs
        .iter()
        .filter(|a| !a.path().is_ident("doc"))
        .cloned()
        .collect();
    let vis = parse_vis(input)?.unwrap_or_else(|| quote!(pub));
    let (mut is_static, mut non_null) = (false, false);
    loop {
        if eat(input, "static") {
            is_static = true;
        } else if !input.peek2(Token![:]) && eat(input, "non_null") {
            non_null = true;
        } else {
            break;
        }
    }
    let rust: Ident = input.parse()?;
    let mut java = java_name(&rust);
    let text = rust.unraw().to_string();
    let bare = text.trim_start_matches('_');
    let setter = format_ident!(
        "{}set_{}",
        "_".repeat(text.len() - bare.len()),
        bare,
        span = rust.span()
    );
    let mut ty = None;
    let (mut get, mut set) = (None, None);
    if input.peek(Token![:]) {
        input.parse::<Token![:]>()?;
        ty = Some(types.parse(input)?);
    } else {
        if input.peek(Token![=]) {
            input.parse::<Token![=]>()?;
        }
        let body;
        braced!(body in input);
        while !body.is_empty() {
            let own = body.call(Attribute::parse_outer)?;
            let own_vis = parse_vis(&body)?;
            let plain = own.is_empty() && own_vis.is_none();
            let key = body.call(Ident::parse_any)?;
            body.parse::<Token![=]>()?;
            let accessor = |own: Vec<Attribute>, other: &[Attribute]| -> syn::Result<Accessor> {
                Ok(Accessor {
                    attrs: if own.is_empty() {
                        other.to_vec()
                    } else {
                        cfgs.iter().cloned().chain(own).collect()
                    },
                    vis: own_vis.clone().unwrap_or_else(|| vis.clone()),
                    name: body.parse()?,
                })
            };
            match key.to_string().as_str() {
                "get" => get = Some(accessor(own, &attrs)?),
                "set" => set = Some(accessor(own, &no_docs)?),
                "sig" if plain => ty = Some(types.parse(&body)?),
                "name" if plain => java = parse_name(&body)?,
                "static" if plain => is_static = body.parse::<LitBool>()?.value,
                "non_null" if plain => non_null = body.parse::<LitBool>()?.value,
                _ => return Err(syn::Error::new(key.span(), "unknown property")),
            }
            comma(&body)?;
        }
    }
    let ty = ty.ok_or_else(|| input.error("a field needs `sig`"))?;
    if matches!(ty, Ty::Void) || non_null && !ty.is_ref() {
        return Err(syn::Error::new(rust.span(), "invalid combination"));
    }
    if get.is_none() && set.is_none() {
        get = Some(Accessor {
            attrs,
            vis: vis.clone(),
            name: rust,
        });
        set = Some(Accessor {
            attrs: no_docs,
            vis,
            name: setter,
        });
    }
    Ok(Field {
        is_static,
        non_null,
        java,
        ty,
        get,
        set,
    })
}

struct Binding {
    attrs: Vec<Attribute>,
    vis: Visibility,
    name: Ident,
    class: String,
    /// `is_instance_of`: the `as_<stem>` name, the type, its class.
    supers: Vec<(Option<Ident>, TokenStream, String)>,
    /// `extends`: the type the binding dereferences to.
    parent: Option<TokenStream>,
    ctors: Vec<Method>,
    methods: Vec<Method>,
    fields: Vec<Field>,
}

impl Binding {
    /// `vis Name => class, sections..`
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let attrs = input.call(Attribute::parse_outer)?;
        let vis = input.parse()?;
        let name: Ident = input.parse()?;
        input.parse::<Token![=>]>()?;
        let class = parse_class(input)?;
        comma(input)?;

        // Sections come in any order, but signatures need the type map.
        let mut sections = Vec::new();
        while !input.is_empty() {
            let key: Ident = input.parse()?;
            if input.peek(Token![=]) {
                input.parse::<Token![=]>()?;
            }
            let body;
            braced!(body in input);
            sections.push((key, body.parse::<TokenStream>()?));
            comma(input)?;
        }
        let mut types = Types { mapped: Vec::new() };
        for (_, body) in sections.iter().filter(|s| s.0 == "type_map") {
            let parse = |input: ParseStream| -> syn::Result<()> {
                while !input.is_empty() {
                    if eat(input, "typealias") {
                        let alias = input.call(syn::Path::parse_mod_style)?;
                        input.parse::<Token![=>]>()?;
                        match types.by_name(&input.call(syn::Path::parse_mod_style)?)? {
                            Ty::Ref(p, c) => types.mapped.push((path_text(&alias), p, c)),
                            _ => return Err(input.error("not a class")),
                        }
                    } else {
                        let path = input.call(syn::Path::parse_mod_style)?;
                        input.parse::<Token![=>]>()?;
                        let class = parse_class(input)?;
                        if REFERENCES[..CORE].iter().any(|r| r.1 == class) {
                            return Err(input.error("a core class"));
                        }
                        types.mapped.push((path_text(&path), quote!(#path), class));
                    }
                    comma(input)?;
                }
                Ok(())
            };
            parse.parse2(body.clone())?;
        }
        let me = name.to_string();
        if !types.mapped.iter().any(|m| m.0 == me) {
            types.mapped.push((me, quote!(#name), class.clone()));
        }

        let mut b = Binding {
            attrs,
            vis,
            name,
            class,
            supers: Vec::new(),
            parent: None,
            ctors: Vec::new(),
            methods: Vec::new(),
            fields: Vec::new(),
        };
        let mut extends = None;
        for (key, body) in sections {
            let parse = |input: ParseStream| -> syn::Result<()> {
                while !input.is_empty() {
                    match key.to_string().as_str() {
                        "constructors" => b.ctors.push(parse_method(input, &types, true)?),
                        "methods" => b.methods.push(parse_method(input, &types, false)?),
                        "fields" => b.fields.push(parse_field(input, &types)?),
                        "is_instance_of" => {
                            let mut stem = None;
                            if input.peek2(Token![:]) && !input.peek2(Token![::]) {
                                stem = Some(input.parse()?);
                                input.parse::<Token![:]>()?;
                            }
                            let path = input.call(syn::Path::parse_mod_style)?;
                            match types.by_name(&path)? {
                                Ty::Ref(p, c) => b.supers.push((stem, p, c)),
                                _ => return Err(input.error("not a class")),
                            }
                        }
                        "extends" => {
                            let path = input.call(syn::Path::parse_mod_style)?;
                            match types.by_name(&path)? {
                                Ty::Ref(p, c) if b.parent.is_none() => {
                                    extends = Some((p.clone(), c));
                                    b.parent = Some(p);
                                }
                                _ => return Err(input.error("not a class, or a second one")),
                            }
                        }
                        _ => return Err(syn::Error::new(key.span(), "unknown section")),
                    }
                    comma(input)?;
                }
                Ok(())
            };
            if key != "type_map" {
                parse.parse2(body)?;
            }
        }
        if let Some((ty, class)) = extends {
            if !b.supers.iter().any(|s| s.2 == class) {
                b.supers.push((None, ty, class));
            }
        }
        Ok(b)
    }

    fn generate(&self) -> TokenStream {
        let jni = quote!(::patchit::jni);
        let p = crate::private();
        let jobject = quote!(#jni::objects::JObject);
        let Binding {
            attrs,
            vis,
            name,
            class,
            ..
        } = self;
        let binary = class.replace('/', ".");
        let doc = if attrs.iter().any(|a| a.path().is_ident("doc")) {
            quote!()
        } else {
            let doc = format!("A reference to a `{binary}`.");
            quote!(#[doc = #doc])
        };

        let mut members = Vec::new();
        let mut fns = Vec::new();
        for m in &self.ctors {
            let i = members.len();
            members.push(member("Constructor", &m.java, &method_desc(m), &Ty::Void));
            let Method {
                attrs, vis, rust, ..
            } = m;
            let (lts, decls, args) = params(m);
            fns.push(quote! {
                #(#attrs)*
                #vis fn #rust<'env_local, #(#lts),*>(
                    __env: &mut #jni::Env<'env_local>,
                    #(#decls),*
                ) -> #jni::errors::Result<#name<'env_local>> {
                    // Safety: the arguments have the types of the signature.
                    unsafe {
                        let __r = __CLASS.construct(__env, #i, &[#(#args),*])?;
                        ::core::result::Result::Ok(#name::from_raw(__env, __r.into_raw()))
                    }
                }
            });
        }
        for m in &self.methods {
            let i = members.len();
            let kind = if m.is_static {
                "StaticMethod"
            } else {
                "Method"
            };
            members.push(member(kind, &m.java, &method_desc(m), &m.ret));
            let Method {
                attrs, vis, rust, ..
            } = m;
            let (lts, decls, args) = params(m);
            let (slf, call) = if m.is_static {
                (quote!(), quote!(call_static(__env, #i, &[#(#args),*])))
            } else {
                (
                    quote!(&self,),
                    quote!(call(__env, &self.0, #i, &[#(#args),*])),
                )
            };
            let (env, ret, body) = returning(&m.ret, &call, m.non_null, &m.java);
            fns.push(quote! {
                #(#attrs)*
                #vis fn #rust<'env_local, #(#lts),*>(
                    #slf
                    __env: #env,
                    #(#decls),*
                ) -> #jni::errors::Result<#ret> {
                    #body
                }
            });
        }
        for f in &self.fields {
            let i = members.len();
            let kind = if f.is_static { "StaticField" } else { "Field" };
            members.push(member(kind, &f.java, &f.ty.desc(), &f.ty));
            let slf = if f.is_static {
                quote!()
            } else {
                quote!(&self,)
            };
            if let Some(Accessor { attrs, vis, name }) = &f.get {
                let call = if f.is_static {
                    quote!(get_static(__env, #i))
                } else {
                    quote!(get(__env, &self.0, #i))
                };
                let (env, ret, body) = returning(&f.ty, &call, f.non_null, &f.java);
                let doc = format!("Gets the `{}` field.", f.java);
                let doc = (!attrs.iter().any(|a| a.path().is_ident("doc")))
                    .then(|| quote!(#[doc = #doc]));
                fns.push(quote! {
                    #doc
                    #(#attrs)*
                    #vis fn #name<'env_local>(
                        #slf
                        __env: #env
                    ) -> #jni::errors::Result<#ret> {
                        #body
                    }
                });
            }
            if let Some(Accessor { attrs, vis, name }) = &f.set {
                let value = Ident::new("value", Span::call_site());
                let v = f.ty.to_jvalue(&value);
                let call = if f.is_static {
                    quote!(set_static(__env, #i, #v))
                } else {
                    quote!(set(__env, &self.0, #i, #v))
                };
                let ty = f.ty.param(&quote!('value));
                let lt = f.ty.is_ref().then(|| quote!('value));
                let check = f.non_null.then(|| {
                    let java = &f.java;
                    quote! {
                        if #jni::refs::Reference::is_null(#value.as_ref()) {
                            return ::core::result::Result::Err(
                                #jni::errors::Error::NullPtr(#java),
                            );
                        }
                    }
                });
                let doc = format!("Sets the `{}` field.", f.java);
                let doc = (!attrs.iter().any(|a| a.path().is_ident("doc")))
                    .then(|| quote!(#[doc = #doc]));
                fns.push(quote! {
                    #doc
                    #(#attrs)*
                    #vis fn #name<#lt>(
                        #slf
                        __env: &#jni::Env<'_>,
                        #value: #ty,
                    ) -> #jni::errors::Result<()> {
                        #check
                        // Safety: the value has the type of the field.
                        #p::borrowed(__env, |__env| unsafe { __CLASS.#call })
                    }
                });
            }
        }

        let super_classes = self.supers.iter().map(|s| &s.2);
        let supers = self.supers.iter().map(|(stem, ty, class)| {
            let as_stem = stem.as_ref().map(|s| {
                let f = format_ident!("as_{}", s);
                let doc = format!("This object as a `{}`.", class.replace('/', "."));
                quote! {
                    impl<'local> #name<'local> {
                        #[doc = #doc]
                        pub fn #f(&self) -> #jni::refs::Cast<'local, '_, #ty<'local>> {
                            // Safety: a super type.
                            unsafe { #jni::refs::Cast::<#ty>::new_unchecked(self) }
                        }
                    }
                }
            });
            let convert = (class != REFERENCES[0].1).then(|| {
                quote! {
                    impl<'local> ::core::convert::From<#name<'local>> for #ty<'local> {
                        fn from(value: #name<'local>) -> #ty<'local> {
                            // Safety: a super type.
                            unsafe {
                                <#ty as #jni::refs::Reference>::kind_from_raw(value.into_raw())
                            }
                        }
                    }

                    impl<'local> ::core::convert::AsRef<#ty<'local>> for #name<'local> {
                        fn as_ref(&self) -> &#ty<'local> {
                            const fn transparent<T: #jni::refs::TransparentReference>() {}
                            const _: () = transparent::<#ty<'_>>();
                            // Safety: both are transparent wrappers of a `jobject`.
                            unsafe { ::core::mem::transmute(self) }
                        }
                    }
                }
            });
            quote!(#as_stem #convert)
        });

        let target = match &self.parent {
            Some(parent) => quote!(#parent<'local>),
            None => quote!(#jobject<'local>),
        };
        quote! {
            #(#attrs)*
            #doc
            #[repr(transparent)]
            #[derive(Debug, Default)]
            #vis struct #name<'local>(#jobject<'local>);

            const _: () = {
                static __CLASS: #p::BoundClass = #p::BoundClass::new(
                    #class,
                    &[#(#members),*],
                    &[#(#super_classes),*],
                );

                #[allow(dead_code)]
                impl<'local> #name<'local> {
                    /// Wraps a raw reference.
                    ///
                    /// # Safety
                    ///
                    /// `raw` must be null or a local reference of `env`'s
                    /// frame to an instance of the class, not owned by
                    /// another wrapper.
                    #[inline]
                    pub unsafe fn from_raw<'env_inner>(
                        env: &#jni::Env<'env_inner>,
                        raw: #jni::sys::jobject,
                    ) -> #name<'env_inner> {
                        #name(unsafe { #jobject::from_raw(env, raw) })
                    }

                    /// A null reference.
                    #[inline]
                    pub const fn null() -> #name<'static> {
                        #name(#jobject::null())
                    }

                    /// Unwraps the raw reference.
                    #[inline]
                    pub fn into_raw(self) -> #jni::sys::jobject {
                        self.0.into_raw()
                    }

                    /// Casts a reference, checking the object's class
                    /// (`Error::WrongObjectType`).
                    #[inline]
                    pub fn cast_local<'any_local>(
                        env: &mut #jni::Env<'_>,
                        obj: impl #jni::refs::Reference
                            + ::core::convert::Into<#jobject<'any_local>>
                            + ::core::convert::AsRef<#jobject<'any_local>>,
                    ) -> #jni::errors::Result<#name<'any_local>> {
                        env.cast_local::<#name>(obj)
                    }
                }

                #[allow(dead_code, clippy::too_many_arguments, clippy::needless_lifetimes)]
                impl #name<'_> {
                    #(#fns)*
                }

                impl<'local> ::core::convert::AsRef<#name<'local>> for #name<'local> {
                    #[inline]
                    fn as_ref(&self) -> &#name<'local> {
                        self
                    }
                }

                impl<'local> ::core::convert::AsRef<#jobject<'local>> for #name<'local> {
                    #[inline]
                    fn as_ref(&self) -> &#jobject<'local> {
                        &self.0
                    }
                }

                impl<'local> ::core::ops::Deref for #name<'local> {
                    type Target = #target;

                    #[inline]
                    fn deref(&self) -> &Self::Target {
                        ::core::convert::AsRef::as_ref(self)
                    }
                }

                impl<'local> ::core::convert::From<#name<'local>> for #jobject<'local> {
                    #[inline]
                    fn from(other: #name<'local>) -> #jobject<'local> {
                        other.0
                    }
                }

                // Safety: a transparent wrapper of a `JObject`.
                unsafe impl<'local> #jni::refs::Reference for #name<'local> {
                    type Kind<'env> = #name<'env>;
                    type GlobalKind = #name<'static>;

                    #[inline]
                    fn as_raw(&self) -> #jni::sys::jobject {
                        self.0.as_raw()
                    }

                    #[inline]
                    fn class_name() -> ::std::borrow::Cow<'static, #jni::strings::JNIStr> {
                        const NAME: &#jni::strings::JNIStr = #jni::jni_str!(jni = #jni, #binary);
                        ::std::borrow::Cow::Borrowed(NAME)
                    }

                    fn lookup_class<'caller>(
                        env: &#jni::Env<'_>,
                        loader_context: &#jni::refs::LoaderContext,
                    ) -> #jni::errors::Result<
                        impl ::core::ops::Deref<
                            Target = #jni::refs::Global<#jni::objects::JClass<'static>>,
                        > + 'caller,
                    > {
                        __CLASS.lookup(env, loader_context)
                    }
                }

                #(#supers)*
            };
        }
    }
}

fn member(kind: &str, name: &str, desc: &str, ty: &Ty) -> TokenStream {
    let p = crate::private();
    let kind = format_ident!("{}", kind);
    let ty = ty.kind();
    quote!(#p::Member { kind: #p::MemberKind::#kind, name: #name, desc: #desc, ty: #ty })
}

fn method_desc(m: &Method) -> String {
    let params: String = m.params.iter().map(|p| p.1.desc()).collect();
    format!("({params}){}", m.ret.desc())
}

/// Lifetimes, declarations and `jvalue`s of the parameters.
fn params(m: &Method) -> (Vec<TokenStream>, Vec<TokenStream>, Vec<TokenStream>) {
    let (mut lts, mut decls, mut args) = (Vec::new(), Vec::new(), Vec::new());
    for (i, (name, ty)) in m.params.iter().enumerate() {
        let lt = syn::Lifetime::new(&format!("'local_{i}"), Span::call_site());
        let lt = quote!(#lt);
        let t = ty.param(&lt);
        decls.push(quote!(#name: #t));
        if ty.is_ref() {
            lts.push(lt);
        }
        let v = ty.to_jvalue(name);
        args.push(quote!(#v.as_jni()));
    }
    (lts, decls, args)
}

/// The `env` type, return type and body of a function returning the
/// `JValueOwned` of `__CLASS.<call>` as `ty`. Only references need an
/// `&mut Env`: they belong to its frame.
fn returning(
    ty: &Ty,
    call: &TokenStream,
    non_null: bool,
    name: &str,
) -> (TokenStream, TokenStream, TokenStream) {
    let jni = quote!(::patchit::jni);
    let p = crate::private();
    let rust = ty.rust(&quote!('env_local));
    let get = match ty {
        Ty::Void => "v",
        Ty::Prim(i) => PRIMITIVES[*i].2,
        _ => "l",
    };
    let get = format_ident!("{}", get);
    if !ty.is_ref() {
        return (
            quote!(&#jni::Env<'env_local>),
            rust,
            quote! {
                // Safety: the arguments have the types of the signature.
                #p::borrowed(__env, |__env| unsafe { __CLASS.#call }?.#get())
            },
        );
    }
    let check = non_null.then(|| {
        quote! {
            if #jni::refs::Reference::is_null(&__r) {
                return ::core::result::Result::Err(#jni::errors::Error::NullPtr(#name));
            }
        }
    });
    (
        quote!(&mut #jni::Env<'env_local>),
        rust.clone(),
        quote! {
            // Safety: the arguments have the types of the signature, and so
            // has the result.
            let __r = unsafe { __CLASS.#call }?.#get()?;
            #check
            ::core::result::Result::Ok(unsafe {
                <#rust>::from_raw(__env, __r.into_raw() as _)
            })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(t: TokenStream) -> Binding {
        Binding::parse.parse2(t).unwrap()
    }

    #[test]
    fn descriptors() {
        let b = parse(quote! {
            pub Game => com.x.Outer::Game,
            methods {
                fn get_all_2d(a: jint, JString[], [other::Foo], x: "com.x.A$B") -> [[jlong]],
                pub(crate) static fn make { sig = () -> Game, name = "a" },
                fn _own(),
            },
            type_map = { other::Foo => com.x.Foo, typealias Bar => other::Foo },
            is_instance_of = { foo: Bar, JList },
            fields { priv static _count: i64, hp { sig = jint, get = hp } },
        });
        assert_eq!(b.class, "com/x/Outer$Game");
        let m: Vec<_> = b
            .methods
            .iter()
            .map(|m| m.java.clone() + &method_desc(m))
            .collect();
        assert_eq!(
            m,
            [
                "getAll2D(I[Ljava/lang/String;[Lcom/x/Foo;Lcom/x/A$B;)[[J",
                "a()Lcom/x/Outer$Game;",
                "own()V",
            ]
        );
        assert!(b.methods[1].is_static);
        assert_eq!(b.supers[0].2, "com/x/Foo");
        assert_eq!(b.fields[0].java, "count");
        assert_eq!(b.fields[0].set.as_ref().unwrap().name, "_set_count");
        assert!(b.fields[1].set.is_none());
    }

    #[test]
    fn extends_is_the_deref_target() {
        let code = |t| expand(t).to_string();
        let of = |ty: &str| format!("type Target = {ty}");
        let plain = code(quote!(A => x.A, type_map = { B => x.B }, is_instance_of = { B }));
        assert!(!plain.contains(&of("B < 'local >")), "{plain}");
        let sub = code(quote!(A => x.A, type_map = { B => x.B }, extends = { B }));
        assert!(sub.contains(&of("B < 'local >")), "{sub}");
        // `B` is a super type too, once.
        for t in [
            quote!(A => x.A, type_map = { B => x.B }, extends = { B }),
            quote!(A => x.A, type_map = { B => x.B }, extends = { B }, is_instance_of = { B }),
        ] {
            assert_eq!(Binding::parse.parse2(t).unwrap().supers.len(), 1);
        }
        for t in [
            quote!(A => x.A, extends = { Unknown }),
            quote!(A => x.A, extends = { jint }),
            quote!(A => x.A, type_map = { B => x.B, C => x.C }, extends = { B, C }),
        ] {
            assert!(code(t).contains("compile_error"));
        }
    }

    #[test]
    fn the_rest_goes_to_jni() {
        for t in [
            quote!(A => x.A, native_methods { fn f() }),
            quote!(A => x.A, type_map = { unsafe H => long }),
            quote!(A => x.A, fields { a: Unknown }),
        ] {
            assert!(expand(t).to_string().contains("jni :: bind_java_type"));
        }
    }
}
