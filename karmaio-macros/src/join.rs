//! Expansion of `karmaio::join!` and `karmaio::try_join!`.
//!
//! Each future gets its own pinned slot on the stack, so the expansion needs no
//! unsafe pin projection into a tuple. Unless `biased;` is given, the branch
//! polled first rotates on every poll so one busy future cannot starve the
//! others.

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote, quote_spanned};
use syn::{
    Expr, Token,
    parse::{Parse, ParseStream},
    punctuated::Punctuated,
};

use crate::support::{CrateInput, kw};

struct JoinInput {
    biased: bool,
    futures: Vec<Expr>,
}

impl Parse for JoinInput {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let biased = input.peek(kw::biased) && input.peek2(Token![;]);
        if biased {
            input.parse::<kw::biased>()?;
            input.parse::<Token![;]>()?;
        }
        let futures = Punctuated::<Expr, Token![,]>::parse_terminated(input)?;
        Ok(Self {
            biased,
            futures: futures.into_iter().collect(),
        })
    }
}

/// Expands `join!` (`fallible == false`) or `try_join!` (`fallible == true`).
pub(crate) fn expand(input: proc_macro::TokenStream, fallible: bool) -> syn::Result<TokenStream> {
    let CrateInput { krate, rest } = syn::parse(input)?;
    let JoinInput { biased, futures } = syn::parse2(rest)?;
    let site = Span::mixed_site();

    if futures.is_empty() {
        return Ok(if fallible {
            quote_spanned!(site=> ::core::result::Result::<(), _>::Ok(()))
        } else {
            quote!(())
        });
    }

    let count = futures.len() as u32;
    let slots: Vec<_> = (0..futures.len())
        .map(|i| format_ident!("__f{}", i, span = site))
        .collect();
    let indices = 0..count;

    let poll_slot = slots.iter().map(|slot| {
        if fallible {
            quote_spanned! {site=>
                if #slot.as_mut().poll_done(__cx).is_pending() {
                    __pending = true;
                } else if let ::core::option::Option::Some(__error) = #slot.as_mut().take_err() {
                    return ::core::task::Poll::Ready(::core::result::Result::Err(__error));
                }
            }
        } else {
            quote_spanned! {site=>
                if #slot.as_mut().poll_done(__cx).is_pending() {
                    __pending = true;
                }
            }
        }
    });

    let output = if fallible {
        quote_spanned!(site=> ::core::result::Result::Ok((#(#slots.as_mut().take_ok(),)*)))
    } else {
        quote_spanned!(site=> (#(#slots.as_mut().take_output(),)*))
    };

    let rotation = (!biased).then(|| quote_spanned!(site=> let mut __next: u32 = 0;));
    let start = if biased {
        quote_spanned!(site=> 0)
    } else {
        quote_spanned! {site=> {
            let __start = __next;
            __next = if __start + 1 == #count { 0 } else { __start + 1 };
            __start
        }}
    };

    Ok(quote_spanned! {site=> {
        #(
            let mut #slots = ::core::pin::pin!(#krate::__private::MaybeDone::new(#futures));
        )*
        #rotation
        ::core::future::poll_fn(|__cx| {
            let __start: u32 = #start;
            let mut __pending = false;
            for __i in 0..#count {
                let __branch = __start + __i;
                match if __branch >= #count { __branch - #count } else { __branch } {
                    #( #indices => { #poll_slot } )*
                    _ => ::core::unreachable!(),
                }
            }
            if __pending {
                ::core::task::Poll::Pending
            } else {
                ::core::task::Poll::Ready(#output)
            }
        })
        .await
    }})
}
