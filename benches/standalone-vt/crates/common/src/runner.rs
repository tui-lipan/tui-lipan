//! Shared, statically monomorphized benchmark and verification harness.
//!
//! Each engine binary implements [`VtEngine`] and calls [`run_cli`], guaranteeing
//! identical inputs, chunk boundaries, timing regions, observation work, and digests.

use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

use crate::canonical::{
    CanonicalCursor, ViewportMirror, fnv1a_bytes, non_empty_line_count, normalize_text,
    normalized_text_digest,
};
use crate::expected::{
    check_app_expected, check_feed_expected, check_lines_match, check_rollover_expected,
    expected_styled_viewport,
};
use crate::metrics::{MemorySample, measure_timer_overhead_ns, percentile_u64};
use crate::workloads::{
    DEFAULT_COLS, DEFAULT_HISTORY, DEFAULT_ROWS, ROLLOVER_BATCH_LINES, ROLLOVER_HISTORY,
    ROLLOVER_LINES_PER_ROUND, ROLLOVER_ROUNDS, build_extract_workload, build_feed_input,
    build_latency_workload, build_resize_workload, default_corpus_dir, find_app_recording,
    find_resize_spec, load_corpus_file, split_variable_chunks, styled_viewport_line,
    write_rollover_batch,
};

pub trait VtEngine: Sized {
    const NAME: &'static str;
    const VERSION: &'static str;
    const SUPPORTS_MODE_2027: bool;
    const SUPPORTS_IDLE_COMPRESS: bool;
    const PAGE_GRANULAR_HISTORY: bool = false;

    /// Construct a fresh `rows x cols` terminal with `history` scrollback rows and
    /// DEC mode 2027 disabled by default.
    fn new(rows: u16, cols: u16, history: usize) -> Self;

    /// Feed a slice of VT bytes.
    fn feed(&mut self, bytes: &[u8]);

    /// Resize the terminal to `rows x cols` (reflowing primary screen and history).
    fn resize(&mut self, rows: u16, cols: u16);

    /// Number of retained scrollback rows above the active viewport.
    fn history_size(&self) -> usize;

    /// Current live cursor position and visibility.
    fn cursor(&self) -> CanonicalCursor;

    /// Extract full retained text (scrollback + active viewport) via the engine's
    /// native text-extraction API.
    fn extract_text(&self) -> String;

    /// Read all cells and cursor of the active viewport into `mirror`.
    fn read_full_viewport(&mut self, mirror: &mut ViewportMirror);

    /// Consume incremental damage since the previous call, update only damaged
    /// cells plus cursor in `mirror`, reset/clean damage, and return the number
    /// of viewport rows touched.
    fn sync_damaged_viewport(&mut self, mirror: &mut ViewportMirror) -> usize;

    /// Clear accumulated damage without reading cells (setup only).
    fn reset_damage(&mut self);

    /// Run full idle scrollback compression when supported. Returns `true` if supported.
    fn compress_idle(&mut self) -> bool {
        false
    }
}

pub fn run_cli<E: VtEngine>() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mut corpus_dir = default_corpus_dir();
    let mut args = Vec::new();
    let mut idx = 0;
    while idx < raw_args.len() {
        if raw_args[idx] == "--corpus-dir" {
            idx += 1;
            corpus_dir = PathBuf::from(&raw_args[idx]);
        } else if let Some(val) = raw_args[idx].strip_prefix("--corpus-dir=") {
            corpus_dir = PathBuf::from(val);
        } else {
            args.push(raw_args[idx].clone());
        }
        idx += 1;
    }

    if args.is_empty() {
        eprintln!(
            "usage: {} <info|fixed|variable|app-single|app-sustained|latency|memory|resize|observe> ...",
            E::NAME
        );
        std::process::exit(2);
    }

    match args[0].as_str() {
        "info" => {
            println!(
                "engine={}\tversion={}\tmode_2027={}\tidle_compress={}",
                E::NAME,
                E::VERSION,
                E::SUPPORTS_MODE_2027,
                E::SUPPORTS_IDLE_COMPRESS
            );
        }
        "fixed" => {
            let input = &args[1];
            let chunk: usize = args[2].parse().expect("chunk_bytes");
            run_fixed::<E>(input, chunk, &corpus_dir);
        }
        "variable" => {
            let input = &args[1];
            let max_chunk: usize = args[2].parse().expect("max_chunk");
            let seed: u64 = args[3].parse().expect("seed");
            run_variable::<E>(input, max_chunk, seed, &corpus_dir);
        }
        "app-single" => {
            run_app_single::<E>(&args[1], &corpus_dir);
        }
        "app-sustained" => {
            run_app_sustained::<E>(&args[1], &corpus_dir);
        }
        "latency" => {
            run_latency::<E>(&args[1]);
        }
        "memory" => {
            run_memory::<E>(&args[1]);
        }
        "resize" => {
            run_resize::<E>(&args[1]);
        }
        "observe" => {
            run_observe::<E>(&args[1]);
        }
        "dump-vp" => {
            let input = &args[1];
            let bytes = build_feed_input(input, &corpus_dir);
            let mut engine = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);
            engine.feed(&bytes);
            let mut mirror =
                ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
            engine.read_full_viewport(&mut mirror);
            println!("cursor={:?} digest={:016x}", mirror.cursor, mirror.digest());
            for y in 0..mirror.rows {
                for x in 0..mirror.cols {
                    let c = mirror.row(y)[x];
                    if c != crate::canonical::CanonicalCell::default() {
                        println!(
                            "({y},{x}) ch={:?} comb={:x} attrs={:x} fg={:?} bg={:?}",
                            c.ch, c.combining_hash, c.attrs, c.fg, c.bg
                        );
                    }
                }
            }
        }
        other => {
            eprintln!("unknown subcommand: {other}");
            std::process::exit(2);
        }
    }
}

fn format_expected(res: Option<Result<(), String>>) -> String {
    match res {
        None => "na".to_string(),
        Some(Ok(())) => "ok".to_string(),
        Some(Err(msg)) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    }
}

fn run_fixed<E: VtEngine>(input: &str, chunk_bytes: usize, corpus_dir: &std::path::Path) {
    let bytes = build_feed_input(input, corpus_dir);
    let mut engine = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);

    let start = Instant::now();
    for chunk in bytes.chunks(chunk_bytes) {
        engine.feed(black_box(chunk));
    }
    let elapsed_s = start.elapsed().as_secs_f64();

    let mib_s = (bytes.len() as f64 / 1_048_576.0) / elapsed_s;
    let history = engine.history_size();
    let cursor = engine.cursor();
    let text = engine.extract_text();
    let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    engine.read_full_viewport(&mut mirror);
    let expected = format_expected(check_feed_expected(
        input,
        &text,
        cursor,
        history,
        E::PAGE_GRANULAR_HISTORY,
    ));

    println!(
        "{}\t{}\t{}\t{}\t{:.6}\t{:.4}\t{}\t{},{},{}\t{}\t{}\t{:016x}\t{:016x}\t{:016x}\t{}",
        E::NAME,
        input,
        chunk_bytes,
        bytes.len(),
        elapsed_s * 1_000.0,
        mib_s,
        history,
        cursor.row,
        cursor.col,
        u8::from(cursor.visible),
        text.len(),
        non_empty_line_count(&text),
        normalized_text_digest(&text),
        mirror.digest(),
        mirror.text_only_digest(),
        expected,
    );
}

fn run_variable<E: VtEngine>(
    input: &str,
    max_chunk: usize,
    seed: u64,
    corpus_dir: &std::path::Path,
) {
    let bytes = build_feed_input(input, corpus_dir);
    let reads = split_variable_chunks(&bytes, max_chunk, seed);
    let mut engine = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);

    let start = Instant::now();
    for &chunk in &reads {
        engine.feed(black_box(chunk));
    }
    let elapsed_s = start.elapsed().as_secs_f64();

    let mib_s = (bytes.len() as f64 / 1_048_576.0) / elapsed_s;
    let history = engine.history_size();
    let cursor = engine.cursor();
    let text = engine.extract_text();
    let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    engine.read_full_viewport(&mut mirror);
    let expected = format_expected(check_feed_expected(
        input,
        &text,
        cursor,
        history,
        E::PAGE_GRANULAR_HISTORY,
    ));

    println!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{:.6}\t{:.4}\t{}\t{},{},{}\t{}\t{:016x}\t{:016x}\t{:016x}\t{}",
        E::NAME,
        input,
        max_chunk,
        seed,
        reads.len(),
        bytes.len(),
        elapsed_s * 1_000.0,
        mib_s,
        history,
        cursor.row,
        cursor.col,
        u8::from(cursor.visible),
        non_empty_line_count(&text),
        normalized_text_digest(&text),
        mirror.digest(),
        mirror.text_only_digest(),
        expected,
    );
}

fn run_app_single<E: VtEngine>(app_id: &str, corpus_dir: &std::path::Path) {
    let rec = find_app_recording(app_id);
    let bytes = load_corpus_file(corpus_dir, rec.filename);

    // Verification pass (outside timer).
    let mut verify = E::new(rec.rows, rec.cols, rec.history);
    for chunk in bytes.chunks(4096) {
        verify.feed(chunk);
    }
    let history = verify.history_size();
    let cursor = verify.cursor();
    let text = verify.extract_text();
    let mut mirror = ViewportMirror::new(usize::from(rec.rows), usize::from(rec.cols));
    verify.read_full_viewport(&mut mirror);
    let expected = match check_app_expected(app_id, &text) {
        Ok(()) => "ok".to_string(),
        Err(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    };
    drop(verify);

    // Warmup.
    for _ in 0..10 {
        let mut engine = E::new(rec.rows, rec.cols, rec.history);
        for chunk in bytes.chunks(4096) {
            engine.feed(black_box(chunk));
        }
        black_box(engine.history_size());
    }

    // Measured single-pass runs (fresh terminal constructed outside each timer window).
    const ITERS: usize = 200;
    let mut samples_ns = Vec::with_capacity(ITERS);
    for _ in 0..ITERS {
        let mut engine = E::new(rec.rows, rec.cols, rec.history);
        let t0 = Instant::now();
        for chunk in bytes.chunks(4096) {
            engine.feed(black_box(chunk));
        }
        samples_ns.push(t0.elapsed().as_nanos() as u64);
        black_box(engine.cursor());
    }
    samples_ns.sort_unstable();
    let median_us = percentile_u64(&samples_ns, 50.0) as f64 / 1_000.0;
    let mean_us = samples_ns.iter().sum::<u64>() as f64 / (ITERS as f64 * 1_000.0);
    let p95_us = percentile_u64(&samples_ns, 95.0) as f64 / 1_000.0;
    let mib_s = (bytes.len() as f64 / 1_048_576.0) / (median_us / 1_000_000.0);

    println!(
        "{}\t{}\tsingle\t{}x{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.4}\t{}\t{},{},{}\t{}\t{:016x}\t{:016x}\t{:016x}\t{}",
        E::NAME,
        app_id,
        rec.cols,
        rec.rows,
        bytes.len(),
        median_us,
        mean_us,
        p95_us,
        mib_s,
        history,
        cursor.row,
        cursor.col,
        u8::from(cursor.visible),
        non_empty_line_count(&text),
        normalized_text_digest(&text),
        mirror.digest(),
        mirror.text_only_digest(),
        expected,
    );
}

fn run_app_sustained<E: VtEngine>(app_id: &str, corpus_dir: &std::path::Path) {
    let rec = find_app_recording(app_id);
    let single = load_corpus_file(corpus_dir, rec.filename);
    let repeats = rec.sustained_target_bytes.div_ceil(single.len());
    let bytes = single.repeat(repeats);

    let mut engine = E::new(rec.rows, rec.cols, rec.history);
    let start = Instant::now();
    for chunk in bytes.chunks(4096) {
        engine.feed(black_box(chunk));
    }
    let elapsed_s = start.elapsed().as_secs_f64();
    let mib_s = (bytes.len() as f64 / 1_048_576.0) / elapsed_s;

    let history = engine.history_size();
    let cursor = engine.cursor();
    let text = engine.extract_text();
    let mut mirror = ViewportMirror::new(usize::from(rec.rows), usize::from(rec.cols));
    engine.read_full_viewport(&mut mirror);
    let expected = match check_app_expected(app_id, &text) {
        Ok(()) => "ok".to_string(),
        Err(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    };

    println!(
        "{}\t{}\tsustained\t{}x{}\t{}\t{:.4}\t{:.4}\t{}\t{},{},{}\t{}\t{:016x}\t{:016x}\t{:016x}\t{}",
        E::NAME,
        app_id,
        rec.cols,
        rec.rows,
        bytes.len(),
        elapsed_s * 1_000.0,
        mib_s,
        history,
        cursor.row,
        cursor.col,
        u8::from(cursor.visible),
        non_empty_line_count(&text),
        normalized_text_digest(&text),
        mirror.digest(),
        mirror.text_only_digest(),
        expected,
    );
}

fn run_latency<E: VtEngine>(case: &str) {
    let workload = build_latency_workload(case);
    let timer_overhead_ns = measure_timer_overhead_ns();

    // Pre-seed steady-state scrollback for scrolling cases so one-time initial
    // scrollback buffer allocation does not dominate per-write latency.
    let preseed: Vec<u8> = if case != "lat-readline-edit" {
        (0..60)
            .map(|i| format!("seed line {i:03}\r\n"))
            .collect::<String>()
            .into_bytes()
    } else {
        Vec::new()
    };

    // Warmup terminal.
    {
        let mut warm = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);
        warm.feed(&preseed);
        warm.feed(&workload.setup_bytes);
        for w in workload.writes.iter().take(400) {
            warm.feed(black_box(w));
        }
        black_box(warm.cursor());
    }

    // Pass A: amortized total timing (no per-write timer overhead).
    let mut engine_a = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);
    engine_a.feed(&preseed);
    engine_a.feed(&workload.setup_bytes);
    let t0 = Instant::now();
    for w in &workload.writes {
        engine_a.feed(black_box(w));
    }
    let total_ns = t0.elapsed().as_nanos() as f64;
    let amortized_ns = total_ns / workload.writes.len() as f64;
    let cursor_a = engine_a.cursor();
    let text_a = engine_a.extract_text();
    let mut mirror_a = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    engine_a.read_full_viewport(&mut mirror_a);

    // Pass B: per-write percentile timing.
    let mut engine_b = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);
    engine_b.feed(&preseed);
    engine_b.feed(&workload.setup_bytes);
    let mut samples = Vec::with_capacity(workload.writes.len());
    for w in &workload.writes {
        let s = Instant::now();
        engine_b.feed(black_box(w));
        samples.push(s.elapsed().as_nanos() as u64);
    }
    let mut mirror_b = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    engine_b.read_full_viewport(&mut mirror_b);
    let consistent =
        mirror_a == mirror_b && normalize_text(&text_a) == normalize_text(&engine_b.extract_text());

    samples.sort_unstable();
    let p50 = percentile_u64(&samples, 50.0);
    let p95 = percentile_u64(&samples, 95.0);
    let p99 = percentile_u64(&samples, 99.0);
    let max_ns = *samples.last().unwrap();
    let total_bytes: usize = workload.writes.iter().map(Vec::len).sum();

    println!(
        "{}\t{}\t{}\t{}\t{:.2}\t{:.2}\t{}\t{}\t{}\t{}\t{},{},{}\t{:016x}\t{:016x}\t{}\t{}",
        E::NAME,
        case,
        workload.writes.len(),
        total_bytes,
        amortized_ns,
        timer_overhead_ns,
        p50,
        p95,
        p99,
        max_ns,
        cursor_a.row,
        cursor_a.col,
        u8::from(cursor_a.visible),
        normalized_text_digest(&text_a),
        mirror_a.digest(),
        consistent,
        workload.requires_mode_2027,
    );
}

fn run_memory<E: VtEngine>(case: &str) {
    // Allocate and fault in the reusable generation buffer BEFORE measuring baseline memory.
    let mut batch_buf = String::with_capacity(160 * 1024);
    write_rollover_batch(case, 0, &mut batch_buf);
    black_box(batch_buf.as_bytes());
    let base = MemorySample::current();

    let mut engine = E::new(DEFAULT_ROWS, DEFAULT_COLS, ROLLOVER_HISTORY);
    let mut round_ms = [0.0f64; ROLLOVER_ROUNDS];
    let mut round_pss_kib = [0i64; ROLLOVER_ROUNDS];

    let batches_per_round = ROLLOVER_LINES_PER_ROUND / ROLLOVER_BATCH_LINES;
    for round in 0..ROLLOVER_ROUNDS {
        let mut elapsed_ns = 0u128;
        for b in 0..batches_per_round {
            let start_line = round * ROLLOVER_LINES_PER_ROUND + b * ROLLOVER_BATCH_LINES;
            write_rollover_batch(case, start_line, &mut batch_buf);
            let t0 = Instant::now();
            for chunk in batch_buf.as_bytes().chunks(4096) {
                engine.feed(black_box(chunk));
            }
            elapsed_ns += t0.elapsed().as_nanos();
        }
        round_ms[round] = elapsed_ns as f64 / 1_000_000.0;
        round_pss_kib[round] = MemorySample::current().delta_from(base).pss_kib;
    }

    let active_mem = MemorySample::current().delta_from(base);

    let t_comp = Instant::now();
    let idle_supported = engine.compress_idle();
    let idle_compress_ms = t_comp.elapsed().as_secs_f64() * 1_000.0;
    let idle_mem = MemorySample::current().delta_from(base);

    let t_ext = Instant::now();
    let text = engine.extract_text();
    let extract_ms = t_ext.elapsed().as_secs_f64() * 1_000.0;
    let after_read_mem = MemorySample::current().delta_from(base);

    let total_lines_fed = ROLLOVER_ROUNDS * ROLLOVER_LINES_PER_ROUND;
    let history = engine.history_size();
    let (expected_ok, retained_lines) =
        match check_rollover_expected(&text, total_lines_fed, E::PAGE_GRANULAR_HISTORY) {
            Ok(n) => ("ok".to_string(), n),
            Err(msg) => (format!("fail:{}", msg.replace(['\t', '\n'], " ")), 0),
        };

    // Digest of the shared last 49,000 non-empty lines so page-granular engines match exact-cap engines.
    let norm = normalize_text(&text);
    let norm_lines: Vec<&str> = norm.split('\n').collect();
    let suffix_start = norm_lines.len().saturating_sub(49_000);
    let suffix_joined = norm_lines[suffix_start..].join("\n");
    let tail_digest = fnv1a_bytes(suffix_joined.as_bytes());

    let mut rollovers_sorted = round_ms[1..].to_vec();
    rollovers_sorted.sort_by(|a, b| a.total_cmp(b));
    let median_rollover_ms = (rollovers_sorted[2] + rollovers_sorted[3]) / 2.0;

    let rounds_ms_str = round_ms
        .iter()
        .map(|v| format!("{v:.3}"))
        .collect::<Vec<_>>()
        .join(",");
    let rounds_pss_str = round_pss_kib
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",");

    println!(
        "{}\t{}\t{:.3}\t{:.3}\t{}\t{}\t{}\t{}\t{}\t{:.3}\t{}\t{:.3}\t{}\t{}\t{}\t{:016x}\t{}",
        E::NAME,
        case,
        round_ms[0],
        median_rollover_ms,
        rounds_ms_str,
        rounds_pss_str,
        active_mem.pss_kib,
        active_mem.rss_kib,
        idle_supported,
        idle_compress_ms,
        idle_mem.pss_kib,
        extract_ms,
        after_read_mem.pss_kib,
        history,
        retained_lines,
        tail_digest,
        expected_ok,
    );
}

fn run_resize<E: VtEngine>(case: &str) {
    let spec = find_resize_spec(case);
    let (bytes, expected) = build_resize_workload(spec);

    let mut engine = E::new(spec.rows, spec.start_cols, spec.history_limit);
    for chunk in bytes.chunks(4096) {
        engine.feed(chunk);
    }

    let before_history = engine.history_size();
    let before_text = engine.extract_text();
    let before_norm = normalize_text(&before_text);
    let before_digest = fnv1a_bytes(before_norm.as_bytes());
    let before_expected =
        match check_lines_match(&before_text, &expected, spec.expect_full_roundtrip) {
            Ok(_) => "ok".to_string(),
            Err(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
        };

    let t_narrow = Instant::now();
    engine.resize(spec.rows, spec.narrow_cols);
    let narrow_ms = t_narrow.elapsed().as_secs_f64() * 1_000.0;
    let narrow_history = engine.history_size();

    let t_widen = Instant::now();
    engine.resize(spec.rows, spec.start_cols);
    let widen_ms = t_widen.elapsed().as_secs_f64() * 1_000.0;
    let after_history = engine.history_size();

    let after_text = engine.extract_text();
    let after_norm = normalize_text(&after_text);
    let after_digest = fnv1a_bytes(after_norm.as_bytes());
    let roundtrip_exact = before_norm == after_norm;
    let after_expected = match check_lines_match(&after_text, &expected, spec.expect_full_roundtrip)
    {
        Ok(_) => "ok".to_string(),
        Err(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    };

    println!(
        "{}\t{}\t{}->{}\t{:.4}\t{:.4}\t{}\t{}\t{}\t{}\t{:016x}\t{:016x}\t{}\t{}\t{}",
        E::NAME,
        case,
        spec.start_cols,
        spec.narrow_cols,
        narrow_ms,
        widen_ms,
        before_history,
        narrow_history,
        after_history,
        roundtrip_exact,
        before_digest,
        after_digest,
        before_expected,
        after_expected,
        spec.requires_mode_2027,
    );
}

fn run_observe<E: VtEngine>(case: &str) {
    if case == "viewport-full" {
        run_observe_viewport_full::<E>();
    } else if case.starts_with("damage-") {
        run_observe_damage::<E>(case);
    } else if case.starts_with("extract-") {
        run_observe_extract::<E>(case);
    } else {
        panic!("unknown observe case: {case}");
    }
}

fn setup_styled_screen<E: VtEngine>() -> E {
    let mut engine = E::new(DEFAULT_ROWS, DEFAULT_COLS, DEFAULT_HISTORY);
    for i in 0..200 {
        engine.feed(format!("history line {i}\r\n").as_bytes());
    }
    engine.feed(b"\x1b[H\x1b[2J");
    for y in 0..usize::from(DEFAULT_ROWS) {
        engine.feed(styled_viewport_line(y).as_bytes());
    }
    engine.feed(b"\x1b[1;1H");
    engine
}

fn run_observe_viewport_full<E: VtEngine>() {
    let mut engine = setup_styled_screen::<E>();
    let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    for _ in 0..50 {
        engine.read_full_viewport(&mut mirror);
        black_box(&mirror.cells);
    }
    const ITERS: usize = 2_000;
    let t0 = Instant::now();
    for _ in 0..ITERS {
        engine.read_full_viewport(&mut mirror);
        black_box(&mirror.cells);
    }
    let ns_per_op = t0.elapsed().as_nanos() as f64 / ITERS as f64;
    let expected = expected_styled_viewport(0, 0);
    let diff = mirror.first_diff(&expected);
    let status = match diff {
        None => "ok".to_string(),
        Some(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    };
    println!(
        "{}\tviewport-full\t{:.2}\t40.00\ttrue\t{:016x}\t{:016x}\t{}",
        E::NAME,
        ns_per_op,
        mirror.digest(),
        mirror.text_only_digest(),
        status,
    );
}

fn run_observe_damage<E: VtEngine>(case: &str) {
    let mut engine = setup_styled_screen::<E>();
    let mut mirror = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    engine.read_full_viewport(&mut mirror);
    engine.reset_damage();

    const WARMUP: usize = 100;
    const MEASURED: usize = 2_000;
    const TOTAL: usize = WARMUP + MEASURED;

    let mut updates: Vec<Vec<u8>> = Vec::with_capacity(TOTAL);
    for i in 0..TOTAL {
        let row = 1 + (i * 7) % 39;
        let payload = match case {
            "damage-cursor-only" => format!("\x1b[{};2H", 1 + (i * 7) % 40).into_bytes(),
            "damage-single-char" => {
                if i % 100 == 0 {
                    b"\x1b[20;1H\x1b[Ka".to_vec()
                } else {
                    b"a".to_vec()
                }
            }
            "damage-status-row" => {
                format!("\x1b[40;1H\x1b[Kline {row:02}\x1b[{row};2H").into_bytes()
            }
            "damage-scroll-region" => {
                format!("\x1b[2;39r\x1b[2;1H\x1bM\x1b[2;1H\x1b[31mline {i:04}\x1b[0m").into_bytes()
            }
            "damage-full-repaint" => {
                let mut buf = String::with_capacity(40 * 240);
                for y in 0..usize::from(DEFAULT_ROWS) {
                    buf.push_str(&styled_viewport_line(y));
                }
                buf.into_bytes()
            }
            other => panic!("unknown damage case: {other}"),
        };
        updates.push(payload);
    }

    let mut elapsed_ns = 0u128;
    let mut touched_rows = 0usize;
    for (i, payload) in updates.iter().enumerate() {
        engine.feed(payload);
        let t0 = Instant::now();
        let rows = engine.sync_damaged_viewport(&mut mirror);
        black_box(&mirror.cells);
        if i >= WARMUP {
            elapsed_ns += t0.elapsed().as_nanos();
            touched_rows += rows;
        }
    }

    let mut fresh = ViewportMirror::new(usize::from(DEFAULT_ROWS), usize::from(DEFAULT_COLS));
    engine.read_full_viewport(&mut fresh);
    let diff = mirror.first_diff(&fresh);
    let matches_fresh = diff.is_none();
    let status = match diff {
        None => "ok".to_string(),
        Some(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    };

    println!(
        "{}\t{}\t{:.2}\t{:.2}\t{}\t{:016x}\t{:016x}\t{}",
        E::NAME,
        case,
        elapsed_ns as f64 / MEASURED as f64,
        touched_rows as f64 / MEASURED as f64,
        matches_fresh,
        mirror.digest(),
        mirror.text_only_digest(),
        status,
    );
}

fn run_observe_extract<E: VtEngine>(case: &str) {
    let (bytes, expected, hist, _) = build_extract_workload(case);
    let mut engine = E::new(DEFAULT_ROWS, DEFAULT_COLS, hist);
    for chunk in bytes.chunks(4096) {
        engine.feed(chunk);
    }

    let warmup = engine.extract_text();
    let status = match check_lines_match(&warmup, &expected, true) {
        Ok(_) => "ok".to_string(),
        Err(msg) => format!("fail:{}", msg.replace(['\t', '\n'], " ")),
    };
    let extracted_bytes = warmup.len();
    let extracted_lines = non_empty_line_count(&warmup);
    let digest = normalized_text_digest(&warmup);
    let history = engine.history_size();
    drop(warmup);

    const ITERS: usize = 10;
    let t0 = Instant::now();
    for _ in 0..ITERS {
        let out = engine.extract_text();
        black_box(out.len());
    }
    let ms_per_op = t0.elapsed().as_secs_f64() * 1_000.0 / ITERS as f64;
    let mib_s = (extracted_bytes as f64 / 1_048_576.0) / (ms_per_op / 1_000.0);

    println!(
        "{}\t{}\t{:.4}\t{:.2}\t{}\t{}\t{}\t{:016x}\t{}",
        E::NAME,
        case,
        ms_per_op,
        mib_s,
        extracted_bytes,
        extracted_lines,
        history,
        digest,
        status,
    );
}
