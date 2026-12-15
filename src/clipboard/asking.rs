//! A host's clipboard, whose answers come later.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use super::{
    ClipboardCommand, ClipboardContent, ClipboardError, ClipboardOperation, ClipboardProvider,
    ImageContent, PasteSource,
};
#[cfg(feature = "terminal-core")]
use super::{ClipboardPasteContent, PasteOrigin};
use crate::core::event::KeyEvent;
use crate::host::{ClipboardFormat, ClipboardSelection, HostGate, ServiceError, ServiceResult};

type Key = (ClipboardSelection, ClipboardFormat);
type Answer = ServiceResult<Option<ClipboardContent>>;

/// A paste that waits for the clipboard, and is done again when that has answered. Nothing else of
/// the input that asked for it is.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Wanted {
    /// A clipboard command of a text widget.
    Command(ClipboardCommand),
    /// A key that Vim puts with.
    Vim(KeyEvent),
    /// A key a pane pastes with.
    #[cfg(feature = "terminal-core")]
    Pane(KeyEvent),
    /// What is on the clipboard, for a pane.
    #[cfg(feature = "terminal-core")]
    Content(PasteOrigin),
    /// A pointer's paste.
    Source(PasteSource),
}

/// What has been asked of the clipboard for a paste, and answered.
///
/// A read that has no answer yet asks for one and fails. Once all have come, the paste is done again
/// and reads them.
#[derive(Default)]
pub(crate) struct ClipboardReads {
    /// A paste can wait.
    open: Cell<bool>,
    /// A paste is reading. Nothing an app reads by itself is asked for.
    pasting: Cell<bool>,
    wanted: Cell<Option<Wanted>>,
    waiting: Cell<usize>,
    answers: RefCell<HashMap<Key, Option<Answer>>>,
    /// Counts the inputs reads were asked for, to tell apart answers that come too late.
    round: Cell<u64>,
}

impl ClipboardReads {
    /// Have pastes ask, or fail for good.
    pub(crate) fn set_open(&self, open: bool) {
        self.open.set(open);
    }

    /// Read for a paste.
    pub(super) fn paste<T>(&self, read: impl FnOnce() -> T) -> T {
        self.pasting.set(true);
        let read = read();
        self.pasting.set(false);
        read
    }

    /// Have `wanted` done later if the paste being done waits. Returns whether it does.
    pub(super) fn want(&self, wanted: Wanted) -> bool {
        let waits = self.open.get() && self.is_waiting();
        if waits {
            self.wanted.set(Some(wanted));
        }
        waits
    }

    /// The paste that waits since the last call.
    pub(crate) fn take_wanted(&self) -> Option<Wanted> {
        self.wanted.take()
    }

    /// Whether an answer is still to come.
    pub(crate) fn is_waiting(&self) -> bool {
        self.waiting.get() > 0
    }

    /// Forget what was asked and answered.
    pub(crate) fn finish(&self) {
        self.waiting.set(0);
        self.answers.borrow_mut().clear();
        self.round.set(self.round.get() + 1);
    }
}

/// The host's clipboard, as a provider.
pub(crate) struct AskingClipboard {
    gate: Rc<HostGate>,
    reads: Rc<ClipboardReads>,
    primary: bool,
}

impl AskingClipboard {
    pub(crate) fn new(gate: Rc<HostGate>, reads: Rc<ClipboardReads>, primary: bool) -> Self {
        Self {
            gate,
            reads,
            primary,
        }
    }

    fn read(
        &self,
        selection: ClipboardSelection,
        format: ClipboardFormat,
        operation: ClipboardOperation,
    ) -> Result<Option<ClipboardContent>, ClipboardError> {
        let key = (selection, format);
        if let Some(answer) = self.reads.answers.borrow().get(&key) {
            return match answer {
                Some(Ok(content)) => Ok(content.clone()),
                Some(Err(ServiceError::Unsupported)) | None => {
                    Err(ClipboardError::unsupported(operation))
                }
                Some(Err(error)) => Err(ClipboardError::provider(operation, error.to_string())),
            };
        }
        if self.reads.open.get() && self.reads.pasting.get() {
            self.reads.answers.borrow_mut().insert(key, None);
            self.reads.waiting.set(self.reads.waiting.get() + 1);
            let (reads, round) = (self.reads.clone(), self.reads.round.get());
            self.gate.read_clipboard(selection, format, move |answer| {
                if reads.round.get() == round {
                    reads.answers.borrow_mut().insert(key, Some(answer));
                    reads.waiting.set(reads.waiting.get().saturating_sub(1));
                }
            });
        }
        Err(ClipboardError::unsupported(operation))
    }

    fn text(
        &self,
        selection: ClipboardSelection,
        operation: ClipboardOperation,
    ) -> Result<String, ClipboardError> {
        match self.read(selection, ClipboardFormat::Text, operation)? {
            Some(ClipboardContent::Text(text)) => Ok(text),
            _ => Ok(String::new()),
        }
    }

    fn write(&self, selection: ClipboardSelection, content: ClipboardContent) {
        self.gate.write_clipboard(selection, content, None);
    }
}

impl ClipboardProvider for AskingClipboard {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        self.text(
            ClipboardSelection::Clipboard,
            ClipboardOperation::ReadClipboard,
        )
    }

    #[cfg(feature = "terminal-core")]
    fn read_terminal_paste(&mut self) -> Result<ClipboardPasteContent, ClipboardError> {
        let operation = ClipboardOperation::ReadClipboard;
        let format = ClipboardFormat::Text;
        match self.read(ClipboardSelection::Clipboard, format, operation)? {
            Some(ClipboardContent::Text(text)) => Ok(ClipboardPasteContent::Text(text)),
            _ => Ok(ClipboardPasteContent::Unavailable),
        }
    }

    fn write_clipboard_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        let content = ClipboardContent::Text(text.to_owned());
        self.write(ClipboardSelection::Clipboard, content);
        Ok(())
    }

    fn read_primary_selection_text(&mut self) -> Result<String, ClipboardError> {
        self.text(
            ClipboardSelection::Primary,
            ClipboardOperation::ReadPrimarySelection,
        )
    }

    fn write_mouse_text(
        &mut self,
        selection: ClipboardSelection,
        text: &str,
        done: Option<super::service::MouseCopyHandler>,
    ) -> std::task::Poll<Result<(), ClipboardError>> {
        self.gate
            .write_clipboard(selection, ClipboardContent::Text(text.to_owned()), done);
        std::task::Poll::Pending
    }

    fn write_primary_selection_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        let content = ClipboardContent::Text(text.to_owned());
        self.write(ClipboardSelection::Primary, content);
        Ok(())
    }

    fn supports_primary_selection(&self) -> bool {
        self.primary
    }

    fn read_clipboard_image(&mut self) -> Result<ImageContent, ClipboardError> {
        let operation = ClipboardOperation::ReadImageClipboard;
        let format = ClipboardFormat::Image;
        match self.read(ClipboardSelection::Clipboard, format, operation)? {
            Some(ClipboardContent::Image(image)) => Ok(image),
            _ => Err(ClipboardError::unsupported(operation)),
        }
    }

    fn write_clipboard_image(&mut self, content: &ImageContent) -> Result<(), ClipboardError> {
        let content = ClipboardContent::Image(content.clone());
        self.write(ClipboardSelection::Clipboard, content);
        Ok(())
    }

    fn read_clipboard_files(&mut self) -> Result<Vec<PathBuf>, ClipboardError> {
        let operation = ClipboardOperation::ReadFileClipboard;
        let format = ClipboardFormat::Files;
        match self.read(ClipboardSelection::Clipboard, format, operation)? {
            Some(ClipboardContent::Files(files)) => Ok(files),
            _ => Ok(Vec::new()),
        }
    }

    fn write_clipboard_files(&mut self, paths: &[PathBuf]) -> Result<(), ClipboardError> {
        let content = ClipboardContent::Files(paths.to_vec());
        self.write(ClipboardSelection::Clipboard, content);
        Ok(())
    }

    fn supports_file_clipboard(&self) -> bool {
        true
    }
}
