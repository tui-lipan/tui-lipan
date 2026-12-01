//! The terminal as a host.

use std::cell::RefCell;
use std::rc::Rc;

use crate::host::{HostServices, Notification, Reply, ServiceError, ServiceResult};
use crate::utils::OpenUrlError;

/// What the terminal is to be sent between frames.
pub(super) type Outbox = Rc<RefCell<Vec<u8>>>;

/// The services of the terminal an app runs in. Its title, pointer and caret are part of what a
/// frame writes, and its clipboard is the system's.
pub(super) struct TerminalServices {
    outbox: Outbox,
}

impl TerminalServices {
    pub(super) fn new(outbox: Outbox) -> Self {
        Self { outbox }
    }
}

impl HostServices for TerminalServices {
    fn notify(&mut self, notification: &Notification, reply: Reply) {
        // A semicolon would end the title early.
        let title = notification.title.replace(';', ",");
        let body = &notification.body;
        let sequence = format!("\x1b]777;notify;{title};{body}\x1b\\");
        self.outbox
            .borrow_mut()
            .extend_from_slice(sequence.as_bytes());
        reply.answer(Ok(()));
    }

    fn open_url(&mut self, url: &str, reply: Reply) {
        reply.answer(crate::utils::open_url(url).map_err(|error| match error {
            OpenUrlError::UnsupportedTarget => ServiceError::Unsupported,
            error => ServiceError::Failed(error.to_string()),
        }));
    }

    fn ring_bell(&mut self) -> ServiceResult {
        self.outbox.borrow_mut().push(b'\x07');
        Ok(())
    }
}
