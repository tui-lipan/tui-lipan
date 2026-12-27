//! What `rsx!` accepts for each widget, from the bundled API data and optional
//! validated offline widget registries.

use crate::widgets::registry::{LoadedRegistries, RegistryMember, RegistryWidget, SourceSpan};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Catalog {
    nodes: BTreeMap<String, Node>,
    element_source: String,
    no_key_types: BTreeSet<String>,
}

pub struct Node {
    pub signature: String,
    pub docs: String,
    /// The property that the macro requires.
    pub key: Option<String>,
    pub properties: BTreeMap<String, Property>,
    /// Additional valid 1-arg builder/IntoElement methods not prioritized in completion,
    /// kept so diagnostics never false-positive on valid `rsx!` code.
    pub extra_valid_properties: BTreeSet<String>,
    pub element: bool,
    pub children: ChildAcceptance,
    pub origin: NodeOrigin,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildAcceptance {
    /// Built-in node with no `UiChildren` implementation.
    None,
    /// Built-in node accepting a specific child type (`"Element"` or companion name).
    Typed { child: String, multiple: bool },
    /// Registry/user widget whose `UiChildren` implementation is not known statically.
    Unknown,
}

#[derive(Clone, Debug)]
pub enum NodeOrigin {
    BuiltIn {
        source: String,
        guide: Option<String>,
    },
    Registry {
        import_prefix: String,
        canonical_path: Option<PathBuf>,
        span: Option<SourceSpan>,
    },
}

pub struct Property {
    pub signature: String,
    pub docs: String,
    pub role: Role,
    pub def_target: PropertyDefTarget,
}

#[derive(Clone, Debug)]
pub enum PropertyDefTarget {
    /// Method on the built-in widget/companion source (e.g. `"new"` or builder name).
    BuiltInMethod(String),
    /// Method on `IntoElement` in `element_source`.
    BuiltInElementMethod(String),
    /// Member `"name"` span inside the widget's registry JSON file.
    RegistryMember(Option<SourceSpan>),
}

/// Ordered by how early completion lists them.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    Constructor,
    Builder,
    Callback,
    Element,
}

struct RsxMeta {
    constructor_keys: BTreeMap<String, String>,
    default_constructed: BTreeSet<String>,
    element_constraints: Vec<String>,
    element_source: String,
    widget_owned_constraints: BTreeMap<String, BTreeSet<String>>,
    no_key_types: BTreeSet<String>,
    terminal_builders: BTreeMap<String, BTreeSet<String>>,
    children: BTreeMap<String, (String, bool)>,
}

impl RsxMeta {
    fn from_api(api: &Value) -> Self {
        let rsx = &api["rsx"];
        let constructor_keys = rsx["constructor_keys"]
            .as_object()
            .expect("generated api.json has rsx.constructor_keys")
            .iter()
            .map(|(k, v)| (k.clone(), str(v).to_owned()))
            .collect();
        let default_constructed = list(&rsx["default_constructed"])
            .iter()
            .map(|v| str(v).to_owned())
            .collect();
        let element_constraints = list(&rsx["element_constraints"])
            .iter()
            .map(|v| str(v).to_owned())
            .collect();
        let element_source = str(&rsx["element_source"]).to_owned();
        let widget_owned_constraints = rsx["widget_owned_constraints"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(widget, props)| {
                let set = list(props).iter().map(|v| str(v).to_owned()).collect();
                (widget.clone(), set)
            })
            .collect();
        let no_key_types = list(&rsx["no_key_types"])
            .iter()
            .map(|v| str(v).to_owned())
            .collect();
        let terminal_builders = rsx["terminal_builders"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(widget, methods)| {
                let set = list(methods).iter().map(|v| str(v).to_owned()).collect();
                (widget.clone(), set)
            })
            .collect();
        let children = rsx["children"]
            .as_object()
            .expect("generated api.json has rsx.children")
            .iter()
            .map(|(parent, spec)| {
                (
                    parent.clone(),
                    (str(&spec["child"]).to_owned(), spec["multiple"] == true),
                )
            })
            .collect();
        Self {
            constructor_keys,
            default_constructed,
            element_constraints,
            element_source,
            widget_owned_constraints,
            no_key_types,
            terminal_builders,
            children,
        }
    }
}

impl Catalog {
    #[cfg(test)]
    pub fn load() -> Self {
        Self::load_with_registries(&LoadedRegistries::default())
    }

    pub fn load_with_registries(registries: &LoadedRegistries) -> Self {
        let api: Value =
            serde_json::from_str(include_str!("../widgets/api.json")).expect("generated JSON");
        let meta = RsxMeta::from_api(&api);
        let widgets = api["widgets"].as_object().into_iter().flatten();

        // Companion items constructible in rsx! come directly from `rsx.children` and
        // `rsx.constructor_keys` rather than a duplicate constant table.
        let mut companion_names: BTreeSet<&str> = BTreeSet::new();
        for (child, _) in meta.children.values() {
            if child != "Element" {
                companion_names.insert(child.as_str());
            }
        }
        for name in meta.constructor_keys.keys() {
            if api["types"].get(name).is_some() {
                companion_names.insert(name.as_str());
            }
        }

        let items = companion_names
            .into_iter()
            .filter_map(|name| api["types"].get(name).map(|entry| (name, entry)));

        let mut nodes: BTreeMap<String, Node> = widgets
            .map(|(name, entry)| (name.as_str(), entry))
            .chain(items)
            .filter_map(|(name, entry)| {
                let node = Node::read_builtin(name, entry, &api["element_methods"], &meta)?;
                Some((name.to_owned(), node))
            })
            .collect();

        for widget in &registries.widgets {
            let node = Node::from_registry(widget, &api["element_methods"], &meta);
            nodes.insert(widget.name.clone(), node);
        }

        Self {
            nodes,
            element_source: meta.element_source,
            no_key_types: meta.no_key_types,
        }
    }

    pub fn node(&self, name: &str) -> Option<&Node> {
        self.nodes.get(name)
    }

    /// Look up a node matching both its name and optional path qualifier.
    /// Suppresses unrelated module qualifiers such as `model::Text` or
    /// `other::MetricCard`, while preserving bare names, `tui_lipan::...`/
    /// `prelude::`/`widgets::` for built-ins, and matching import prefixes for
    /// registry widgets.
    pub fn resolve_node(&self, qualifier: Option<&str>, name: &str) -> Option<&Node> {
        let node = self.nodes.get(name)?;
        node.matches_qualifier(qualifier).then_some(node)
    }

    pub fn element_source(&self) -> &str {
        &self.element_source
    }

    pub fn is_no_key_type(&self, name: &str) -> bool {
        self.no_key_types.contains(name)
    }

    /// The nodes that fit in `parent`, or at the root of the macro.
    pub fn children<'a>(
        &'a self,
        parent: Option<&'a Node>,
    ) -> impl Iterator<Item = (&'a str, &'a Node)> {
        let accepted = parent.map(|n| &n.children);
        self.nodes
            .iter()
            .filter(move |(name, node)| match accepted {
                // Macro root, unknown custom widget, or registry widget: any Element fits.
                None | Some(ChildAcceptance::Unknown) => node.element,
                Some(ChildAcceptance::None) => false,
                Some(ChildAcceptance::Typed { child, .. }) if child == "Element" => node.element,
                Some(ChildAcceptance::Typed { child, .. }) => name.as_str() == child.as_str(),
            })
            .map(|(name, node)| (name.as_str(), node))
    }
}

impl Node {
    pub fn is_builtin(&self) -> bool {
        matches!(self.origin, NodeOrigin::BuiltIn { .. })
    }

    fn matches_qualifier(&self, qualifier: Option<&str>) -> bool {
        match (&self.origin, qualifier) {
            (_, None) => true,
            (NodeOrigin::BuiltIn { .. }, _) => super::scan::is_builtin_path(qualifier),
            (NodeOrigin::Registry { import_prefix, .. }, Some(raw)) => raw
                .trim_start_matches("::")
                .split("::")
                .map(str::trim)
                .eq(import_prefix.split("::")),
        }
    }

    pub fn accepts_property(&self, name: &str) -> bool {
        self.properties.contains_key(name) || self.extra_valid_properties.contains(name)
    }

    /// Suggest the closest known property name for a typo diagnostic.
    pub fn suggest_property(&self, unknown: &str) -> Option<&str> {
        let max_dist = (unknown.chars().count() / 3).clamp(1, 2);
        self.properties
            .keys()
            .filter_map(|candidate| {
                let dist = crate::widgets::edit_distance(unknown, candidate);
                (dist <= max_dist).then_some((dist, candidate.as_str()))
            })
            .min()
            .map(|(_, name)| name)
    }

    /// Returns `None` where `rsx!` cannot call the constructor.
    fn read_builtin(
        name: &str,
        api: &Value,
        element_methods: &Value,
        meta: &RsxMeta,
    ) -> Option<Self> {
        let new = named(&api["constructors"], "new")?;
        let signature = str(&new["signature"]);
        let key = meta.constructor_keys.get(name).cloned();
        // rsx! supplies a temporary child for default-constructed wrappers until the child block runs.
        if key.is_none() && !meta.default_constructed.contains(name) && !signature.contains("new()")
        {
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
                    let prop_name = str(&entry["name"]).to_owned();
                    let property = Property {
                        signature: format!(
                            "pub fn {prop_name}(self, {}: {})",
                            str(&parameter["name"]),
                            str(&parameter["type"])
                        ),
                        docs: docs(entry),
                        role,
                        def_target: PropertyDefTarget::BuiltInMethod(prop_name.clone()),
                    };
                    properties.insert(prop_name, property);
                }
            }
        }
        // The macro rejects `child:` and `children:` in favor of direct children.
        properties.remove("child");
        properties.remove("children");

        let mut insert_method = |prop_name: &str, method: &Value, role, target| {
            let property = Property {
                signature: str(&method["signature"]).to_owned(),
                docs: docs(method),
                role,
                def_target: target,
            };
            properties.insert(prop_name.to_owned(), property);
        };

        if let Some(terminals) = meta.terminal_builders.get(name) {
            for method_name in terminals {
                if let Some(method) = named(&api["methods"], method_name) {
                    insert_method(
                        method_name,
                        method,
                        Role::Builder,
                        PropertyDefTarget::BuiltInMethod(method_name.clone()),
                    );
                }
            }
        }

        let owned_constraints = meta.widget_owned_constraints.get(name);
        if element {
            for prop in &meta.element_constraints {
                if owned_constraints.is_some_and(|set| set.contains(prop)) {
                    continue;
                }
                if let Some(method) = named(element_methods, prop) {
                    insert_method(
                        prop,
                        method,
                        Role::Element,
                        PropertyDefTarget::BuiltInElementMethod(prop.clone()),
                    );
                }
            }
            if let Some(method) = named(element_methods, "key") {
                insert_method(
                    "key",
                    method,
                    Role::Element,
                    PropertyDefTarget::BuiltInElementMethod("key".to_owned()),
                );
            }
        }
        if let Some(ref key_name) = key {
            insert_method(
                key_name,
                new,
                Role::Constructor,
                PropertyDefTarget::BuiltInMethod("new".to_owned()),
            );
        }

        // Collect additional valid 1-arg `self` methods and `IntoElement` methods so
        // diagnostics never flag valid Rust builder chains in `rsx!`.
        let mut extra_valid_properties = BTreeSet::new();
        if element {
            for method in list(element_methods) {
                let mname = str(&method["name"]);
                if !mname.is_empty() && !properties.contains_key(mname) {
                    extra_valid_properties.insert(mname.to_owned());
                }
            }
        }
        for method in list(&api["methods"]) {
            let sig = str(&method["signature"]);
            let mname = str(&method["name"]);
            if !mname.is_empty()
                && !properties.contains_key(mname)
                && is_single_arg_by_value_element_method(sig)
            {
                extra_valid_properties.insert(mname.to_owned());
            }
        }

        let children = match meta.children.get(name) {
            Some((child, multiple)) => ChildAcceptance::Typed {
                child: child.clone(),
                multiple: *multiple,
            },
            None => ChildAcceptance::None,
        };

        let source = str(&api["source"]).to_owned();
        let guide = api["guide"].as_str().map(str::to_owned);

        Some(Self {
            signature: signature.to_owned(),
            docs: format!(
                "{}\n\n[API reference](https://docs.rs/tui-lipan/{VERSION}/tui_lipan/struct.{name}.html)",
                docs(&with_features(new, api))
            ),
            key,
            properties,
            extra_valid_properties,
            element,
            children,
            origin: NodeOrigin::BuiltIn { source, guide },
        })
    }

    fn from_registry(widget: &RegistryWidget, element_methods: &Value, meta: &RsxMeta) -> Self {
        let mut properties = BTreeMap::new();

        for member in &widget.properties {
            let signature = match &member.kind {
                Some(kind) => format!("pub fn {}(self, value: {kind})", member.name),
                None => format!("pub fn {}(self, value: _)", member.name),
            };
            properties.insert(
                member.name.clone(),
                Property {
                    signature,
                    docs: registry_member_docs(member),
                    role: Role::Builder,
                    def_target: PropertyDefTarget::RegistryMember(member.name_span),
                },
            );
        }

        for member in &widget.callbacks {
            let signature = match (&member.kind, &member.payload) {
                (Some(kind), _) => format!("pub fn {}(self, handler: {kind})", member.name),
                (None, Some(payload)) => {
                    format!("pub fn {}(self, handler: Callback<{payload}>)", member.name)
                }
                (None, None) => format!("pub fn {}(self, handler: _)", member.name),
            };
            properties.insert(
                member.name.clone(),
                Property {
                    signature,
                    docs: registry_member_docs(member),
                    role: Role::Callback,
                    def_target: PropertyDefTarget::RegistryMember(member.name_span),
                },
            );
        }

        // Standard Element properties work on every widget converting into Element.
        for prop in meta
            .element_constraints
            .iter()
            .map(String::as_str)
            .chain(std::iter::once("key"))
        {
            if properties.contains_key(prop) {
                continue;
            }
            if let Some(method) = named(element_methods, prop) {
                properties.insert(
                    prop.to_owned(),
                    Property {
                        signature: str(&method["signature"]).to_owned(),
                        docs: docs(method),
                        role: Role::Element,
                        def_target: PropertyDefTarget::BuiltInElementMethod(prop.to_owned()),
                    },
                );
            }
        }

        let import_prefix = widget
            .import
            .rsplit_once("::")
            .map_or("", |(prefix, _)| prefix)
            .to_owned();

        Self {
            signature: format!("use {};", widget.import),
            docs: registry_widget_docs(widget),
            key: None,
            properties,
            extra_valid_properties: BTreeSet::new(),
            element: true,
            children: ChildAcceptance::Unknown,
            origin: NodeOrigin::Registry {
                import_prefix,
                canonical_path: widget.canonical_path.clone(),
                span: widget.name_span,
            },
        }
    }
}

/// Detect 1-arg by-value methods returning `Element` (e.g. `List::render_rows`).
fn is_single_arg_by_value_element_method(sig: &str) -> bool {
    let Some(open) = sig.find('(') else {
        return false;
    };
    let mut depth = 0usize;
    let mut close = None;
    for (idx, ch) in sig[open..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return false;
    };
    let tail = sig[close + 1..].trim();
    if !tail.starts_with("-> Element") {
        return false;
    }
    let params = sig[open + 1..close].trim();
    if !(params.starts_with("self,") || params.starts_with("mut self,")) {
        return false;
    }
    // Count top-level commas inside parameter list (1 comma == self + 1 arg).
    let mut commas = 0usize;
    let mut angle_or_paren = 0usize;
    let bytes = params.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'<' | b'(' | b'[' => angle_or_paren += 1,
            b')' | b']' => angle_or_paren = angle_or_paren.saturating_sub(1),
            b'>' if i == 0 || !matches!(bytes[i - 1], b'-' | b'=') => {
                angle_or_paren = angle_or_paren.saturating_sub(1);
            }
            b',' if angle_or_paren == 0 => commas += 1,
            _ => {}
        }
    }
    commas == 1
}

fn registry_widget_docs(widget: &RegistryWidget) -> String {
    let mut parts = vec![widget.description.clone()];
    if let Some(docs) = &widget.docs {
        parts.push(docs.clone());
    }
    let mut meta_lines = Vec::new();
    meta_lines.push(format!("Category: {}", widget.category));
    match (&widget.crate_name, &widget.version) {
        (Some(crate_name), Some(version)) => {
            meta_lines.push(format!("Crate: `{crate_name}` (`{version}`)"));
        }
        (Some(crate_name), None) => meta_lines.push(format!("Crate: `{crate_name}`")),
        (None, Some(version)) => meta_lines.push(format!("Version: `{version}`")),
        (None, None) => {}
    }
    match &widget.registry_name {
        Some(name) => meta_lines.push(format!("Registry: `{name}` (`{}`)", widget.registry_path)),
        None => meta_lines.push(format!("Registry: `{}`", widget.registry_path)),
    }
    if !widget.features.is_empty() {
        meta_lines.push(format!("Cargo feature: `{}`", widget.features.join("`, `")));
    }
    if let Some(compat) = &widget.compatibility {
        let mut compat_parts = Vec::new();
        if let Some(lipan) = &compat.tui_lipan {
            compat_parts.push(format!("tui-lipan `{lipan}`"));
        }
        if let Some(rust) = &compat.rust {
            compat_parts.push(format!("rust `{rust}`"));
        }
        if !compat.platforms.is_empty() {
            compat_parts.push(format!("platforms `{}`", compat.platforms.join(", ")));
        }
        if !compat_parts.is_empty() {
            meta_lines.push(format!("Compatibility: {}", compat_parts.join(" · ")));
        }
        if let Some(notes) = &compat.notes {
            meta_lines.push(format!("Compatibility notes: {notes}"));
        }
    }
    if !meta_lines.is_empty() {
        parts.push(meta_lines.join("\n"));
    }
    let mut links = Vec::new();
    if let Some(url) = &widget.docs_url {
        links.push(format!("[Docs]({url})"));
    }
    if let Some(url) = &widget.repository {
        links.push(format!("[Repository]({url})"));
    }
    if !links.is_empty() {
        parts.push(links.join(" · "));
    }
    if let Some(example) = &widget.example {
        parts.push(format!("```rust\n{example}\n```"));
    }
    parts.join("\n\n")
}

fn registry_member_docs(member: &RegistryMember) -> String {
    let mut parts = Vec::new();
    if let Some(description) = &member.description {
        parts.push(description.clone());
    }
    if let Some(default) = &member.default {
        parts.push(format!("Default: `{default}`"));
    }
    if let Some(payload) = &member.payload {
        parts.push(format!("Payload: `{payload}`"));
    }
    if !member.features.is_empty() {
        parts.push(format!("Cargo feature: `{}`", member.features.join("`, `")));
    }
    parts.join("\n\n")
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
