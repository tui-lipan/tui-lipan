use std::io::{self, BufWriter, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::app::context::SurfaceMode;
use crate::host::PresentOutcome;
use crate::style::{
    drain_pending_terminal_responses, flush_pending_terminal_responses_on_exit, host_renders_utf8,
    query_host_capabilities_with,
};
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::execute;
use crossterm::style::Print;
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::{TerminalOptions, Viewport};

use super::image_target::ImageTarget;
use super::terminal_handoff::reset_handoff_state_for_terminal_restore;
#[cfg(unix)]
use super::terminal_transition::theme_notification_plan;
use super::terminal_transition::{
    CrosstermTransitionExecutor, enter_plan, execute_plan, execute_plan_with_rollback, exit_plan,
    modifier_key_reporting_plan,
};

#[cfg(feature = "image")]
use super::image_support;

type TerminalWriter = BufWriter<FrameOutput>;
const TERMINAL_BUFFER_CAPACITY: usize = 64 * 1024;

/// Whether the keyboard enhancement a surface pushed is live on the main screen,
/// which the shell shares with an inline surface. A fullscreen surface pushes
/// onto the alternate screen's own stack and never sets this.
///
/// Swapped rather than read wherever the push is popped, so the stack stays
/// balanced however many of the exit, suspend and background-stop paths run.
pub(crate) static MAIN_SCREEN_KEYBOARD_PUSHED: AtomicBool = AtomicBool::new(false);

/// Whether the running inline surface uses keyboard enhancement at all, so a
/// resume knows to push it again after a suspend popped it.
pub(crate) static MAIN_SCREEN_KEYBOARD_WANTED: AtomicBool = AtomicBool::new(false);

/// Whether an exit plan should pop the keyboard enhancement: always on the
/// alternate screen, and on the main screen only while the push is still live.
fn pop_keyboard_on_exit(policy: SurfaceTerminalPolicy, keyboard_enhancement: bool) -> bool {
    MAIN_SCREEN_KEYBOARD_WANTED.store(false, Ordering::SeqCst);
    let main_screen_pushed = MAIN_SCREEN_KEYBOARD_PUSHED.swap(false, Ordering::SeqCst);
    keyboard_enhancement && (policy.uses_alternate_screen || main_screen_pushed)
}

/// Where frames go: the terminal on standard output, unbuffered here because
/// the [`BufWriter`] above it is the only buffer frames may sit in.
///
/// A background stop releases the terminal from a signal handler, wherever the
/// renderer happens to be, and the renderer carries on from there once the
/// process is continued. Every write therefore goes through
/// [`frame_write`](crate::app::job_control::frame_write), which drops the frame
/// once the terminal is released and makes the release wait for a write already
/// under way; the runner repaints in full once it has taken the terminal back.
///
/// The release waits for that write, so it should be short. Frames go through a
/// descriptor of their own opened non-blocking: a full terminal is waited out
/// in `poll`, outside `frame_write`, and checked again before the next write.
/// Where it cannot be reopened, frames fall back to standard output, blocking:
/// still never after the release, but the release may then wait for the
/// terminal to drain. Writing to a descriptor directly, rather than through
/// [`Stdout`], also keeps a dropped frame's tail from waiting in `Stdout`'s own
/// buffer for the next writer to flush it.
pub(crate) struct FrameOutput {
    // Successful writes discarded by job control still invalidate the frame's handoffs.
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    test_buffer: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
    #[cfg(test)]
    test_job_control: bool,
    #[cfg(unix)]
    terminal: Option<std::os::fd::OwnedFd>,
    #[cfg(not(unix))]
    stdout: Stdout,
}

impl FrameOutput {
    pub(crate) fn new() -> Self {
        Self {
            dropped: Default::default(),
            #[cfg(test)]
            test_buffer: None,
            #[cfg(test)]
            test_job_control: false,
            #[cfg(unix)]
            terminal: open_stdout_terminal_nonblocking(),
            #[cfg(not(unix))]
            stdout: io::stdout(),
        }
    }
}

/// A new, non-blocking open of the terminal standard output refers to, or
/// `None` when it is not a terminal or cannot be opened again; frames then go
/// to standard output itself. Its own open file description, so the flag never
/// reaches the shell sharing standard output's.
#[cfg(unix)]
fn open_stdout_terminal_nonblocking() -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;

    // SAFETY: `isatty` takes no pointers.
    #[allow(unsafe_code)]
    if unsafe { libc::isatty(libc::STDOUT_FILENO) } != 1 {
        return None;
    }
    let mut name = [0 as libc::c_char; 256];
    // SAFETY: `name` is a writable buffer of the length passed, and `ttyname_r`
    // fails rather than overrun it.
    #[allow(unsafe_code)]
    let named = unsafe { libc::ttyname_r(libc::STDOUT_FILENO, name.as_mut_ptr(), name.len()) };
    if named != 0 {
        crate::debug::internal_log!(
            "[tui-lipan] frame output: no path for the terminal on stdout ({}), writing \
             frames to stdout blocking",
            io::Error::from_raw_os_error(named)
        );
        return None;
    }
    // SAFETY: `ttyname_r` succeeded, so `name` holds a nul-terminated path.
    #[allow(unsafe_code)]
    let fd = unsafe {
        libc::open(
            name.as_ptr(),
            libc::O_WRONLY | libc::O_NOCTTY | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        crate::debug::internal_log!(
            "[tui-lipan] frame output: reopening the terminal failed ({}), writing frames to \
             stdout blocking",
            io::Error::last_os_error()
        );
        return None;
    }
    // SAFETY: a non-negative `fd` was just opened here and nothing else owns it.
    #[allow(unsafe_code)]
    Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

impl Write for FrameOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(test)]
        if let Some(buffer) = &mut self.test_buffer {
            let mut buffer = buffer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !self.test_job_control {
                buffer.extend_from_slice(buf);
                return Ok(buf.len());
            }
            if !crate::app::job_control::frame_write(false, || {
                buffer.extend_from_slice(buf);
                true
            }) {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            return Ok(buf.len());
        }
        cfg_select! {
            unix => {
                use std::os::fd::AsRawFd;

                let fd = self
                    .terminal
                    .as_ref()
                    .map_or(libc::STDOUT_FILENO, AsRawFd::as_raw_fd);
                loop {
                    let written = crate::app::job_control::frame_write(None, || {
                        // SAFETY: the pointer and length describe the live `buf` slice.
                        #[allow(unsafe_code)]
                        let written = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
                        Some(usize::try_from(written).map_err(|_| io::Error::last_os_error()))
                    });
                    let err = match written {
                        None => {
                            self.dropped.fetch_add(1, Ordering::Relaxed);
                            return Ok(buf.len());
                        },
                        Some(Ok(written)) => return Ok(written),
                        Some(Err(err)) => err,
                    };
                    match err.kind() {
                        io::ErrorKind::Interrupted => {}
                        io::ErrorKind::WouldBlock => wait_until_writable(fd),
                        _ => return Err(err),
                    }
                }
            }
            _ => {
                let stdout = &mut self.stdout;
                match crate::app::job_control::frame_write(None, || Some(stdout.write(buf))) {
                    Some(result) => result,
                    None => {
                        self.dropped.fetch_add(1, Ordering::Relaxed);
                        Ok(buf.len())
                    }
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        #[cfg(test)]
        if self.test_buffer.is_some() {
            return Ok(());
        }
        cfg_select! {
            unix => Ok(()),
            _ => self.stdout.flush(),
        }
    }
}

/// Wait for room in the terminal's output queue. A signal ends the wait early,
/// which is the point: the caller checks the frame output again first.
#[cfg(unix)]
fn wait_until_writable(fd: libc::c_int) {
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: `descriptor` is one valid `pollfd`, as the count says.
    #[allow(unsafe_code)]
    unsafe {
        libc::poll(&mut descriptor, 1, -1)
    };
}

/// Image id for the startup graphics probe, high enough not to collide with a real placement's.
#[cfg(feature = "terminal-images")]
const GRAPHICS_PROBE_ID: u32 = u32::MAX;
/// The image id of the startup probe's temporary-file question, asked alongside the
/// shared-memory one.
#[cfg(feature = "terminal-images")]
const TEMP_FILE_PROBE_ID: u32 = u32::MAX - 1;

pub(crate) type Terminal = ratatui::Terminal<HostBackend<TerminalWriter>>;

/// How long a cursor position query waits for the terminal, as crossterm's own query does.
const CURSOR_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// The crossterm backend with guarded graphics handoffs and cursor queries through [`host_input`].
///
/// ratatui asks for the cursor whenever it places an inline viewport: on creation, on autoresize,
/// and around `insert_before`. crossterm answers that by reading its own Unix event source, which
/// spins forever if the terminal hangs up during the wait, and which would compete with the
/// runner's reader for the reply. Graphics handoffs become final only after a successful flush
/// without discarded frame output; ordinary placements are deleted on the following frame.
///
/// [`host_input`]: super::host_input
#[cfg(feature = "terminal-images")]
pub(crate) enum GraphicsPresentation {
    Unavailable,
    Unchanged,
    Written,
    Discarded,
}

/// Extends the graphics transaction through synchronized-output closure and cursor writes.
pub(crate) struct HostFrame {
    active: std::rc::Rc<std::cell::Cell<bool>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    epoch: usize,
    committed: bool,
    started: std::time::Instant,
    paints_cells: bool,
    flush_time: std::rc::Rc<std::cell::Cell<Duration>>,
}

impl Drop for HostFrame {
    fn drop(&mut self) {
        self.active.set(false);
        if !self.committed {
            // Invalidate every upload/scene staged by this abandoned output transaction.
            self.dropped.fetch_add(1, Ordering::Relaxed);
            crate::core::terminal_metrics::update(|metrics| metrics.frames_failed += 1);
        }
    }
}

/// Per-cell mask of screen coordinates whose `default_background` cells must keep their concrete
/// color instead of being rewritten to SGR 49 (`Color::Reset`).
///
/// Empty (zero allocation) unless `default_background` is set and at least one pulsing background
/// `EffectScope` is visible.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SolidBackgroundMask {
    area: ratatui::layout::Rect,
    bits: Vec<u64>,
}

impl SolidBackgroundMask {
    pub(crate) fn is_empty(&self) -> bool {
        self.bits.is_empty()
    }

    pub(crate) fn contains(&self, x: u16, y: u16) -> bool {
        if self.bits.is_empty()
            || x < self.area.x
            || y < self.area.y
            || x >= self.area.right()
            || y >= self.area.bottom()
        {
            return false;
        }
        let idx = usize::from(y - self.area.y) * usize::from(self.area.width)
            + usize::from(x - self.area.x);
        (self.bits[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    pub(crate) fn intersects(&self, rect: ratatui::layout::Rect) -> bool {
        if self.is_empty() {
            return false;
        }
        let clipped = rect.intersection(self.area);
        (clipped.top()..clipped.bottom())
            .any(|y| (clipped.left()..clipped.right()).any(|x| self.contains(x, y)))
    }

    pub(crate) fn set_rect(
        &mut self,
        frame_area: ratatui::layout::Rect,
        rect: ratatui::layout::Rect,
    ) {
        let clipped = rect.intersection(frame_area);
        if clipped.width == 0 || clipped.height == 0 {
            return;
        }
        if self.bits.is_empty() {
            let cells = usize::from(frame_area.width) * usize::from(frame_area.height);
            if cells == 0 {
                return;
            }
            self.area = frame_area;
            self.bits.resize(cells.div_ceil(64), 0);
        } else if self.area != frame_area {
            return;
        }
        let stride = usize::from(self.area.width);
        for y in clipped.top()..clipped.bottom() {
            let row_start = usize::from(y - self.area.y) * stride;
            for x in clipped.left()..clipped.right() {
                let idx = row_start + usize::from(x - self.area.x);
                self.bits[idx / 64] |= 1u64 << (idx % 64);
            }
        }
    }

    pub(crate) fn clear_rect(&mut self, rect: ratatui::layout::Rect) {
        if self.bits.is_empty() {
            return;
        }
        let clipped = rect.intersection(self.area);
        if clipped.width == 0 || clipped.height == 0 {
            return;
        }
        let stride = usize::from(self.area.width);
        for y in clipped.top()..clipped.bottom() {
            let row_start = usize::from(y - self.area.y) * stride;
            for x in clipped.left()..clipped.right() {
                let idx = row_start + usize::from(x - self.area.x);
                self.bits[idx / 64] &= !(1u64 << (idx % 64));
            }
        }
    }

    pub(crate) fn include_rect_from(&mut self, underlay: &Self, rect: ratatui::layout::Rect) {
        let clipped = rect.intersection(underlay.area);
        for y in clipped.top()..clipped.bottom() {
            for x in clipped.left()..clipped.right() {
                if underlay.contains(x, y) {
                    self.set_rect(underlay.area, ratatui::layout::Rect::new(x, y, 1, 1));
                }
            }
        }
    }

    pub(crate) fn canonicalize(&mut self) {
        if !self.bits.is_empty() && self.bits.iter().all(|&word| word == 0) {
            self.bits.clear();
            self.area = ratatui::layout::Rect::default();
        }
    }

    /// Mark every cell in `buffer` whose membership changed between `previous` and `next` so
    /// Ratatui resends it even when the buffer cell itself did not change.
    pub(crate) fn invalidate_changed_cells(
        previous: &Self,
        next: &Self,
        buffer: &mut ratatui::buffer::Buffer,
    ) {
        if previous == next {
            return;
        }
        let area = buffer.area;
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                if previous.contains(x, y) != next.contains(x, y)
                    && let Some(cell) = buffer.cell_mut((x, y))
                {
                    cell.set_diff_option(ratatui::buffer::CellDiffOption::Skip);
                }
            }
        }
    }
}

pub(crate) struct HostBackend<W: io::Write> {
    backend: CrosstermBackend<W>,
    frame_active: std::rc::Rc<std::cell::Cell<bool>>,
    frame_flush_time: std::rc::Rc<std::cell::Cell<Duration>>,
    title: Option<std::sync::Arc<str>>,
    pending_title: Option<(std::sync::Arc<str>, usize)>,
    /// Where the caret was last shown, once [`Self::parking_hidden_caret`] asked for it.
    parked_caret: Option<ratatui::layout::Position>,
    parks_hidden_caret: bool,
    /// Cells with this background are written with the host's default background instead.
    default_background: Option<ratatui::style::Color>,
    /// Screen cells that keep `default_background` as a concrete color rather than SGR 49.
    solid_background: SolidBackgroundMask,
    #[cfg(test)]
    test_flush_action: u8,
    /// The size a test terminal reports, so tests never ask a host that may not be a tty.
    #[cfg(test)]
    test_size: Option<ratatui::layout::Size>,
    #[cfg(all(test, feature = "terminal"))]
    test_output: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(feature = "terminal-images")]
    images: super::image_target::TerminalTarget,
    #[cfg(feature = "terminal-images")]
    composed_scene: super::renderers::image::HostComposedScene,
    #[cfg(feature = "terminal-images")]
    kitty_uploads: super::renderers::image::HostKittyUploads,
    #[cfg(feature = "terminal-images")]
    graphics_scene: super::renderers::image::HostGraphicsScene,
    #[cfg(feature = "terminal-images")]
    pending_scene: Option<(super::renderers::image::SceneTransition, usize, bool)>,
    #[cfg(feature = "terminal-images")]
    retired_native_ids: Vec<u32>,
    #[cfg(feature = "terminal-images")]
    retired_native_epoch: Option<usize>,
    #[cfg(feature = "terminal-images")]
    uploads: Vec<(std::sync::Arc<super::renderers::image::KittyUpload>, usize)>,
}

impl<W: io::Write> HostBackend<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self {
            backend: CrosstermBackend::new(writer),
            frame_active: Default::default(),
            frame_flush_time: Default::default(),
            title: None,
            pending_title: None,
            parked_caret: None,
            parks_hidden_caret: false,
            default_background: None,
            solid_background: SolidBackgroundMask::default(),
            #[cfg(test)]
            test_flush_action: 0,
            #[cfg(test)]
            test_size: None,
            #[cfg(all(test, feature = "terminal"))]
            test_output: None,
            dropped: Default::default(),
            #[cfg(feature = "terminal-images")]
            uploads: Vec::new(),
            #[cfg(feature = "terminal-images")]
            images: Default::default(),
            #[cfg(feature = "terminal-images")]
            composed_scene: Default::default(),
            #[cfg(feature = "terminal-images")]
            kitty_uploads: Default::default(),
            #[cfg(feature = "terminal-images")]
            graphics_scene: Default::default(),
            #[cfg(feature = "terminal-images")]
            pending_scene: None,
            #[cfg(feature = "terminal-images")]
            retired_native_ids: Vec::new(),
            #[cfg(feature = "terminal-images")]
            retired_native_epoch: None,
        }
    }

    /// Keep the host cursor on the caret while the caret is hidden.
    ///
    /// Hiding the cursor does not move it, so a hidden cursor otherwise sits wherever the last
    /// cell write left it. Terminals with cursor effects follow it there: Kitty's cursor trail
    /// flies to that cell and back on every blink of a software-blinked caret. Parking it on the
    /// caret keeps a blink a blink. Until a caret has been shown, the cursor parks on the origin,
    /// so a surface that never shows one keeps a still cursor too.
    ///
    /// Only a fullscreen surface asks for this. An inline viewport relies on ratatui's own record
    /// of where the cursor is, which a move it did not make would falsify.
    pub(crate) fn parking_hidden_caret(mut self) -> Self {
        self.parks_hidden_caret = true;
        self
    }

    /// Write cells whose background is `color` with the host's default background (SGR 49), so a
    /// translucent terminal shows through them. Returns whether the value changed, in which case
    /// the caller must redraw every cell.
    pub(crate) fn set_default_background(&mut self, color: Option<crate::style::Color>) -> bool {
        let color = color.map(super::common::to_ratatui_color);
        let changed = self.default_background != color;
        self.default_background = color;
        changed
    }

    /// Whether [`Self::set_default_background`] would change the value.
    pub(crate) fn default_background_differs(&self, color: Option<crate::style::Color>) -> bool {
        self.default_background != color.map(super::common::to_ratatui_color)
    }

    /// Update the screen mask of cells that must keep `default_background` as a concrete color.
    /// Returns the previous mask when it changed so the caller can invalidate changed cells.
    pub(crate) fn set_solid_background_mask(
        &mut self,
        mask: SolidBackgroundMask,
    ) -> Option<SolidBackgroundMask> {
        if self.solid_background == mask {
            return None;
        }
        Some(std::mem::replace(&mut self.solid_background, mask))
    }

    pub(crate) fn solid_background_mask(&self) -> &SolidBackgroundMask {
        &self.solid_background
    }

    pub(crate) fn set_title(&mut self, title: &str) -> io::Result<()> {
        if self.title.as_deref() == Some(title) {
            return Ok(());
        }
        self.pending_title = Some((std::sync::Arc::from(title), self.output_epoch()));
        self.backend
            .write_all(format!("\x1b]2;{title}\x07").as_bytes())
    }

    pub(crate) fn invalidate_host_state(&mut self) {
        // Whatever ran in our place may have reported its own resume command.
        crate::program_resume::reporter::host_forgot();
        self.title = None;
        self.pending_title = None;
        #[cfg(feature = "terminal-images")]
        self.invalidate_graphics_state();
    }

    #[cfg(feature = "terminal-images")]
    fn invalidate_graphics_state(&mut self) {
        self.graphics_scene.invalidate();
        self.composed_scene.invalidate();
        self.kitty_uploads.invalidate();
        if let Some((_, _, ready)) = &mut self.pending_scene {
            *ready = false;
        }
    }

    pub(crate) fn begin_output_frame(&self) -> io::Result<HostFrame> {
        self.begin_frame(true)
    }

    fn begin_frame(&self, paints_cells: bool) -> io::Result<HostFrame> {
        if self.frame_active.replace(true) {
            return Err(io::Error::other("nested host output transaction"));
        }
        self.frame_flush_time.set(Duration::ZERO);
        crate::core::terminal_metrics::update(|metrics| {
            metrics.frames_requested += 1;
            metrics.frames_composed += u64::from(paints_cells);
        });
        Ok(HostFrame {
            active: std::rc::Rc::clone(&self.frame_active),
            dropped: std::sync::Arc::clone(&self.dropped),
            epoch: self.output_epoch(),
            committed: false,
            started: std::time::Instant::now(),
            paints_cells,
            flush_time: std::rc::Rc::clone(&self.frame_flush_time),
        })
    }

    /// Flush what the frame wrote. Only then is it known whether the terminal took all of it.
    pub(crate) fn finish_output_frame(
        &mut self,
        mut frame: HostFrame,
    ) -> io::Result<PresentOutcome> {
        frame.active.set(false);
        self.flush_frame()?;
        frame.committed = frame.epoch == self.output_epoch();
        if frame.committed {
            crate::core::terminal_metrics::presented(std::time::Instant::now());
            if frame.paints_cells {
                crate::core::terminal_metrics::update(|metrics| {
                    metrics.compose_us += frame
                        .started
                        .elapsed()
                        .saturating_sub(frame.flush_time.get())
                        .as_micros()
                        .min(u128::from(u64::MAX)) as u64
                });
            }
            return Ok(PresentOutcome::Presented);
        }
        Ok(PresentOutcome::Lost)
    }

    #[cfg(feature = "terminal-images")]
    fn prepare_scene(
        &self,
        desired: super::renderers::image::DesiredScene,
    ) -> io::Result<super::renderers::image::SceneTransition> {
        if let Some((transition, epoch, ready)) = &self.pending_scene {
            if self.frame_active.get() && *ready && *epoch == self.output_epoch() {
                return transition.continue_with(desired);
            }
            return self.graphics_scene.prepare(desired, Some(&transition.next));
        }
        self.graphics_scene.prepare(desired, None)
    }

    /// Where a paint of a whole frame leaves its images for this terminal.
    pub(crate) fn image_target(&self) -> ImageTarget {
        #[cfg(feature = "terminal-images")]
        {
            ImageTarget::terminal(self.images.for_draw())
        }
        #[cfg(not(feature = "terminal-images"))]
        {
            ImageTarget::default()
        }
    }

    /// [`Self::image_target`] for a paint of part of the frame the terminal shows.
    pub(crate) fn partial_image_target(&self) -> ImageTarget {
        #[cfg(feature = "terminal-images")]
        {
            ImageTarget::terminal(self.images.over(self.graphics_scene.committed_plans()))
        }
        #[cfg(not(feature = "terminal-images"))]
        {
            ImageTarget::default()
        }
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn native_plan_owners(
        &self,
    ) -> std::collections::HashSet<crate::core::node::NodeId> {
        self.graphics_scene.native_plan_owners()
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn terminal_graphics_visible(&self, owner: crate::core::node::NodeId) -> bool {
        self.graphics_scene.terminal_visible(owner)
    }

    #[cfg(feature = "terminal-images")]
    pub(crate) fn present_graphics<'a>(
        &mut self,
        updates: impl Iterator<
            Item = (
                crate::core::node::NodeId,
                &'a [crate::widgets::TerminalImagePlacement],
            ),
        >,
    ) -> io::Result<GraphicsPresentation> {
        let Some(desired) = self.graphics_scene.graphics_update(updates) else {
            return Ok(GraphicsPresentation::Unavailable);
        };
        let transition = self.prepare_scene(desired)?;
        if transition.commands.is_empty() {
            transition.record_metrics();
            return Ok(GraphicsPresentation::Unchanged);
        }
        let output_frame = self.begin_frame(false)?;
        let epoch = self.dropped.load(Ordering::Relaxed);
        self.pending_scene = Some((transition, epoch, false));
        self.backend.write_all(b"\x1b[?2026h\x1b7")?;
        if let Some((transition, _, _)) = &self.pending_scene {
            for command in &transition.commands {
                self.backend.write_all(command.as_bytes())?;
            }
        }
        self.backend.write_all(b"\x1b8\x1b[?2026l")?;
        if let Some((_, _, ready)) = self.pending_scene.as_mut() {
            *ready = true;
        }
        let outcome = self.finish_output_frame(output_frame)?;
        Ok(if outcome == PresentOutcome::Presented {
            crate::core::terminal_metrics::update(|metrics| metrics.graphics_direct += 1);
            GraphicsPresentation::Written
        } else {
            GraphicsPresentation::Discarded
        })
    }

    pub(crate) fn output_epoch(&self) -> usize {
        self.dropped.load(Ordering::Relaxed)
    }

    #[cfg(all(test, feature = "terminal"))]
    pub(crate) fn test_fail_next_flush(&mut self, discard: bool) {
        self.test_flush_action = if discard { 2 } else { 1 };
    }

    fn flush_frame(&mut self) -> io::Result<()> {
        #[cfg(test)]
        match std::mem::take(&mut self.test_flush_action) {
            1 => return Err(io::Error::other("injected host flush failure")),
            2 => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        let write_started = std::time::Instant::now();
        let result = io::Write::flush(&mut self.backend);
        let duration = write_started.elapsed();
        self.frame_flush_time
            .set(self.frame_flush_time.get().saturating_add(duration));
        crate::core::terminal_metrics::update(|metrics| {
            metrics.host_write_us += duration.as_micros().min(u128::from(u64::MAX)) as u64
        });
        if self.frame_active.get() {
            return result;
        }
        if let Some((title, epoch)) = self.pending_title.take()
            && result.is_ok()
            && epoch == self.output_epoch()
        {
            self.title = Some(title);
        }
        #[cfg(feature = "terminal-images")]
        {
            let unplaced = self
                .composed_scene
                .flushed(result.is_ok(), self.output_epoch());
            self.kitty_uploads.forget(unplaced);
            if result.is_ok() && self.retired_native_epoch.take() == Some(self.output_epoch()) {
                self.retired_native_ids.clear();
            }
        }
        #[cfg(feature = "terminal-images")]
        for (upload, epoch) in self.uploads.drain(..) {
            if result.is_ok() && epoch == self.dropped.load(Ordering::Relaxed) {
                self.kitty_uploads.acknowledge(&upload);
                upload.handed_over();
            }
        }
        #[cfg(feature = "terminal-images")]
        if let Some((transition, epoch, ready)) = self.pending_scene.as_mut() {
            if result.is_ok() && *ready && *epoch == self.dropped.load(Ordering::Relaxed) {
                for upload in &transition.uploads {
                    upload.handed_over();
                }
                transition.record_metrics();
                self.graphics_scene = transition.next.clone();
                self.graphics_scene.commit_retirements();
                self.pending_scene = None;
            } else {
                *ready = false;
            }
        }
        result
    }
}

impl<W: io::Write> Drop for HostBackend<W> {
    fn drop(&mut self) {
        #[cfg(feature = "terminal-images")]
        {
            let pending = self
                .pending_scene
                .as_ref()
                .map(|(transition, _, _)| &transition.next);
            let commands = self.graphics_scene.cleanup_commands(pending);
            if !commands.is_empty() {
                let epoch = self.output_epoch();
                let result = self
                    .backend
                    .write_all(commands.as_bytes())
                    .and_then(|()| io::Write::flush(&mut self.backend));
                if result.is_err() || epoch != self.output_epoch() {
                    self.graphics_scene.defer_cleanup(pending);
                }
            }
        }
    }
}

impl HostBackend<TerminalWriter> {
    #[cfg(all(test, feature = "terminal"))]
    pub(crate) fn test_output(&self) -> Vec<u8> {
        self.test_output
            .as_ref()
            .expect("test output")
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn buffered(writer: TerminalWriter) -> Self {
        let dropped = std::sync::Arc::clone(&writer.get_ref().dropped);
        #[cfg(all(test, feature = "terminal"))]
        let test_output = writer.get_ref().test_buffer.clone();
        let mut backend = Self::new(writer);
        #[cfg(all(test, feature = "terminal"))]
        {
            backend.test_output = test_output;
        }
        backend.dropped = dropped;
        backend
    }
}

impl<W: io::Write> io::Write for HostBackend<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.backend.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_frame()
    }
}

/// Point a cell drawn on the host background at the host's default background instead, unless
/// `solid_background` keeps that cell concrete (e.g. under a pulsing background tint).
fn use_default_background(
    x: u16,
    y: u16,
    cell: &mut std::borrow::Cow<'_, ratatui::buffer::Cell>,
    background: ratatui::style::Color,
    solid_background: &SolidBackgroundMask,
) {
    if cell.bg == background && !solid_background.contains(x, y) {
        cell.to_mut().bg = ratatui::style::Color::Reset;
    }
}

impl<W: io::Write> Backend for HostBackend<W> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    {
        #[cfg(feature = "terminal-images")]
        {
            let epoch = self.dropped.load(Ordering::Relaxed);
            if let Some(desired) = self.images.take_scene() {
                let transition = self.prepare_scene(desired)?;
                self.pending_scene = Some((transition, epoch, false));
                if let Some((transition, _, _)) = &self.pending_scene {
                    for command in &transition.commands {
                        self.backend.write_all(command.as_bytes())?;
                    }
                }
            }
            self.retired_native_ids
                .extend(super::renderers::image::take_retired_native_ids());
            self.retired_native_epoch = None;
            for id in &self.retired_native_ids {
                write!(self.backend, "\x1b_Ga=d,q=2,d=I,i={id};\x1b\\")?;
            }
            self.retired_native_epoch = Some(epoch);
            let mut prepared = self.kitty_uploads.prepare(content)?;
            if let Some(background) = self.default_background {
                let solid = &self.solid_background;
                for (x, y, cell) in &mut prepared.cells {
                    use_default_background(*x, *y, cell, background, solid);
                }
            }
            for delete in self
                .composed_scene
                .prepare(&mut prepared, epoch, &self.kitty_uploads)
            {
                self.backend.write_all(delete.as_bytes())?;
            }
            self.backend.draw(
                prepared
                    .cells
                    .iter()
                    .map(|(x, y, cell)| (*x, *y, cell.as_ref())),
            )?;
            for command in &prepared.restored_placements {
                self.backend.write_all(command.as_bytes())?;
            }
            self.composed_scene.drawn();
            // Draw may only fill BufWriter. Acknowledge after flush, provided FrameOutput
            // has not discarded any part of this frame during terminal release.
            self.uploads
                .extend(prepared.uploads.into_iter().map(|upload| (upload, epoch)));
            if let Some((_, _, ready)) = self.pending_scene.as_mut() {
                *ready = true;
            }
            Ok(())
        }
        #[cfg(not(feature = "terminal-images"))]
        {
            let Some(background) = self.default_background else {
                return self.backend.draw(content);
            };
            let solid = &self.solid_background;
            let cells: Vec<_> = content
                .map(|(x, y, cell)| {
                    let mut cell = std::borrow::Cow::Borrowed(cell);
                    use_default_background(x, y, &mut cell, background, solid);
                    (x, y, cell)
                })
                .collect();
            self.backend
                .draw(cells.iter().map(|(x, y, cell)| (*x, *y, cell.as_ref())))
        }
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.backend.append_lines(n)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.backend.hide_cursor()?;
        if !self.parks_hidden_caret {
            return Ok(());
        }
        let position = self
            .parked_caret
            .unwrap_or(ratatui::layout::Position::ORIGIN);
        self.backend.set_cursor_position(position)
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.backend.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<ratatui::layout::Position> {
        // Anything still buffered has to reach the terminal before it can say where the cursor is.
        self.flush_frame()?;
        match super::host_input::cursor_position(CURSOR_REPLY_TIMEOUT)? {
            Some((x, y)) => Ok(ratatui::layout::Position { x, y }),
            None => Err(io::Error::other("the cursor position could not be read")),
        }
    }

    fn set_cursor_position<P: Into<ratatui::layout::Position>>(
        &mut self,
        position: P,
    ) -> io::Result<()> {
        let position = position.into();
        self.parked_caret = Some(position);
        self.backend.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        // Host erase commands can remove image data as well as text. Ratatui also uses them
        // during resize, so an unchanged native source must be uploaded again on the next draw.
        #[cfg(feature = "terminal-images")]
        self.invalidate_graphics_state();
        self.backend.clear()
    }

    fn clear_region(&mut self, clear_type: ratatui::backend::ClearType) -> io::Result<()> {
        #[cfg(feature = "terminal-images")]
        self.invalidate_graphics_state();
        self.backend.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<ratatui::layout::Size> {
        #[cfg(test)]
        if let Some(size) = self.test_size {
            return Ok(size);
        }
        self.backend.size()
    }

    fn window_size(&mut self) -> io::Result<ratatui::backend::WindowSize> {
        self.backend.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_frame()
    }

    fn scroll_region_up(
        &mut self,
        region: std::ops::Range<u16>,
        line_count: u16,
    ) -> io::Result<()> {
        self.backend.scroll_region_up(region, line_count)
    }

    fn scroll_region_down(
        &mut self,
        region: std::ops::Range<u16>,
        line_count: u16,
    ) -> io::Result<()> {
        self.backend.scroll_region_down(region, line_count)
    }
}

fn buffered_stdout() -> TerminalWriter {
    BufWriter::with_capacity(TERMINAL_BUFFER_CAPACITY, FrameOutput::new())
}

#[cfg(all(test, feature = "terminal-images"))]
pub(crate) fn buffered_test_output() -> (
    HostBackend<TerminalWriter>,
    std::sync::MutexGuard<'static, ()>,
) {
    let state = crate::app::job_control::lock_test_terminal_state();
    let backend = HostBackend::buffered(BufWriter::with_capacity(
        TERMINAL_BUFFER_CAPACITY,
        FrameOutput {
            dropped: Default::default(),
            test_buffer: Some(Default::default()),
            test_job_control: true,
            #[cfg(unix)]
            terminal: None,
            #[cfg(not(unix))]
            stdout: io::stdout(),
        },
    ));
    (backend, state)
}

/// Exercise the production renderer without reading or writing the host terminal.
#[cfg(test)]
pub(crate) fn create_test_terminal(width: u16, height: u16) -> io::Result<Terminal> {
    let output = FrameOutput {
        dropped: Default::default(),
        test_buffer: Some(Default::default()),
        test_job_control: false,
        #[cfg(unix)]
        terminal: None,
        #[cfg(not(unix))]
        stdout: io::stdout(),
    };
    let mut backend = HostBackend::buffered(BufWriter::new(output)).parking_hidden_caret();
    backend.test_size = Some(ratatui::layout::Size::new(width, height));
    ratatui::Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(ratatui::layout::Rect::new(0, 0, width, height)),
        },
    )
}

pub(crate) fn create_inline_terminal(height: u16) -> io::Result<Terminal> {
    let backend = HostBackend::buffered(buffered_stdout());
    let options = TerminalOptions {
        viewport: Viewport::Inline(height.max(1)),
    };
    ratatui::Terminal::with_options(backend, options)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceTerminalPolicy {
    pub(crate) uses_alternate_screen: bool,
    pub(crate) disable_auto_wrap: bool,
    pub(crate) clear_on_start: bool,
}

pub(crate) fn surface_terminal_policy(surface_mode: SurfaceMode) -> SurfaceTerminalPolicy {
    let inline_disable_auto_wrap = matches!(surface_mode, SurfaceMode::InlineEphemeral { .. });
    SurfaceTerminalPolicy {
        uses_alternate_screen: !surface_mode.is_inline(),
        disable_auto_wrap: inline_disable_auto_wrap,
        clear_on_start: surface_mode.clear_on_start(),
    }
}

pub(crate) struct DisableMouseAllMotion;

impl crossterm::Command for DisableMouseAllMotion {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1003l\x1b[?1006l")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        true
    }
}

pub(crate) struct DisableAutoWrap;

impl crossterm::Command for DisableAutoWrap {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?7l")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        true
    }
}

pub(crate) struct EnableAutoWrap;

impl crossterm::Command for EnableAutoWrap {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?7h")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        true
    }
}

struct EnableMouseMotionTracking;

impl crossterm::Command for EnableMouseMotionTracking {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1003h")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        true
    }
}

struct DisableMouseMotionTracking;

impl crossterm::Command for DisableMouseMotionTracking {
    fn write_ansi(&self, f: &mut impl std::fmt::Write) -> std::fmt::Result {
        f.write_str("\x1b[?1003l")
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        true
    }
}

pub(crate) fn set_mouse_all_motion_enabled(
    writer: &mut impl std::io::Write,
    enabled: bool,
) -> io::Result<()> {
    if enabled {
        execute!(writer, EnableMouseMotionTracking)?;
    } else {
        execute!(writer, DisableMouseMotionTracking)?;
        // Keep button and drag reports enabled without changing their coordinate encoding.
        // Re-enabling 1006 here can replace an active SGR-pixels (1016) mode while the input
        // decoder still expects pixel coordinates.
        execute!(writer, Print("\x1b[?1000h\x1b[?1002h"))?;
    }
    Ok(())
}

pub(crate) fn set_mouse_capture_enabled(
    writer: &mut impl std::io::Write,
    enabled: bool,
) -> io::Result<()> {
    if enabled {
        execute!(writer, EnableMouseCapture)?;
    } else {
        execute!(writer, DisableMouseAllMotion, DisableMouseCapture)?;
    }
    Ok(())
}

/// A ratatui terminal dropped so that a host which has gone away cannot abort the exit.
///
/// ratatui's own `Drop` shows a cursor it hid and reports a failure with `eprintln!`. Once the host
/// terminal has hung up, the write and the report both fail, and a failed `eprintln!` panics: under
/// `panic = "abort"` that is a core dump on the way out of an otherwise clean exit. So the cursor is
/// shown here first, and a terminal that cannot take even that is not dropped at all. Nothing can
/// use it by then, and its buffers go when the process does.
pub(crate) struct OwnedTerminal<B: Backend = HostBackend<TerminalWriter>>(
    Option<ratatui::Terminal<B>>,
);

impl<B: Backend> OwnedTerminal<B> {
    pub(crate) fn new(terminal: ratatui::Terminal<B>) -> Self {
        Self(Some(terminal))
    }
}

impl<B: Backend> std::ops::Deref for OwnedTerminal<B> {
    type Target = ratatui::Terminal<B>;

    fn deref(&self) -> &Self::Target {
        self.0
            .as_ref()
            .expect("the terminal is only taken when dropped")
    }
}

impl<B: Backend> std::ops::DerefMut for OwnedTerminal<B> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0
            .as_mut()
            .expect("the terminal is only taken when dropped")
    }
}

impl<B: Backend> Drop for OwnedTerminal<B> {
    fn drop(&mut self) {
        if let Some(mut terminal) = self.0.take()
            && terminal.show_cursor().is_err()
        {
            std::mem::forget(terminal);
        }
    }
}

pub(crate) struct TerminalGuard {
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    pub(crate) host_cursor_style: Option<crate::style::TerminalCursorStyle>,
    stdout: Stdout,
    policy: SurfaceTerminalPolicy,
    keyboard_enhancement: bool,
    modifier_key_reporting: bool,
    #[cfg(unix)]
    theme_notifications: bool,
}

impl TerminalGuard {
    pub(crate) fn enter(
        surface_mode: SurfaceMode,
        mouse_enabled: bool,
        require_utf8: bool,
        panic_keyboard_enhancement: &AtomicBool,
    ) -> io::Result<(OwnedTerminal, Self)> {
        let policy = surface_terminal_policy(surface_mode);
        let stdout = io::stdout();
        // Input kept while starting, here or by a color query before `run()`, belongs to this run
        // only if it starts. Every early return below drops it.
        #[cfg(unix)]
        let startup_input = crate::style::startup_input::Claim::new();
        // The object outlives the query so a terminal that declines it still finds it there, and is
        // unlinked when this scope ends whether or not the terminal read it.
        //
        // Nothing is asked of a host that cannot answer. This runs before the alternate screen is
        // entered, so a terminal that prints an `APC` string instead of consuming one leaves the
        // question in the user's scrollback for good.
        //
        // Both media are asked about in the one round trip, shared memory first because it is
        // cheaper: a terminal that declines it can still read a temporary file (Ghostty on macOS).
        #[cfg(feature = "terminal-images")]
        let graphics_probes: Vec<_> = if super::shared_frame::worth_asking_about_shared_memory() {
            use super::shared_frame::Medium;
            [
                (GRAPHICS_PROBE_ID, Medium::SharedMemory),
                (TEMP_FILE_PROBE_ID, Medium::TempFile),
            ]
            .into_iter()
            .filter_map(|(id, medium)| {
                let probe = super::shared_frame::kitty_frame_probe(id, medium)?;
                Some((id, medium, probe))
            })
            .collect()
        } else {
            Vec::new()
        };
        #[cfg(feature = "terminal-images")]
        let probe_bytes: Vec<u8> = graphics_probes
            .iter()
            .flat_map(|(_, _, (_, query))| query.bytes())
            .collect();
        #[cfg(feature = "terminal-images")]
        let probe_bytes = probe_bytes.as_slice();
        #[cfg(not(feature = "terminal-images"))]
        let probe_bytes: &[u8] = &[];
        #[cfg(unix)]
        crate::app::input::pixel_mouse::start_run();
        let (capabilities, host_cursor_style) =
            query_host_capabilities_with(probe_bytes, require_utf8).unwrap_or_default();
        // Refused here, before raw mode or the alternate screen, so the error lands on a terminal
        // that is exactly as the user left it. A probe reply still in flight is dropped first, or
        // it would surface at the shell prompt. The probe has already restored cooked mode, so raw
        // mode is held for the drain: in cooked mode the tty would echo the replies it reads.
        if require_utf8 && host_renders_utf8() == Some(false) {
            let raw = crossterm::terminal::enable_raw_mode().is_ok();
            flush_pending_terminal_responses_on_exit();
            if raw {
                let _ = crossterm::terminal::disable_raw_mode();
            }
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the terminal does not display UTF-8 text",
            ));
        }
        let keyboard_enhancement = capabilities.keyboard_enhancement;
        // Recorded rather than acted on: the mode is only worth asking for once the cell size is
        // known too. Both halves have to be settled here, before the runner chooses an input
        // decoder, because only one of them can read a pixel report - asking a decoder that cannot
        // for one would put every click in the wrong cell.
        #[cfg(unix)]
        {
            crate::app::input::pixel_mouse::note_host_support(capabilities.pixel_mouse);
            if let Ok(size) = crossterm::terminal::window_size() {
                crate::app::input::pixel_mouse::note_window_size(
                    size.columns,
                    size.rows,
                    Some(size.width),
                    Some(size.height),
                );
            }
        }
        #[cfg(feature = "terminal-images")]
        super::shared_frame::note_host_medium(
            graphics_probes
                .iter()
                .find(|(id, _, _)| {
                    capabilities.graphics_query_ok
                        && crate::style::terminal_colors::host_answered_graphics_query(*id)
                })
                .map(|(_, medium, _)| *medium),
        );
        let plan = enter_plan(policy, mouse_enabled, keyboard_enhancement);
        let mut executor = CrosstermTransitionExecutor::new(stdout);
        execute_plan_with_rollback(&mut executor, &plan)?;
        panic_keyboard_enhancement.store(keyboard_enhancement, Ordering::SeqCst);
        let main_screen_keyboard = keyboard_enhancement && !policy.uses_alternate_screen;
        MAIN_SCREEN_KEYBOARD_WANTED.store(main_screen_keyboard, Ordering::SeqCst);
        MAIN_SCREEN_KEYBOARD_PUSHED.store(main_screen_keyboard, Ordering::SeqCst);

        #[cfg(feature = "image")]
        image_support::init_image_picker();

        // Both the keyboard-enhancement probe above and the image graphics query
        // send a `CSI c` sentinel. The keyboard probe consumes its reply unless it
        // arrives after timeout; the image probe may leave one unread. Drain either
        // case before the event loop starts.
        drain_pending_terminal_responses();

        let terminal = if policy.uses_alternate_screen {
            let backend = HostBackend::buffered(buffered_stdout()).parking_hidden_caret();
            match ratatui::Terminal::new(backend) {
                Ok(terminal) => terminal,
                Err(err) => {
                    rollback_entered_terminal(policy, keyboard_enhancement);
                    panic_keyboard_enhancement.store(false, Ordering::SeqCst);
                    return Err(err);
                }
            }
        } else {
            let height = match surface_mode {
                SurfaceMode::InlineEphemeral { height }
                | SurfaceMode::InlineTranscript { height, .. } => height.initial_rows(),
                SurfaceMode::Fullscreen => 1,
            };
            match create_inline_terminal(height) {
                Ok(terminal) => terminal,
                Err(err) => {
                    rollback_entered_terminal(policy, keyboard_enhancement);
                    panic_keyboard_enhancement.store(false, Ordering::SeqCst);
                    return Err(err);
                }
            }
        };

        let guard = Self {
            host_cursor_style,
            stdout: io::stdout(),
            policy,
            keyboard_enhancement,
            modifier_key_reporting: false,
            #[cfg(unix)]
            theme_notifications: false,
        };
        #[cfg(unix)]
        startup_input.hand_over();
        Ok((OwnedTerminal::new(terminal), guard))
    }

    pub(crate) fn enable_theme_notifications(&mut self) -> io::Result<bool> {
        cfg_select! {
            unix => {
                if self.theme_notifications {
                    return Ok(true);
                }
                let plan = theme_notification_plan(true);
                let mut executor = CrosstermTransitionExecutor::new(&mut self.stdout);
                execute_plan_with_rollback(&mut executor, &plan)?;
                self.theme_notifications = true;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn set_modifier_key_reporting(&mut self, enabled: bool) -> io::Result<bool> {
        // Unix inline input goes through Termina's EventReader, which drops CSI-u associated
        // text. Keep its ordinary text mode until that reader can preprocess raw bytes too.
        #[cfg(unix)]
        if !self.policy.uses_alternate_screen {
            return Ok(false);
        }
        if !self.keyboard_enhancement || self.modifier_key_reporting == enabled {
            return Ok(false);
        }
        let plan = modifier_key_reporting_plan(enabled);
        let mut executor = CrosstermTransitionExecutor::new(&mut self.stdout);
        execute_plan_with_rollback(&mut executor, &plan)?;
        self.modifier_key_reporting = enabled;
        #[cfg(unix)]
        crate::app::input::kitty_text::set_enabled(enabled);
        Ok(true)
    }
}

/// Write a program resume change the app made in its last update, typically the `clear` of a
/// user quitting, which no frame carried.
fn flush_program_resume_for_exit(out: &mut impl io::Write) {
    if let Some(report) = crate::program_resume::reporter::take_output() {
        let _ = out.write_all(&report).and_then(|()| out.flush());
    }
}

/// Withdraw the app's drag-and-drop registrations before the terminal goes back to the shell.
fn withdraw_drag_and_drop(out: &mut impl io::Write) {
    let withdraw = crate::dnd::host::withdraw_for_exit();
    if !withdraw.is_empty() {
        let _ = out.write_all(&withdraw).and_then(|()| out.flush());
    }
}

fn rollback_entered_terminal(policy: SurfaceTerminalPolicy, keyboard_enhancement: bool) {
    // Drop any probe DA1 reply still queued before `exit_plan` disables raw mode,
    // so it is not echoed to the shell as `^[[?…c`.
    flush_pending_terminal_responses_on_exit();
    let mut stdout = io::stdout();
    withdraw_drag_and_drop(&mut stdout);
    let plan = exit_plan(policy, pop_keyboard_on_exit(policy, keyboard_enhancement));
    let mut executor = CrosstermTransitionExecutor::new(&mut stdout);
    let _ = execute_plan(&mut executor, &plan);
    note_terminal_restored();
}

/// What every exit leaves behind for the next run in this process.
///
/// The exit plan turned pixel reporting off, so the host is back to reporting cells. Input kept
/// during startup belonged to this run; whatever no reader took is dropped here, at the end, and
/// not when the next run starts - by then the app may already have asked the host something
/// before `run()`, such as its colors, and kept what the user typed meanwhile.
fn note_terminal_restored() {
    #[cfg(unix)]
    {
        crate::app::input::pixel_mouse::note_mode_enabled(false);
        crate::style::startup_input::forget();
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        crate::app::input::kitty_text::set_enabled(false);
        #[cfg(unix)]
        super::terminal_handoff::pause_input_for_terminal_restore();
        #[cfg(unix)]
        if self.theme_notifications {
            // Stop notifications and flush the command while raw mode is still
            // active, then discard any report that raced the Termina shutdown.
            let mut executor = CrosstermTransitionExecutor::new(&mut self.stdout);
            let _ = execute_plan(&mut executor, &theme_notification_plan(false));
            self.theme_notifications = false;
        }
        flush_pending_terminal_responses_on_exit();
        flush_program_resume_for_exit(&mut self.stdout);
        withdraw_drag_and_drop(&mut self.stdout);
        let mut executor = CrosstermTransitionExecutor::new(&mut self.stdout);
        let plan = exit_plan(
            self.policy,
            pop_keyboard_on_exit(self.policy, self.keyboard_enhancement),
        );
        let _ = execute_plan(&mut executor, &plan);
        note_terminal_restored();
    }
}

pub(crate) fn restore_terminal_on_panic(
    surface_mode: SurfaceMode,
    keyboard_enhancement: bool,
    theme_notifications: bool,
) {
    #[cfg(unix)]
    super::terminal_handoff::pause_input_for_terminal_restore();
    let policy = surface_terminal_policy(surface_mode);
    let mut stdout = io::stdout();
    let mut executor = CrosstermTransitionExecutor::new(&mut stdout);
    #[cfg(unix)]
    if theme_notifications {
        let _ = execute_plan(&mut executor, &theme_notification_plan(false));
    }
    #[cfg(not(unix))]
    let _ = theme_notifications;
    flush_pending_terminal_responses_on_exit();
    withdraw_drag_and_drop(&mut io::stdout());
    let plan = exit_plan(policy, pop_keyboard_on_exit(policy, keyboard_enhancement));
    let _ = execute_plan(&mut executor, &plan);
    note_terminal_restored();
    reset_handoff_state_for_terminal_restore();
}

#[cfg(test)]
pub(crate) fn assert_inline_surface_internal_wrap_policy_is_opaque() {
    use crate::app::context::{InlineHeight, InlineStartupPolicy, SurfaceMode};

    let fullscreen = surface_terminal_policy(SurfaceMode::Fullscreen);
    assert!(fullscreen.uses_alternate_screen);
    assert!(!fullscreen.disable_auto_wrap);

    let ephemeral = surface_terminal_policy(SurfaceMode::InlineEphemeral {
        height: InlineHeight::Fixed(3),
    });
    assert!(!ephemeral.uses_alternate_screen);
    assert!(ephemeral.disable_auto_wrap);

    let transcript = surface_terminal_policy(SurfaceMode::InlineTranscript {
        height: InlineHeight::Fixed(3),
        startup: InlineStartupPolicy::PreserveHost,
    });
    assert!(!transcript.uses_alternate_screen);
    assert!(!transcript.disable_auto_wrap);
}

#[cfg(test)]
mod mouse_motion_tests {
    use super::set_mouse_all_motion_enabled;

    #[test]
    fn changing_motion_tracking_preserves_mouse_coordinate_encoding() {
        let mut transcript = Vec::new();
        transcript.extend_from_slice(b"\x1b[?1016h");

        set_mouse_all_motion_enabled(&mut transcript, true).unwrap();
        set_mouse_all_motion_enabled(&mut transcript, false).unwrap();
        set_mouse_all_motion_enabled(&mut transcript, true).unwrap();

        assert_eq!(
            transcript,
            b"\x1b[?1016h\x1b[?1003h\x1b[?1003l\x1b[?1000h\x1b[?1002h\x1b[?1003h"
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::backend::ratatui_backend::host_input::{
        HostRead, InlineHostReader,
        pty_test::{child_report, run_with_text},
    };
    use crate::core::event::KeyCode;
    use crate::host::HostEvent;

    #[test]
    fn inline_modifier_request_preserves_shifted_and_composed_text() {
        if let Some(report) = child_report() {
            crossterm::terminal::enable_raw_mode().expect("raw PTY");
            let mut guard = TerminalGuard {
                host_cursor_style: None,
                stdout: io::stdout(),
                policy: surface_terminal_policy(SurfaceMode::InlineEphemeral { height: 3.into() }),
                keyboard_enhancement: true,
                modifier_key_reporting: false,
                theme_notifications: false,
            };
            assert!(
                !guard
                    .set_modifier_key_reporting(true)
                    .expect("request modifiers")
            );
            assert!(!guard.modifier_key_reporting);
            // The transcript surface shares the same input restriction.
            guard.policy = surface_terminal_policy(SurfaceMode::InlineTranscript {
                height: 3.into(),
                startup: crate::app::context::InlineStartupPolicy::PreserveHost,
            });
            assert!(
                !guard
                    .set_modifier_key_reporting(true)
                    .expect("request modifiers")
            );
            let reader = InlineHostReader::start().expect("inline reader");
            report.line("ready", 1);
            let mut text = String::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while text.chars().count() < 2 && std::time::Instant::now() < deadline {
                if let HostRead::Input(HostEvent::Key(key)) =
                    reader.read(Duration::from_millis(50)).expect("inline key")
                    && let KeyCode::Char(ch) = key.code
                {
                    text.push(ch);
                }
            }
            report.line("text", text);
            return;
        }
        let module = module_path!().split_once("::").unwrap().1;
        let name = format!("{module}::inline_modifier_request_preserves_shifted_and_composed_text");
        let report = run_with_text(&name, "Ał");
        assert_eq!(report.get("text").map(String::as_str), Some("Ał"));
    }
}

#[cfg(test)]
mod hidden_caret_tests {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    use ratatui::layout::{Position, Rect};
    use ratatui::{Terminal, TerminalOptions, Viewport};

    use super::HostBackend;

    /// What the backend sent, readable while the terminal still owns the writer.
    #[derive(Clone, Default)]
    struct Sent(Rc<RefCell<Vec<u8>>>);

    impl io::Write for Sent {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Draw a first frame, placing the caret when `caret` asks, then one that hides it while
    /// repainting the bottom-right cell, as a software blink's off phase does when a clock or
    /// status repaints. Returns the bytes the second frame sent.
    fn hidden_frame_output(parks: bool, caret: Option<Position>) -> Vec<u8> {
        let sent = Sent::default();
        let mut backend = HostBackend::new(sent.clone());
        if parks {
            backend = backend.parking_hidden_caret();
        }
        let options = TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 20, 5)),
        };
        let mut terminal = Terminal::with_options(backend, options).expect("terminal");
        terminal
            .draw(|f| {
                if let Some(caret) = caret {
                    f.set_cursor_position(caret);
                }
            })
            .expect("first frame");
        let lit = sent.0.borrow().len();
        terminal
            .draw(|f| {
                f.buffer_mut()[(19, 4)].set_symbol("x");
            })
            .expect("hidden frame");
        sent.0.borrow()[lit..].to_vec()
    }

    #[test]
    fn a_hidden_caret_stays_on_its_cell_instead_of_after_the_last_write() {
        let output = hidden_frame_output(true, Some(Position::new(3, 1)));
        assert!(
            output.ends_with(b"\x1b[?25l\x1b[2;4H"),
            "after hiding, the cursor returns to the caret: {:?}",
            String::from_utf8_lossy(&output),
        );
    }

    #[test]
    fn a_surface_that_never_showed_a_caret_parks_its_hidden_cursor_on_the_origin() {
        let output = hidden_frame_output(true, None);
        assert!(
            output.ends_with(b"\x1b[?25l\x1b[1;1H"),
            "with no caret to return to, the cursor parks on the origin: {:?}",
            String::from_utf8_lossy(&output),
        );
    }

    #[test]
    fn without_parking_a_hidden_cursor_stays_where_the_frame_left_it() {
        // An inline viewport does not park: ratatui tracks that cursor itself.
        let output = hidden_frame_output(false, Some(Position::new(3, 1)));
        assert!(
            output.ends_with(b"\x1b[?25l"),
            "nothing moves the cursor after hiding it: {:?}",
            String::from_utf8_lossy(&output),
        );
    }
}

#[cfg(test)]
mod default_background_tests {
    use super::HostBackend;
    use crate::style::Color;
    use ratatui::backend::Backend;
    use ratatui::buffer::Cell;
    use ratatui::style::Color as RColor;

    #[derive(Clone, Default)]
    struct Output(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

    impl std::io::Write for Output {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn written(default_background: Option<Color>) -> String {
        let output = Output::default();
        let mut backend = HostBackend::new(output.clone());
        backend.set_default_background(default_background);
        let mut raised = Cell::new("X");
        raised.bg = RColor::Rgb(40, 50, 60);
        let mut host = Cell::new("Y");
        host.bg = RColor::Rgb(10, 20, 30);
        backend
            .draw([(0, 0, &raised), (1, 0, &host)].into_iter())
            .unwrap();
        let output = String::from_utf8_lossy(&output.0.borrow()).into_owned();
        // Only what is written between the two cells: the draw always ends with a reset.
        let start = output.find('X').expect("first cell");
        let end = output.find('Y').expect("second cell");
        output[start..end].to_string()
    }

    #[test]
    fn cells_on_the_host_background_use_the_default_background() {
        let between = written(Some(Color::Rgb(10, 20, 30)));
        assert!(between.contains("49m"), "{between:?}");
        assert!(!between.contains("48;2;10;20;30"), "{between:?}");

        let between = written(None);
        assert!(between.contains("48;2;10;20;30"), "{between:?}");
    }

    #[test]
    fn solid_background_mask_keeps_masked_cells_concrete() {
        let output = Output::default();
        let mut backend = HostBackend::new(output.clone());
        backend.set_default_background(Some(Color::Rgb(10, 20, 30)));
        let mut mask = super::SolidBackgroundMask::default();
        let area = ratatui::layout::Rect::new(0, 0, 4, 1);
        mask.set_rect(area, ratatui::layout::Rect::new(1, 0, 1, 1));
        backend.set_solid_background_mask(mask);

        let mut raised = Cell::new("X");
        raised.bg = RColor::Rgb(40, 50, 60);
        let mut masked = Cell::new("M");
        masked.bg = RColor::Rgb(10, 20, 30);
        let mut unmasked = Cell::new("U");
        unmasked.bg = RColor::Rgb(10, 20, 30);
        backend
            .draw([(0, 0, &raised), (1, 0, &masked), (2, 0, &unmasked)].into_iter())
            .unwrap();
        let bytes = String::from_utf8_lossy(&output.0.borrow()).into_owned();
        let x = bytes.find('X').expect("raised cell");
        let m = bytes.find('M').expect("masked cell");
        let u = bytes.find('U').expect("unmasked cell");
        assert!(
            bytes[x..m].contains("48;2;10;20;30"),
            "masked cell must keep concrete host_bg: {:?}",
            &bytes[x..m]
        );
        assert!(
            bytes[m..u].contains("49m") && !bytes[m..u].contains("48;2;10;20;30"),
            "unmasked cell must switch to default background: {:?}",
            &bytes[m..u]
        );
    }
}
