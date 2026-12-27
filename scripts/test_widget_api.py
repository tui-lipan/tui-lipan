"""Regression cases for reading the widget API from Rust source."""

import runpy
import tempfile
import unittest
from pathlib import Path

generator = runpy.run_path(str(Path(__file__).with_name("generate-widget-api.py")))

LIB = """
pub mod style;
mod dnd;
mod widgets;
pub use crate::style::Style;
#[cfg(feature = "frames")]
pub use widgets::Frame;
pub use widgets::Provider;
"""
FRAME = '''
use crate::style::{Slot, Style};
const LIMIT: usize = 9;
type Label<T> = Rc<dyn Fn(&T) -> Option<Slot>>;
mod inner { pub struct Source; pub const LINES: usize = 4; }
/// A border around a child.
pub struct Frame { symbol: Arc<str>, slot: Slot, limit: usize, width: Length, hidden: bool, lines: usize, source: inner::Source, label: Option<Label<usize>>, on_pick: Option<Callback<(usize, crate::style::Style)>> }
impl Frame {
    /// Create a frame.
    pub fn new(symbol: impl Into<Arc<str>>) -> Self {
        Self { symbol: symbol.into(), slot: Slot::Inherit, limit: LIMIT, width: Length::Auto, hidden: false, lines: inner::LINES, source: inner::Source::default(), label: None, on_pick: None }
    }
    pub(crate) fn internal(&self) {}
    /// Set the "[ }" symbol.
    pub fn symbol(mut self, symbol: impl Into<Arc<str>>) -> Self { self.symbol = symbol.into(); self }
    pub fn style<S>(mut self, style: S) -> Self where S: Into<Style> { self.slot = Slot::Replace(style.into()); self }
    pub fn slot(mut self, slot: Slot) -> Self { self.slot = slot; self }
    pub fn limit(mut self, limit: usize) -> Self { self.limit = limit; self }
    pub fn full_width(mut self, full: bool) -> Self { self.width = if full { Length::Flex(1) } else { Length::Auto }; self }
    pub fn visible(mut self, visible: bool) -> Self { self.hidden = !visible; self }
    pub fn lines(mut self, lines: usize) -> Self { self.lines = lines; self }
    pub fn source(mut self, source: usize) -> Self { self.source = source.into(); self }
    pub fn label(mut self, label: Label<usize>) -> Self { self.label = Some(label); self }
    pub fn key_of(mut self, key: fn(&Style) -> usize) -> Self { self }
    pub fn titles<F, I>(mut self, titles: I) -> Self where I: IntoIterator<Item = F>, F: Into<Style> { self }
    #[cfg(feature = "mouse")]
    pub fn on_pick(mut self, cb: Callback<(usize, crate::style::Style)>) -> Self { self.on_pick = Some(cb); self }
}
impl From<Frame> for Element { fn from(value: Frame) -> Self { todo!() } }
/// A typed value.
pub struct Provider<T> { value: T }
impl<T> Provider<T> where T: Clone { pub fn new(value: T) -> Self { Self { value } } }
impl<T: Clone> From<Provider<T>> for Element where T: 'static { fn from(value: Provider<T>) -> Self { todo!() } }
'''


class WidgetApiTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        for path, text in {
            "lib.rs": LIB,
            "dnd.rs": "pub struct Frame { wire: u8 }\nimpl Frame { pub fn wire(self) -> Self { self } }",
            "style.rs": "pub struct Style { pub bold: bool }\npub enum Slot { Inherit, Replace(Style) }",
            "widgets/mod.rs": "mod frame;\npub use frame::{Frame, Provider};",
            "widgets/frame.rs": FRAME,
        }.items():
            target = root / "src" / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text, encoding="utf-8")
        self.api = generator["Api"](generator["Crate"](root))
        self.frame = self.api.widget("Frame")
        self.members = {m["name"]: m for m in self.frame["properties"] + self.frame["callbacks"]}

    def test_exports_decide_between_types_with_one_name(self):
        self.assertEqual(self.frame["source"], "src/widgets/frame.rs")
        self.assertEqual(self.frame["features"], ["frames"])
        self.assertTrue(self.frame["element"])
        self.assertNotIn("wire", self.members)
        self.assertNotIn("internal", str(self.frame))

    def test_defaults_are_reported_only_when_the_setter_stores_them(self):
        defaults = {name: m.get("default") for name, m in self.members.items()}
        self.assertEqual(
            defaults,
            {
                "symbol": None,
                "style": None,
                "slot": "Slot::Inherit",
                "limit": "9",
                "full_width": None,
                "visible": None,
                "lines": "4",
                "source": None,
                "label": "None",
                "key_of": None,
                "titles": None,
                "on_pick": "None",
            },
        )

    def test_types_use_names_an_app_can_import(self):
        pick = self.members["on_pick"]
        self.assertEqual(pick["payload"], "(usize, Style)")
        self.assertEqual(pick["features"], ["mouse"])
        self.assertEqual(self.members["style"]["parameters"][0]["type"], "impl Into<Style>")
        self.assertEqual(self.api.companion("Slot")["import"], "tui_lipan::style::Slot")

    def test_generics_keep_their_bounds(self):
        titles = self.members["titles"]["parameters"][0]["type"]
        self.assertEqual(titles, "impl IntoIterator<Item = impl Into<Style>>")
        self.assertEqual(self.api.widget("Provider")["type"], "Provider<T: Clone + 'static>")

    def test_private_aliases_and_function_pointers_are_callbacks(self):
        callbacks = {m["name"]: m for m in self.frame["callbacks"]}
        label = callbacks["label"]
        self.assertEqual(label["parameters"][0]["type"], "Rc<dyn Fn(&usize) -> Option<Slot>>")
        self.assertEqual((label["payload"], label["returns"]), ("&usize", "Option<Slot>"))
        self.assertEqual(callbacks["key_of"]["payload"], "&Style")

    def test_joining_lines_keeps_string_contents(self):
        self.assertEqual(generator["squash"]('Some(\n    "[ ] //",\n)'), 'Some("[ ] //")')

    def test_rsx_metadata_extracts_macro_and_children_rules(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        rsx_expand = root / "crates/tui-lipan-macro/src/rsx_expand.rs"
        rsx_expand.parent.mkdir(parents=True, exist_ok=True)
        rsx_expand.write_text(
            """
            const ELEMENT_CONSTRAINTS: &[&str] = &["min_width", "automation_id"];
            const WIDGET_OWNED_CONSTRAINTS: &[(&str, &str)] = &[("Modal", "max_height")];
            const KEY_OWNED_TYPES: &[&str] = &["ListItem", "TreeNode"];
            const DEFAULT_CONSTRUCTED_WIDGETS: &[&str] = &["Animated"];
            const CONSTRUCTOR_KEYS: &[(&str, &str)] = &[("Button", "label"), ("ListItem", "label")];
            fn finish() {
                if matches!(ty, "Tab" | "GraphNode") {
                    return Err(syn::Error::new(span, format!("`key:` is not supported for `{ty}`")));
                }
                if name_str == "precision" && matches!(ty.as_str(), "Slider" | "ProgressBar") {}
            }
            """,
            encoding="utf-8",
        )
        ui_children = root / "src/core/ui_children.rs"
        ui_children.parent.mkdir(parents=True, exist_ok=True)
        ui_children.write_text(
            """
            convertible_children! {
                many:
                VStack => child(Element),
                List => item(ListItem),
            }
            convertible_children! {
                one:
                Frame => child,
            }
            impl<T: ContextValue, C: Into<Element>> UiChildren<C> for ContextProvider<T> {}
            impl<const ADDITIONAL: bool> UiChildren<TreeNode, ADDITIONAL> for TreeNode {}
            #[cfg(test)]
            mod tests {
                impl UiChildren<Element> for Ignored {}
            }
            """,
            encoding="utf-8",
        )
        meta = generator["rsx_metadata"](root, "src/core/element.rs")
        self.assertEqual(meta["constructor_keys"], {"Button": "label", "ListItem": "label"})
        self.assertEqual(meta["default_constructed"], ["Animated"])
        self.assertEqual(meta["element_constraints"], ["automation_id", "min_width"])
        self.assertEqual(meta["element_source"], "src/core/element.rs")
        self.assertEqual(meta["widget_owned_constraints"], {"Modal": ["max_height"]})
        self.assertEqual(meta["key_owned_types"], ["ListItem", "TreeNode"])
        self.assertEqual(meta["no_key_types"], ["GraphNode", "Tab"])
        self.assertEqual(meta["terminal_builders"], {"ProgressBar": ["precision"], "Slider": ["precision"]})
        self.assertEqual(
            meta["children"],
            {
                "ContextProvider": {"child": "Element", "multiple": False},
                "Frame": {"child": "Element", "multiple": False},
                "List": {"child": "ListItem", "multiple": True},
                "TreeNode": {"child": "TreeNode", "multiple": True},
                "VStack": {"child": "Element", "multiple": True},
            },
        )


if __name__ == "__main__":
    unittest.main()
