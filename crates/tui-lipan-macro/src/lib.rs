use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse_macro_input;

mod child_block;
mod rsx_ast;
mod rsx_expand;
mod ui_ast;
mod ui_expand;

use crate::rsx_ast::RsxInput;
use crate::ui_ast::UiInput;

#[proc_macro]
pub fn rsx(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as RsxInput);
    let lipan = lipan_crate_path();
    input.expand(&lipan).into()
}

/// Autocomplete-friendly alternative to [`rsx!`].
///
/// Uses standard Rust builder chains with `=> { children }` sugar:
///
/// ```ignore
/// ui! {
///     Frame::new().title("Panel").border(true) => {
///         Text::new("Hello"),
///         Button::new("Click").on_click(handler),
///     }
/// }
/// ```
///
/// Everything before `=>` is a normal Rust expression (full autocomplete).
/// `=> { child1, child2, ... }` adds children through the parent type's
/// `UiChildren` implementation.
#[proc_macro]
pub fn ui(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as UiInput);
    let lipan = lipan_crate_path();
    input.expand(&lipan).into()
}

// A forwarded `$crate` is a single hygienic token. Keep it intact, including
// when another library re-exports the UI macros for its own users.
fn forwarded(input: TokenStream) -> (TokenStream2, TokenStream) {
    let mut tokens = input.into_iter();
    let path: TokenStream = tokens.next().into_iter().collect();
    (path.into(), tokens.collect())
}

#[doc(hidden)]
#[proc_macro]
pub fn __expand_ui(input: TokenStream) -> TokenStream {
    let (lipan, body) = forwarded(input);
    parse_macro_input!(body as UiInput).expand(&lipan).into()
}

#[doc(hidden)]
#[proc_macro]
pub fn __expand_rsx(input: TokenStream) -> TokenStream {
    let (lipan, body) = forwarded(input);
    parse_macro_input!(body as RsxInput).expand(&lipan).into()
}

fn lipan_crate_path() -> TokenStream2 {
    #[cfg(feature = "standalone")]
    if let Ok(proc_macro_crate::FoundCrate::Name(name)) = proc_macro_crate::crate_name("tui-lipan")
    {
        let ident = syn::Ident::new(&name, proc_macro2::Span::call_site());
        return quote!(::#ident);
    }
    quote!(::tui_lipan)
}
