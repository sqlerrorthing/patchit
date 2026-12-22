//! `#[mixin_impl]`: handler methods -> trampolines + `impl Mixin`.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;
use syn::{
    Attribute, Expr, FnArg, GenericArgument, Ident, ImplItem, ImplItemFn, ItemImpl, LitStr, Pat,
    PathArguments, ReturnType, Token, Type, punctuated::Punctuated,
};

use crate::at::{self, AtExpr};
use crate::{HArg, HValue, private};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Inject,
    ModifyReturnValue,
    Redirect,
    ModifyArg,
    ModifyConstant,
    Overwrite,
    WrapOperation,
    ModifyExpressionValue,
    WrapWithCondition,
    ModifyReceiver,
    ModifyVariable,
    ModifyArgs,
}

impl Kind {
    fn from_attr(a: &Attribute) -> Option<Kind> {
        let id = a.path().get_ident()?.to_string();
        Some(match id.as_str() {
            "inject" => Kind::Inject,
            "modify_return_value" => Kind::ModifyReturnValue,
            "redirect" => Kind::Redirect,
            "modify_arg" => Kind::ModifyArg,
            "modify_constant" => Kind::ModifyConstant,
            "overwrite" => Kind::Overwrite,
            "wrap_operation" => Kind::WrapOperation,
            "modify_expression_value" => Kind::ModifyExpressionValue,
            "wrap_with_condition" => Kind::WrapWithCondition,
            "modify_receiver" => Kind::ModifyReceiver,
            "modify_variable" => Kind::ModifyVariable,
            "modify_args" => Kind::ModifyArgs,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Inject => "inject",
            Kind::ModifyReturnValue => "modify_return_value",
            Kind::Redirect => "redirect",
            Kind::ModifyArg => "modify_arg",
            Kind::ModifyConstant => "modify_constant",
            Kind::Overwrite => "overwrite",
            Kind::WrapOperation => "wrap_operation",
            Kind::ModifyExpressionValue => "modify_expression_value",
            Kind::WrapWithCondition => "wrap_with_condition",
            Kind::ModifyReceiver => "modify_receiver",
            Kind::ModifyVariable => "modify_variable",
            Kind::ModifyArgs => "modify_args",
        }
    }
}

/// The parsed handler attribute.
struct Spec {
    kind: Kind,
    span: Span,
    methods: Vec<LitStr>,
    at: Vec<AtExpr>,
    slice: Option<(Option<AtExpr>, Option<AtExpr>)>,
    cancellable: bool,
    index: Option<Expr>,
    /// Which variable `#[modify_variable]` changes.
    local: LocalArgs,
    require: Option<Expr>,
    expect: Option<Expr>,
    allow: Option<Expr>,
    order: Option<Expr>,
}

fn parse_spec(kind: Kind, attr: &Attribute) -> syn::Result<Spec> {
    let mut spec = Spec {
        kind,
        span: attr.span(),
        methods: Vec::new(),
        at: Vec::new(),
        slice: None,
        cancellable: false,
        index: None,
        local: LocalArgs::default(),
        require: None,
        expect: None,
        allow: None,
        order: None,
    };
    let args = match &attr.meta {
        syn::Meta::Path(_) => Punctuated::new(),
        _ => attr.parse_args_with(Punctuated::<HArg, Token![,]>::parse_terminated)?,
    };
    for arg in args {
        match arg {
            HArg::Flag(f) => match f.to_string().as_str() {
                "cancellable" if kind == Kind::Inject => spec.cancellable = true,
                "args_only" if kind == Kind::ModifyVariable => spec.local.args_only = true,
                other => {
                    return Err(syn::Error::new(
                        f.span(),
                        format!("unknown flag `{other}` for #[{}]", kind.name()),
                    ));
                }
            },
            HArg::Kv(k, v) => {
                let key = k.to_string();
                match (key.as_str(), v) {
                    ("method", HValue::Strs(s)) => spec.methods.extend(s),
                    ("at", HValue::At(a)) => spec.at.push(a),
                    ("slice", HValue::Slice(f, t)) => spec.slice = Some((f, t)),
                    ("constant", HValue::Const(c, v)) if kind == Kind::ModifyConstant => {
                        spec.at.push(constant_at(&c, v)?);
                    }
                    ("index", HValue::Expr(e)) if kind == Kind::ModifyArg => spec.index = Some(e),
                    ("index" | "name" | "ordinal", HValue::Expr(e))
                        if kind == Kind::ModifyVariable =>
                    {
                        spec.local.set(&k, e)?;
                    }
                    ("require", HValue::Expr(e)) => spec.require = Some(e),
                    ("expect", HValue::Expr(e)) => spec.expect = Some(e),
                    ("allow", HValue::Expr(e)) => spec.allow = Some(e),
                    ("order", HValue::Expr(e)) => spec.order = Some(e),
                    (other, _) => {
                        return Err(syn::Error::new(
                            k.span(),
                            format!("unknown or misplaced key `{other}` for #[{}]", kind.name()),
                        ));
                    }
                }
            }
        }
    }
    Ok(spec)
}

/// The selector of a local variable: `index = N`, `name = ".."`,
/// `ordinal = N`, `args_only`.
#[derive(Default, Clone)]
struct LocalArgs {
    index: Option<Expr>,
    name: Option<Expr>,
    ordinal: Option<Expr>,
    args_only: bool,
}

impl LocalArgs {
    fn set(&mut self, key: &Ident, value: Expr) -> syn::Result<()> {
        match key.to_string().as_str() {
            "index" => self.index = Some(value),
            "name" => self.name = Some(value),
            "ordinal" => self.ordinal = Some(value),
            _ => {
                return Err(syn::Error::new(
                    key.span(),
                    "expected index, name, ordinal or args_only",
                ));
            }
        }
        Ok(())
    }

    /// `#[local]` or `#[local(..)]` on a handler parameter.
    fn from_attr(attr: &Attribute) -> syn::Result<Self> {
        let mut out = LocalArgs::default();
        if let syn::Meta::Path(_) = &attr.meta {
            return Ok(out);
        }
        for arg in attr.parse_args_with(Punctuated::<HArg, Token![,]>::parse_terminated)? {
            match arg {
                HArg::Flag(f) if f == "args_only" => out.args_only = true,
                HArg::Kv(k, HValue::Expr(e)) => out.set(&k, e)?,
                HArg::Flag(k) | HArg::Kv(k, _) => {
                    return Err(syn::Error::new(
                        k.span(),
                        "expected index, name, ordinal or args_only",
                    ));
                }
            }
        }
        Ok(out)
    }

    /// A `LocalSelector` for a variable with the descriptor `desc`.
    fn selector(&self, desc: &TokenStream) -> TokenStream {
        let p = private();
        let mut t = quote!(#p::LocalSelector::of_type(#desc));
        if let Some(e) = &self.index {
            t = quote!(#t.index(#e));
        }
        if let Some(e) = &self.name {
            t = quote!(#t.name(#e));
        }
        if let Some(e) = &self.ordinal {
            t = quote!(#t.ordinal(#e));
        }
        if self.args_only {
            t = quote!(#t.args_only());
        }
        t
    }
}

/// `constant = int(20)` -> `constant(int = 20)`.
fn constant_at(kind: &Ident, value: Option<Expr>) -> syn::Result<AtExpr> {
    let k = kind.to_string();
    let arg = match (k.as_str(), value) {
        ("null", None) => at::AtArg::Flag(kind.clone()),
        ("int" | "long" | "float" | "double" | "string" | "class", Some(v)) => {
            at::AtArg::Kv(kind.clone(), v)
        }
        _ => {
            return Err(syn::Error::new(
                kind.span(),
                "expected int(..), long(..), float(..), double(..), string(..), class(..) or null",
            ));
        }
    };
    Ok(AtExpr {
        name: Ident::new("constant", kind.span()),
        args: vec![arg],
    })
}

/// What a handler parameter is.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
enum Role {
    Env,
    /// `this: T` (`None`) or `self`/`&self` (the prefix to pass it with).
    This(Type, Option<TokenStream>),
    /// `&mut CallbackInfo` (`None`) or `&mut CallbackInfoReturnable<T>`.
    Ci(Type, Option<Type>),
    /// `Operation<R>` (`#[wrap_operation]`), with `R`.
    Op(Type, Type, bool),
    Value(Type),
    /// `#[local(..)] x: T`: a local variable of the target method.
    Local(Type, LocalArgs),
    /// `#[local(..)] x: &mut T`: one the handler can change.
    LocalMut(Type, LocalArgs),
}

fn last_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(p) if p.qself.is_none() => p.path.segments.last(),
        Type::Group(g) => last_segment(&g.elem),
        Type::Paren(p) => last_segment(&p.elem),
        _ => None,
    }
}

fn first_type_arg(seg: &syn::PathSegment) -> Option<Type> {
    match &seg.arguments {
        PathArguments::AngleBracketed(a) => a.args.iter().find_map(|g| match g {
            GenericArgument::Type(t) => Some(t.clone()),
            _ => None,
        }),
        _ => None,
    }
}

fn classify(arg: &syn::PatType) -> syn::Result<Role> {
    let name = match &*arg.pat {
        Pat::Ident(p) => p.ident.to_string(),
        _ => String::new(),
    };
    let ty = &*arg.ty;
    if let Type::Reference(r) = ty {
        let seg = last_segment(&r.elem);
        let seg_name = seg.map(|s| s.ident.to_string()).unwrap_or_default();
        return match seg_name.as_str() {
            "Env" => Ok(Role::Env),
            "CallbackInfo" => Ok(Role::Ci((*r.elem).clone(), None)),
            "Operation" => {
                let op = seg
                    .and_then(first_type_arg)
                    .unwrap_or_else(|| syn::parse_quote!(()));
                Ok(Role::Op((*r.elem).clone(), op, true))
            }
            "CallbackInfoReturnable" => {
                let t = seg.and_then(first_type_arg).ok_or_else(|| {
                    syn::Error::new_spanned(ty, "CallbackInfoReturnable needs its value type")
                })?;
                Ok(Role::Ci((*r.elem).clone(), Some(t)))
            }
            _ => Err(syn::Error::new_spanned(
                ty,
                "handler parameters are Java values (passed by value), `&mut Env`, \
                 or `&mut CallbackInfo[Returnable<T>]`",
            )),
        };
    }
    if name == "this" || name == "_this" {
        return Ok(Role::This(ty.clone(), None));
    }
    if let Some(seg) = last_segment(ty) {
        if seg.ident == "Operation" {
            let r = first_type_arg(seg).unwrap_or_else(|| syn::parse_quote!(()));
            return Ok(Role::Op(ty.clone(), r, false));
        }
    }
    Ok(Role::Value(ty.clone()))
}

/// Replaces all lifetimes with `'static`.
pub fn static_lifetimes(ty: &Type) -> Type {
    struct V;
    impl VisitMut for V {
        fn visit_lifetime_mut(&mut self, l: &mut syn::Lifetime) {
            *l = syn::Lifetime::new("'static", l.span());
        }
    }
    let mut ty = ty.clone();
    V.visit_type_mut(&mut ty);
    ty
}

/// Replaces named lifetimes with `'_`, for use in function bodies.
pub fn infer_lifetimes(ty: &Type) -> Type {
    struct V;
    impl VisitMut for V {
        fn visit_lifetime_mut(&mut self, l: &mut syn::Lifetime) {
            if l.ident != "static" {
                *l = syn::Lifetime::new("'_", l.span());
            }
        }
    }
    let mut ty = ty.clone();
    V.visit_type_mut(&mut ty);
    ty
}

/// Types whose first generic parameter is the JNI frame lifetime.
const FRAME_TYPES: &[&str] = &[
    "Env",
    "CallbackInfo",
    "CallbackInfoReturnable",
    "JObject",
    "JString",
    "JClass",
    "JThrowable",
    "Operation",
    "JObjectArray",
    "JPrimitiveArray",
    "JBooleanArray",
    "JByteArray",
    "JCharArray",
    "JShortArray",
    "JIntArray",
    "JLongArray",
    "JFloatArray",
    "JDoubleArray",
];

/// Lifetime elision for handlers that declare no lifetime: adds `'local`
/// (the native method's frame), and uses it for every `'_` and for the
/// lifetime left out of the frame types above and of bindings: any other
/// type written as a bare CamelCase name (primitives are lower case). So
/// `fn f(env: &mut Env, x: Game) -> Result<Game>` means `fn f<'local>(env:
/// &mut Env<'local>, x: Game<'local>) -> Result<Game<'local>>`. The error
/// type of a `Result` stays as it is.
fn elide_lifetimes(sig: &mut syn::Signature, impl_local: bool) {
    if sig.generics.lifetimes().next().is_some() {
        return;
    }
    struct V(syn::Lifetime, bool);
    impl VisitMut for V {
        fn visit_lifetime_mut(&mut self, l: &mut syn::Lifetime) {
            if l.ident == "_" {
                *l = self.0.clone();
                self.1 = true;
            }
        }
        fn visit_path_segment_mut(&mut self, seg: &mut syn::PathSegment) {
            let name = seg.ident.to_string();
            if name == "Result" {
                if let PathArguments::AngleBracketed(a) = &mut seg.arguments {
                    if let Some(GenericArgument::Type(t)) = a.args.first_mut() {
                        self.visit_type_mut(t);
                    }
                }
                return;
            }
            syn::visit_mut::visit_path_segment_mut(self, seg);
            let binding = seg.arguments.is_none()
                && name != "Self"
                && name.starts_with(|c: char| c.is_uppercase());
            if !binding && !FRAME_TYPES.contains(&name.as_str()) {
                return;
            }
            let lt = GenericArgument::Lifetime(self.0.clone());
            match &mut seg.arguments {
                PathArguments::None => {
                    seg.arguments = PathArguments::AngleBracketed(syn::parse_quote!(<#lt>));
                    self.1 = true;
                }
                PathArguments::AngleBracketed(a) => {
                    if !a
                        .args
                        .iter()
                        .any(|g| matches!(g, GenericArgument::Lifetime(_)))
                    {
                        a.args.insert(0, lt);
                        self.1 = true;
                    }
                }
                PathArguments::Parenthesized(_) => {}
            }
        }
    }
    let lt = syn::Lifetime::new("'local", Span::call_site());
    let mut v = V(lt.clone(), false);
    for input in &mut sig.inputs {
        if let FnArg::Typed(pt) = input {
            v.visit_type_mut(&mut pt.ty);
        }
    }
    if let ReturnType::Type(_, ty) = &mut sig.output {
        v.visit_type_mut(ty);
    }
    if v.1 && !impl_local {
        sig.generics.params.insert(0, syn::parse_quote!(#lt));
    }
}

/// The return type of a handler: the Java value type and whether it is
/// written as `Result<T, E>`.
fn return_type(ret: &ReturnType) -> (Type, bool) {
    match ret {
        ReturnType::Default => (syn::parse_quote!(()), false),
        ReturnType::Type(_, ty) => {
            if let Some(seg) = last_segment(ty) {
                if seg.ident == "Result" {
                    if let Some(t) = first_type_arg(seg) {
                        return (t, true);
                    }
                }
            }
            ((**ty).clone(), false)
        }
    }
}

/// One JNI parameter of the trampoline.
struct JniParam {
    /// Index of the handler parameter it feeds.
    index: usize,
    ty: Type,
    /// Passed in an array, to be changed.
    cell: bool,
}

/// `snake_case` -> `lowerCamelCase`, for `#[overwrite]` without `method`.
pub fn lower_camel(s: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for (i, c) in s.trim_start_matches('_').chars().enumerate() {
        if c == '_' {
            up = i > 0;
        } else if up {
            out.extend(c.to_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

struct Generated {
    trampoline: TokenStream,
    build: TokenStream,
}

fn expand_handler(
    self_ty: &Type,
    struct_name: &str,
    impl_local: bool,
    f: &mut ImplItemFn,
    spec: Spec,
) -> syn::Result<Generated> {
    let p = private();
    let fn_name = &f.sig.ident.clone();
    let kind = spec.kind;
    let self_infer = infer_lifetimes(self_ty);
    if f.sig.asyncness.is_some() || f.sig.generics.type_params().count() > 0 {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "handlers cannot be async or generic over types",
        ));
    }

    elide_lifetimes(&mut f.sig, impl_local);

    // Classify parameters.
    let mut roles = Vec::new();
    for input in &mut f.sig.inputs {
        match input {
            FnArg::Receiver(r) => {
                let prefix = match (&r.reference, &r.mutability) {
                    (Some(_), Some(_)) => quote!(&mut),
                    (Some(_), None) => quote!(&),
                    (None, _) => quote!(),
                };
                roles.push(Role::This(self_ty.clone(), Some(prefix)));
            }
            FnArg::Typed(pt) => {
                let mut local = None;
                let mut keep = Vec::new();
                for a in pt.attrs.drain(..) {
                    if a.path().is_ident("local") {
                        local = Some(LocalArgs::from_attr(&a)?);
                    } else {
                        keep.push(a);
                    }
                }
                pt.attrs = keep;
                if let (Some(l), Type::Reference(r)) = (&local, &*pt.ty) {
                    if r.mutability.is_some() {
                        roles.push(Role::LocalMut((*r.elem).clone(), l.clone()));
                        continue;
                    }
                }
                let role = classify(pt)?;
                roles.push(match (local, role) {
                    (None, role) => role,
                    (Some(l), Role::Value(t)) => Role::Local(t, l),
                    (Some(_), _) => {
                        return Err(syn::Error::new_spanned(
                            &pt.ty,
                            "#[local] goes on a parameter that is a Java value",
                        ));
                    }
                });
            }
        }
    }
    let count = |pred: fn(&Role) -> bool| roles.iter().filter(|r| pred(r)).count();
    if count(|r| matches!(r, Role::Env)) > 1 {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "at most one `&mut Env` parameter",
        ));
    }
    if count(|r| matches!(r, Role::Ci(..))) > 1 {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "at most one CallbackInfo parameter",
        ));
    }
    if count(|r| matches!(r, Role::Ci(..))) > 0 && kind != Kind::Inject {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "only #[inject] handlers take a CallbackInfo",
        ));
    }
    let this = roles.iter().position(|r| matches!(r, Role::This(..)));
    if count(|r| matches!(r, Role::This(..))) > 1 {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "`this` twice (`self` is already the target instance)",
        ));
    }
    if this.is_some() && kind == Kind::ModifyArg {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "#[modify_arg] handlers do not get `this`",
        ));
    }
    let ci = roles.iter().position(|r| matches!(r, Role::Ci(..)));
    let op = roles.iter().position(|r| matches!(r, Role::Op(..)));
    if count(|r| matches!(r, Role::Op(..))) > 1 {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "at most one Operation parameter",
        ));
    }
    if (op.is_some()) != (kind == Kind::WrapOperation) {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "#[wrap_operation] handlers, and only they, take an `Operation<R>`",
        ));
    }
    let values: Vec<usize> = roles
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Role::Value(_)))
        .map(|(i, _)| i)
        .collect();
    let ty_of = |i: usize| -> Type {
        match &roles[i] {
            Role::This(t, _)
            | Role::Value(t)
            | Role::Local(t, _)
            | Role::LocalMut(t, _)
            | Role::Ci(t, _)
            | Role::Op(t, _, _) => t.clone(),
            Role::Env => unreachable!(),
        }
    };
    let (ret_ty, is_result) = return_type(&f.sig.output);

    // The JNI parameter order the injector uses.
    let param = |i: usize| JniParam {
        index: i,
        ty: ty_of(i),
        cell: matches!(roles[i], Role::LocalMut(..)),
    };
    let mut jni: Vec<JniParam> = Vec::new();
    match kind {
        // ([this] args.. [ci])
        Kind::Inject | Kind::Overwrite => {
            jni.extend(this.map(param));
            jni.extend(values.iter().copied().map(param));
            jni.extend(ci.map(param));
        }
        // (original [this] [args..])
        Kind::ModifyReturnValue
        | Kind::ModifyConstant
        | Kind::ModifyExpressionValue
        | Kind::ModifyVariable => {
            let Some((&first, rest)) = values.split_first() else {
                return Err(syn::Error::new_spanned(
                    &f.sig,
                    "the first value parameter is the original value",
                ));
            };
            jni.push(param(first));
            jni.extend(this.map(param));
            jni.extend(rest.iter().copied().map(param));
        }
        // (receiver? args.. Operation [this])
        Kind::WrapOperation => {
            jni.extend(values.iter().copied().map(param));
            jni.extend(op.map(param));
            jni.extend(this.map(param));
        }
        // (operands.. [target args..] [this]): which values are target
        // args is decided per point by the injector (`values(n)`).
        Kind::WrapWithCondition | Kind::ModifyReceiver | Kind::ModifyArgs => {
            if values.is_empty() {
                return Err(syn::Error::new_spanned(
                    &f.sig,
                    "the handler takes the operation's operands",
                ));
            }
            jni.extend(values.iter().copied().map(param));
            jni.extend(this.map(param));
        }
        // (receiver? args.. [this])
        Kind::Redirect => {
            jni.extend(values.iter().copied().map(param));
            jni.extend(this.map(param));
        }
        // (arg) or (all args..)
        Kind::ModifyArg => {
            if values.is_empty() {
                return Err(syn::Error::new_spanned(
                    &f.sig,
                    "a #[modify_arg] handler takes the argument (or all arguments)",
                ));
            }
            jni.extend(values.iter().copied().map(param));
        }
    }

    // Captured locals come last, whatever the injector.
    let locals: Vec<(usize, LocalArgs)> = roles
        .iter()
        .enumerate()
        .filter_map(|(i, r)| match r {
            Role::Local(_, l) | Role::LocalMut(_, l) => Some((i, l.clone())),
            _ => None,
        })
        .collect();
    jni.extend(locals.iter().map(|(i, _)| param(*i)));

    // #[modify_args] returns a tuple with the new arguments; the native
    // method returns them as an `Object[]`.
    let new_args: Option<Vec<Type>> = match (&ret_ty, kind) {
        (Type::Tuple(t), Kind::ModifyArgs) if !t.elems.is_empty() => {
            Some(t.elems.iter().cloned().collect())
        }
        (_, Kind::ModifyArgs) => {
            return Err(syn::Error::new_spanned(
                &f.sig,
                "a #[modify_args] handler returns the new arguments as a tuple, e.g. \
                 `(i32, JString)`; `(i32,)` for one",
            ));
        }
        _ => None,
    };
    if new_args.as_ref().is_some_and(|a| a.len() > values.len()) {
        return Err(syn::Error::new_spanned(
            &f.sig,
            "the handler returns more arguments than it takes",
        ));
    }

    // Trampoline.
    let tramp = format_ident!("__patchit_{}", fn_name);
    let generics: Vec<Ident> = (0..jni.len()).map(|i| format_ident!("__A{}", i)).collect();
    let raw_args: Vec<Ident> = (0..jni.len()).map(|i| format_ident!("__j{}", i)).collect();
    let mut converts = Vec::new();
    let mut stores = Vec::new();
    for (k, jp) in jni.iter().enumerate() {
        let local = format_ident!("__a{}", jp.index);
        let ty = infer_lifetimes(&jp.ty);
        let raw = &raw_args[k];
        if jp.cell {
            let old = format_ident!("__old{}", jp.index);
            converts.push(quote! {
                let (mut #local, #old) = #p::cell_get::<#ty>(&mut *__env, #p::cast(#raw))?;
            });
            stores.push(quote! {
                #p::cell_set::<#ty>(&mut *__env, #p::cast(#raw), #local, #old)?;
            });
            continue;
        }
        converts.push(quote! {
            let mut #local: #ty = unsafe {
                <#ty as #p::FromJni<'_>>::from_abi(&*__env, #p::cast(#raw))
            };
        });
    }
    // `this: T` must be the mixin's target binding.
    if let Some(Role::This(t, None)) = this.map(|i| &roles[i]) {
        let t = infer_lifetimes(t);
        converts.push(quote! {
            #p::same_type::<#t, <#self_infer as ::patchit::MixinHeader>::View<'_>>();
        });
    }
    let call_args = roles.iter().enumerate().map(|(i, r)| {
        let local = format_ident!("__a{}", i);
        match r {
            Role::Env => quote!(&mut *__env),
            Role::Ci(..) | Role::LocalMut(..) => quote!(&mut #local),
            Role::Op(_, _, true) => quote!(&#local),
            Role::This(_, Some(prefix)) => quote!(#prefix #local),
            _ => quote!(#local),
        }
    });
    let wrap = if is_result {
        quote!(#p::result)
    } else {
        quote!(#p::plain)
    };
    let ret_infer = infer_lifetimes(&ret_ty);
    let ret_abi_value = if new_args.is_some() {
        quote!(#p::IntoJni::into_abi(#p::Operands::into_array(__r, &mut *__env)?))
    } else {
        quote!(#p::IntoJni::into_abi(__r))
    };
    // Errors point at the handler, but names resolve like those of the other
    // `quote!`s: a handler written by a `macro_rules!` has another hygiene.
    let sig_span = Span::call_site().located_at(f.sig.span());
    let trampoline = quote_spanned! {sig_span=>
        #[doc(hidden)]
        #[allow(non_snake_case, unused_mut, clippy::all)]
        extern "system" fn #tramp<'__jni, #(#generics: ::core::marker::Copy + 'static,)* __R: ::core::marker::Copy + ::core::default::Default + 'static>(
            mut __unowned: #p::EnvUnowned<'__jni>,
            __class: #p::jclass,
            #(#raw_args: #generics,)*
        ) -> __R {
            static __CALLERS: #p::Callers = #p::Callers::new();
            let __entered = #p::enter(&__CALLERS, __class);
            __unowned
                .with_env(|__env| -> ::core::result::Result<__R, ::patchit::Error> {
                    #(#converts)*
                    let __r: #ret_infer = #wrap(<#self_infer>::#fn_name(#(#call_args),*))?;
                    #(#stores)*
                    ::core::result::Result::Ok(#p::cast(#ret_abi_value))
                })
                .resolve::<#p::ThrowRuntimeExAndDefault>()
        }
    };

    // Descriptors (computed at run time from `JavaType::DESC`).
    let desc_of = |ty: &Type| {
        let ty = infer_lifetimes(ty);
        quote!(<#ty as #p::JavaType>::DESC)
    };
    let abi_of = |ty: &Type| {
        let ty = infer_lifetimes(ty);
        quote!(<#ty as #p::JavaType>::Abi)
    };
    let jni_descs: Vec<_> = jni
        .iter()
        .map(|j| {
            let d = desc_of(&j.ty);
            if j.cell { quote!(#p::cell_desc(#d)) } else { d }
        })
        .collect();
    let jni_abis: Vec<_> = jni
        .iter()
        .map(|j| match j.cell {
            true => quote!(::patchit::RawRef),
            false => abi_of(&j.ty),
        })
        .collect();
    let native_ret: Type = if new_args.is_some() {
        syn::parse_quote!(::patchit::jni::objects::JObjectArray<'_>)
    } else {
        ret_ty.clone()
    };
    let ret_desc = desc_of(&native_ret);
    let ret_abi = abi_of(&native_ret);

    // Target method selector: names from `method`, the descriptor (or its
    // parameter part) inferred from the signature when that is possible.
    let method_names: Vec<LitStr> = if spec.methods.is_empty() {
        if kind == Kind::Overwrite {
            vec![LitStr::new(
                &lower_camel(&fn_name.to_string()),
                fn_name.span(),
            )]
        } else {
            return Err(syn::Error::new(spec.span, "`method = \"..\"` is required"));
        }
    } else {
        spec.methods.clone()
    };
    // As `Option<&[&str]>` / `Option<&str>`, built with `d` (run-time or
    // `const` descriptor expressions).
    let sel_for = |d: &dyn Fn(&Type) -> TokenStream| -> (TokenStream, TokenStream) {
        let value_descs: Vec<TokenStream> = values.iter().map(|&i| d(&ty_of(i))).collect();
        let ret_desc = d(&native_ret);
        match kind {
            Kind::Inject if !values.is_empty() => {
                let ret = match ci.map(|i| &roles[i]) {
                    Some(Role::Ci(_, Some(t))) => {
                        let d = d(t);
                        quote!(::core::option::Option::Some(#d))
                    }
                    Some(Role::Ci(_, None)) => quote!(::core::option::Option::Some("V")),
                    _ => quote!(::core::option::Option::None),
                };
                (
                    quote!(::core::option::Option::Some(&[#(#value_descs),*]as &[&'static str])),
                    ret,
                )
            }
            Kind::ModifyReturnValue if values.len() > 1 => {
                let rest = &value_descs[1..];
                let first = &value_descs[0];
                (
                    quote!(::core::option::Option::Some(&[#(#rest),*]as &[&'static str])),
                    quote!(::core::option::Option::Some(#first)),
                )
            }
            Kind::ModifyConstant | Kind::ModifyVariable if values.len() > 1 => {
                let rest = &value_descs[1..];
                (
                    quote!(::core::option::Option::Some(&[#(#rest),*]as &[&'static str])),
                    quote!(::core::option::Option::None),
                )
            }
            Kind::Overwrite => (
                quote!(::core::option::Option::Some(&[#(#value_descs),*]as &[&'static str])),
                quote!(::core::option::Option::Some(#ret_desc)),
            ),
            _ => (
                quote!(::core::option::Option::None),
                quote!(::core::option::Option::None),
            ),
        }
    };
    let (sel_params, sel_ret) = sel_for(&desc_of);
    let desc_const = |ty: &Type| {
        let ty = static_lifetimes(ty);
        quote!(<#ty as #p::JavaType>::DESC)
    };
    let (sel_params_c, sel_ret_c) = sel_for(&desc_const);

    // `method = ".."`: a name, optionally with a descriptor, in named
    // identifiers. The descriptor is remapped now; the name is resolved
    // against the targets' member tables in a `const` block (a compile
    // error if the targets have no such method) and per target when the
    // mixin is built.
    let self_static = static_lifetimes(self_ty);
    let mut selectors = Vec::new();
    for m in &method_names {
        let text = m.value();
        let qualified = text.contains('*') || {
            let head = &text[..text.find(['(', ':']).unwrap_or(text.len())];
            head.contains(['.', '/', ';'])
        };
        if qualified || text.contains(':') {
            let t = crate::remap::member_ref(&text).map_err(|e| syn::Error::new(m.span(), e))?;
            selectors.push(quote! {
                __inj = __inj.method(#p::selector(#t, #sel_params, #sel_ret)?);
            });
            continue;
        }
        let (name, desc) = match text.find('(') {
            Some(i) => (&text[..i], Some(&text[i..])),
            None => (text.as_str(), None),
        };
        let desc = match desc {
            Some(d) => {
                let d = crate::remap::desc(d).map_err(|e| syn::Error::new(m.span(), e))?;
                quote!(::core::option::Option::Some(#d))
            }
            None => quote!(::core::option::Option::None),
        };
        let check = quote_spanned! {m.span()=>
            const {
                #p::check_method(
                    <#self_static>::__PATCHIT_TARGETS, #name, #sel_params_c, #sel_ret_c, #desc,
                )
            };
        };
        selectors.push(quote! {
            #check
            for __n in #p::method_refs(
                <#self_infer>::__PATCHIT_TARGETS, #name, #sel_params, #sel_ret, #desc,
            ) {
                __inj = __inj.method(#p::selector_with(__n, #desc, #sel_params, #sel_ret)?);
            }
        });
    }

    // Injector.
    let has_this = this.is_some();
    let has_args = |n: usize| values.len() > n;
    let injector = match kind {
        Kind::Inject => {
            let args = has_args(0);
            let mut t =
                quote!(#p::injectors::Inject::new(__h).with_this(#has_this).with_args(#args));
            if spec.cancellable {
                t = quote!(#t.cancellable());
            }
            if ci.is_some() {
                t = quote!(#t.callback_info());
            }
            t
        }
        Kind::ModifyReturnValue => {
            let args = has_args(1);
            quote!(#p::injectors::ModifyReturnValue::new(__h).with_this(#has_this).with_args(#args))
        }
        Kind::ModifyConstant => {
            let args = has_args(1);
            quote!(#p::injectors::ModifyConstant::new(__h).with_this(#has_this).with_args(#args))
        }
        Kind::Redirect => quote!(#p::injectors::Redirect::new(__h).with_this(#has_this)),
        Kind::ModifyExpressionValue => {
            let args = has_args(1);
            quote!(#p::injectors::ModifyExpressionValue::new(__h).with_this(#has_this).with_args(#args))
        }
        Kind::WrapWithCondition => {
            let n = values.len();
            quote!(#p::injectors::WrapWithCondition::new(__h).with_this(#has_this).values(#n))
        }
        Kind::ModifyVariable => {
            let args = has_args(1);
            quote!(
                #p::injectors::ModifyVariable::new(__h, __local.clone())
                    .with_this(#has_this)
                    .with_args(#args)
            )
        }
        Kind::ModifyArgs => {
            let n = values.len();
            let k = new_args.as_ref().map_or(0, Vec::len);
            quote!(
                #p::injectors::ModifyArgs::new(__h).with_this(#has_this).values(#n).returns(#k)
            )
        }
        Kind::ModifyReceiver => {
            let n = values.len();
            quote!(#p::injectors::ModifyReceiver::new(__h).with_this(#has_this).values(#n))
        }
        Kind::WrapOperation => {
            quote!(#p::injectors::WrapOperation::new(__h).with_this(#has_this))
        }
        Kind::ModifyArg => {
            let index = spec
                .index
                .as_ref()
                .ok_or_else(|| syn::Error::new(spec.span, "#[modify_arg] needs `index = N`"))?;
            let mut t = quote!(#p::injectors::ModifyArg::new(__h, #index));
            if values.len() > 1 {
                t = quote!(#t.all_args());
            }
            t
        }
        Kind::Overwrite => quote!(#p::injectors::Overwrite::new(__h)),
    };

    // Points.
    let mut ats = spec.at.clone();
    if ats.is_empty() {
        match kind {
            Kind::Inject | Kind::Overwrite => ats.push(at::named("head")),
            Kind::ModifyReturnValue => ats.push(at::named("return")),
            _ => {
                return Err(syn::Error::new(
                    spec.span,
                    format!("#[{}] needs `at = ..`", kind.name()),
                ));
            }
        }
    }
    // `this` does not exist yet at the head of a constructor.
    if has_this && method_names.iter().any(|m| m.value().starts_with("<init>")) {
        if let Some(a) = ats.iter().find(|a| a.name == "head") {
            return Err(syn::Error::new(
                a.name.span(),
                "a handler at the head of a constructor cannot take the instance: it is \
                 created by super(..); use `at = ctor_head`, or drop `self`",
            ));
        }
    }
    let mut at_specs = Vec::new();
    for a in &ats {
        let mut s = a.to_spec(&p)?;
        if let Some((from, to)) = &spec.slice {
            let from = match from {
                Some(a) => {
                    let s = a.to_spec(&p)?;
                    quote!(::core::option::Option::Some(#s))
                }
                None => quote!(::core::option::Option::None),
            };
            let to = match to {
                Some(a) => {
                    let s = a.to_spec(&p)?;
                    quote!(::core::option::Option::Some(#s))
                }
                None => quote!(::core::option::Option::None),
            };
            s = quote!(#s.slice(#from, #to));
        }
        at_specs.push(s);
    }
    let mut extra = Vec::new();
    for (name, e) in [
        ("require", &spec.require),
        ("expect", &spec.expect),
        ("allow", &spec.allow),
        ("order", &spec.order),
    ] {
        if let Some(e) = e {
            let m = Ident::new(name, Span::call_site());
            extra.push(quote!(.#m(#e)));
        }
    }

    let fn_name_str = fn_name.to_string();
    // `Operation<R>` must return what the handler returns.
    let op_check = match op.map(|i| &roles[i]) {
        Some(Role::Op(_, r, _)) => {
            let r_desc = desc_of(r);
            quote! {
                if #r_desc != #ret_desc {
                    return ::core::result::Result::Err(::patchit::Error::msg(format!(
                        "handler {}: Operation<{}> but returns {}",
                        __id, #r_desc, #ret_desc,
                    )));
                }
            }
        }
        _ => quote!(),
    };
    // The new arguments must have the types of the old ones.
    let args_check = match &new_args {
        Some(new) => {
            let new: Vec<_> = new.iter().map(&desc_of).collect();
            let old: Vec<_> = values[..new.len()]
                .iter()
                .map(|&i| desc_of(&ty_of(i)))
                .collect();
            quote! {
                const {
                    #(
                        ::core::assert!(
                            #p::const_eq(#new, #old),
                            "a #[modify_args] handler returns the types of the arguments it takes",
                        );
                    )*
                }
            }
        }
        None => quote!(),
    };
    // The variable of #[modify_variable].
    let (local, at_fn) = if kind == Kind::ModifyVariable {
        let sel = spec.local.selector(&desc_of(&ret_ty));
        (
            quote!(let __local = #sel;),
            quote!(|__b: &::patchit::MixinBuilder<'_>, __s| __b.at_variable(&__s, &__local)),
        )
    } else {
        (
            quote!(),
            quote!(|__b: &::patchit::MixinBuilder<'_>, __s| __b.at(&__s)),
        )
    };
    let captures: Vec<_> = locals
        .iter()
        .map(|(i, l)| {
            let sel = l.selector(&desc_of(&ty_of(*i)));
            match &roles[*i] {
                Role::LocalMut(..) => quote!(#sel.mutable()),
                _ => sel,
            }
        })
        .collect();
    let build = quote! {
        {
            let __id = concat!(module_path!(), "::", #struct_name, "::", #fn_name_str);
            #op_check
            #args_check
            #local
            let __at = #at_fn;
            let __desc = #p::desc(&[#(#jni_descs),*], #ret_desc);
            // Safety: the trampoline implements a static native method with
            // parameters `jni_descs` and return `ret_desc`; it is
            // instantiated with exactly their C types.
            let __h = unsafe {
                __b.native(
                    __id,
                    __desc,
                    <#self_infer>::#tramp::<#(#jni_abis,)* #ret_abi> as *mut ::core::ffi::c_void,
                )
            };
            let mut __inj = #p::Injection::new(#fn_name_str, #injector) #(#extra)*;
            #(#selectors)*
            #(
                __inj = __inj.local(#captures);
            )*
            #(
                __inj = __inj.at(__at(__b, #at_specs)?);
            )*
            __b.inject(__inj);
        }
    };
    Ok(Generated { trampoline, build })
}

pub fn expand_impl(mut item: ItemImpl) -> syn::Result<TokenStream> {
    if item.trait_.is_some() {
        return Err(syn::Error::new_spanned(
            &item,
            "#[mixin_impl] goes on an inherent impl block",
        ));
    }
    // `impl PlayerMixin` -> `impl<'local> PlayerMixin<'local>`: the mixin
    // struct carries the frame lifetime, which handlers share.
    let mut impl_local = false;
    if item.generics.params.is_empty() {
        if let Type::Path(tp) = &mut *item.self_ty {
            if let Some(seg) = tp.path.segments.last_mut() {
                if seg.arguments.is_empty() {
                    seg.arguments = PathArguments::AngleBracketed(syn::parse_quote!(<'local>));
                    item.generics.params.push(syn::parse_quote!('local));
                    impl_local = true;
                }
            }
        }
    }
    let self_ty = (*item.self_ty).clone();
    let struct_name = match &self_ty {
        Type::Path(tp) => tp
            .path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default(),
        _ => String::new(),
    };
    let mut tramps = Vec::new();
    let mut builds = Vec::new();
    let mut errors: Option<syn::Error> = None;
    for it in &mut item.items {
        let ImplItem::Fn(f) = it else { continue };
        let mut found = None;
        let mut keep = Vec::new();
        for a in f.attrs.drain(..) {
            match Kind::from_attr(&a) {
                Some(k) if found.is_none() => found = Some((k, a)),
                Some(_) => {
                    let e = syn::Error::new_spanned(&a, "a handler has one injector attribute");
                    match &mut errors {
                        Some(es) => es.combine(e),
                        None => errors = Some(e),
                    }
                }
                None => keep.push(a),
            }
        }
        f.attrs = keep;
        let Some((kind, attr)) = found else { continue };
        // The target decides how many parameters there are.
        f.attrs
            .push(syn::parse_quote!(#[allow(clippy::too_many_arguments)]));
        let res = parse_spec(kind, &attr)
            .and_then(|spec| expand_handler(&self_ty, &struct_name, impl_local, f, spec));
        match res {
            Ok(g) => {
                tramps.push(g.trampoline);
                builds.push(g.build);
            }
            Err(e) => match &mut errors {
                Some(es) => es.combine(e),
                None => errors = Some(e),
            },
        }
    }
    if let Some(e) = errors {
        return Err(e);
    }
    let (impl_g, _, where_g) = item.generics.split_for_impl();
    // Registration for `Mixins::add_all` (not for generic mixins: which
    // instances would be meant?).
    let register = if item.generics.type_params().next().is_none()
        && item.generics.const_params().next().is_none()
    {
        quote! {
            const _: () = {
                fn __name #impl_g () -> &'static str #where_g {
                    <#self_ty as ::patchit::MixinHeader>::NAME
                }
                fn __priority #impl_g () -> i32 #where_g {
                    <#self_ty as ::patchit::MixinHeader>::PRIORITY
                }
                fn __add #impl_g (__m: &mut ::patchit::Mixins) -> ::patchit::Result<()> #where_g {
                    __m.add::<#self_ty>()?;
                    ::core::result::Result::Ok(())
                }
                ::patchit::__private::inventory::submit! {
                    ::patchit::MixinEntry { name: __name, priority: __priority, add: __add }
                }
            };
        }
    } else {
        quote! {}
    };
    Ok(quote! {
        #register

        #item

        impl #impl_g #self_ty #where_g {
            #(#tramps)*
        }

        impl #impl_g ::patchit::Mixin for #self_ty #where_g {
            fn build(__b: &mut ::patchit::MixinBuilder<'_>) -> ::patchit::Result<()> {
                #(#builds)*
                ::core::result::Result::Ok(())
            }
        }
    })
}
