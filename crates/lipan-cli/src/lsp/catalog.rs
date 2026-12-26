//! What `rsx!` accepts for each widget, from the bundled API data.

use serde_json::Value;
use std::collections::BTreeMap;

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The property that `rsx!` passes to `new()`. The macro requires it. Keep in
/// step with `CONSTRUCTOR_KEYS` in `tui-lipan-macro/src/rsx_expand.rs`.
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

/// Non-element children and the parents that accept them.
const ITEMS: &[(&str, &str)] = &[
    ("AccordionItem", "Accordion"),
    ("DraggableTab", "DraggableTabBar"),
    ("GraphNode", "Graph"),
    ("GraphNode", "GraphNode"),
    ("ListItem", "List"),
    ("Tab", "Tabs"),
    ("TreeNode", "TreeNode"),
];

/// Element methods that `rsx!` applies after the widget's own builders.
const ELEMENT_PROPERTIES: &[&str] = &[
    "automation_id",
    "key",
    "max_height",
    "max_width",
    "min_height",
    "min_width",
];

pub struct Catalog {
    nodes: BTreeMap<String, Node>,
}

pub struct Node {
    pub signature: String,
    pub docs: String,
    /// The property that the macro requires.
    pub key: Option<&'static str>,
    pub properties: BTreeMap<String, Property>,
    element: bool,
    takes_elements: bool,
}

pub struct Property {
    pub signature: String,
    pub docs: String,
    pub role: Role,
}

/// Ordered by how early completion lists them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Constructor,
    Builder,
    Callback,
    Element,
}

impl Catalog {
    pub fn load() -> Self {
        let api: Value =
            serde_json::from_str(include_str!("../widgets/api.json")).expect("generated JSON");
        let widgets = api["widgets"].as_object().into_iter().flatten();
        let items = ITEMS.iter().map(|(name, _)| (*name, &api["types"][name]));
        let nodes = widgets
            .map(|(name, entry)| (name.as_str(), entry))
            .chain(items)
            .filter_map(|(name, entry)| {
                let node = Node::read(name, entry, &api["element_methods"])?;
                Some((name.to_owned(), node))
            })
            .collect();
        Self { nodes }
    }

    pub fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.get(name)
    }

    /// The nodes that fit in `parent`, or at the root of the macro.
    pub fn children(&self, parent: Option<&str>) -> impl Iterator<Item = (&str, &Node)> {
        let item = parent.and_then(|parent| ITEMS.iter().find(|(_, owner)| *owner == parent));
        // A widget of the app's own may take any element.
        let elements = parent
            .and_then(|parent| self.node(parent))
            .is_none_or(|parent| parent.takes_elements);
        self.nodes
            .iter()
            .filter(move |(name, node)| match item {
                Some((item, _)) => item == name,
                None => elements && node.element,
            })
            .map(|(name, node)| (name.as_str(), node))
    }
}

impl Node {
    /// Returns `None` where `rsx!` cannot call the constructor.
    fn read(name: &str, api: &Value, element_methods: &Value) -> Option<Self> {
        let new = named(&api["constructors"], "new")?;
        let signature = str(&new["signature"]);
        let key = CONSTRUCTOR_KEYS
            .iter()
            .find_map(|(widget, key)| (*widget == name).then_some(*key));
        // rsx! supplies a temporary child for Animated until the child block runs.
        if key.is_none() && name != "Animated" && !signature.contains("new()") {
            return None;
        }
        let element = api["element"] == true;
        let mut properties = BTreeMap::new();
        for (group, role) in [
            ("properties", Role::Builder),
            ("builders", Role::Builder),
            ("callbacks", Role::Callback),
        ] {
            for entry in list(&api[group]) {
                // The macro passes exactly one value.
                if let [parameter] = list(&entry["parameters"]) {
                    let property = Property {
                        signature: format!(
                            "pub fn {}(self, {}: {})",
                            str(&entry["name"]),
                            str(&parameter["name"]),
                            str(&parameter["type"])
                        ),
                        docs: docs(entry),
                        role,
                    };
                    properties.insert(str(&entry["name"]).to_owned(), property);
                }
            }
        }
        // These two call their single child `content`.
        let takes_elements =
            ["AccordionItem", "Popover"].contains(&name) || properties.contains_key("child");
        // The macro asks for direct children instead.
        properties.remove("child");
        properties.remove("children");

        let mut insert = |name: &str, method: &Value, role| {
            let property = Property {
                signature: str(&method["signature"]).to_owned(),
                docs: docs(method),
                role,
            };
            properties.insert(name.to_owned(), property);
        };
        // These finish the builder, so the API lists them as methods.
        if let Some(method) = named(&api["methods"], "precision") {
            insert("precision", method, Role::Builder);
        }
        if element {
            for prop in ELEMENT_PROPERTIES {
                // Popup dimensions with matching Length setters go to the
                // widget. ContextMenu has u16 setters, so it uses Element.
                if name != "ContextMenu" && named(&api["properties"], prop).is_some() {
                    continue;
                }
                if let Some(method) = named(element_methods, prop) {
                    insert(prop, method, Role::Element);
                }
            }
        }
        if let Some(key) = key {
            insert(key, new, Role::Constructor);
        }
        Some(Self {
            signature: signature.to_owned(),
            docs: format!(
                "{}\n\n[API reference](https://docs.rs/tui-lipan/{VERSION}/tui_lipan/struct.{name}.html)",
                docs(&with_features(new, api))
            ),
            key,
            properties,
            element,
            takes_elements,
        })
    }
}

/// A constructor needs the Cargo features of its widget.
fn with_features(new: &Value, api: &Value) -> Value {
    let mut entry = new.clone();
    entry["features"] = api["features"].clone();
    entry
}

/// Markdown for one constructor or builder.
fn docs(entry: &Value) -> String {
    let mut parts = Vec::new();
    if !str(&entry["description"]).is_empty() {
        parts.push(str(&entry["description"]).to_owned());
    }
    for (label, key) in [
        ("Default", "default"),
        ("Payload", "payload"),
        ("Returns", "returns"),
        ("Condition", "cfg"),
    ] {
        if let Some(value) = entry[key].as_str() {
            parts.push(format!("{label}: `{value}`"));
        }
    }
    let features: Vec<_> = list(&entry["features"]).iter().map(str).collect();
    if !features.is_empty() {
        parts.push(format!("Cargo feature: `{}`", features.join("`, `")));
    }
    parts.join("\n\n")
}

fn named<'a>(entries: &'a Value, name: &str) -> Option<&'a Value> {
    list(entries).iter().find(|entry| entry["name"] == name)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn str(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
