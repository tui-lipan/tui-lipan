//! Safe in-process hot-reload research prototype.
//!
//! Run interactively with OS file notifications (`notify`):
//!   cargo run --example in_process_hot_reload --features file-tree-watch
//!
//! Or with default features (portable polling fallback):
//!   cargo run --example in_process_hot_reload
//!
//! Measure offscreen save-to-frame latency in-process:
//!   cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30

#![forbid(unsafe_code)]

mod app;
mod spec;
mod watcher;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

use app::{HotReloadLab, LabProps, Msg};
use spec::{BorderKind, ButtonKind, ControlSlot, Orientation, ViewSpec};
use watcher::{DEFAULT_DEBOUNCE, DEFAULT_TRANSIENT_GRACE, WatchConfig, watcher_backend_name};

struct CliArgs {
    spec_path: PathBuf,
    debounce_ms: u64,
    measure_samples: Option<usize>,
}

fn parse_args() -> std::result::Result<CliArgs, String> {
    let mut spec_path = PathBuf::from("examples/assets/in_process_hot_reload.json");
    let mut debounce_ms = DEFAULT_DEBOUNCE.as_millis() as u64;
    let mut measure_samples = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--spec" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--spec requires a file path".to_string())?;
                spec_path = PathBuf::from(value);
            }
            "--debounce-ms" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--debounce-ms requires an integer".to_string())?;
                debounce_ms = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --debounce-ms value `{value}`"))?;
            }
            "--measure" => {
                let value = args
                    .next()
                    .ok_or_else(|| "--measure requires a sample count".to_string())?;
                let samples = value
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --measure value `{value}`"))?;
                if samples == 0 {
                    return Err("--measure must be >= 1".to_string());
                }
                measure_samples = Some(samples);
            }
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            other => {
                return Err(format!("unknown argument `{other}` (use --help)"));
            }
        }
    }

    Ok(CliArgs {
        spec_path,
        debounce_ms,
        measure_samples,
    })
}

fn print_usage() {
    println!(
        "in_process_hot_reload — safe in-process JSON view reload prototype\n\
         \n\
         Usage:\n\
           in_process_hot_reload [--spec PATH] [--debounce-ms MS] [--measure SAMPLES]\n\
         \n\
         Options:\n\
           --spec PATH        JSON view spec to watch (default: examples/assets/in_process_hot_reload.json)\n\
           --debounce-ms MS   Trailing debounce window in ms (default: 15)\n\
           --measure SAMPLES  Run reproducible offscreen save-to-frame benchmark on a private temp spec"
    );
}

fn main() -> Result<()> {
    let args = match parse_args() {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(2);
        }
    };

    if let Some(samples) = args.measure_samples {
        run_measurement(samples, Duration::from_millis(args.debounce_ms));
        return Ok(());
    }

    let props = LabProps {
        spec_path: args.spec_path,
        watch_config: WatchConfig {
            debounce: Duration::from_millis(args.debounce_ms),
            transient_grace: DEFAULT_TRANSIENT_GRACE,
        },
        watch_enabled: true,
    };

    let terminal_bg = query_host_colors().map(|colors| colors.bg);

    App::new()
        .title("tui-lipan — In-Process Hot Reload Lab")
        .host_background_hint(terminal_bg)
        .toast_placement(ToastPlacement::BottomEnd)
        .mount_with_props(HotReloadLab, props)
        .run()
}

fn run_measurement(samples: usize, debounce: Duration) {
    let temp_dir = tempfile::tempdir().expect("create private temp dir");
    let spec_path = temp_dir.path().join("view_spec.json");
    let base_spec = ViewSpec::default();
    write_atomic(
        &spec_path,
        &serde_json::to_string_pretty(&base_spec).unwrap(),
    );

    let props = LabProps {
        spec_path: spec_path.clone(),
        watch_config: WatchConfig {
            debounce,
            transient_grace: Duration::from_millis(80),
        },
        watch_enabled: true,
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

    // Wait deterministically for the watcher thread to subscribe rather than sleeping blindly.
    let ready_deadline = Instant::now() + Duration::from_secs(2);
    while !backend.state().watcher_ready {
        let _ = backend.pump();
        assert!(
            Instant::now() < ready_deadline,
            "timed out waiting for watcher readiness"
        );
        std::thread::sleep(Duration::from_micros(250));
    }

    // Establish non-trivial native state that must survive every reload.
    assert!(backend.focus_key(&Key::from("draft")));
    backend.state_mut().draft.set_cursor(5);
    backend.state_mut().draft.set_anchor(Some(0));
    backend.state_mut().selected_task = Some(ItemId::from(104u64));
    backend.render();

    let initial_pid = backend.state().pid;
    let initial_focus = backend.focused_key().cloned();
    let initial_selected = backend.state().selected_task.clone();
    let initial_text = backend.state().draft.text().to_string();
    let initial_cursor = backend.state().draft.cursor();
    let initial_anchor = backend.state().draft.anchor();

    let presets = [
        "tokyo_night",
        "dracula",
        "nord",
        "gruvbox_dark",
        "catppuccin_mocha",
        "rose_pine",
    ];
    let borders = [
        BorderKind::Rounded,
        BorderKind::Double,
        BorderKind::Plain,
        BorderKind::Thick,
    ];
    let buttons = [
        ButtonKind::Filled,
        ButtonKind::Outlined,
        ButtonKind::Bracket,
    ];

    let mut save_to_paint_us = Vec::with_capacity(samples);
    let mut io_us = Vec::with_capacity(samples);
    let mut parse_us = Vec::with_capacity(samples);
    let mut paint_us = Vec::with_capacity(samples);

    for i in 0..samples {
        let mut next = base_spec.clone();
        next.title = format!("In-Process Hot Reload Rev {}", i + 2);
        next.theme.preset = presets[i % presets.len()].to_string();
        next.layout.orientation = if i % 2 == 0 {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        next.layout.swap_panels = i % 3 == 0;
        next.chrome.border_style = borders[i % borders.len()];
        next.chrome.button_variant = buttons[i % buttons.len()];
        next.controls.order = if i % 2 == 0 {
            vec![
                ControlSlot::Filter,
                ControlSlot::Draft,
                ControlSlot::Actions,
                ControlSlot::Progress,
            ]
        } else {
            vec![
                ControlSlot::Draft,
                ControlSlot::Actions,
                ControlSlot::Filter,
                ControlSlot::Progress,
            ]
        };

        let json = serde_json::to_string_pretty(&next).expect("serialize spec");
        let target_rev = backend.state().spec_revision + 1;

        let saved_at = Instant::now();
        write_atomic(&spec_path, &json);

        let deadline = saved_at + Duration::from_secs(3);
        let (frame, paint_elapsed, total_elapsed) = loop {
            // `pump()` drains messages and runs view/reconcile/layout when dirty.
            let _ = backend.pump();
            if backend.state().spec_revision >= target_rev {
                let paint_start = Instant::now();
                let frame = backend.capture_frame();
                let paint_elapsed = paint_start.elapsed();
                let total_elapsed = saved_at.elapsed();
                break (frame, paint_elapsed, total_elapsed);
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for reload rev {target_rev}"
            );
            std::thread::sleep(Duration::from_micros(250));
        };

        let frame_text = frame.plain_text();
        assert!(
            frame_text.contains(&next.title),
            "rendered frame missing updated title `{}`",
            next.title
        );
        assert_eq!(backend.state().pid, initial_pid);
        assert_eq!(backend.focused_key(), initial_focus.as_ref());
        assert_eq!(backend.state().selected_task, initial_selected);
        assert_eq!(backend.state().draft.text(), initial_text);
        assert_eq!(backend.state().draft.cursor(), initial_cursor);
        assert_eq!(backend.state().draft.anchor(), initial_anchor);

        save_to_paint_us.push(total_elapsed.as_micros());
        paint_us.push(paint_elapsed.as_micros());
        if let Some(timing) = &backend.state().last_timing {
            io_us.push(timing.io_duration.as_micros());
            parse_us.push(timing.parse_duration.as_micros());
        }
    }

    // Measure direct in-memory parse + dispatch (update/reconcile/layout) + offscreen paint.
    let mut direct_us = Vec::with_capacity(samples);
    for i in 0..samples {
        let mut next = base_spec.clone();
        next.title = format!("Direct Apply Rev {}", i + 1);
        next.layout.orientation = if i % 2 == 0 {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        };
        let raw = serde_json::to_string(&next).unwrap();
        let start = Instant::now();
        let parsed = ViewSpec::parse_json(&raw).unwrap();
        let parse_duration = start.elapsed();
        backend
            .dispatch(Msg::Watch(watcher::WatchUpdate::Applied(Box::new(
                watcher::ReloadPayload {
                    spec: parsed,
                    io_duration: Duration::ZERO,
                    parse_duration,
                    byte_len: raw.len(),
                },
            ))))
            .expect("dispatch reload");
        let frame = backend.capture_frame();
        let elapsed = start.elapsed();
        assert!(frame.plain_text().contains(&next.title));
        direct_us.push(elapsed.as_micros());
    }

    println!(
        "in-process hot reload measurement (offscreen TestBackend, backend={}, debounce={}ms, samples={}, viewport=120x30, pid={})",
        watcher_backend_name(),
        debounce.as_millis(),
        samples,
        initial_pid
    );
    print_stats(
        "save -> fs -> io+parse -> layout -> offscreen paint",
        &save_to_paint_us,
    );
    print_stats("file read (fs::read) only", &io_us);
    print_stats("JSON parse + validate only", &parse_us);
    print_stats("offscreen cell paint (capture_frame) only", &paint_us);
    print_stats(
        "parse + dispatch/layout + offscreen paint (no FS)",
        &direct_us,
    );
}

fn write_atomic(path: &Path, content: &str) {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, content).expect("write temp spec");
    fs::rename(&tmp, path).expect("rename temp spec into place");
}

fn print_stats(label: &str, samples_us: &[u128]) {
    let mut sorted = samples_us.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let median = sorted[n / 2];
    let p95 = sorted[(n * 95).div_ceil(100).saturating_sub(1).min(n - 1)];
    let min = sorted[0];
    let max = sorted[n - 1];
    println!(
        "  {label:<52} min={:.2}ms  median={:.2}ms  p95={:.2}ms  max={:.2}ms  (median={}us)",
        min as f64 / 1000.0,
        median as f64 / 1000.0,
        p95 as f64 / 1000.0,
        max as f64 / 1000.0,
        median
    );
}
