//! A Windows console is shared with every child. Keep VT output available
//! between launches so the supervisor can undo a held screen on startup errors.
use std::io;
use winapi_util::console::{mode, set_mode};

const ENABLE_PROCESSED_OUTPUT: u32 = 0x0001;
const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

pub(super) struct Modes {
    input: u32,
    output: u32,
}

impl Modes {
    pub(super) fn enable() -> Option<Self> {
        // A terminal name can survive redirection. Probe the actual console handles.
        let input = mode(io::stdin()).ok()?;
        let output = mode(io::stdout()).ok()?;
        let required = ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
        set_mode(io::stdout(), output | required).ok()?;
        let saved = Self { input, output };
        let enabled = mode(io::stdout()).ok()?;
        (enabled & required == required).then_some(saved)
    }
}

impl Drop for Modes {
    fn drop(&mut self) {
        let _ = set_mode(io::stdin(), self.input);
        let _ = set_mode(io::stdout(), self.output);
    }
}
