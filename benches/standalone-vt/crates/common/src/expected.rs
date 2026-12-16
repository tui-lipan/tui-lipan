//! Independent expected-result generators computed without any terminal emulator.

use crate::canonical::{
    ATTR_BOLD, ATTR_ITALIC, ATTR_UNDERLINE, CanonicalCell, CanonicalColor, CanonicalCursor,
    ViewportMirror, normalize_text,
};
use crate::workloads::{
    CYRILLIC_LINE, DEFAULT_COLS, DEFAULT_ROWS, EAST_ASIAN_LINE, LATIN1_LINE, PLAIN_LINE,
    rollover_expected_line,
};

/// Build the independent expected `ViewportMirror` for `viewport-full` (40x120 styled grid
/// created by feeding `styled_viewport_line(0..40)` and placing cursor at `(row=39, col=119)`
/// or after explicit `\x1b[1;1H`).
pub fn expected_styled_viewport(cursor_row: usize, cursor_col: usize) -> ViewportMirror {
    let rows = usize::from(DEFAULT_ROWS);
    let cols = usize::from(DEFAULT_COLS);
    let mut mirror = ViewportMirror::new(rows, cols);
    mirror.cursor = CanonicalCursor {
        row: cursor_row,
        col: cursor_col,
        visible: true,
    };
    for y in 0..rows {
        let row = mirror.row_mut(y);
        for run in 0..10 {
            let fg = CanonicalColor::Indexed(((y * 10 + run) % 256) as u8);
            let bg = CanonicalColor::Indexed(((y * 7 + run * 13 + 16) % 231 + 16) as u8);
            let attrs = match (y + run) % 4 {
                0 => ATTR_BOLD,
                1 => ATTR_ITALIC,
                2 => ATTR_UNDERLINE,
                _ => 0,
            };
            let label = format!("w{y:02}r{run}");
            let padded = format!("{label:<12}");
            for (k, ch) in padded.chars().enumerate() {
                row[run * 12 + k] = CanonicalCell::new(ch, 0, attrs, fg, bg);
            }
        }
    }
    mirror
}

/// Independent check for fixed/variable feed workloads where the retained plain lines
/// can be predicted directly without running a terminal emulator.
///
/// Returns `Some(ok)` when an independent check applies, or `None` for recorded/complex
/// control streams that are cross-checked across engines and corpus invariants instead.
pub fn check_feed_expected(
    input_name: &str,
    extracted_text: &str,
    cursor: CanonicalCursor,
    history_rows: usize,
    page_granular_history: bool,
) -> Option<Result<(), String>> {
    let min_hist = if page_granular_history { 1_500 } else { 2_000 };
    let norm = normalize_text(extracted_text);
    let lines: Vec<&str> = if norm.is_empty() {
        Vec::new()
    } else {
        norm.split('\n').collect()
    };
    match input_name {
        "plain" | "latin" | "cyr" | "east" => {
            let expected_line = match input_name {
                "plain" => PLAIN_LINE,
                "latin" => LATIN1_LINE,
                "cyr" => CYRILLIC_LINE,
                "east" => EAST_ASIAN_LINE,
                _ => unreachable!(),
            };
            // Every non-empty retained line must equal `expected_line`.
            if lines.len() < min_hist {
                return Some(Err(format!(
                    "expected >={min_hist} lines for {input_name}, got {}",
                    lines.len()
                )));
            }
            if let Some((idx, got)) = lines.iter().enumerate().find(|(_, l)| **l != expected_line) {
                return Some(Err(format!(
                    "{input_name} line {idx} mismatch: got {got:?}"
                )));
            }
            if cursor
                != (CanonicalCursor {
                    row: 39,
                    col: 0,
                    visible: true,
                })
            {
                return Some(Err(format!("{input_name} cursor mismatch: {cursor:?}")));
            }
            if history_rows < min_hist {
                return Some(Err(format!(
                    "{input_name} history too small: {history_rows} (min {min_hist})"
                )));
            }
            Some(Ok(()))
        }
        "cjk" => {
            let suffix = "日本語".repeat(10);
            if lines.len() < min_hist {
                return Some(Err(format!(
                    "cjk expected >={min_hist} lines, got {}",
                    lines.len()
                )));
            }
            // The very last line must be line 44,999.
            let expected_last = format!("{:06} {suffix}", 44_999);
            let actual_last = *lines.last().unwrap();
            if actual_last != expected_last {
                return Some(Err(format!(
                    "cjk last line mismatch: expected {expected_last:?}, got {actual_last:?}"
                )));
            }
            let check_count = lines.len().min(2_039);
            let start_idx = lines.len() - check_count;
            for (k, &line) in lines[start_idx..].iter().enumerate() {
                let expected_num = 45_000 - check_count + k;
                let expected = format!("{expected_num:06} {suffix}");
                if line != expected {
                    return Some(Err(format!(
                        "cjk line -{k} mismatch: expected {expected:?}, got {line:?}"
                    )));
                }
            }
            if cursor
                != (CanonicalCursor {
                    row: 39,
                    col: 0,
                    visible: true,
                })
            {
                return Some(Err(format!("cjk cursor mismatch: {cursor:?}")));
            }
            Some(Ok(()))
        }
        "changing-lines" => {
            if lines.len() < min_hist {
                return Some(Err(format!(
                    "changing-lines expected >={min_hist} lines, got {}",
                    lines.len()
                )));
            }
            let last = *lines.last().unwrap();
            if !last.starts_with("000059999 [") {
                return Some(Err(format!(
                    "changing-lines last line did not start with 000059999: {last:?}"
                )));
            }
            let check_count = lines.len().min(2_039);
            let first_checked = lines[lines.len() - check_count];
            let expected_prefix = format!("{:09} [", 60_000 - check_count);
            if !first_checked.starts_with(&expected_prefix) {
                return Some(Err(format!(
                    "changing-lines line -{check_count} expected prefix {expected_prefix:?}, got {first_checked:?}"
                )));
            }
            if cursor
                != (CanonicalCursor {
                    row: 39,
                    col: 0,
                    visible: true,
                })
            {
                return Some(Err(format!("changing-lines cursor mismatch: {cursor:?}")));
            }
            Some(Ok(()))
        }
        "unique" | "random-rgb" => {
            // 40 rows of 120 half-block characters, cursor at bottom-right (row 39, col 119).
            let expected_row = "\u{2580}".repeat(120);
            if lines.len() != 40 {
                return Some(Err(format!(
                    "{input_name} expected 40 lines, got {}",
                    lines.len()
                )));
            }
            if let Some((idx, got)) = lines.iter().enumerate().find(|(_, l)| **l != expected_row) {
                return Some(Err(format!(
                    "{input_name} row {idx} len {} mismatch",
                    got.chars().count()
                )));
            }
            if cursor
                != (CanonicalCursor {
                    row: 39,
                    col: 119,
                    visible: true,
                })
            {
                return Some(Err(format!("{input_name} cursor mismatch: {cursor:?}")));
            }
            Some(Ok(()))
        }
        "sync" | "raw" => {
            // Last frame leaves 40 lines starting with "frame N line {y} the quick brown fox..."
            if lines.len() < 40 {
                return Some(Err(format!(
                    "{input_name} expected >=40 lines, got {}",
                    lines.len()
                )));
            }
            let screen_tail = &lines[lines.len() - 40..];
            for (y, line) in screen_tail.iter().enumerate() {
                let needle = format!(" line {y} the quick brown fox jumps over the lazy dog");
                if !line.contains(&needle) {
                    return Some(Err(format!(
                        "{input_name} viewport row {y} missing {needle:?}: got {line:?}"
                    )));
                }
            }
            Some(Ok(()))
        }
        _ => None,
    }
}

/// Independent check for recorded corpus applications.
pub fn check_app_expected(app_id: &str, extracted_text: &str) -> Result<(), String> {
    match app_id {
        "cargo" => {
            if extracted_text.contains("error[E0308]: mismatched types")
                && extracted_text.contains("expected `i32`, found `&str`")
            {
                Ok(())
            } else {
                Err("cargo-error output missing expected rustc diagnostic".into())
            }
        }
        "git" => {
            if extracted_text.contains("Ada Example") && extracted_text.contains("tag: v1.0.0") {
                Ok(())
            } else {
                Err("git-log output missing expected commit/tag text".into())
            }
        }
        "bash" => {
            if extracted_text.contains("24 80") && extracted_text.contains("user@host") {
                Ok(())
            } else {
                Err("bash-color output missing expected prompt or stty size 24 80".into())
            }
        }
        "bash-wide" => {
            if extracted_text.contains("40 120") && extracted_text.contains("user@host") {
                Ok(())
            } else {
                Err("bash-color-120x40 output missing expected prompt or stty size 40 120".into())
            }
        }
        "nvim" | "btop" => {
            // Both exit the alternate screen back to a blank primary screen.
            let norm = normalize_text(extracted_text);
            if norm.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "{app_id} expected blank primary screen after exit, got {norm:?}"
                ))
            }
        }
        other => Err(format!("unknown app id: {other}")),
    }
}

/// Independent check for the 350,000-line rollover workload.
/// Verifies that the last `min(lines.len(), 50_039)` non-empty lines exactly match
/// `rollover_expected_line(350_000 - n .. 350_000)` and that every earlier retained line
/// (for page-granular engines like libghostty-vt) also matches the contiguous sequence!
pub fn check_rollover_expected(
    extracted_text: &str,
    total_lines_fed: usize,
    page_granular_history: bool,
) -> Result<usize, String> {
    let min_lines = if page_granular_history {
        49_000
    } else {
        50_039
    };
    let norm = normalize_text(extracted_text);
    let lines: Vec<&str> = if norm.is_empty() {
        Vec::new()
    } else {
        norm.split('\n').collect()
    };
    if lines.len() < min_lines {
        return Err(format!(
            "expected at least {min_lines} retained non-empty lines, got {}",
            lines.len()
        ));
    }
    let first_line_num = total_lines_fed.checked_sub(lines.len()).ok_or_else(|| {
        format!(
            "retained more lines ({}) than fed ({total_lines_fed})",
            lines.len()
        )
    })?;
    for (idx, &got) in lines.iter().enumerate() {
        let expected = rollover_expected_line(first_line_num + idx);
        if got != expected {
            return Err(format!(
                "rollover retained line {idx} (expected #{}) mismatch: got {got:?}",
                first_line_num + idx
            ));
        }
    }
    Ok(lines.len())
}

/// Independent check for resize/extract workloads against precomputed expected lines.
/// When `exact_all` is true, every single expected line must be present in order.
/// When `exact_all` is false (saturated history eviction), the extracted lines must be
/// a contiguous suffix of `expected`.
pub fn check_lines_match(
    extracted_text: &str,
    expected: &[String],
    exact_all: bool,
) -> Result<usize, String> {
    let norm = normalize_text(extracted_text);
    let lines: Vec<&str> = if norm.is_empty() {
        Vec::new()
    } else {
        norm.split('\n').collect()
    };
    if exact_all {
        if lines.len() != expected.len() {
            return Err(format!(
                "line count mismatch: expected {}, got {}",
                expected.len(),
                lines.len()
            ));
        }
        for (idx, (&got, exp)) in lines.iter().zip(expected.iter()).enumerate() {
            if got != exp {
                return Err(format!(
                    "line {idx} mismatch: expected {exp:?}, got {got:?}"
                ));
            }
        }
        Ok(lines.len())
    } else {
        if lines.is_empty() || lines.len() > expected.len() {
            return Err(format!(
                "suffix line count {} out of range (expected <= {})",
                lines.len(),
                expected.len()
            ));
        }
        // Saturated history reflow can split the oldest surviving wrapped logical line,
        // leaving its trailing fragment on row 0 while all subsequent lines match whole.
        let expected_joined = expected.join("\n");
        if !expected_joined.ends_with(&norm) {
            let start = expected.len() - lines.len();
            for (idx, (&got, exp)) in lines.iter().zip(expected[start..].iter()).enumerate() {
                if got != exp {
                    return Err(format!(
                        "suffix line {idx} (global {}) mismatch: expected {exp:?}, got {got:?}",
                        start + idx
                    ));
                }
            }
            return Err("suffix text did not match expected tail".into());
        }
        Ok(lines.len())
    }
}
