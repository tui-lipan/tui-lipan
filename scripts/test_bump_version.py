import tempfile
import tomllib
import unittest
from pathlib import Path

from scripts.bump_version import (
    ROOT_MANIFEST,
    MACRO_MANIFEST,
    BRIDGE,
    BumpError,
    bump_bridge_files,
    bump_companion_manifest,
    bump_macro_manifest,
    bump_root_manifest,
    check_compatibility,
    companion_manifests,
    package_version,
    parse_version,
    path_dependencies,
    previous_release,
)


ROOT_TEXT = """\
[package]
name = "tui-lipan"
version = "0.12.1"
edition = "2024"

[dependencies]
crossterm = { version = "0.29.0", default-features = false }
tui-lipan-macro = { path = "tui-lipan-macro", version = "0.12.1" }

[dev-dependencies]
insta = { version = "1.0" }
"""


class ParseVersionTests(unittest.TestCase):
    def test_accepts_stable_versions(self):
        self.assertEqual(parse_version("0.12.2"), (0, 12, 2))
        self.assertEqual(parse_version("1.0.0"), (1, 0, 0))

    def test_orders_numerically(self):
        self.assertLess(parse_version("0.9.9"), parse_version("0.10.0"))

    def test_rejects_non_release_versions(self):
        for version in ["0.12", "v0.12.2", "0.12.2-rc.1", "0.012.2", "0.12.2 "]:
            with self.subTest(version=version), self.assertRaises(BumpError):
                parse_version(version)


class ManifestRewriteTests(unittest.TestCase):
    def test_root_manifest_bumps_package_and_macro_dependency_only(self):
        bumped = bump_root_manifest(ROOT_TEXT, "0.13.0")
        self.assertEqual(
            bumped,
            ROOT_TEXT.replace('version = "0.12.1"\n', 'version = "0.13.0"\n', 1).replace(
                'version = "0.12.1" }', 'version = "0.13.0" }'
            ),
        )
        self.assertIn('crossterm = { version = "0.29.0"', bumped)

    def test_root_manifest_without_macro_dependency_is_an_error(self):
        text = ROOT_TEXT.replace("tui-lipan-macro = ", "other = ")
        with self.assertRaises(BumpError):
            bump_root_manifest(text, "0.13.0")

    def test_macro_manifest_bumps_package_version(self):
        text = '[package]\nname = "tui-lipan-macro"\nversion = "0.12.1"\n'
        self.assertEqual(
            bump_macro_manifest(text, "0.12.2"),
            '[package]\nname = "tui-lipan-macro"\nversion = "0.12.2"\n',
        )

    def test_real_manifests_still_match(self):
        # Guards the regexes against layout changes in the checked-in manifests.
        root = ROOT_MANIFEST.read_text("utf-8")
        bumped = bump_root_manifest(root, "99.0.0")
        self.assertEqual(bumped.count('"99.0.0"'), 2)
        macro = bump_macro_manifest(MACRO_MANIFEST.read_text("utf-8"), "99.0.0")
        self.assertEqual(macro.count('"99.0.0"'), 1)


class CompatibilityTests(unittest.TestCase):
    def check(self, old, new, *, marked=(), api=False, allow_minor=False):
        check_compatibility(old, new, list(marked), lambda _: api, allow_minor)

    def test_a_patch_breaks_nothing(self):
        self.check("0.62.0", "0.62.1")
        with self.assertRaisesRegex(BumpError, "feat!: drop it"):
            self.check("0.62.0", "0.62.1", marked=["feat!: drop it"])
        with self.assertRaisesRegex(BumpError, "public API"):
            self.check("0.62.0", "0.62.1", api=True)

    def test_a_new_series_breaks_something(self):
        self.check("0.62.3", "0.63.0", marked=["feat!: drop it"])
        self.check("0.62.3", "0.63.0", api=True)
        self.check("0.62.3", "0.63.0", allow_minor=True)
        with self.assertRaisesRegex(BumpError, r"release 0\.62\.4"):
            self.check("0.62.3", "0.63.0")

    def test_from_1_0_the_major_version_is_the_series(self):
        self.check("1.2.0", "1.3.0")
        with self.assertRaises(BumpError):
            self.check("1.2.0", "1.3.0", api=True)
        self.check("1.2.0", "2.0.0", api=True)

    def test_the_previous_release_is_the_newest_older_tag(self):
        tags = ["v0.9.0", "v0.10.0", "v0.10.1", "v0.11.0", "v0.10.2-rc.1", "vt-lab"]
        self.assertEqual(previous_release(tags, "0.11.0"), "0.10.1")
        with self.assertRaises(BumpError):
            previous_release(tags, "0.9.0")


class CompanionTests(unittest.TestCase):
    def test_companions_share_the_framework_version(self):
        text = (
            '[package]\nname = "lipan-media"\nversion = "0.55.0"\n'
            '[dependencies]\n'
            'tui-lipan = { path = "../..", version = "0.55.0", default-features = false }\n'
            'png = { version = "0.55.0" }\n'
            '[target.\'cfg(unix)\'.dependencies]\n'
            'tui-lipan = { path = "../..", version = "0.55.0", features = ["image"] }\n'
        )
        self.assertEqual(
            bump_companion_manifest(text, "0.56.1"),
            text.replace("0.55.0", "0.56.1").replace('png = { version = "0.56.1"', 'png = { version = "0.55.0"'),
        )

    def test_publishable_crates_are_the_companions(self):
        # A companion without a framework version would be skipped by the bump, and Cargo
        # refuses to publish it.
        publishable = {
            manifest
            for manifest in (ROOT_MANIFEST.parent / "crates").glob("*/Cargo.toml")
            if manifest != MACRO_MANIFEST
            and tomllib.loads(manifest.read_text("utf-8"))["package"].get("publish", True)
        }
        self.assertEqual(set(companion_manifests()), publishable)
        for manifest in publishable:
            with self.subTest(manifest=manifest):
                self.assertEqual(package_version(manifest), package_version(ROOT_MANIFEST))

    def test_the_bridge_clients_share_its_version(self):
        version = package_version(BRIDGE / "Cargo.toml")
        for path, text in bump_bridge_files("99.0.0").items():
            with self.subTest(path=path):
                self.assertIn("99.0.0", text)
                self.assertNotIn(version, text)

    def test_path_dependencies_name_published_crates_by_package(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, version in [("sys", "0.3.2"), ("macro", "0.55.0"), ("local", "0.0.1")]:
                (root / name).mkdir()
                (root / name / "Cargo.toml").write_text(f'[package]\nname = "{name}"\nversion = "{version}"\n')
            (root / "Cargo.toml").write_text(
                '[package]\nname = "tui-lipan"\nversion = "0.55.0"\n'
                '[dependencies]\n'
                'lipan-vt = { version = "=0.2.0", optional = true }\n'
                'tui-lipan-macro = { path = "macro", version = "0.55.0" }\n'
                '[target.\'cfg(unix)\'.dependencies]\n'
                'platform = { package = "example-platform-sys", version = "0.3.2", path = "sys" }\n'
                '[dev-dependencies]\n'
                'local = { path = "local" }\n'
            )
            self.assertEqual(
                path_dependencies(root / "Cargo.toml"),
                [("example-platform-sys", "0.3.2")],
            )


if __name__ == "__main__":
    unittest.main()
