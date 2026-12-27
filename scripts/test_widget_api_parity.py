"""Regression tests for scripts/check-widget-api-parity.py."""

import copy
import runpy
import unittest
from pathlib import Path

check_parity = runpy.run_path(str(Path(__file__).with_name("check-widget-api-parity.py")))[
    "check_parity"
]

BASE_API = {
    "widgets": {
        "Animated": {
            "element": True,
            "constructors": [{"name": "new", "signature": "pub fn new(child: impl Into<Element>) -> Self"}],
            "properties": [{"name": "child", "parameters": [{"name": "child", "type": "impl Into<Element>"}]}],
        },
        "ContextMenu": {
            "element": True,
            "constructors": [{"name": "new", "signature": "pub fn new(trigger: impl IntoElement) -> Self"}],
            "properties": [{"name": "min_width", "parameters": [{"name": "min_width", "type": "u16"}]}],
        },
        "Tabs": {
            "element": True,
            "constructors": [{"name": "new", "signature": "pub fn new() -> Self"}],
            "properties": [
                {
                    "name": "focus_style",
                    "parameters": [{"name": "style", "type": "Style"}],
                    "default": "StyleSlot::Inherit",
                },
                {
                    "name": "extend_focus_style",
                    "parameters": [{"name": "style", "type": "Style"}],
                    "default": "StyleSlot::Inherit",
                },
                {"name": "inherit_focus_style", "parameters": []},
                {
                    "name": "focus_style_slot",
                    "parameters": [{"name": "slot", "type": "StyleSlot"}],
                    "default": "StyleSlot::Inherit",
                },
            ],
        },
        "Tooltip": {
            "element": True,
            "constructors": [{"name": "new", "signature": "pub fn new(content: impl Into<TooltipContent>) -> Self"}],
            "properties": [{"name": "max_width", "parameters": [{"name": "max_width", "type": "Length"}]}],
        },
        "Tree": {
            "element": True,
            "constructors": [{"name": "new", "signature": "pub fn new(root: TreeNode) -> Self"}],
            "properties": [],
        },
        "TerminalPty": {
            "element": False,
            "constructors": [{"name": "spawn", "signature": "pub fn spawn() -> Self"}],
            "properties": [],
        },
    },
    "types": {
        "TreeNode": {
            "constructors": [{"name": "new", "signature": "pub fn new(item: impl Into<ListItem>) -> Self"}],
            "builders": [{"name": "key", "parameters": [{"name": "key", "type": "impl Into<Arc<str>>"}]}],
        }
    },
}

BASE_RSX = """
const ELEMENT_CONSTRAINTS: &[&str] = &["min_width", "max_width", "min_height", "max_height", "automation_id"];
const WIDGET_OWNED_CONSTRAINTS: &[(&str, &str)] = &[
    ("Tooltip", "max_width"),
];
const KEY_OWNED_TYPES: &[&str] = &["TreeNode"];
const DEFAULT_CONSTRUCTED_WIDGETS: &[&str] = &["Animated"];
const CONSTRUCTOR_KEYS: &[(&str, &str)] = &[
    ("ContextMenu", "trigger"),
    ("Tooltip", "content"),
    ("Tree", "root"),
    ("TreeNode", "item"),
];
"""

BASE_UI_CHILDREN = """
convertible_children! {
    one:
    Animated => child,
    Tooltip => child,
}
impl<T: ContextValue, C: Into<Element>> UiChildren<C> for ContextProvider<T> {
    fn ui_child(self, child: C) -> Self { self.child(child) }
}
impl<const ADDITIONAL: bool> UiChildren<TreeNode, ADDITIONAL> for TreeNode {
    fn ui_child(self, child: TreeNode) -> Self { self.child(child) }
}
#[cfg(test)]
mod tests {
    impl UiChildren<Element> for TestOnlyParent {
        fn ui_child(self, child: Element) -> Self { self }
    }
}
"""

BASE_MACROS_MD = """
### Constructor Keys

| Widget | Key | Example |
|--------|-----|---------|
| `ContextMenu` | `trigger` | `ContextMenu { trigger: btn }` |
| `Tooltip` | `content` | `Tooltip { content: "Help" }` |
| `Tree` | `root` | `Tree { root: node }` |
| `TreeNode` | `item` | `TreeNode { item: "Root" }` |

### Children & Nesting

| Parent | Child method |
|--------|--------------|
| `Animated`, `ContextProvider`, `Tooltip` | `.child(...)` |
| `TreeNode` | `.child(...)` |

### Next
"""


class WidgetApiParityTests(unittest.TestCase):
    def test_valid_fixture_passes(self):
        self.assertEqual(check_parity(BASE_API, BASE_RSX, BASE_UI_CHILDREN, BASE_MACROS_MD), [])

    def test_catches_missing_rsx_constructor_key(self):
        rsx = BASE_RSX.replace('    ("Tooltip", "content"),\n', "")
        errors = check_parity(BASE_API, rsx, BASE_UI_CHILDREN, BASE_MACROS_MD)
        self.assertTrue(any("Tooltip" in err and "cannot be constructed" in err for err in errors))

    def test_guards_constraints_ignores_line_comments_and_rejects_u16_hijack(self):
        commented = BASE_RSX.replace('("Tooltip", "max_width"),', '// ("Tooltip", "max_width"),')
        errors = check_parity(BASE_API, commented, BASE_UI_CHILDREN, BASE_MACROS_MD)
        self.assertTrue(any("Tooltip::max_width" in err for err in errors))

        hijacked_u16 = BASE_RSX.replace(
            '("Tooltip", "max_width"),',
            '("Tooltip", "max_width"),\n    ("ContextMenu", "min_width"),',
        )
        errors = check_parity(BASE_API, hijacked_u16, BASE_UI_CHILDREN, BASE_MACROS_MD)
        self.assertTrue(any("ContextMenu" in err and "min_width" in err for err in errors))

    def test_catches_missing_non_element_key_owner(self):
        rsx = BASE_RSX.replace('&["TreeNode"]', "&[]")
        errors = check_parity(BASE_API, rsx, BASE_UI_CHILDREN, BASE_MACROS_MD)
        self.assertTrue(any("TreeNode" in err and "KEY_OWNED_TYPES" in err for err in errors))

    def test_catches_macros_md_children_drift(self):
        md = BASE_MACROS_MD.replace("`Animated`, `ContextProvider`, `Tooltip`", "`Animated`, `ContextProvider`")
        errors = check_parity(BASE_API, BASE_RSX, BASE_UI_CHILDREN, md)
        self.assertTrue(any("Children & Nesting" in err and "Tooltip" in err for err in errors))

    def test_catches_missing_whole_style_slot_family_from_inherit_default(self):
        api = copy.deepcopy(BASE_API)
        api["widgets"]["Tabs"]["properties"] = [api["widgets"]["Tabs"]["properties"][0]]
        errors = check_parity(api, BASE_RSX, BASE_UI_CHILDREN, BASE_MACROS_MD)
        self.assertEqual(
            errors,
            [
                "StyleSlot quadruplet parity: `Tabs` is missing `extend_focus_style`",
                "StyleSlot quadruplet parity: `Tabs` is missing `inherit_focus_style`",
                "StyleSlot quadruplet parity: `Tabs` is missing `focus_style_slot`",
            ],
        )


    def test_catches_stale_api_rsx_metadata(self):
        api = copy.deepcopy(BASE_API)
        api["rsx"] = {
            "constructor_keys": {"ContextMenu": "trigger"},
            "default_constructed": ["Animated"],
            "element_constraints": ["min_width", "max_width", "min_height", "max_height", "automation_id"],
            "widget_owned_constraints": {"Tooltip": ["max_width"]},
            "key_owned_types": ["TreeNode"],
            "children": {
                "Animated": {"child": "Element", "multiple": False},
                "ContextProvider": {"child": "Element", "multiple": False},
                "Tooltip": {"child": "Element", "multiple": False},
                "TreeNode": {"child": "TreeNode", "multiple": True},
            },
        }
        errors = check_parity(api, BASE_RSX, BASE_UI_CHILDREN, BASE_MACROS_MD)
        self.assertTrue(any("rsx.constructor_keys" in err for err in errors))


if __name__ == "__main__":
    unittest.main()
