use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{Expr, Ident, Result};

use crate::child_block::ChildBlock;
use crate::rsx_ast::{Child, Entry, IfChild, Node, NodeOrExpr, RsxInput};

impl RsxInput {
    pub(crate) fn expand(self, lipan: &TokenStream2) -> TokenStream2 {
        let root = self.root.expand_value(lipan);
        quote! { ::core::convert::Into::<#lipan::Element>::into(#root) }
    }
}

impl NodeOrExpr {
    fn expand_value(&self, lipan: &TokenStream2) -> TokenStream2 {
        match self {
            Self::Node(node) => node.expand_value(lipan),
            Self::Expr(expr) => quote! { #expr },
        }
    }
}

impl Node {
    fn type_name(&self) -> String {
        self.path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
            .unwrap_or_default()
    }

    fn expand_value(&self, lipan: &TokenStream2) -> TokenStream2 {
        match self.expand_value_impl(lipan) {
            Ok(tokens) => tokens,
            Err(err) => err.to_compile_error(),
        }
    }

    fn expand_value_impl(&self, lipan: &TokenStream2) -> Result<TokenStream2> {
        let ty = self.type_name();
        let constructor_key = CONSTRUCTOR_KEYS
            .iter()
            .find_map(|&(widget, key)| (widget == ty).then_some(key));

        let mut constructor_arg = None;
        let mut finish_builder = None;
        let mut key_expr: Option<(Ident, Expr)> = None;
        let mut constraint_exprs: Vec<(Ident, Expr)> = Vec::new();

        let node_ident = format_ident!("__rsx_node", span = Span::mixed_site());
        let mut block = ChildBlock::new(lipan, &node_ident);
        let mut stmts = Vec::new();

        for entry in &self.entries {
            match entry {
                Entry::Prop(name, value) => {
                    let name_str = name.to_string();

                    // ListItem and TreeNode are not elements; their `key` is one of their own props.
                    if name_str == "key" && !KEY_OWNED_TYPES.contains(&ty.as_str()) {
                        let NodeOrExpr::Expr(expr) = value.as_ref() else {
                            return Err(syn::Error::new(
                                name.span(),
                                "`key:` must be a Rust expression",
                            ));
                        };
                        key_expr = Some((name.clone(), expr.as_ref().clone()));
                        continue;
                    }

                    if is_element_constraint(&name_str)
                        && !is_widget_owned_constraint(&ty, &name_str)
                    {
                        let NodeOrExpr::Expr(expr) = value.as_ref() else {
                            return Err(syn::Error::new(
                                name.span(),
                                format!("`{}:` must be a Rust expression", name_str),
                            ));
                        };
                        constraint_exprs.push((name.clone(), expr.as_ref().clone()));
                        continue;
                    }

                    let value = value.expand_value(lipan);
                    if constructor_key == Some(name_str.as_str()) && constructor_arg.is_none() {
                        constructor_arg = Some(value);
                    } else if name_str == "precision"
                        && matches!(ty.as_str(), "Slider" | "ProgressBar")
                    {
                        // This terminal builder returns Element. Apply it after widget
                        // properties, before Element constraints and the key.
                        finish_builder =
                            Some(quote! { let #node_ident = #node_ident.#name(#value); });
                    } else {
                        // A builder can change its type (e.g. Spinner::frames). Shadowing
                        // preserves the same left-to-right evaluation as a method chain.
                        stmts.push(quote! { let mut #node_ident = #node_ident.#name(#value); });
                    }
                }
                Entry::Child(child) => stmts.push(child.expand_apply(&mut block)),
            }
        }

        let path = &self.path;
        if let Some(key) = constructor_key
            && constructor_arg.is_none()
        {
            return Err(syn::Error::new_spanned(
                path,
                format!("`{ty}` requires `{key}: ...` property"),
            ));
        }

        let builder = if ty == "AccordionItem" {
            // The declared child replaces the constructor's initial content.
            quote! { #path::new(#constructor_arg, #lipan::prelude::Spacer::new()) }
        } else if DEFAULT_CONSTRUCTED_WIDGETS.contains(&ty.as_str()) {
            // Single-child wrappers whose `new(child)` takes the child start with a
            // placeholder that the declared child block replaces.
            quote! { #path::new(#lipan::prelude::Spacer::new()) }
        } else {
            quote! { #path::new(#constructor_arg) }
        };
        let finish = finish_node(lipan, &ty, &node_ident, key_expr, constraint_exprs)?;
        Ok(quote! {{
            let mut #node_ident = #builder;
            #(#stmts)*
            #finish_builder
            #finish
        }})
    }
}

fn finish_node(
    lipan: &TokenStream2,
    ty: &str,
    node: &Ident,
    key: Option<(Ident, Expr)>,
    constraints: Vec<(Ident, Expr)>,
) -> Result<TokenStream2> {
    if key.is_none() && constraints.is_empty() {
        return Ok(quote! { #node });
    }

    let mut chain = quote! { ::core::convert::Into::<#lipan::Element>::into(#node) };
    for (name, expr) in constraints {
        // The call is where the property is written, not where the macro is.
        let call = quote_spanned! { name.span()=> .#name(#expr) };
        chain = quote! { #chain #call };
    }

    if let Some((ident, expr)) = key {
        if matches!(ty, "Tab" | "DraggableTab" | "AccordionItem" | "GraphNode") {
            return Err(syn::Error::new(
                ident.span(),
                format!("`key:` is not supported for `{ty}`"),
            ));
        }
        chain = quote! { #chain.key(#expr) };
    }
    Ok(chain)
}

impl Child {
    fn expand_apply(&self, block: &mut ChildBlock<'_>) -> TokenStream2 {
        match self {
            Self::Node(node) => block.append(node.path.span(), node.expand_value(block.lipan)),
            Self::Expr(expr) => block.append(expr.span(), quote! { #expr }),
            Self::For(for_child) => {
                let pat = &for_child.pat;
                let expr = &for_child.expr;
                let body = block.nested(&for_child.body, Self::expand_apply);

                quote! {
                    for #pat in #expr {
                        #(#body)*
                    }
                }
            }
            Self::If(if_child) => expand_if_child(if_child, block),
        }
    }
}

fn expand_if_child(if_child: &IfChild, block: &ChildBlock<'_>) -> TokenStream2 {
    let cond = &if_child.cond;
    let then_body = block.nested(&if_child.then_body, Child::expand_apply);
    let else_clause = if_child.else_body.as_ref().map(|else_body| {
        let body = block.nested(else_body, Child::expand_apply);
        quote! { else { #(#body)* } }
    });

    quote! {
        if #cond {
            #(#then_body)*
        } #else_clause
    }
}

const ELEMENT_CONSTRAINTS: &[&str] = &[
    "min_width",
    "max_width",
    "min_height",
    "max_height",
    "automation_id",
    "focus_group",
];

fn is_element_constraint(name: &str) -> bool {
    ELEMENT_CONSTRAINTS.contains(&name)
}

// Widgets that define their own `Length`-typed builder methods with the same names as Element
// constraints. `ContextMenu::{min_width, max_width}` take `u16` popup widths, so `rsx!` leaves
// them as `Element` `Length` constraints for backwards compatibility.
// Keep this table in sync with `api.json` (guarded by `scripts/check-widget-api-parity.py`).
const WIDGET_OWNED_CONSTRAINTS: &[(&str, &str)] = &[
    ("Modal", "max_height"),
    ("Popover", "max_width"),
    ("SearchPalette", "max_height"),
    ("SearchPalette", "max_width"),
    ("Toast", "max_width"),
    ("Toast", "min_width"),
    ("Tooltip", "max_width"),
];

fn is_widget_owned_constraint(ty: &str, name: &str) -> bool {
    WIDGET_OWNED_CONSTRAINTS.contains(&(ty, name))
}

// Non-Element companion builders whose `key:` property calls their own `.key(...)` method.
const KEY_OWNED_TYPES: &[&str] = &["ListItem", "TreeNode"];

// Indexed Element widgets whose `new(child)` takes a child that rsx! supplies via a child block
//erty.
const DEFAULT_CONSTRUCTED_WIDGETS: &[&str] = &["Animated"];

const CONSTRUCTOR_KEYS: &[(&str, &str)] = &[
    ("AccordionItem", "title"),
    ("AsciiCanvas", "lines"),
    ("Badge", "content"),
    ("Button", "label"),
    ("Checkbox", "checked"),
    ("ContextMenu", "trigger"),
    ("ContextProvider", "value"),
    ("CustomWidget", "draw"),
    ("Divider", "orientation"),
    ("DocumentView", "value"),
    ("DraggableTab", "label"),
    ("Field", "label"),
    ("FileTree", "root"),
    ("Flowchart", "direction"),
    ("GraphNode", "label"),
    ("Heatmap", "data"),
    ("HexArea", "bytes"),
    ("Hyperlink", "label"),
    ("Image", "src"),
    ("Input", "value"),
    ("ListItem", "label"),
    ("NumberInput", "value"),
    ("PaginationBar", "state"),
    ("ProgressBar", "progress"),
    ("QrCode", "data"),
    ("Radio", "options"),
    ("SegmentedControl", "options"),
    ("Scrollbar", "target"),
    ("Slider", "value"),
    ("Sparkline", "data"),
    ("Splitter", "orientation"),
    ("Tab", "label"),
    ("Text", "content"),
    ("TextArea", "value"),
    ("ThemeProvider", "theme"),
    ("Toast", "content"),
    ("Tooltip", "content"),
    ("Tree", "root"),
    ("TreeNode", "item"),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use quote::quote;

    use super::CONSTRUCTOR_KEYS;
    use crate::rsx_ast::RsxInput;

    #[test]
    fn documented_constructor_keys_match_expansion() {
        let docs = include_str!("../../../docs/macros.md");
        let documented: BTreeSet<_> = docs
            .lines()
            .skip_while(|line| *line != "### Constructor Keys")
            .skip(1)
            .take_while(|line| !line.starts_with("### "))
            .filter_map(|line| {
                let mut cells = line.strip_prefix("| `")?.split("` | `");
                Some((cells.next()?, cells.next()?))
            })
            .collect();
        let implemented = CONSTRUCTOR_KEYS.iter().copied().collect();
        assert_eq!(documented, implemented);
        assert_eq!(documented.len(), CONSTRUCTOR_KEYS.len());
    }

    #[test]
    fn leaf_known_nodes_in_prop_values_expand_as_nodes_while_structs_stay_expressions() {
        let lipan = quote!(::tui_lipan);
        let expand = |src: &str| {
            syn::parse_str::<RsxInput>(src)
                .unwrap()
                .expand(&lipan)
                .to_string()
                .split_whitespace()
                .collect::<String>()
        };

        let tree_expanded = expand(r#"Tree { root: TreeNode { item: "Root", key: "root" } }"#);
        assert!(tree_expanded.contains(r#"TreeNode::new("Root")"#));
        assert!(tree_expanded.contains(r#".key("root")"#));

        let graph_expanded = expand(r#"Graph { root: GraphNode { label: "Leaf" } }"#);
        assert!(graph_expanded.contains(r#"GraphNode::new("Leaf")"#));

        let frame_expanded =
            expand(r#"Frame { padding: Padding { left: 1, right: 1, top: 0, bottom: 0 } }"#);
        assert!(frame_expanded.contains("Padding{left:1,right:1,top:0,bottom:0}"));
        assert!(!frame_expanded.contains("Padding::new"));

        let enum_expanded = expand(r#"VStack { custom: model::Text { content: "x" } }"#);
        assert!(enum_expanded.contains(r#"model::Text{content:"x"}"#));
        assert!(!enum_expanded.contains("model::Text::new"));
    }
}
