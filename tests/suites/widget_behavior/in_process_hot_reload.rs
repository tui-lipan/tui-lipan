#[allow(dead_code)]
#[path = "../../../examples/in_process_hot_reload/spec.rs"]
mod spec;

#[allow(dead_code)]
#[path = "../../../examples/in_process_hot_reload/watcher.rs"]
mod watcher;

#[allow(dead_code)]
#[path = "../../../examples/in_process_hot_reload/app.rs"]
mod app;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

use app::{HotReloadLab, LabProps, Msg};
use spec::{BorderKind, ButtonKind, ControlSlot, Orientation, SpecError, SpecErrorKind, ViewSpec};
use watcher::{ReloadFailure, ReloadPayload, WatchConfig, WatchUpdate};

fn write_atomic(path: &Path, content: &str) {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, content).expect("write temp spec");
    fs::rename(&tmp, path).expect("rename temp spec into place");
}

fn wait_until(
    backend: &mut TestBackend<HotReloadLab>,
    timeout: Duration,
    mut predicate: impl FnMut(&TestBackend<HotReloadLab>) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let _ = backend.pump();
        if predicate(backend) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn starter_asset_spec_parses_and_validates() {
    let raw = fs::read_to_string("examples/assets/in_process_hot_reload.json")
        .expect("starter JSON spec should exist");
    let parsed = ViewSpec::parse_json(&raw).expect("starter JSON spec should parse and validate");
    assert_eq!(parsed.schema_version, 1);
    let _theme = parsed
        .theme
        .resolve()
        .expect("starter theme should resolve");
}

#[test]
fn spec_rejects_unknown_fields_bad_schema_and_invalid_values() {
    let base = ViewSpec::default();

    let unknown = r#"{"schema_version":1,"title":"T","bogus":true}"#;
    let err = ViewSpec::parse_json(unknown).expect_err("unknown field should fail");
    assert_eq!(err.kind, SpecErrorKind::Syntax);

    let mut wrong_version = base.clone();
    wrong_version.schema_version = 99;
    let err = wrong_version.validate().expect_err("bad schema version");
    assert_eq!(err.kind, SpecErrorKind::Validation);

    let mut bad_preset = base.clone();
    bad_preset.theme.preset = "nonexistent_theme".to_string();
    let err = bad_preset.validate().expect_err("bad theme preset");
    assert_eq!(err.kind, SpecErrorKind::Validation);

    for malformed_hex in ["#GGGGGG", "#éa", "#ééé", "#12345"] {
        let mut bad_color = base.clone();
        bad_color.theme.overrides.accent = Some(malformed_hex.to_string());
        let err = bad_color
            .validate()
            .expect_err("malformed hex color should fail without panicking");
        assert_eq!(err.kind, SpecErrorKind::Validation);
    }

    let mut dup_slots = base.clone();
    dup_slots.controls.order = vec![ControlSlot::Draft, ControlSlot::Draft];
    let err = dup_slots.validate().expect_err("duplicate control slots");
    assert_eq!(err.kind, SpecErrorKind::Validation);

    let mut zero_weight = base;
    zero_weight.layout.list_weight = 0;
    let err = zero_weight.validate().expect_err("zero flex weight");
    assert_eq!(err.kind, SpecErrorKind::Validation);
}

#[test]
fn in_process_reload_preserves_pid_focus_selection_and_typed_state() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spec_path = dir.path().join("spec.json");
    let initial = ViewSpec::default();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&initial).unwrap());

    let props = LabProps {
        spec_path,
        watch_config: WatchConfig::default(),
        watch_enabled: false,
    };
    let mut backend = TestBackend::new_with_app_and_viewport(
        App::new(),
        HotReloadLab,
        props,
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 30,
        },
    );
    backend.render();

    assert!(backend.focus_key(&Key::from("draft")));
    backend.state_mut().draft = TextInput::new("Ship hot-reload lab");
    backend.dispatch(Msg::AddTask).expect("add task");
    let added_id = backend
        .state()
        .selected_task
        .clone()
        .expect("added task selected");
    assert_eq!(added_id, ItemId::from(106u64));

    backend.state_mut().draft = TextInput::new("in-progress edit");
    backend.state_mut().draft.set_cursor(11);
    backend.state_mut().draft.set_anchor(Some(3));
    backend
        .dispatch(Msg::ToggleOnlyOpen(true))
        .expect("enable open-only filter");
    assert!(backend.focus_key(&Key::from("draft")));
    backend.render();

    let pid_before = backend.state().pid;
    let interactions_before = backend.state().interaction_count;
    let list_rect_before = backend
        .rect_of_key(&Key::from("task-list"))
        .expect("task-list rect before");
    let controls_rect_before = backend
        .rect_of_key(&Key::from("controls-pane"))
        .expect("controls-pane rect before");
    assert!(
        list_rect_before.x < controls_rect_before.x,
        "initial horizontal layout should place list left of controls"
    );

    let mut updated = initial;
    updated.title = "Reloaded Vertical Studio".to_string();
    updated.theme.preset = "dracula".to_string();
    updated.theme.overrides.accent = Some("#FF79C6".to_string());
    updated.layout.orientation = Orientation::Vertical;
    updated.layout.swap_panels = true;
    updated.chrome.border_style = BorderKind::Double;
    updated.chrome.button_variant = ButtonKind::Outlined;
    updated.chrome.dense_rows = true;
    updated.controls.add_label = "Create Item".to_string();
    updated.controls.order = vec![
        ControlSlot::Filter,
        ControlSlot::Progress,
        ControlSlot::Draft,
        ControlSlot::Actions,
    ];

    backend
        .dispatch(Msg::Watch(WatchUpdate::Applied(Box::new(ReloadPayload {
            spec: updated,
            io_duration: Duration::from_micros(15),
            parse_duration: Duration::from_micros(40),
            byte_len: 512,
        }))))
        .expect("apply reload");

    assert_eq!(backend.state().pid, pid_before);
    assert_eq!(backend.state().pid, std::process::id());
    assert_eq!(backend.state().spec_revision, 2);
    assert_eq!(backend.focused_key(), Some(&Key::from("draft")));
    assert_eq!(backend.state().selected_task, Some(added_id));
    assert_eq!(backend.state().draft.text(), "in-progress edit");
    assert_eq!(backend.state().draft.cursor(), 11);
    assert_eq!(backend.state().draft.anchor(), Some(3));
    assert!(backend.state().only_open);
    assert_eq!(backend.state().interaction_count, interactions_before);
    assert!(
        backend
            .state()
            .tasks
            .iter()
            .any(|task| task.id == 106 && task.title == "Ship hot-reload lab")
    );

    let list_rect_after = backend
        .rect_of_key(&Key::from("task-list"))
        .expect("task-list rect after");
    let controls_rect_after = backend
        .rect_of_key(&Key::from("controls-pane"))
        .expect("controls-pane rect after");
    assert!(
        controls_rect_after.y < list_rect_after.y,
        "swapped vertical layout should place controls above task list"
    );
    let rendered = backend.capture_frame().plain_text();
    assert!(rendered.contains("Reloaded Vertical Studio"));
    assert!(rendered.contains("Create Item"));
    assert!(rendered.contains("dracula"));
}

#[test]
fn invalid_edit_keeps_last_good_spec_interactive_until_repaired() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spec_path = dir.path().join("spec.json");
    let initial = ViewSpec::default();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&initial).unwrap());

    let mut backend = TestBackend::new_with_app_and_viewport(
        App::new(),
        HotReloadLab,
        LabProps {
            spec_path,
            watch_config: WatchConfig::default(),
            watch_enabled: false,
        },
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 30,
        },
    );
    backend.render();

    assert!(backend.focus_key(&Key::from("task-list")));
    backend.render();

    let rev_before = backend.state().spec_revision;
    backend
        .dispatch(Msg::Watch(WatchUpdate::Rejected(ReloadFailure {
            error: SpecError::syntax("invalid JSON: expected value at line 3 column 1"),
            transient_retries: 2,
        })))
        .expect("reject invalid reload");

    assert_eq!(backend.state().spec_revision, rev_before);
    assert_eq!(backend.state().rejected_edits, 1);
    assert!(backend.state().last_error.is_some());
    assert_eq!(backend.focused_key(), Some(&Key::from("task-list")));

    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("Invalid Spec Edit"));
    assert!(frame.contains("expected value at line 3"));

    backend
        .dispatch(Msg::ToggleSelectedDone)
        .expect("toggle task while error banner shown");
    assert!(
        backend
            .state()
            .tasks
            .iter()
            .find(|t| t.id == 102)
            .expect("task 102")
            .done
    );

    let mut repaired = initial;
    repaired.title = "Recovered Live View".to_string();
    backend
        .dispatch(Msg::Watch(WatchUpdate::Applied(Box::new(ReloadPayload {
            spec: repaired,
            io_duration: Duration::from_micros(10),
            parse_duration: Duration::from_micros(25),
            byte_len: 400,
        }))))
        .expect("apply repaired spec");

    assert!(backend.state().last_error.is_none());
    assert_eq!(backend.state().spec_revision, rev_before + 1);
    assert_eq!(backend.focused_key(), Some(&Key::from("task-list")));
    assert!(
        backend
            .state()
            .tasks
            .iter()
            .find(|t| t.id == 102)
            .expect("task 102")
            .done
    );
    let recovered_frame = backend.capture_frame().plain_text();
    assert!(recovered_frame.contains("Recovered Live View"));
    assert!(!recovered_frame.contains("Invalid Spec Edit"));
}

#[test]
fn live_file_watcher_handles_atomic_transient_and_invalid_saves() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spec_path = dir.path().join("live_spec.json");
    let mut spec = ViewSpec::default();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

    let mut backend = TestBackend::new_with_app_and_viewport(
        App::new(),
        HotReloadLab,
        LabProps {
            spec_path: spec_path.clone(),
            watch_config: WatchConfig {
                debounce: Duration::from_millis(5),
                transient_grace: Duration::from_millis(120),
            },
            watch_enabled: true,
        },
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 30,
        },
    );
    backend.render();
    assert!(backend.focus_key(&Key::from("draft")));
    backend.state_mut().draft.set_cursor(4);
    backend.render();

    assert!(
        wait_until(&mut backend, Duration::from_secs(2), |b| {
            b.state().watcher_ready
        }),
        "watcher should signal readiness"
    );

    // 1. Atomic rename edit updates the UI while preserving focus and state.
    spec.title = "Atomic Edit Applied".to_string();
    spec.theme.preset = "nord".to_string();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

    assert!(
        wait_until(&mut backend, Duration::from_secs(2), |b| {
            b.state().spec_revision >= 2
        }),
        "watcher should apply atomic save"
    );
    assert_eq!(backend.state().spec.title, "Atomic Edit Applied");
    assert_eq!(backend.state().rejected_edits, 0);
    assert_eq!(backend.focused_key(), Some(&Key::from("draft")));
    assert_eq!(backend.state().draft.cursor(), 4);

    // 2. Transient truncated write followed quickly by valid JSON is absorbed within grace window.
    fs::write(&spec_path, "{\"schema_version\": 1, \"title\":").expect("write truncated JSON");
    std::thread::sleep(Duration::from_millis(20));
    spec.title = "Transient Write Survived".to_string();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

    assert!(
        wait_until(&mut backend, Duration::from_secs(2), |b| {
            b.state().spec_revision >= 3
        }),
        "watcher should recover from transient truncated write"
    );
    assert_eq!(backend.state().spec.title, "Transient Write Survived");
    assert_eq!(
        backend.state().rejected_edits,
        0,
        "transient truncated write within grace period should not register as a failure"
    );

    // 3. Persistent invalid JSON surfaces an error banner and retains last-good spec.
    write_atomic(&spec_path, r#"{"schema_version": 1, "unknown_field": 123}"#);
    assert!(
        wait_until(&mut backend, Duration::from_secs(2), |b| {
            b.state().rejected_edits >= 1 && b.state().last_error.is_some()
        }),
        "watcher should report persistent invalid JSON"
    );
    assert_eq!(backend.state().spec.title, "Transient Write Survived");

    // 4. Subsequent valid save clears the error banner and advances revision.
    spec.title = "Recovered From Disk".to_string();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());
    assert!(
        wait_until(&mut backend, Duration::from_secs(2), |b| {
            b.state().spec_revision >= 4 && b.state().last_error.is_none()
        }),
        "watcher should clear error banner on valid recovery save"
    );
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .contains("Recovered From Disk")
    );
}

#[test]
fn watcher_reports_each_persistent_failure_once_until_recovery() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("view.json");
    let mut backend = TestBackend::new_with_props(
        HotReloadLab,
        LabProps {
            spec_path: path.clone(),
            watch_config: WatchConfig {
                debounce: Duration::ZERO,
                transient_grace: Duration::ZERO,
            },
            watch_enabled: true,
        },
    );
    backend.render();
    let timeout = Duration::from_secs(2);
    assert!(wait_until(&mut backend, timeout, |b| {
        b.state().watcher_ready
    }));
    assert_eq!(backend.state().rejected_edits, 1, "missing at startup");

    let valid = serde_json::to_string(&ViewSpec::default()).unwrap();
    for (count, content) in [(2, ""), (3, "{")] {
        write_atomic(&path, content);
        assert!(wait_until(&mut backend, timeout, |b| {
            b.state().rejected_edits >= count
        }));
        // Repeat the save for notify and leave it in place across multiple polls.
        write_atomic(&path, content);
        assert!(
            !wait_until(&mut backend, Duration::from_millis(80), |b| {
                b.state().rejected_edits > count
            }),
            "repeated rejection for {content:?}"
        );
    }

    write_atomic(&path, &valid);
    assert!(wait_until(&mut backend, timeout, |b| {
        b.state().last_error.is_none()
    }));
    write_atomic(&path, "{");
    assert!(wait_until(&mut backend, timeout, |b| {
        b.state().rejected_edits >= 4
    }));
    write_atomic(&path, &valid);
    assert!(wait_until(&mut backend, timeout, |b| {
        b.state().last_error.is_none()
    }));
    assert_eq!(
        backend.state().spec_revision,
        2,
        "restoring identical valid bytes must clear the error"
    );
    assert_eq!(backend.state().rejected_edits, 4);
}

#[test]
fn watcher_catches_immediate_edit_without_readiness_sleep() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spec_path = dir.path().join("race_spec.json");
    let mut spec = ViewSpec::default();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

    let mut backend = TestBackend::new_with_app_and_viewport(
        App::new(),
        HotReloadLab,
        LabProps {
            spec_path: spec_path.clone(),
            watch_config: WatchConfig {
                debounce: Duration::from_millis(5),
                transient_grace: Duration::from_millis(80),
            },
            watch_enabled: true,
        },
        Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 30,
        },
    );

    // Edit immediately without sleeping or waiting for watcher readiness.
    spec.title = "Immediate First Edit Caught".to_string();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

    assert!(
        wait_until(&mut backend, Duration::from_secs(2), |b| {
            b.state().spec_revision >= 2 && b.state().spec.title == "Immediate First Edit Caught"
        }),
        "post-subscribe hash check should catch edits that race with watcher startup"
    );
}

#[test]
fn layout_renders_non_zero_controls_across_viewports() {
    let dir = tempfile::tempdir().expect("tempdir");
    let spec_path = dir.path().join("viewport_spec.json");
    let mut spec = ViewSpec::default();
    write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

    for (orientation, width, height) in [
        (Orientation::Horizontal, 80, 24),
        (Orientation::Horizontal, 120, 30),
        (Orientation::Vertical, 80, 24),
        (Orientation::Vertical, 160, 40),
    ] {
        spec.layout.orientation = orientation;
        write_atomic(&spec_path, &serde_json::to_string_pretty(&spec).unwrap());

        let mut backend = TestBackend::new_with_app_and_viewport(
            App::new(),
            HotReloadLab,
            LabProps {
                spec_path: spec_path.clone(),
                watch_config: WatchConfig::default(),
                watch_enabled: false,
            },
            Rect {
                x: 0,
                y: 0,
                w: width,
                h: height,
            },
        );
        backend.render();

        for key in ["task-list", "draft", "add-btn", "only-open"] {
            let rect = backend
                .rect_of_key(&Key::from(key))
                .unwrap_or_else(|| panic!("missing `{key}` at {width}x{height} ({orientation:?})"));
            assert!(
                rect.w > 0 && rect.h > 0,
                "`{key}` had zero area {rect:?} at {width}x{height} ({orientation:?})"
            );
        }
    }
}
