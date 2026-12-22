//! One patch rendered in both Markdown diff modes.
use tui_lipan::prelude::*;
use tui_lipan::{Result, Sketch};

const PATCH: &str = r#"```diff
--- a/src/retry.rs
+++ b/src/retry.rs
@@ -40,4 +40,5 @@
 fn retry_count() -> usize {
-    let attempts = 3;
+    let attempts = 5;
+    log::debug!("retry limit: {attempts}");
     attempts
 }
```"#;

fn view() -> Element {
    let block = |mode| {
        DocumentView::new(format!("## {mode:?}\n\n{PATCH}"))
            .markdown()
            .diff_blocks(mode)
            .wrap(true)
            .border(false)
            .scrollbar(false)
            .height(Length::Auto)
    };
    ThemeProvider::new(Theme::one_dark())
        .child(
            VStack::new()
                .padding(1)
                .gap(1)
                .child(block(DiffViewMode::Unified))
                .child(block(DiffViewMode::Split)),
        )
        .into()
}

pub fn sketch() -> Result<()> {
    Sketch::view("diff-blocks", view)
        .viewport(102, 24)
        .write()?;
    Ok(())
}
