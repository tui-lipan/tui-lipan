use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use tui_lipan::{CapturedFrame, ClipboardError, ClipboardProvider, Key, Rect, TestBackend};

use super::*;

struct RecordingClipboard {
    copied: Rc<RefCell<Vec<String>>>,
}

impl RecordingClipboard {
    fn new() -> (Self, Rc<RefCell<Vec<String>>>) {
        let copied = Rc::new(RefCell::new(Vec::new()));
        (
            Self {
                copied: Rc::clone(&copied),
            },
            copied,
        )
    }
}

impl ClipboardProvider for RecordingClipboard {
    fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok(self.copied.borrow().last().cloned().unwrap_or_default())
    }

    fn write_clipboard_text(&mut self, text: &str) -> std::result::Result<(), ClipboardError> {
        self.copied.borrow_mut().push(text.to_owned());
        Ok(())
    }
}

// Keep copies inside the fake provider, including under cargo test --nocapture.
fn test_app(clipboard: RecordingClipboard) -> App {
    App::new()
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..ClipboardConfig::default()
        })
        .clipboard_provider(clipboard)
}

fn send_key(app: &mut TestBackend<Playground>, code: KeyCode) {
    app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
    app.render();
}

fn type_text(app: &mut TestBackend<Playground>, text: &str) {
    for ch in text.chars() {
        send_key(app, KeyCode::Char(ch));
    }
}

fn extract_stage_cells(frame: &CapturedFrame, rect: Rect) -> String {
    let mut out = String::new();
    for dy in 0..rect.h {
        let y = (rect.y as u16) + dy;
        for dx in 0..rect.w {
            let x = (rect.x as u16) + dx;
            let idx = usize::from(y) * usize::from(frame.width) + usize::from(x);
            let cell = &frame.cells[idx];
            out.push_str(&format!("{cell:?}\n"));
        }
    }
    out
}

fn extract_stage_text(frame: &CapturedFrame, rect: Rect) -> String {
    let mut out = String::new();
    for dy in 0..rect.h {
        let y = (rect.y as u16) + dy;
        for dx in 0..rect.w {
            let x = (rect.x as u16) + dx;
            let idx = usize::from(y) * usize::from(frame.width) + usize::from(x);
            out.push_str(&frame.cells[idx].symbol);
        }
        out.push('\n');
    }
    out
}

fn write_if_changed(path: &Path, contents: &str) {
    if fs::read_to_string(path).is_ok_and(|existing| existing == contents) {
        return;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

#[test]
fn search_opens_the_matching_guide_and_can_return() {
    let mut app = TestBackend::new(Playground::new());
    app.render();
    send_key(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "Hex");
    send_key(&mut app, KeyCode::Enter);
    let frame = app.capture_frame().plain_text();
    assert!(frame.contains("HexArea"), "{frame}");
    for _ in 0..2 {
        send_key(&mut app, KeyCode::Esc);
    }
    assert!(app.capture_frame().plain_text().contains("Playground"));
}

#[test]
fn preview_and_code_follow_controls_at_two_sizes() {
    for width in [48, 90] {
        let mut app = TestBackend::new_with_viewport(
            Playground::new(),
            Rect {
                x: 0,
                y: 0,
                w: width,
                h: 23,
            },
        );
        app.render();
        for c in ['+', 'v'] {
            send_key(&mut app, KeyCode::Char(c));
        }
        let frame = app.capture_frame().plain_text();
        assert!(
            frame.contains("ProgressBar::new(0.70)") && frame.contains(".inverted(true)"),
            "{frame}"
        );
        if width == 90 {
            app.focus_next();
            send_key(&mut app, KeyCode::Down);
            let frame = app.capture_frame().plain_text();
            assert!(frame.contains("Sparkline::new(samples)"), "{frame}");
        }
    }
}

#[test]
fn widget_search_theme_search_size_and_direct_docs_work() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();

    // Find a widget by keyword via interactive search.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "markdown");
    send_key(&mut app, KeyCode::Enter);
    let frame = app.capture_frame().plain_text();
    assert!(frame.contains("DocumentView"), "{frame}");

    // Open that widget's bundled docs directly with `g`, then return with a single Esc.
    send_key(&mut app, KeyCode::Char('g'));
    let docs_frame = app.capture_frame().plain_text();
    assert!(docs_frame.contains("DocumentView"), "{docs_frame}");
    assert!(docs_frame.contains("Esc playground"), "{docs_frame}");
    send_key(&mut app, KeyCode::Esc);
    assert!(app.capture_frame().plain_text().contains("Playground"));

    // Select Dracula theme via interactive theme search.
    send_key(&mut app, KeyCode::Char('t'));
    type_text(&mut app, "dracula");
    send_key(&mut app, KeyCode::Enter);
    let themed = app.capture_frame().plain_text();
    assert!(themed.contains("Theme::dracula()"), "{themed}");

    // Cycle preview size to fixed 28x6 and verify stage geometry matches.
    send_key(&mut app, KeyCode::Char('s'));
    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    assert_eq!((stage.w, stage.h), (28, 6));

    // Grow width with `]` and height with `}`.
    send_key(&mut app, KeyCode::Char(']'));
    send_key(&mut app, KeyCode::Char('}'));
    let resized = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("resized preview-stage rect");
    assert_eq!((resized.w, resized.h), (32, 8));

    // Copy builder code and check exact clipboard payload.
    send_key(&mut app, KeyCode::Char('c'));
    let payload = copied
        .borrow()
        .last()
        .cloned()
        .expect("copied builder code");
    assert!(payload.contains("Theme::dracula()"), "{payload}");
    assert!(payload.contains("DocumentView::new("), "{payload}");
}

#[test]
fn editing_text_prop_does_not_trigger_global_shortcuts() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();

    // Switch to Button (slot 5) and focus its label input.
    send_key(&mut app, KeyCode::Char('5'));
    assert!(app.focus_key(&Key::from("prop-text-label")));
    app.render();

    // Type characters that would otherwise quit (`q`), open docs (`/`), or copy (`c`).
    type_text(&mut app, " q/c");
    assert_eq!(app.focused_key(), Some(&Key::from("prop-text-label")));

    // Esc exits the text input instead of quitting the app.
    send_key(&mut app, KeyCode::Esc);
    assert_ne!(app.focused_key(), Some(&Key::from("prop-text-label")));

    // A variant change and preview click should both preserve a custom label.
    send_key(&mut app, KeyCode::Char('v'));
    app.dispatch(Message::PreviewClicked).unwrap();
    // Now copy the emitted code and confirm the edited label is reflected.
    send_key(&mut app, KeyCode::Char('c'));
    let payload = copied.borrow().last().cloned().expect("copied button code");
    assert!(payload.contains("Button::new(\"Pause q/c\")"), "{payload}");
}

#[test]
fn responsive_preview_and_fit_follow_the_available_stage() {
    let mut app = TestBackend::new(Playground::new());
    let lipan = THEMES.iter().position(|theme| theme.id == "lipan").unwrap();
    for (w, h, name, themed) in [
        (48, 20, "Table", false),
        (48, 20, "ProgressBar", true),
        (100, 17, "ProgressBar", true),
        (80, 24, "List", false),
        (72, 18, "Table", true),
        (120, 21, "Frame", false),
        (112, 20, "Input", false),
        (120, 34, "Text", false),
    ] {
        app.set_viewport(Rect { x: 0, y: 0, w, h });
        app.state_mut().index = CATALOG
            .iter()
            .position(|widget| widget.name == name)
            .unwrap();
        app.state_mut().theme_idx = if themed { lipan } else { 0 };
        app.state_mut().preview_size = PreviewSize::Auto;
        app.render();
        let stage = Key::from("preview-stage");
        let bounds = app.rect_of_key(&stage).unwrap_or_default();
        let frame = app.capture_frame().plain_text();
        assert!(bounds.h >= 5, "{w}×{h} {name} {bounds:?}\n{frame}");
        if !themed {
            let constructor = format!("{name}::new(");
            assert!(frame.contains(&constructor), "{w}×{h} {name}\n{frame}");
        }
        if name == "Table" && !themed {
            assert!(frame.contains("Service"), "{frame}");
            app.focus_prev();
            send_key(&mut app, KeyCode::End);
            let scrolled = app.capture_frame().plain_text();
            let code = app.state().current_code();
            assert!(
                scrolled.contains(code.lines().last().unwrap().trim()),
                "{scrolled}"
            );
            assert!(scrolled.contains("Service"), "{scrolled}");
        }
        let (target_w, target_h) = if name == "List" { (28, 6) } else { (72, 16) };
        app.state_mut().preview_size = PreviewSize::Fixed {
            w: target_w,
            h: target_h,
        };
        app.render();
        let actual = app.rect_of_key(&stage).unwrap();
        let frame = app.capture_frame().plain_text();
        assert_eq!(
            (actual.w, actual.h),
            (target_w.min(bounds.w - 2), target_h.min(bounds.h - 2)),
            "{frame}"
        );
        let fit = format!("fit {}×{}", actual.w, actual.h);
        assert!(frame.contains(&fit), "{frame}");
    }
}

#[test]
fn responsive_builder_starts_at_the_constructor_after_sidebar_navigation() {
    let mut app = TestBackend::new_with_viewport(
        Playground::new(),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 24,
        },
    );
    app.render();
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "Table");
    send_key(&mut app, KeyCode::Enter);
    app.focus_prev();
    send_key(&mut app, KeyCode::End);
    let scrolled = app.capture_frame().plain_text();
    assert!(!scrolled.contains("Table::new()"), "{scrolled}");

    send_key(&mut app, KeyCode::Tab);
    send_key(&mut app, KeyCode::Down);
    let frame = app.capture_frame().plain_text();
    assert!(frame.contains("Frame::new()"), "{frame}");
}

#[test]
fn responsive_properties_reach_the_last_control() {
    for (w, h) in [(48, 20), (80, 24)] {
        let mut app = TestBackend::new_with_viewport(Playground::new(), Rect { x: 0, y: 0, w, h });
        app.state_mut().index = CATALOG
            .iter()
            .position(|widget| widget.name == "Text")
            .unwrap();
        app.render();
        assert!(app.focus_key(&Key::from("prop-text-content")));
        for _ in 0..4 {
            send_key(&mut app, KeyCode::Tab);
        }
        let frame = app.capture_frame().plain_text();
        assert_eq!(
            app.focused_key(),
            Some(&Key::from("prop-overflow")),
            "{frame}"
        );
        assert!(frame.contains("Overflow"), "{frame}");
        send_key(&mut app, KeyCode::Enter);
        assert!(app.state().current_code().contains("Overflow::Ellipsis"));
    }
}

#[test]
fn narrow_terminal_supports_widget_search_theme_and_copy() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 48,
            h: 20,
        },
    );
    app.render();

    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "Badge");
    send_key(&mut app, KeyCode::Enter);
    send_key(&mut app, KeyCode::Char('v'));
    send_key(&mut app, KeyCode::Char('T'));
    send_key(&mut app, KeyCode::Char('c'));

    let payload = copied.borrow().last().cloned().expect("copied badge code");
    assert!(payload.contains("Badge::new("), "{payload}");
    assert!(payload.contains(".border(true)"), "{payload}");
    assert!(payload.contains("Theme::lipan()"), "{payload}");
}

#[test]
fn copied_builder_code_compiles_and_matches_preview_cells() {
    struct Case {
        name: String,
        w: u16,
        h: u16,
        code: String,
        expected_cells: String,
    }

    let mut cases = Vec::new();

    // 1. End-to-end interactive flow from docs/design/developer-tools.md:
    //    Find a widget by name, change a property and the theme, resize, and copy the code.
    {
        let (clipboard, copied) = RecordingClipboard::new();
        let mut app = TestBackend::new_with_app_and_viewport(
            test_app(clipboard),
            Playground::new(),
            (),
            Rect {
                x: 0,
                y: 0,
                w: 120,
                h: 36,
            },
        );
        app.render();

        // Find Button by name, switch to Filled variant, apply Dracula theme, pick 40x8 size, copy.
        send_key(&mut app, KeyCode::Char('f'));
        type_text(&mut app, "Button");
        send_key(&mut app, KeyCode::Enter);
        assert!(app.focus_key(&Key::from("prop-variant")));
        app.render();
        send_key(&mut app, KeyCode::Enter);
        send_key(&mut app, KeyCode::Char('t'));
        type_text(&mut app, "dracula");
        send_key(&mut app, KeyCode::Enter);
        send_key(&mut app, KeyCode::Char('s'));
        send_key(&mut app, KeyCode::Char('s'));
        // Move focus away from the preview so preview cells match unfocused standalone code.
        assert!(app.focus_key(&Key::from("widget-list")));
        app.render();
        send_key(&mut app, KeyCode::Char('c'));

        let code = copied.borrow().last().cloned().expect("copied code");
        let stage_rect = app
            .rect_of_key(&Key::from("preview-stage"))
            .expect("preview-stage rect");
        assert_eq!((stage_rect.w, stage_rect.h), (40, 8));
        let frame = app.capture_frame();
        cases.push(Case {
            name: "interactive_button_dracula_40x8".to_owned(),
            w: stage_rect.w,
            h: stage_rect.h,
            code,
            expected_cells: extract_stage_cells(&frame, stage_rect),
        });
    }

    // 2. Interactive flow with a light theme (Solarized Light) + modified ProgressBar.
    {
        let (clipboard, copied) = RecordingClipboard::new();
        let mut app = TestBackend::new_with_app_and_viewport(
            test_app(clipboard),
            Playground::new(),
            (),
            Rect {
                x: 0,
                y: 0,
                w: 120,
                h: 36,
            },
        );
        app.render();
        send_key(&mut app, KeyCode::Char('+'));
        send_key(&mut app, KeyCode::Char('v'));
        send_key(&mut app, KeyCode::Char('t'));
        type_text(&mut app, "solarized light");
        send_key(&mut app, KeyCode::Enter);
        send_key(&mut app, KeyCode::Char('s'));
        send_key(&mut app, KeyCode::Char('c'));

        let code = copied.borrow().last().cloned().expect("copied code");
        let stage_rect = app
            .rect_of_key(&Key::from("preview-stage"))
            .expect("preview-stage rect");
        let frame = app.capture_frame();
        cases.push(Case {
            name: "interactive_progress_solarized_light".to_owned(),
            w: stage_rect.w,
            h: stage_rect.h,
            code,
            expected_cells: extract_stage_cells(&frame, stage_rect),
        });
    }

    // 3. Every widget in the catalog (default theme + ANSI + Nord rotating) captured from Playground.
    let sample_themes = ["default", "nord", "ansi", "solarized_light"]
        .map(|id| THEMES.iter().position(|theme| theme.id == id).unwrap());
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 124,
            h: 38,
        },
    );
    // Workspace feature unification can add DevTools commands that the starter
    // app doesn't have. Match its registry before comparing every palette cell.
    app.dispatch(Message::UseStarterCommands).unwrap();
    app.render();
    // The fixed 40×8 stage also exercises the QR fallback in copied code.
    send_key(&mut app, KeyCode::Char('s'));
    send_key(&mut app, KeyCode::Char('s'));

    for (idx, meta) in CATALOG.iter().enumerate() {
        app.dispatch(Message::SelectWidget(idx)).unwrap();
        app.dispatch(Message::SelectTheme(
            sample_themes[idx % sample_themes.len()],
        ))
        .unwrap();
        app.render();
        send_key(&mut app, KeyCode::Char('c'));

        let code = copied.borrow().last().cloned().expect("copied widget code");
        let stage_rect = app
            .rect_of_key(&Key::from("preview-stage"))
            .expect("preview-stage rect");
        let frame = app.capture_frame();
        if meta.id == catalog::WidgetId::QrCode {
            assert!(code.contains(".fit_within((40, 8))"), "{code}");
        }
        cases.push(Case {
            name: format!("catalog_{}", meta.name.to_lowercase()),
            w: stage_rect.w,
            h: stage_rect.h,
            code,
            expected_cells: extract_stage_cells(&frame, stage_rect),
        });

        if meta.id == catalog::WidgetId::StatusBar {
            // With padding off the left label must touch the preview outline.
            assert!(frame.plain_text().contains("│ NORMAL"));
            send_key(&mut app, KeyCode::Char('v'));
            send_key(&mut app, KeyCode::Char('c'));
            let unpadded = app.capture_frame();
            assert!(
                unpadded.plain_text().contains("│NORMAL"),
                "{}",
                unpadded.plain_text()
            );
            cases.push(Case {
                name: "status_bar_unpadded".to_owned(),
                w: stage_rect.w,
                h: stage_rect.h,
                code: copied.borrow().last().cloned().expect("copied status bar"),
                expected_cells: extract_stage_cells(&unpadded, stage_rect),
            });
        }

        if meta.id == catalog::WidgetId::FileTree {
            // Toggle ChangedOnly via `v` and verify the emitted code matches.
            send_key(&mut app, KeyCode::Char('v'));
            send_key(&mut app, KeyCode::Char('c'));
            let changed_only = app.capture_frame();
            cases.push(Case {
                name: "file_tree_changed_only".to_owned(),
                w: stage_rect.w,
                h: stage_rect.h,
                code: copied
                    .borrow()
                    .last()
                    .cloned()
                    .expect("copied file_tree changed_only"),
                expected_cells: extract_stage_cells(&changed_only, stage_rect),
            });
            send_key(&mut app, KeyCode::Char('v'));
        }

        if meta.id == catalog::WidgetId::CommandPalette {
            // Toggle show_disabled off via `v` and verify cell parity.
            send_key(&mut app, KeyCode::Char('v'));
            send_key(&mut app, KeyCode::Char('c'));
            let enabled_only = app.capture_frame();
            cases.push(Case {
                name: "command_palette_enabled_only".to_owned(),
                w: stage_rect.w,
                h: stage_rect.h,
                code: copied
                    .borrow()
                    .last()
                    .cloned()
                    .expect("copied command_palette enabled_only"),
                expected_cells: extract_stage_cells(&enabled_only, stage_rect),
            });
            send_key(&mut app, KeyCode::Char('v'));
        }

        // A demo can expose a toggle, a multi-way choice, or no variant.
        // Include every variant reached by a single shortcut without keeping
        // a second list of supported widgets here.
        let original = app.state().current_code();
        send_key(&mut app, KeyCode::Char('v'));
        if app.state().current_code() != original {
            send_key(&mut app, KeyCode::Char('c'));
            let toggled = app.capture_frame();
            cases.push(Case {
                name: format!("catalog_{}_toggled", meta.name.to_lowercase()),
                w: stage_rect.w,
                h: stage_rect.h,
                code: copied
                    .borrow()
                    .last()
                    .cloned()
                    .expect("copied toggled code"),
                expected_cells: extract_stage_cells(&toggled, stage_rect),
            });
            send_key(&mut app, KeyCode::Char('r'));
        }
    }

    // Use the starter's default features so copied expressions work in a
    // fresh project with `use tui_lipan::prelude::*;` in scope.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let target_base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root.join("target"));
    let probe_root = target_base.join("playground-code-probe");
    let probe_crate = probe_root.join("crate");
    let probe_target = probe_root.join("target");

    let probe_manifest = format!(
        "[package]\nname = \"playground-code-probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\n\n[dependencies]\ntui-lipan = {{ path = {:?} }}\n",
        workspace_root.display().to_string()
    );
    // Keep the default snippets honest even when the CLI itself enables more
    // features. Compile the optional examples separately with their listed gates.
    let features: std::collections::BTreeSet<_> = CATALOG
        .iter()
        .filter_map(|meta| meta.id.feature().map(|name| format!("tui-lipan/{name}")))
        .collect();
    let probe_manifest = format!(
        "{probe_manifest}\n[features]\ngated = {:?}\n",
        features.into_iter().collect::<Vec<_>>()
    );
    write_if_changed(&probe_crate.join("Cargo.toml"), &probe_manifest);

    let mut main_rs = String::from(
        "use tui_lipan::prelude::*;\nuse tui_lipan::{CapturedFrame, Rect, TestBackend};\n\n\
         struct Snippet(fn() -> Element);\n\n\
         impl Component for Snippet {\n\
             type Properties = ();\n\
             type State = ();\n\
             type Message = ();\n\
             fn create_state(&self, _: &()) {}\n\
             fn update(&mut self, _: (), _: &mut Context<Self>) -> Update { Update::none() }\n\
             fn view(&self, _ctx: &Context<Self>) -> Element { (self.0)() }\n\
         }\n\n\
         fn dump_cells(frame: &CapturedFrame) -> String {\n\
             let mut out = String::new();\n\
             for cell in &frame.cells {\n\
                 out.push_str(&format!(\"{cell:?}\\n\"));\n\
             }\n\
             out\n\
         }\n\n\
         fn main() {\n",
    );

    for (i, case) in cases.iter().enumerate() {
        let gate = if case.code.starts_with("// tui-lipan feature: ") {
            "#[cfg(feature = \"gated\")]"
        } else {
            "#[cfg(not(feature = \"gated\"))]"
        };
        let fn_name = format!("build_{i}");
        main_rs.push_str(&format!(
            "    {gate}\n    fn {fn_name}() -> Element {{\n        ({code}).into()\n    }}\n\
             {gate}\n    {{\n\
                 let mut backend = TestBackend::new_with_viewport(\n\
                     Snippet({fn_name}),\n\
                     Rect {{ x: 0, y: 0, w: {w}, h: {h} }},\n\
                 );\n\
                 backend.render();\n\
                 let _ = backend.pump();\n\
                 let actual = dump_cells(&backend.capture_frame());\n\
                 let expected = {expected:?};\n\
                 if actual != expected {{\n\
                     for (idx, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {{\n\
                         if a != e {{\n\
                             panic!(\"case {} cell {{idx}} mismatch:\\n  actual:   {{a}}\\n  expected: {{e}}\");\n\
                         }}\n\
                     }}\n\
                     panic!(\"case {} length mismatch: actual {{}} vs expected {{}}\", actual.len(), expected.len());\n\
                 }}\n\
             }}\n",
            case.name,
            case.name,
            code = case.code,
            w = case.w,
            h = case.h,
            expected = case.expected_cells,
        ));
    }
    main_rs.push_str("}\n");

    write_if_changed(&probe_crate.join("src/main.rs"), &main_rs);

    let jobs = std::env::var("CARGO_BUILD_JOBS").unwrap_or_else(|_| "2".to_owned());
    for flags in [&[][..], &["--features", "gated"][..]] {
        let output = Command::new("cargo")
            .args(["run", "--quiet"])
            .args(flags)
            .arg("--manifest-path")
            .arg(probe_crate.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", &probe_target)
            .env("CARGO_BUILD_JOBS", &jobs)
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            .output()
            .expect("run playground code probe");

        assert!(
            output.status.success(),
            "emitted builder code probe failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn shortcuts_respect_modifiers_and_preview_editing() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "Input");
    send_key(&mut app, KeyCode::Enter);
    assert!(app.focus_key(&Key::from("preview-input")));
    app.render();
    send_key(&mut app, KeyCode::Esc);
    assert_ne!(app.focused_key(), Some(&Key::from("preview-input")));
    send_key(&mut app, KeyCode::Char('c'));
    assert_eq!(copied.borrow().len(), 1);
    copied.borrow_mut().clear();
    app.send_key(KeyEvent::new(KeyCode::Char('c'), KeyMods::CTRL))
        .unwrap();
    assert!(copied.borrow().is_empty());
}

#[test]
fn find_every_renderable_widget_with_its_required_feature() {
    let api: serde_json::Value = serde_json::from_str(include_str!("../widgets/api.json")).unwrap();
    let mut app = TestBackend::new(Playground::new());
    app.render();
    let widgets = api["widgets"].as_object().unwrap();
    let helpers = ["TerminalPty", "TerminalScreen"];
    assert_eq!(CATALOG.len() + helpers.len(), widgets.len());
    for (name, widget) in widgets {
        // These terminal helpers are not renderable widgets.
        if helpers.contains(&name.as_str()) {
            continue;
        }
        let feature = widget["features"][0].as_str();
        send_key(&mut app, KeyCode::Char('f'));
        type_text(&mut app, name);
        send_key(&mut app, KeyCode::Enter);
        assert_eq!(CATALOG[app.state().index].name, name);
        assert_eq!(CATALOG[app.state().index].id.feature(), feature, "{name}");
        let code = app.state().current_code();
        if let Some(feature) = feature {
            assert!(
                code.starts_with(&format!("// tui-lipan feature: {feature}\n")),
                "{code}"
            );
        }
        if name == "ManagedTerminal" {
            assert!(code.contains(".auto_start(false)"));
            assert!(
                app.capture_frame()
                    .plain_text()
                    .contains("Waiting for launch")
            );
        }
    }
}

#[test]
fn recorder_counts_the_chosen_key_and_escape_returns_to_the_picker() {
    let mut app = TestBackend::new(Playground::new());
    let index = CATALOG
        .iter()
        .position(|meta| meta.name == "KeyCapture")
        .unwrap();
    app.dispatch(Message::SelectWidget(index)).unwrap();
    send_key(&mut app, KeyCode::Char('v'));
    assert!(app.focus_key(&"recorder".into()));
    send_key(&mut app, KeyCode::F(2));
    assert!(app.capture_frame().plain_text().contains("Press F3 · 0"));
    send_key(&mut app, KeyCode::F(3));
    assert!(app.capture_frame().plain_text().contains("Press F3 · 1"));
    send_key(&mut app, KeyCode::Esc);
    assert!(app.has_focus_within_key("widget-list"));
    send_key(&mut app, KeyCode::Char('r'));
    assert!(app.capture_frame().plain_text().contains("Press F2 · 0"));
}

fn wide_preview(name: &str) -> TestBackend<Playground> {
    let mut app = TestBackend::new_with_viewport(
        Playground::new(),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 24,
        },
    );
    let index = CATALOG.iter().position(|meta| meta.name == name).unwrap();
    app.dispatch(Message::SelectWidget(index)).unwrap();
    app.render();
    app
}

fn preview_text(app: &TestBackend<Playground>) -> String {
    let stage = app.rect_of_key(&"preview-stage".into()).unwrap();
    extract_stage_text(&app.capture_frame(), stage)
}

#[test]
fn flow_preview_wraps_and_obeys_the_row_limit() {
    let mut app = wide_preview("Flow");
    let two = preview_text(&app);
    send_key(&mut app, KeyCode::Char('v'));
    let one = preview_text(&app);
    assert!(
        two.contains("input") && !one.contains("input"),
        "{two}\n{one}"
    );
    assert!(one.contains('+'), "{one}");
}

#[test]
fn pan_preview_keeps_wheel_movement_across_a_render() {
    let mut app = wide_preview("PanView");
    let stage = app.rect_of_key(&"preview-stage".into()).unwrap();
    let before = preview_text(&app);
    assert!(
        before.contains("Market") && !before.contains("Harbor"),
        "{before}"
    );
    assert!(
        app.send_mouse(MouseEvent {
            kind: tui_lipan::core::event::MouseKind::ScrollDown,
            x: stage.x as u16 + 1,
            y: stage.y as u16,
            mods: KeyMods::SHIFT,
        })
        .unwrap()
    );
    app.render();
    let after = preview_text(&app);
    assert!(!after.contains("Market"), "{after}");
    send_key(&mut app, KeyCode::Char('r'));
    assert_eq!(preview_text(&app), before);
}

#[test]
fn qr_preview_shows_a_fallback_instead_of_a_partial_symbol() {
    let mut app = wide_preview("QrCode");
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    });
    app.render();
    assert!(preview_text(&app).contains('█'));
    app.dispatch(Message::SetText(
        "text",
        "https://example.com/products/featured".into(),
    ))
    .unwrap();
    app.render();
    let too_large = preview_text(&app);
    assert!(
        !too_large.contains('█') && too_large.contains("QR"),
        "{too_large}"
    );
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 120,
        h: 36,
    });
    app.render();
    assert!(preview_text(&app).contains('█'));
    send_key(&mut app, KeyCode::Char('r'));
    send_key(&mut app, KeyCode::Char('s'));
    let small = preview_text(&app);
    assert!(!small.contains('█') && small.contains("QR"), "{small}");
}

#[test]
fn auto_stage_fits_tall_samples_without_hiding_controls() {
    let mut app = TestBackend::new(Playground::new());
    for w in [80, 120] {
        app.set_viewport(Rect {
            x: 0,
            y: 0,
            w,
            h: 24,
        });
        for (name, needed) in [("ClassDiagram", 14), ("ErDiagram", 14), ("QrCode", 15)] {
            app.state_mut().index = CATALOG
                .iter()
                .position(|widget| widget.name == name)
                .unwrap();
            app.render();
            let stage = app.rect_of_key(&Key::from("preview-stage")).unwrap();
            let text = app.capture_frame().plain_text();
            assert!(
                stage.h >= needed && stage.w >= 29,
                "{name} {stage:?}\n{text}"
            );
            assert!(text.contains(&format!("{name}::new(")), "{text}");
            assert!(app.focus_key(&Key::from("prop-variant")), "{text}");
            app.render();
            let source = app.state().current_code();
            send_key(&mut app, KeyCode::Enter);
            assert_ne!(source, app.state().current_code(), "{name}");
        }
    }
}

#[test]
fn direct_help_opens_the_widget_article() {
    for widget in CATALOG {
        let body = crate::guide::article_for_widget(widget.name).expect(widget.name);
        assert!(
            !body.lines().next().unwrap().contains('→'),
            "{}",
            widget.name
        );
    }
}

#[test]
fn pagination_emits_bracket_explicitly_and_hides_unused_controls() {
    let mut config = WidgetConfig::default_for(catalog::WidgetId::PaginationBar);
    config.cycle_choice("button_variant", 1);
    assert!(
        config
            .emit_widget_code()
            .contains(".button_variant(ButtonVariant::Bracket)")
    );
    config.set_bool("compact", true);
    assert!(
        !config
            .prop_specs()
            .iter()
            .any(|spec| matches!(spec.id, "show_first_last" | "button_variant"))
    );
}

#[test]
fn overlay_previews_stay_bounded_and_do_not_steal_focus() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();

    // Fix preview stage to 40x8 so bounded layout is checked explicitly.
    send_key(&mut app, KeyCode::Char('s'));
    send_key(&mut app, KeyCode::Char('s'));

    for (query, expected_snippet, expected_text) in [
        ("Modal", "OverlayScope::Local", "Deploy release"),
        ("CommandPalette", "OverlayScope::Local", "Save file"),
        ("SearchPalette", "SearchPalette::new()", "Open file"),
        ("Select", "Select::new()", "Dark"),
    ] {
        send_key(&mut app, KeyCode::Char('f'));
        type_text(&mut app, query);
        send_key(&mut app, KeyCode::Enter);

        // Navigating to overlay/picker previews must keep focus on the sidebar list
        // and never let the preview stage steal focus.
        assert!(
            app.has_focus_within_key("widget-list"),
            "{query} stole focus from widget-list"
        );
        assert!(
            !app.has_focus_within_key("preview-stage"),
            "{query} stole focus into preview-stage"
        );
        let stage = app
            .rect_of_key(&Key::from("preview-stage"))
            .expect("preview-stage rect");
        assert_eq!((stage.w, stage.h), (40, 8), "{query} escaped bounded stage");

        let preview_text = extract_stage_text(&app.capture_frame(), stage);
        assert!(
            preview_text.contains(expected_text),
            "{query} preview:\n{preview_text}"
        );

        // Global shortcuts remain active without focus trapping.
        send_key(&mut app, KeyCode::Char('c'));
        let payload = copied.borrow().last().cloned().expect("copied code");
        assert!(
            payload.contains(expected_snippet),
            "{query} code:\n{payload}"
        );
    }

    // CommandPalette uses namespaced demo IDs and `v` toggles disabled commands.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "CommandPalette");
    send_key(&mut app, KeyCode::Enter);
    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    let before = extract_stage_text(&app.capture_frame(), stage);
    assert!(before.contains("Publish crate"), "{before}");
    send_key(&mut app, KeyCode::Char('c'));
    let palette_code = copied
        .borrow()
        .last()
        .cloned()
        .expect("copied CommandPalette code");
    assert!(
        palette_code.contains("lipan.playground.demo.file.save")
            && palette_code.contains("lipan.playground.demo.view.wrap")
            && palette_code.contains("lipan.playground.demo.build.publish"),
        "{palette_code}"
    );
    send_key(&mut app, KeyCode::Char('v'));
    let after = extract_stage_text(&app.capture_frame(), stage);
    assert!(!after.contains("Publish crate"), "{after}");
    assert!(app.has_focus_within_key("widget-list"));
    assert!(!app.has_focus_within_key("preview-stage"));

    // Focusing TextArea preview allows typing without triggering global shortcuts,
    // and Esc returns focus to widget-list instead of quitting.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "TextArea");
    send_key(&mut app, KeyCode::Enter);
    assert!(app.focus_key(&Key::from("preview-text-area")));
    app.render();
    type_text(&mut app, "qc");
    assert_eq!(app.focused_key(), Some(&Key::from("preview-text-area")));
    send_key(&mut app, KeyCode::Esc);
    assert!(app.has_focus_within_key("widget-list"));
    assert!(!app.has_focus_within_key("preview-stage"));
}

#[test]
fn file_tree_preview_is_in_memory_and_editable() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();

    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "FileTree");
    send_key(&mut app, KeyCode::Enter);

    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    let preview = extract_stage_text(&app.capture_frame(), stage);
    assert!(preview.contains("workspace"), "{preview}");
    assert!(preview.contains("main.rs"), "{preview}");
    assert!(preview.contains("Cargo.toml"), "{preview}");
    assert!(preview.contains("+12 -3"), "{preview}");

    // Toggle ChangedOnly via `v` and confirm virtual projection updates live.
    send_key(&mut app, KeyCode::Char('v'));
    let changed = extract_stage_text(&app.capture_frame(), stage);
    assert!(changed.contains("main.rs"), "{changed}");
    assert!(!changed.contains("Cargo.toml"), "{changed}");

    // Toggle show_hidden via property control and verify virtual `.github` appears.
    send_key(&mut app, KeyCode::Char('v'));
    app.dispatch(Message::SetBool("show_hidden", true)).unwrap();
    app.render();
    let with_hidden = extract_stage_text(&app.capture_frame(), stage);
    assert!(with_hidden.contains(".github"), "{with_hidden}");

    send_key(&mut app, KeyCode::Char('c'));
    let payload = copied
        .borrow()
        .last()
        .cloned()
        .expect("copied FileTree code");
    assert!(
        payload.contains("FileTree::new(\"/workspace\")"),
        "{payload}"
    );
    assert!(
        payload.contains("FileTreeEntrySource::provided("),
        "{payload}"
    );
    assert!(
        payload.contains("FileTreeChangeSource::provided("),
        "{payload}"
    );
    assert!(payload.contains(".show_hidden(true)"), "{payload}");
}

#[test]
fn expanded_widgets_work_on_compact_screens_and_keyboard_navigation() {
    let mut app = TestBackend::new(Playground::new());
    let new_widgets = [
        "TextArea",
        "Select",
        "MultiSelect",
        "Tree",
        "FileTree",
        "Modal",
        "CommandPalette",
        "SearchPalette",
    ];
    for (w, h) in [(48, 20), (80, 24)] {
        app.set_viewport(Rect { x: 0, y: 0, w, h });
        for name in new_widgets {
            app.state_mut().index = CATALOG
                .iter()
                .position(|widget| widget.name == name)
                .expect(name);
            app.state_mut().theme_idx = 0;
            app.state_mut().preview_size = PreviewSize::Auto;
            app.render();
            let bounds = app
                .rect_of_key(&Key::from("preview-stage"))
                .unwrap_or_default();
            let frame = app.capture_frame().plain_text();
            assert!(bounds.h >= 5, "{w}×{h} {name} {bounds:?}\n{frame}");
            let constructor = format!("{name}::new(");
            assert!(frame.contains(&constructor), "{w}×{h} {name}\n{frame}");
        }
    }

    // Verify sidebar keyboard navigation walks across all new widgets cleanly.
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 120,
        h: 30,
    });
    app.state_mut().index = CATALOG
        .iter()
        .position(|widget| widget.name == "TextArea")
        .unwrap();
    app.render();
    assert!(app.focus_key(&Key::from("widget-list")));
    app.render();
    for expected in &new_widgets[1..] {
        send_key(&mut app, KeyCode::Down);
        assert_eq!(CATALOG[app.state().index].name, *expected);
        assert!(app.has_focus_within_key("widget-list"));
        assert!(!app.has_focus_within_key("preview-stage"));
    }
}

#[test]
fn interactive_file_tree_tree_and_search_palette_reset_stay_in_sync() {
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();

    // 1. FileTree: interactive folder toggle updates live preview AND copied expanded_paths.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "FileTree");
    send_key(&mut app, KeyCode::Enter);
    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    assert!(app.focus_key(&Key::from("preview-file-tree")));
    app.render();
    // Row 0 is /workspace, row 1 is docs (collapsed by default). Move down to docs and expand.
    send_key(&mut app, KeyCode::Down);
    send_key(&mut app, KeyCode::Right);
    let expanded_preview = extract_stage_text(&app.capture_frame(), stage);
    assert!(expanded_preview.contains("guide.md"), "{expanded_preview}");
    send_key(&mut app, KeyCode::Esc);
    send_key(&mut app, KeyCode::Char('c'));
    let file_tree_code = copied.borrow().last().cloned().expect("copied file tree");
    assert!(
        file_tree_code.contains(".expanded_paths([\"/workspace/docs\", \"/workspace/src\"])"),
        "{file_tree_code}"
    );
    // Reset restores default expanded_paths.
    send_key(&mut app, KeyCode::Char('r'));
    let reset_preview = extract_stage_text(&app.capture_frame(), stage);
    assert!(!reset_preview.contains("guide.md"), "{reset_preview}");

    // 2. Tree: toggling crates ([1]), src ([0]), and root ([]) all work in preview and code.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "Tree");
    send_key(&mut app, KeyCode::Enter);
    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    assert!(app.focus_key(&Key::from("preview-tree")));
    app.render();
    // Initial selection is row 1 (`src`). Collapse `src` ([0]).
    send_key(&mut app, KeyCode::Left);
    let after_src = extract_stage_text(&app.capture_frame(), stage);
    assert!(!after_src.contains("main.rs"), "{after_src}");
    assert!(after_src.contains("lipan-cli"), "{after_src}");
    // Move down to row 2 (`crates`) and collapse `crates` ([1]).
    send_key(&mut app, KeyCode::Down);
    send_key(&mut app, KeyCode::Left);
    let after_crates = extract_stage_text(&app.capture_frame(), stage);
    assert!(!after_crates.contains("lipan-cli"), "{after_crates}");
    // Move up to row 0 (`workspace`) and collapse root ([]).
    send_key(&mut app, KeyCode::Up);
    send_key(&mut app, KeyCode::Up);
    send_key(&mut app, KeyCode::Left);
    let after_root = extract_stage_text(&app.capture_frame(), stage);
    assert!(!after_root.contains("Cargo.toml"), "{after_root}");
    send_key(&mut app, KeyCode::Esc);
    send_key(&mut app, KeyCode::Char('c'));
    let tree_code = copied.borrow().last().cloned().expect("copied tree");
    assert!(
        tree_code.contains("TreeNode::new(\"workspace\")\n        .expanded(false)"),
        "{tree_code}"
    );
    assert!(
        tree_code.contains("TreeNode::new(\"src\")\n                .expanded(false)"),
        "{tree_code}"
    );
    assert!(
        tree_code.contains("TreeNode::new(\"crates\")\n                .expanded(false)"),
        "{tree_code}"
    );

    // 3. SearchPalette: typing in preview, pressing Esc, then `r` resets the mounted input.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "SearchPalette");
    send_key(&mut app, KeyCode::Enter);
    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    assert!(app.focus_key(&Key::from("preview-search-palette")));
    app.render();
    type_text(&mut app, "branch");
    let filtered = extract_stage_text(&app.capture_frame(), stage);
    assert!(filtered.contains("Switch branch"), "{filtered}");
    assert!(!filtered.contains("Format code"), "{filtered}");
    send_key(&mut app, KeyCode::Esc);
    assert!(app.has_focus_within_key("widget-list"));
    send_key(&mut app, KeyCode::Char('r'));
    let reset_palette = extract_stage_text(&app.capture_frame(), stage);
    assert!(reset_palette.contains("Format code"), "{reset_palette}");
    assert!(reset_palette.contains("Open file"), "{reset_palette}");
    send_key(&mut app, KeyCode::Char('c'));
    let palette_code = copied
        .borrow()
        .last()
        .cloned()
        .expect("copied search palette");
    assert!(!palette_code.contains(".initial_query("), "{palette_code}");
}

#[test]
fn added_widgets_render_at_80x24_stay_bounded_and_escape_focus() {
    const ADDED: &[&str] = &[
        "ComboBox",
        "NumberInput",
        "DatePicker",
        "DateRangePicker",
        "TimePicker",
        "Form",
        "HexArea",
        "Hyperlink",
        "Spinner",
        "Divider",
        "Splitter",
        "Chart",
        "Heatmap",
        "LogView",
        "Popover",
        "DraggableTabBar",
        "Flowchart",
        "Tooltip",
        "ContextMenu",
    ];

    let mut app = TestBackend::new(Playground::new());
    for (w, h) in [(48, 20), (80, 24)] {
        app.set_viewport(Rect { x: 0, y: 0, w, h });
        for name in ADDED {
            app.state_mut().index = CATALOG
                .iter()
                .position(|widget| widget.name == *name)
                .expect(name);
            app.state_mut().theme_idx = 0;
            app.state_mut().preview_size = PreviewSize::Auto;
            app.render();
            let _ = app.pump();
            let bounds = app
                .rect_of_key(&Key::from("preview-stage"))
                .unwrap_or_default();
            let frame = app.capture_frame().plain_text();
            assert!(bounds.h >= 5, "{w}×{h} {name} {bounds:?}\n{frame}");
            let prefix = format!("{name}::");
            assert!(frame.contains(&prefix), "{w}×{h} {name}\n{frame}");

            // Compact/stacked integer sliders must render whole integers, never `.0`.
            if matches!(
                *name,
                "DatePicker" | "NumberInput" | "TimePicker" | "ComboBox"
            ) {
                for bad in ["10.0", "40.0", "9.0", "30.0", "0.0"] {
                    assert!(
                        !frame.contains(&format!(" {bad}")),
                        "{w}×{h} {name} rendered float slider value {bad}:\n{frame}"
                    );
                }
            }
            if w == 80 && matches!(*name, "DatePicker" | "DateRangePicker") {
                let stage_text = extract_stage_text(&app.capture_frame(), bounds);
                assert!(
                    stage_text.contains("29 30"),
                    "80×24 {name} clipped last week of June:\n{stage_text}"
                );
            }
        }
    }

    // Bordered DatePicker at 80×24 also keeps the full month (including day 30) on screen,
    // and TimePicker exposes separate Hour and Minute controls.
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 24,
    });
    app.state_mut().index = CATALOG
        .iter()
        .position(|widget| widget.name == "DatePicker")
        .unwrap();
    app.state_mut().preview_size = PreviewSize::Auto;
    app.render();
    send_key(&mut app, KeyCode::Char('v'));
    app.dispatch(Message::SetRange("day", 30)).unwrap();
    app.render();
    let dp_stage = app.rect_of_key(&Key::from("preview-stage")).unwrap();
    let dp_text = extract_stage_text(&app.capture_frame(), dp_stage);
    assert!(
        dp_text.contains("29 30"),
        "80×24 bordered DatePicker clipped last week:\n{dp_text}"
    );

    app.state_mut().index = CATALOG
        .iter()
        .position(|widget| widget.name == "TimePicker")
        .unwrap();
    app.render();
    let tp_frame = app.capture_frame().plain_text();
    assert!(
        tp_frame.contains("Hour")
            && tp_frame.contains("Minute")
            && !tp_frame.contains("Minute of day"),
        "TimePicker should show separate Hour and Minute sliders:\n{tp_frame}"
    );
    app.dispatch(Message::SetRange("hour", 14)).unwrap();
    app.dispatch(Message::SetRange("minute", 45)).unwrap();
    app.render();
    let tp_updated = app.capture_frame().plain_text();
    assert!(tp_updated.contains("14:45"), "{tp_updated}");
    assert!(
        app.state()
            .current_code()
            .contains("TimeOfDay::new(14, 45)")
            && !app.state().current_code().contains("tui_lipan::TimeOfDay"),
        "{}",
        app.state().current_code()
    );

    // Popover stays bounded in OverlayScope::Local without stealing focus,
    // and ComboBox stays closed by default without stealing focus.
    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::new(),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 34,
        },
    );
    app.render();
    send_key(&mut app, KeyCode::Char('s'));
    send_key(&mut app, KeyCode::Char('s'));

    for (query, expected_code, expected_text) in [
        ("Popover", "OverlayScope::Local", "Inspect metrics"),
        ("Tooltip", "OverlayScope::Local", "Save workspace"),
        ("ContextMenu", "OverlayScope::Local", "Rename"),
        ("ComboBox", "ComboBox::new()", "Rust"),
    ] {
        send_key(&mut app, KeyCode::Char('f'));
        type_text(&mut app, query);
        send_key(&mut app, KeyCode::Enter);
        assert!(
            app.has_focus_within_key("widget-list"),
            "{query} stole focus from widget-list"
        );
        assert!(
            !app.has_focus_within_key("preview-stage"),
            "{query} stole focus into preview-stage"
        );
        let stage = app
            .rect_of_key(&Key::from("preview-stage"))
            .expect("preview-stage rect");
        assert_eq!((stage.w, stage.h), (40, 8));
        let text = extract_stage_text(&app.capture_frame(), stage);
        assert!(text.contains(expected_text), "{query} preview:\n{text}");
        send_key(&mut app, KeyCode::Char('c'));
        let payload = copied.borrow().last().cloned().expect("copied code");
        assert!(payload.contains(expected_code), "{query} code:\n{payload}");
    }

    // Focusing into an interactive preview input and pressing Esc returns focus
    // to widget-list rather than quitting the playground.
    for name in [
        "ComboBox",
        "NumberInput",
        "DatePicker",
        "DateRangePicker",
        "TimePicker",
        "Form",
        "HexArea",
        "LogView",
        "Popover",
        "Tooltip",
        "ContextMenu",
    ] {
        send_key(&mut app, KeyCode::Char('f'));
        type_text(&mut app, name);
        send_key(&mut app, KeyCode::Enter);
        // Tab from widget-list enters preview-stage.
        send_key(&mut app, KeyCode::Tab);
        assert!(
            app.has_focus_within_key("preview-stage"),
            "{name} should receive focus inside preview-stage"
        );
        send_key(&mut app, KeyCode::Esc);
        assert!(
            app.has_focus_within_key("widget-list"),
            "Esc should return focus from {name} to widget-list"
        );
    }

    // ContextMenu preview: submenu opens inside the bounded stage, Esc closes the
    // submenu first, then Esc closes the menu and returns focus to widget-list.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "ContextMenu");
    send_key(&mut app, KeyCode::Enter);
    let stage = app
        .rect_of_key(&Key::from("preview-stage"))
        .expect("preview-stage rect");
    // Tab 1 enters trigger button; Tab 2 enters the open menu list.
    send_key(&mut app, KeyCode::Tab);
    send_key(&mut app, KeyCode::Tab);
    send_key(&mut app, KeyCode::Down);
    send_key(&mut app, KeyCode::Right);
    let with_sub = extract_stage_text(&app.capture_frame(), stage);
    assert!(
        with_sub.contains("JSON") && with_sub.contains("CSV"),
        "ContextMenu submenu should appear inside stage:\n{with_sub}"
    );
    send_key(&mut app, KeyCode::Esc);
    let after_sub_esc = extract_stage_text(&app.capture_frame(), stage);
    assert!(
        !after_sub_esc.contains("JSON") && after_sub_esc.contains("Rename"),
        "First Esc should close only the submenu:\n{after_sub_esc}"
    );
    send_key(&mut app, KeyCode::Esc);
    assert!(
        app.has_focus_within_key("widget-list"),
        "Second Esc should close ContextMenu and return focus to widget-list"
    );
}

#[test]
fn emitted_code_skips_defaults_and_previews_are_deterministic() {
    // Spinner omits default style (Dots) and gap (1), and advancing virtual time
    // does not change its deterministic frame.
    let spinner = WidgetConfig::default_for(catalog::WidgetId::Spinner);
    let spinner_code = spinner.emit_widget_code();
    assert!(!spinner_code.contains(".spinner_style("), "{spinner_code}");
    assert!(!spinner_code.contains(".gap("), "{spinner_code}");

    // NumberInput omits step when set to default 1.0, and omits false bools.
    let mut num = WidgetConfig::default_for(catalog::WidgetId::NumberInput);
    num.cycle_choice("step", -1);
    let num_code = num.emit_widget_code();
    assert!(!num_code.contains(".step("), "{num_code}");
    assert!(!num_code.contains(".required("), "{num_code}");
    assert!(!num_code.contains(".disabled("), "{num_code}");

    // DatePicker omits Sunday week_start, false outside_days, and false border.
    let dp = WidgetConfig::default_for(catalog::WidgetId::DatePicker);
    let dp_code = dp.emit_widget_code();
    assert!(!dp_code.contains(".week_start("), "{dp_code}");
    assert!(!dp_code.contains(".show_outside_days("), "{dp_code}");
    assert!(!dp_code.contains(".border("), "{dp_code}");

    // Chart omits Line mode, true show_grid/show_legend, and false border.
    let mut chart = WidgetConfig::default_for(catalog::WidgetId::Chart);
    chart.cycle_choice("mode", -1);
    let chart_code = chart.emit_widget_code();
    assert!(!chart_code.contains(".mode("), "{chart_code}");
    assert!(!chart_code.contains(".show_grid("), "{chart_code}");
    assert!(!chart_code.contains(".show_legend("), "{chart_code}");
    assert!(!chart_code.contains(".border("), "{chart_code}");

    // HexArea omits default bytes_per_row(16), show_ascii(true), uppercase_hex(true).
    let mut hex = WidgetConfig::default_for(catalog::WidgetId::HexArea);
    hex.cycle_choice("bytes_per_row", 1);
    let hex_code = hex.emit_widget_code();
    assert!(!hex_code.contains(".bytes_per_row("), "{hex_code}");
    assert!(!hex_code.contains(".show_ascii("), "{hex_code}");
    assert!(!hex_code.contains(".uppercase_hex("), "{hex_code}");

    // Deterministic rendering across time advances for Spinner and date/time pickers.
    for name in ["Spinner", "DatePicker", "DateRangePicker", "TimePicker"] {
        let mut app = TestBackend::new_with_viewport(
            Playground::new(),
            Rect {
                x: 0,
                y: 0,
                w: 120,
                h: 34,
            },
        );
        app.state_mut().index = CATALOG
            .iter()
            .position(|widget| widget.name == name)
            .expect(name);
        app.render();
        let before = app.capture_frame().plain_text();
        app.advance(std::time::Duration::from_secs(5));
        app.render();
        let after = app.capture_frame().plain_text();
        assert_eq!(before, after, "{name} drifted after virtual time advance");
    }
}

#[test]
fn registry_catalog_view_is_searchable_non_executing_and_copies_snippet() {
    let dir = tempfile::tempdir().unwrap();
    let manifest_path = dir.path().join("team-widgets.json");
    let manifest = serde_json::json!({
        "schema": "tui-lipan.widget-registry/1",
        "name": "acme-widgets",
        "widgets": [
            {
                "name": "MetricCard",
                "category": "Team Dashboards",
                "description": "Compact KPI card with delta badge",
                "crate": "acme-lipan-widgets",
                "version": "0.3.0",
                "import": "acme_lipan_widgets::MetricCard",
                "features": ["metrics"],
                "tags": ["kpi", "dashboard"],
                "compatibility": {
                    "tui_lipan": ">=0.62",
                    "rust": "1.96",
                    "platforms": ["unix", "windows"],
                    "notes": "Uses halfblock glyphs without truecolor."
                },
                "docs": "Displays a titled metric with an optional trend delta.",
                "properties": [
                    {
                        "name": "delta",
                        "type": "impl Into<Arc<str>>",
                        "default": "None",
                        "description": "Optional trend badge"
                    }
                ],
                "callbacks": [
                    {
                        "name": "on_select",
                        "payload": "MetricSelectEvent",
                        "description": "Fired when activated"
                    }
                ],
                "example": "use tui_lipan::prelude::*;\nMetricCard::new(\"Requests\", \"1,240/s\").delta(\"+4.2%\").into()"
            }
        ]
    });
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    let mut loaded = crate::widgets::load_registries(&[manifest_path]).unwrap();
    let widget = &mut loaded.widgets[0];
    let example = widget.example.take();
    for code in [
        "use acme_lipan_widgets::{Other, MetricCard};",
        "acme_lipan_widgets::MetricCard::new()",
    ] {
        widget.example = Some(code.to_owned());
        let snippet = registry_view::copy_snippet(widget);
        assert!(
            !snippet.contains("use acme_lipan_widgets::MetricCard;"),
            "{snippet}"
        );
    }
    widget.example = example;

    let (clipboard, copied) = RecordingClipboard::new();
    let mut app = TestBackend::new_with_app_and_viewport(
        test_app(clipboard),
        Playground::with_registries(loaded),
        (),
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 36,
        },
    );
    app.render();

    // Toolbar advertises the Registry catalog when --registry is loaded.
    let initial = app.capture_frame().plain_text();
    assert!(initial.contains("Registry R"), "{initial}");

    // 1. Dedicated Registry catalog search (`R`) matches by tag and opens non-executing detail view.
    send_key(&mut app, KeyCode::Char('R'));
    let search_frame = app.capture_frame().plain_text();
    assert!(search_frame.contains("Registry catalog"), "{search_frame}");
    assert!(search_frame.contains("no code executed"), "{search_frame}");
    type_text(&mut app, "kpi");
    send_key(&mut app, KeyCode::Enter);

    let detail = app.capture_frame().plain_text();
    assert!(detail.contains("MetricCard"), "{detail}");
    assert!(
        detail.contains("Read-only offline registry entry"),
        "{detail}"
    );
    assert!(
        detail.contains("acme_lipan_widgets::MetricCard"),
        "{detail}"
    );
    assert!(detail.contains("Compatibility"), "{detail}");
    assert!(detail.contains(">=0.62"), "{detail}");

    // Scroll down to verify docs, properties, callbacks and example are rendered.
    send_key(&mut app, KeyCode::End);
    let bottom = app.capture_frame().plain_text();
    assert!(
        bottom.contains("MetricCard::new(\"Requests\", \"1,240/s\")")
            || detail.contains("MetricCard::new(\"Requests\", \"1,240/s\")"),
        "top:\n{detail}\nbottom:\n{bottom}"
    );
    assert!(
        bottom.contains("on_select") || detail.contains("on_select"),
        "top:\n{detail}\nbottom:\n{bottom}"
    );

    // Copy snippet copies feature comment, import and example without executing anything.
    send_key(&mut app, KeyCode::Char('c'));
    let payload = copied
        .borrow()
        .last()
        .cloned()
        .expect("copied registry snippet");
    assert!(payload.contains("// Cargo feature: metrics"), "{payload}");
    assert!(
        payload.contains("use acme_lipan_widgets::MetricCard;"),
        "{payload}"
    );
    assert!(
        payload.contains("MetricCard::new(\"Requests\""),
        "{payload}"
    );

    // Esc returns to Registry search, second Esc returns to Demo playground.
    send_key(&mut app, KeyCode::Esc);
    assert!(
        app.capture_frame()
            .plain_text()
            .contains("Registry catalog")
    );
    send_key(&mut app, KeyCode::Esc);
    assert!(app.capture_frame().plain_text().contains("Playground"));

    // 2. Unified widget search (`f`) and docs reference (`/`) also find registry widgets.
    send_key(&mut app, KeyCode::Char('f'));
    type_text(&mut app, "MetricCard");
    send_key(&mut app, KeyCode::Enter);
    assert!(app.capture_frame().plain_text().contains("catalog only"));
    send_key(&mut app, KeyCode::Esc);
    send_key(&mut app, KeyCode::Esc);

    send_key(&mut app, KeyCode::Char('/'));
    type_text(&mut app, "MetricCard");
    send_key(&mut app, KeyCode::Enter);
    assert!(
        app.capture_frame()
            .plain_text()
            .contains("acme_lipan_widgets::MetricCard")
    );

    // 3. Narrow terminal stays readable.
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 48,
        h: 20,
    });
    app.render();
    let narrow = app.capture_frame().plain_text();
    assert!(narrow.contains("MetricCard"), "{narrow}");
}
