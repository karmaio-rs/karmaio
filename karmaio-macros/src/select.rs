//! Expansion of `karmaio::select!`.
//!
//! Every branch gets its own pinned future and output slot on the stack. One
//! `poll_fn` polls the enabled branches, starting from a random one unless
//! `biased;` is given, and reports the index of the first branch whose output
//! matches its pattern. The handler then runs outside the poll, so `return`,
//! `break`, `continue` and `?` in handlers act on the enclosing function or
//! loop.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote_spanned};
use syn::{
    Expr, Pat, Token,
    parse::{Parse, ParseStream},
};

use crate::support::{CrateInput, kw};

/// Branch masks are `u64`s.
const MAX_BRANCHES: usize = 64;

struct Branch {
    pat: Pat,
    future: Expr,
    guard: Option<Expr>,
    handler: Expr,
}

struct SelectInput {
    biased: bool,
    branches: Vec<Branch>,
    otherwise: Option<Expr>,
}

impl Parse for SelectInput {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let biased = input.peek(kw::biased) && input.peek2(Token![;]);
        if biased {
            input.parse::<kw::biased>()?;
            input.parse::<Token![;]>()?;
        }

        let mut branches = Vec::new();
        let mut otherwise = None;
        while !input.is_empty() {
            if input.peek(Token![else]) {
                let token = input.parse::<Token![else]>()?;
                if otherwise.is_some() {
                    return Err(syn::Error::new_spanned(
                        token,
                        "`select!` takes at most one `else` branch",
                    ));
                }
                input.parse::<Token![=>]>()?;
                otherwise = Some(parse_handler(input)?);
                continue;
            }

            let pat = Pat::parse_multi_with_leading_vert(input)?;
            input.parse::<Token![=]>()?;
            let future = input.parse()?;
            let guard = if input.peek(Token![,]) && input.peek2(Token![if]) {
                input.parse::<Token![,]>()?;
                input.parse::<Token![if]>()?;
                Some(input.parse()?)
            } else {
                None
            };
            input.parse::<Token![=>]>()?;
            let handler = parse_handler(input)?;
            branches.push(Branch {
                pat,
                future,
                guard,
                handler,
            });
        }

        if branches.is_empty() {
            return Err(input.error("`select!` needs at least one `pattern = future => handler` branch"));
        }
        if branches.len() > MAX_BRANCHES {
            return Err(input.error(format!("`select!` supports at most {MAX_BRANCHES} branches")));
        }
        Ok(Self {
            biased,
            branches,
            otherwise,
        })
    }
}

/// Parses a handler and its trailing comma, which a block-like handler may
/// leave out, as in a `match` arm.
fn parse_handler(input: ParseStream) -> syn::Result<Expr> {
    let handler: Expr = input.parse()?;
    if input.peek(Token![,]) {
        input.parse::<Token![,]>()?;
    } else if !input.is_empty() && !is_block_like(&handler) {
        return Err(input.error("expected `,` after a `select!` handler"));
    }
    Ok(handler)
}

fn is_block_like(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Block(_)
            | Expr::If(_)
            | Expr::Match(_)
            | Expr::Loop(_)
            | Expr::While(_)
            | Expr::ForLoop(_)
            | Expr::Unsafe(_)
            | Expr::Const(_)
            | Expr::TryBlock(_)
    )
}

/// Removes `ref` and `mut` from bindings, so the pattern can test an output
/// through a shared reference without moving out of it.
fn clean_pattern(pat: &mut Pat) {
    match pat {
        Pat::Ident(ident) => {
            ident.by_ref = None;
            ident.mutability = None;
            if let Some((_, pat)) = &mut ident.subpat {
                clean_pattern(pat);
            }
        }
        Pat::Or(or) => or.cases.iter_mut().for_each(clean_pattern),
        Pat::Slice(slice) => slice.elems.iter_mut().for_each(clean_pattern),
        Pat::Tuple(tuple) => tuple.elems.iter_mut().for_each(clean_pattern),
        Pat::TupleStruct(tuple) => tuple.elems.iter_mut().for_each(clean_pattern),
        Pat::Struct(fields) => fields.fields.iter_mut().for_each(|field| clean_pattern(&mut field.pat)),
        Pat::Reference(reference) => {
            reference.mutability = None;
            clean_pattern(&mut reference.pat);
        }
        Pat::Paren(paren) => clean_pattern(&mut paren.pat),
        Pat::Type(typed) => clean_pattern(&mut typed.pat),
        _ => {}
    }
}

pub(crate) fn expand(input: proc_macro::TokenStream) -> syn::Result<TokenStream> {
    let CrateInput { krate, rest } = syn::parse(input)?;
    let SelectInput {
        biased,
        branches,
        otherwise,
    } = syn::parse2(rest)?;
    let site = Span::mixed_site();
    let count = branches.len() as u32;

    let mut setup = TokenStream::new();
    let mut polls = TokenStream::new();
    let mut handlers = TokenStream::new();
    for (index, branch) in branches.into_iter().enumerate() {
        let Branch {
            pat,
            future,
            guard,
            handler,
        } = branch;
        let bit = quote_spanned!(site=> (1u64 << #index));
        let index = index as u32;
        let slot = format_ident!("__f{}", index, span = site);
        let output = format_ident!("__o{}", index, span = site);
        let mut test = pat.clone();
        clean_pattern(&mut test);

        // A guard runs before its future expression, which is evaluated even
        // when the branch is disabled.
        if let Some(guard) = guard {
            setup.extend(quote_spanned! {site=>
                if !(#guard) {
                    __disabled |= #bit;
                }
            });
        }
        setup.extend(quote_spanned! {site=>
            let mut #slot = ::core::pin::pin!(::core::future::IntoFuture::into_future(#future));
            let mut #output = ::core::option::Option::None;
        });

        polls.extend(quote_spanned! {site=>
            #index => {
                let __out = match ::core::future::Future::poll(#slot.as_mut(), __cx) {
                    ::core::task::Poll::Ready(__out) => __out,
                    ::core::task::Poll::Pending => {
                        __pending = true;
                        continue;
                    }
                };
                // A completed future is never polled again.
                __disabled |= #bit;
                #[allow(unused_variables, unreachable_patterns)]
                match &__out {
                    #test => {}
                    _ => continue,
                }
                #output = ::core::option::Option::Some(__out);
                return ::core::task::Poll::Ready(#index);
            }
        });

        handlers.extend(quote_spanned! {site=>
            #index => match #output {
                ::core::option::Option::Some(#pat) => #handler,
                _ => ::core::unreachable!(),
            },
        });
    }

    let start = if biased {
        quote_spanned!(site=> 0)
    } else {
        quote_spanned!(site=> #krate::__private::random_below(#count))
    };
    let otherwise = otherwise.unwrap_or_else(|| {
        syn::parse_quote_spanned! {site=>
            ::core::panic!("all `select!` branches are disabled and there is no `else` branch")
        }
    });

    Ok(quote_spanned! {site=> {
        #[allow(unused_mut)]
        let mut __disabled: u64 = 0;
        #setup
        let __branch: u32 = ::core::future::poll_fn(|__cx| {
            #krate::__private::ready!(#krate::__private::poll_budget(__cx));
            let __start: u32 = #start;
            let mut __pending = false;
            for __i in 0..#count {
                let __branch = __start + __i;
                let __branch = if __branch >= #count { __branch - #count } else { __branch };
                if __disabled & (1u64 << __branch) != 0 {
                    continue;
                }
                match __branch {
                    #polls
                    _ => {}
                }
            }
            if __pending {
                ::core::task::Poll::Pending
            } else {
                ::core::task::Poll::Ready(u32::MAX)
            }
        })
        .await;
        match __branch {
            #handlers
            _ => #otherwise,
        }
    }})
}
