//! Viewport and responsive sweep parsing (`WxH` and `START..END[:STEP]xHEIGHT`).
use crate::verify::scenario::check_size;

/// Hard cap on viewports per sweep so one command cannot spawn hundreds of
/// headless app processes.
pub(super) const MAX_SWEEP_VIEWPORTS: usize = 64;

const MAX_WIDTH: u16 = 1024;
const MAX_HEIGHT: u16 = 512;

fn parse_u16_digits(text: &str) -> Option<u16> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub(super) fn parse_viewport(size: &str) -> Result<String, String> {
    let (width, height) = size.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    if parse_u16_digits(width).is_none() || parse_u16_digits(height).is_none() {
        return Err("expected WIDTHxHEIGHT with positive integers".into());
    }
    check_size(size)?;
    Ok(size.to_owned())
}

/// Parse an inclusive width sweep specification `START..END[:STEP]xHEIGHT`.
///
/// The step defaults to `1`. Both `START` and `END` are always included even
/// when `(END - START)` is not a multiple of `STEP`.
pub(super) fn parse(spec: &str) -> Result<Vec<String>, String> {
    let (widths_part, height_part) = spec
        .split_once('x')
        .ok_or("expected START..END[:STEP]xHEIGHT, e.g. 40..120:10x24")?;
    let height = parse_u16_digits(height_part)
        .filter(|h| (1..=MAX_HEIGHT).contains(h))
        .ok_or("sweep height must be an integer between 1 and 512")?;

    let (range_part, step) = match widths_part.split_once(':') {
        Some((range, step_str)) => {
            let step = parse_u16_digits(step_str)
                .filter(|s| *s >= 1)
                .ok_or("sweep step must be a positive integer")?;
            (range, step)
        }
        None => (widths_part, 1),
    };

    let (start_str, end_str) = range_part
        .split_once("..")
        .ok_or("expected START..END[:STEP]xHEIGHT, e.g. 40..120:10x24")?;
    let start = parse_u16_digits(start_str)
        .filter(|w| (1..=MAX_WIDTH).contains(w))
        .ok_or("sweep start width must be an integer between 1 and 1024")?;
    let end = parse_u16_digits(end_str)
        .filter(|w| (1..=MAX_WIDTH).contains(w))
        .ok_or("sweep end width must be an integer between 1 and 1024")?;
    if start > end {
        return Err(format!(
            "sweep start width ({start}) must not exceed end width ({end})"
        ));
    }

    let mut viewports = Vec::new();
    let mut width = start;
    loop {
        if viewports.len() == MAX_SWEEP_VIEWPORTS {
            return Err(format!(
                "sweep exceeds the limit of {MAX_SWEEP_VIEWPORTS} viewports; increase the step (e.g. {start}..{end}:10x{height})"
            ));
        }
        viewports.push(format!("{width}x{height}"));
        if width == end {
            break;
        }
        width = width.saturating_add(step).min(end);
    }
    Ok(viewports)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stepped_unstepped_and_non_multiple_inclusive_sweeps() {
        assert_eq!(
            parse("40..120:10x24").unwrap(),
            [
                "40x24", "50x24", "60x24", "70x24", "80x24", "90x24", "100x24", "110x24", "120x24"
            ]
        );
        assert_eq!(
            parse("40..115:10x24").unwrap(),
            [
                "40x24", "50x24", "60x24", "70x24", "80x24", "90x24", "100x24", "110x24", "115x24"
            ]
        );
        assert_eq!(
            parse("40..44x24").unwrap(),
            ["40x24", "41x24", "42x24", "43x24", "44x24"]
        );
        assert_eq!(parse("80..80x24").unwrap(), ["80x24"]);
        assert_eq!(parse("80..80:10x24").unwrap(), ["80x24"]);
        assert_eq!(parse("40..45:10x24").unwrap(), ["40x24", "45x24"]);
        assert_eq!(
            parse("1..1024:1000x512").unwrap(),
            ["1x512", "1001x512", "1024x512"]
        );
        assert_eq!(parse("1..64x1").unwrap().len(), MAX_SWEEP_VIEWPORTS);
    }

    #[test]
    fn rejects_invalid_or_oversized_sweeps_and_viewports() {
        for bad in [
            "",
            "80x24",
            "40..120",
            "40..120:10",
            "40..120x0",
            "40..120x513",
            "0..120:10x24",
            "40..1025:10x24",
            "120..40:10x24",
            "40..120:0x24",
            "40..120:x24",
            "40..120:10:2x24",
            "40..120x24x1",
            "+40..120:10x24",
            "40..+120:10x24",
            "40..120:+10x24",
            "40..120:10x+24",
            "1..65x24",
            "40..120x24",
        ] {
            assert!(parse(bad).is_err(), "expected error for {bad:?}");
        }

        assert_eq!(parse_viewport("80x24").unwrap(), "80x24");
        for bad in [
            "0x24", "80x0", "1025x24", "80x513", "+80x24", "80x+24", "80",
        ] {
            assert!(parse_viewport(bad).is_err(), "expected error for {bad:?}");
        }
    }
}
