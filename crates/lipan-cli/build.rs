//! Locates the widget guides that `src/guide.rs` embeds.
//!
//! `cargo package` replaces the `widgets` symlink with the files it points to.
//! A Windows checkout may hold a plain text file there instead, so fall back to
//! the framework's own copy.

use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by Cargo"));
    let guides = [root.join("widgets"), root.join("../../docs/widgets")]
        .into_iter()
        .find(|dir| dir.join("index.md").is_file())
        .expect("widget guides are in the package or the framework checkout");
    println!("cargo:rustc-env=LIPAN_WIDGET_GUIDES={}", guides.display());
}
