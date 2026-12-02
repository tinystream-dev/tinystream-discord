// SPDX-License-Identifier: MPL-2.0

//! The macros of tinysdk-discord. Use them through the `tinysdk_discord` crate.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::{
    Error, Expr, ExprLit, FnArg, GenericArgument, ItemFn, Lit, Meta, Pat, PathArguments, Result, Token, Type,
    parse_macro_input,
};

/// Makes a slash command from an `async fn`, for [`Bot::command`].
///
/// Its first parameter is `ctx: &Context<YourExtension>`, and the others are the command's
/// options, each described with `#[description = "…"]`. The function's doc comment describes the
/// command, and its name names it.
///
/// ```ignore
/// /// Asks for a show or movie.
/// #[command]
/// async fn request(
///     ctx: &Context<Discord>,
///     #[description = "What it's called"]
///     #[autocomplete = titles]
///     title: String,
/// ) -> Result<()> {
///     ctx.reply_private(format!("Asked for {title}")).await
/// }
/// ```
///
/// Options can have `#[autocomplete = function]`, an `async fn(&Autocomplete<YourExtension>, &str)`
/// that gives up to 25 suggestions for what's typed so far, and `#[min = 1]` and `#[max = 10]`:
/// bounds for numbers, or lengths for text. `#[command(name = "…")]` names the command
/// otherwise.
///
/// [`Bot::command`]: https://docs.rs/tinysdk-discord/latest/tinysdk_discord/struct.Bot.html#method.command
#[proc_macro_attribute]
pub fn command(attr: TokenStream, item: TokenStream) -> TokenStream {
    let attr = parse_macro_input!(attr with Punctuated::<Meta, Token![,]>::parse_terminated);
    let item = parse_macro_input!(item as ItemFn);
    expand(attr, item).unwrap_or_else(Error::into_compile_error).into()
}

fn string(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) => Some(s.value()),
        _ => None,
    }
}

/// The doc comment, joined into one line.
fn doc(attrs: &[syn::Attribute]) -> String {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            Meta::NameValue(nv) => string(&nv.value).map(|s| s.trim().to_string()),
            _ => None,
        })
        .collect();
    lines.join(" ").trim().to_string()
}

/// `X`, from `&Context<X>`.
fn data_type(ty: &Type) -> Option<&Type> {
    let Type::Reference(reference) = ty else { return None };
    let Type::Path(path) = &*reference.elem else { return None };
    let last = path.path.segments.last()?;
    if last.ident != "Context" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &last.arguments else { return None };
    args.args.iter().find_map(|a| match a {
        GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

struct Option_ {
    ident: syn::Ident,
    name: String,
    ty: Type,
    description: String,
    autocomplete: Option<syn::Path>,
    min: Option<Expr>,
    max: Option<Expr>,
}

fn expand(attr: Punctuated<Meta, Token![,]>, mut item: ItemFn) -> Result<Tokens> {
    if item.sig.asyncness.is_none() {
        return Err(Error::new(item.sig.fn_token.span, "#[command] goes on an `async fn`"));
    }

    let mut name = item.sig.ident.to_string().trim_start_matches("r#").to_string();
    let mut description = doc(&item.attrs);
    for meta in &attr {
        let Meta::NameValue(nv) = meta else { return Err(Error::new(meta.span(), "commands take `name = \"…\"`")) };
        let value = string(&nv.value).ok_or_else(|| Error::new(nv.value.span(), "write it in quotes"))?;
        if nv.path.is_ident("name") {
            name = value;
        } else if nv.path.is_ident("description") {
            description = value;
        } else {
            return Err(Error::new(nv.path.span(), "commands take `name` and `description`"));
        }
    }
    if description.is_empty() {
        return Err(Error::new(item.sig.ident.span(), "describe the command in a doc comment; Discord shows it"));
    }
    if name.len() > 32 || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') {
        return Err(Error::new(
            item.sig.ident.span(),
            "Discord's command names are up to 32 lowercase letters, digits, `-` and `_`",
        ));
    }

    let inputs_span = item.sig.inputs.span();
    let mut inputs = item.sig.inputs.iter_mut();
    let data = match inputs.next() {
        Some(FnArg::Typed(first)) => data_type(&first.ty).cloned(),
        _ => None,
    };
    let data = data.ok_or_else(|| Error::new(inputs_span, "the first parameter is `ctx: &Context<YourExtension>`"))?;

    let mut options = Vec::new();
    for input in inputs {
        let FnArg::Typed(param) = input else { return Err(Error::new(input.span(), "commands don't take `self`")) };
        let Pat::Ident(pat) = &*param.pat else { return Err(Error::new(param.pat.span(), "name each option plainly")) };
        let ident = pat.ident.clone();
        let mut option = Option_ {
            name: ident.to_string().trim_start_matches("r#").to_string(),
            ident,
            ty: (*param.ty).clone(),
            description: String::new(),
            autocomplete: None,
            min: None,
            max: None,
        };

        let mut kept = Vec::new();
        for attr in std::mem::take(&mut param.attrs) {
            let Meta::NameValue(nv) = &attr.meta else {
                kept.push(attr);
                continue;
            };
            if nv.path.is_ident("description") {
                option.description =
                    string(&nv.value).ok_or_else(|| Error::new(nv.value.span(), "write it in quotes"))?;
            } else if nv.path.is_ident("autocomplete") {
                let Expr::Path(path) = &nv.value else {
                    return Err(Error::new(nv.value.span(), "name the function, like `autocomplete = titles`"));
                };
                option.autocomplete = Some(path.path.clone());
            } else if nv.path.is_ident("min") {
                option.min = Some(nv.value.clone());
            } else if nv.path.is_ident("max") {
                option.max = Some(nv.value.clone());
            } else {
                kept.push(attr);
            }
        }
        param.attrs = kept;
        if option.description.is_empty() {
            return Err(Error::new(
                option.ident.span(),
                "describe the option with `#[description = \"…\"]`; Discord shows it",
            ));
        }
        options.push(option);
    }

    let params = options.iter().map(|o| {
        let (ty, name, description) = (&o.ty, &o.name, &o.description);
        let autocomplete = o.autocomplete.is_some();
        let bound = |b: &Option<Expr>| match b {
            Some(e) => quote!(::std::option::Option::Some((#e) as f64)),
            None => quote!(::std::option::Option::None),
        };
        let (min, max) = (bound(&o.min), bound(&o.max));
        quote! {
            ::tinysdk_discord::Param::of::<#ty>(#name, #description).autocomplete(#autocomplete).min(#min).max(#max)
        }
    });
    let reads = options.iter().map(|o| {
        let (ident, ty, name) = (&o.ident, &o.ty, &o.name);
        quote!(let #ident: #ty = __ctx.option::<#ty>(#name)?;)
    });
    let idents: Vec<_> = options.iter().map(|o| &o.ident).collect();

    let completing: Vec<Tokens> = options
        .iter()
        .filter_map(|o| {
            let (name, path) = (&o.name, o.autocomplete.as_ref()?);
            Some(quote! {
                #name => ::std::result::Result::Ok(
                    ::std::iter::IntoIterator::into_iter(#path(&__ac, &__typed).await?)
                        .map(::std::convert::Into::into)
                        .collect(),
                ),
            })
        })
        .collect();
    let autocomplete = if completing.is_empty() {
        quote!(::std::option::Option::None)
    } else {
        quote! {
            ::std::option::Option::Some(|__ac| ::std::boxed::Box::pin(async move {
                let (__name, __typed) = __ac.focused();
                match __name.as_str() {
                    #(#completing)*
                    _ => ::std::result::Result::Ok(::std::vec::Vec::new()),
                }
            }))
        }
    };

    let vis = &item.vis;
    let ident = &item.sig.ident;
    let docs: Vec<_> = item.attrs.iter().filter(|a| a.path().is_ident("doc")).collect();
    let others: Vec<_> = item.attrs.iter().filter(|a| !a.path().is_ident("doc")).collect();
    let inner = format_ident!("__command");
    let mut sig = item.sig.clone();
    sig.ident = inner.clone();
    let block = &item.block;

    Ok(quote! {
        #(#docs)*
        #vis fn #ident() -> ::tinysdk_discord::Command<#data> {
            #(#others)*
            #sig #block

            ::tinysdk_discord::Command {
                name: #name,
                description: ::std::string::String::from(#description),
                params: ::std::vec![#(#params),*],
                run: |__ctx| ::std::boxed::Box::pin(async move {
                    #(#reads)*
                    #inner(&__ctx, #(#idents),*).await
                }),
                autocomplete: #autocomplete,
            }
        }
    })
}
