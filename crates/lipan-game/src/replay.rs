use std::error::Error;
use std::fmt;

const REPLAY_HEADER: &str = "lipan-replay v1";

/// Failure returned when recording, validating, encoding, or decoding an input log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// An input was recorded with a tick earlier than the previous entry.
    OutOfOrderTick {
        /// Tick of the preceding entry.
        previous: u64,
        /// Rejected tick.
        tick: u64,
    },
    /// Total recording length was shorter than the final recorded input tick.
    TotalTicksTooSmall {
        /// Supplied total tick count.
        total_ticks: u64,
        /// Tick of the final recorded input.
        last_input_tick: u64,
    },
    /// An encoded input payload was empty or contained line breaks.
    InvalidPayload {
        /// Zero-based entry index.
        index: usize,
    },
    /// First non-empty line was not the expected `lipan-replay v1` header.
    InvalidHeader {
        /// One-based line number.
        line: usize,
    },
    /// A line did not match the expected replay text syntax.
    InvalidFormat {
        /// One-based line number.
        line: usize,
        /// Short description of the format problem.
        message: &'static str,
    },
    /// The caller's decoder returned `None` for an input token.
    UnknownInput {
        /// One-based line number.
        line: usize,
        /// Unrecognized input payload.
        token: String,
    },
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfOrderTick { previous, tick } => {
                write!(f, "input tick {tick} precedes previous tick {previous}")
            }
            Self::TotalTicksTooSmall {
                total_ticks,
                last_input_tick,
            } => write!(
                f,
                "total ticks {total_ticks} is less than last recorded input tick {last_input_tick}"
            ),
            Self::InvalidPayload { index } => {
                write!(f, "encoded input at index {index} is empty or multiline")
            }
            Self::InvalidHeader { line } => {
                write!(f, "line {line}: expected '{REPLAY_HEADER}' header")
            }
            Self::InvalidFormat { line, message } => write!(f, "line {line}: {message}"),
            Self::UnknownInput { line, token } => {
                write!(f, "line {line}: unknown input '{token}'")
            }
        }
    }
}

impl Error for ReplayError {}

/// One discrete gameplay input stamped with the simulation tick on which it occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecordedInput<I> {
    /// Simulation tick when this input was observed.
    pub tick: u64,
    /// Application-defined input value.
    pub input: I,
}

impl<I> RecordedInput<I> {
    /// Construct a tick-stamped input entry.
    pub const fn new(tick: u64, input: I) -> Self {
        Self { tick, input }
    }
}

/// Append-only recorder for deterministic tick-indexed gameplay inputs.
///
/// Owns no wall clock or timer: the simulation supplies its own monotonically
/// non-decreasing tick counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRecorder<I> {
    seed: u64,
    entries: Vec<RecordedInput<I>>,
}

impl<I> Default for InputRecorder<I> {
    fn default() -> Self {
        Self::new()
    }
}

impl<I> InputRecorder<I> {
    /// Start an empty recorder with seed `0`.
    pub fn new() -> Self {
        Self::with_seed(0)
    }

    /// Start an empty recorder tagged with a deterministic RNG `seed`.
    pub fn with_seed(seed: u64) -> Self {
        Self {
            seed,
            entries: Vec::new(),
        }
    }

    /// Deterministic seed metadata associated with this recording.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Recorded entries so far, in non-decreasing tick order.
    pub fn entries(&self) -> &[RecordedInput<I>] {
        &self.entries
    }

    /// Number of recorded inputs.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no inputs have been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Tick of the most recently recorded input, if any.
    pub fn last_tick(&self) -> Option<u64> {
        self.entries.last().map(|entry| entry.tick)
    }

    /// Record `input` at simulation `tick`.
    ///
    /// Rejects ticks earlier than the previous recorded input so logs stay
    /// strictly deterministic and monotonic.
    pub fn record(&mut self, tick: u64, input: I) -> Result<(), ReplayError> {
        if let Some(previous) = self.last_tick()
            && tick < previous
        {
            return Err(ReplayError::OutOfOrderTick { previous, tick });
        }
        self.entries.push(RecordedInput::new(tick, input));
        Ok(())
    }

    /// Discard all recorded inputs while preserving the configured seed.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Clone the current buffer into an immutable [`InputRecording`] ending at `total_ticks`.
    pub fn snapshot(&self, total_ticks: u64) -> Result<InputRecording<I>, ReplayError>
    where
        I: Clone,
    {
        InputRecording::new(self.seed, total_ticks, self.entries.iter().cloned())
    }

    /// Finish recording and build an immutable [`InputRecording`] ending at `total_ticks`.
    pub fn finish(self, total_ticks: u64) -> Result<InputRecording<I>, ReplayError> {
        InputRecording::new(self.seed, total_ticks, self.entries)
    }
}

/// An immutable, validated log of tick-indexed gameplay inputs.
///
/// Can be encoded to a human-readable line format for regression tests or
/// bug reports and replayed deterministically via [`InputReplay`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputRecording<I> {
    seed: u64,
    total_ticks: u64,
    entries: Vec<RecordedInput<I>>,
}

impl<I> InputRecording<I> {
    /// Validate and construct a recording from entries in non-decreasing tick order.
    pub fn new(
        seed: u64,
        total_ticks: u64,
        entries: impl IntoIterator<Item = RecordedInput<I>>,
    ) -> Result<Self, ReplayError> {
        let mut built = Vec::new();
        let mut last: Option<u64> = None;
        for entry in entries {
            if let Some(previous) = last
                && entry.tick < previous
            {
                return Err(ReplayError::OutOfOrderTick {
                    previous,
                    tick: entry.tick,
                });
            }
            last = Some(entry.tick);
            built.push(entry);
        }
        if let Some(last_input_tick) = last
            && total_ticks < last_input_tick
        {
            return Err(ReplayError::TotalTicksTooSmall {
                total_ticks,
                last_input_tick,
            });
        }
        Ok(Self {
            seed,
            total_ticks,
            entries: built,
        })
    }

    /// Seed metadata recorded with the run.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Final simulation tick covered by this recording.
    pub fn total_ticks(&self) -> u64 {
        self.total_ticks
    }

    /// All recorded inputs in non-decreasing tick order.
    pub fn entries(&self) -> &[RecordedInput<I>] {
        &self.entries
    }

    /// Number of recorded inputs.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the recording contains no inputs.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Begin deterministic playback from tick 0.
    pub fn replay(self) -> InputReplay<I> {
        InputReplay::new(self)
    }

    /// Encode the recording to the line-oriented `lipan-replay v1` text format.
    ///
    /// Each formatted input token must be non-empty and single-line (no `\n` or `\r`).
    pub fn encode(
        &self,
        mut format_input: impl FnMut(&I) -> String,
    ) -> Result<String, ReplayError> {
        use std::fmt::Write as _;

        let mut out = String::new();
        let _ = writeln!(out, "{REPLAY_HEADER}");
        let _ = writeln!(out, "seed {}", self.seed);
        let _ = writeln!(out, "ticks {}", self.total_ticks);
        for (index, entry) in self.entries.iter().enumerate() {
            let payload = format_input(&entry.input);
            if payload.trim().is_empty() || payload.contains(['\n', '\r']) {
                return Err(ReplayError::InvalidPayload { index });
            }
            let _ = writeln!(out, "{} {}", entry.tick, payload);
        }
        Ok(out)
    }

    /// Decode a `lipan-replay v1` text log back into a validated [`InputRecording`].
    ///
    /// Blank lines and `#` comment lines are ignored.
    pub fn decode(
        text: &str,
        mut parse_input: impl FnMut(&str) -> Option<I>,
    ) -> Result<Self, ReplayError> {
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(i, line)| (i + 1, line.trim()))
            .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'));

        let Some((header_line, header)) = lines.next() else {
            return Err(ReplayError::InvalidHeader { line: 1 });
        };
        if header != REPLAY_HEADER {
            return Err(ReplayError::InvalidHeader { line: header_line });
        }

        let Some((seed_line, seed_text)) = lines.next() else {
            return Err(ReplayError::InvalidFormat {
                line: header_line + 1,
                message: "missing 'seed <u64>' line",
            });
        };
        let seed = seed_text
            .strip_prefix("seed ")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .ok_or(ReplayError::InvalidFormat {
                line: seed_line,
                message: "expected 'seed <u64>'",
            })?;

        let Some((ticks_line, ticks_text)) = lines.next() else {
            return Err(ReplayError::InvalidFormat {
                line: seed_line + 1,
                message: "missing 'ticks <u64>' line",
            });
        };
        let total_ticks = ticks_text
            .strip_prefix("ticks ")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .ok_or(ReplayError::InvalidFormat {
                line: ticks_line,
                message: "expected 'ticks <u64>'",
            })?;

        let mut entries = Vec::new();
        for (line_no, line) in lines {
            let Some((tick_str, raw_input)) = line.split_once(' ') else {
                return Err(ReplayError::InvalidFormat {
                    line: line_no,
                    message: "expected '<tick> <input>'",
                });
            };
            let tick = tick_str
                .parse::<u64>()
                .map_err(|_| ReplayError::InvalidFormat {
                    line: line_no,
                    message: "invalid tick integer",
                })?;
            let payload = raw_input.trim();
            if payload.is_empty() {
                return Err(ReplayError::InvalidFormat {
                    line: line_no,
                    message: "empty input token",
                });
            }
            let input = parse_input(payload).ok_or_else(|| ReplayError::UnknownInput {
                line: line_no,
                token: payload.to_owned(),
            })?;
            entries.push(RecordedInput::new(tick, input));
        }

        Self::new(seed, total_ticks, entries)
    }
}

/// Deterministic cursor for replaying an [`InputRecording`] by simulation tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputReplay<I> {
    recording: InputRecording<I>,
    cursor: usize,
}

impl<I> InputReplay<I> {
    /// Start replaying `recording` from the first entry.
    pub fn new(recording: InputRecording<I>) -> Self {
        Self {
            recording,
            cursor: 0,
        }
    }

    /// Underlying immutable recording.
    pub fn recording(&self) -> &InputRecording<I> {
        &self.recording
    }

    /// Index of the next unconsumed entry.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Number of inputs left to replay.
    pub fn remaining(&self) -> usize {
        self.recording.entries.len().saturating_sub(self.cursor)
    }

    /// Tick of the next pending input, or `None` once all inputs are consumed.
    pub fn next_tick(&self) -> Option<u64> {
        self.recording
            .entries
            .get(self.cursor)
            .map(|entry| entry.tick)
    }

    /// Consume and return all recorded inputs whose tick is `<= tick`, in recorded order.
    ///
    /// When called sequentially for each simulation tick `0, 1, 2, ...`, this
    /// yields the exact inputs recorded for that tick without allocating.
    pub fn take_due(&mut self, tick: u64) -> &[RecordedInput<I>] {
        let start = self.cursor;
        while let Some(entry) = self.recording.entries.get(self.cursor) {
            if entry.tick <= tick {
                self.cursor += 1;
            } else {
                break;
            }
        }
        &self.recording.entries[start..self.cursor]
    }

    /// Whether every recorded input has been consumed and `current_tick` has
    /// reached the recording's `total_ticks`.
    pub fn is_finished(&self, current_tick: u64) -> bool {
        self.cursor >= self.recording.entries.len() && current_tick >= self.recording.total_ticks
    }

    /// Rewind playback to the beginning.
    pub fn reset(&mut self) {
        self.cursor = 0;
    }

    /// Recover the underlying [`InputRecording`].
    pub fn into_recording(self) -> InputRecording<I> {
        self.recording
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Move {
        Up,
        Right,
        Wait,
    }

    fn encode_move(m: &Move) -> String {
        match m {
            Move::Up => "up".to_owned(),
            Move::Right => "right".to_owned(),
            Move::Wait => "wait".to_owned(),
        }
    }

    fn decode_move(s: &str) -> Option<Move> {
        match s {
            "up" => Some(Move::Up),
            "right" => Some(Move::Right),
            "wait" => Some(Move::Wait),
            _ => None,
        }
    }

    #[test]
    fn records_round_trips_text_and_replays_exact_ticks() {
        let mut rec = InputRecorder::with_seed(42);
        rec.record(0, Move::Right).unwrap();
        rec.record(0, Move::Up).unwrap();
        rec.record(3, Move::Right).unwrap();
        rec.record(5, Move::Wait).unwrap();

        let recording = rec.finish(7).unwrap();
        let text = recording.encode(encode_move).unwrap();
        let with_comment = format!("{text}\n# trailing comment\n");
        let decoded = InputRecording::decode(&with_comment, decode_move).unwrap();
        assert_eq!(decoded, recording);

        let mut player = decoded.replay();
        let mut observed = Vec::new();
        for tick in 0..=7 {
            for entry in player.take_due(tick) {
                observed.push((tick, entry.input));
            }
        }
        assert_eq!(
            observed,
            vec![
                (0, Move::Right),
                (0, Move::Up),
                (3, Move::Right),
                (5, Move::Wait),
            ]
        );
        assert!(player.is_finished(7));

        player.reset();
        assert_eq!(player.remaining(), 4);
        assert_eq!(player.next_tick(), Some(0));
    }

    #[test]
    fn rejects_backward_ticks_short_totals_and_malformed_logs() {
        let mut rec = InputRecorder::new();
        rec.record(4, Move::Up).unwrap();
        assert_eq!(
            rec.record(3, Move::Right).unwrap_err(),
            ReplayError::OutOfOrderTick {
                previous: 4,
                tick: 3,
            }
        );
        assert_eq!(
            rec.snapshot(3).unwrap_err(),
            ReplayError::TotalTicksTooSmall {
                total_ticks: 3,
                last_input_tick: 4,
            }
        );

        let recording = rec.finish(4).unwrap();
        assert_eq!(
            recording.encode(|_| "bad\nline".to_owned()).unwrap_err(),
            ReplayError::InvalidPayload { index: 0 }
        );

        assert_eq!(
            InputRecording::decode("wrong header\n", decode_move).unwrap_err(),
            ReplayError::InvalidHeader { line: 1 }
        );
        assert_eq!(
            InputRecording::decode("lipan-replay v1\nseed 0\nticks 5\n2 warp\n", decode_move)
                .unwrap_err(),
            ReplayError::UnknownInput {
                line: 4,
                token: "warp".to_owned(),
            }
        );
    }
}
