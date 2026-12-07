//! A screen's side of OSC 7577: verifying reports against the token its child was given.

use std::collections::VecDeque;

use crate::program_resume::{
    PathStyle, ProgramResumeRejection, ProgramResumeToken, ProgramResumeVerdict,
    VerifiedProgramResume, verify_report,
};

/// Reports kept between drains. A program has no reason to write more than a few per output
/// batch; past this the oldest go, since a later report from the same owner supersedes it.
const MAX_PENDING: usize = 64;

/// A program resume report that passed authentication, in stream order.
///
/// Reports that fail `mac` or `time` produce nothing at all: nothing is known about who sent them.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProgramResumeEvent {
    /// An authentic, well-formed report. The host decides whether to accept it, and applies the
    /// rule that a report older than the last one it accepted for the same owner is ignored.
    Verified(VerifiedProgramResume),
    /// An authentic report the protocol does not allow. The host removes every record of `pid`.
    Rejected {
        /// The owner the report named, when it named one.
        pid: Option<u32>,
        /// What was wrong.
        reason: ProgramResumeRejection,
    },
}

#[derive(Debug, Default)]
pub(super) struct ProgramResumeTap {
    token: Option<ProgramResumeToken>,
    events: VecDeque<ProgramResumeEvent>,
}

impl ProgramResumeTap {
    pub fn enabled(&self) -> bool {
        self.token.is_some()
    }

    /// Replace the token. Reports still queued were verified against the old one and stay.
    pub fn set_token(&mut self, token: Option<ProgramResumeToken>) {
        self.token = token;
    }

    pub fn report(&mut self, body: &[u8]) {
        let Some(token) = &self.token else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let event = match verify_report(body, token, now, PathStyle::HOST) {
            ProgramResumeVerdict::Ignored => return,
            ProgramResumeVerdict::Rejected { pid, reason } => {
                ProgramResumeEvent::Rejected { pid, reason }
            }
            ProgramResumeVerdict::Verified(report) => ProgramResumeEvent::Verified(report),
        };
        if self.events.len() == MAX_PENDING {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    pub fn drain(&mut self) -> Vec<ProgramResumeEvent> {
        self.events.drain(..).collect()
    }
}
