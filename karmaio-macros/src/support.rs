//! Parsing shared by the function-like macros.

use proc_macro2::{TokenStream, TokenTree};
use syn::parse::{Parse, ParseStream};

pub(crate) mod kw {
    syn::custom_keyword!(biased);
}

/// Input of a function-like macro forwarded by a `macro_rules!` wrapper in
/// `karmaio`: the wrapper's `$crate`, a `;`, then the user's tokens.
///
/// Forwarding `$crate` keeps the expansion working when `karmaio` is renamed
/// in `Cargo.toml`.
pub(crate) struct CrateInput {
    pub(crate) krate: TokenStream,
    pub(crate) rest: TokenStream,
}

impl Parse for CrateInput {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut krate = TokenStream::new();
        loop {
            if input.peek(syn::Token![;]) {
                input.parse::<syn::Token![;]>()?;
                break;
            }
            krate.extend([input.parse::<TokenTree>()?]);
        }
        Ok(Self {
            krate,
            rest: input.parse()?,
        })
    }
}
