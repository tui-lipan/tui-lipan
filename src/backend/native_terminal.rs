use std::io::{self, BufWriter, Stdout, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::terminal::control;
use super::terminal_handoff::reset_handoff_state_for_terminal_restore;
use super::terminal_transition::{
    TransitionWriter, enter_plan, execute_exit_plan, execute_plan_with_rollback,
    modifier_key_reporting_plan,
};
#[cfg(unix)]
use super::terminal_transition::{
    enter_modes_plan, enter_screen_plan, execute_plan, rollback_plan, theme_notification_plan,
};
use crate::app::context::SurfaceMode;
use crate::backend::terminal::{Backend, Changes, DrawStyle, draw_cells, draw_changes};
use crate::host::PresentOutcome;
use crate::render::image_target::ImageTarget;
use crate::style::{
    drain_pending_terminal_responses, flush_pending_terminal_responses_on_exit, host_renders_utf8,
    query_host_startup_probe,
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

pub(crate) type Terminal = crate::backend::terminal::Terminal<HostBackend<TerminalWriter>>;

/// How long a cursor position query waits for the terminal, as crossterm's own query does.
const CURSOR_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// Outcome of an attempt to present graphics without repainting cells.
#[cfg(feature = "terminal-images")]
pub(crate) enum GraphicsPresentation {
    Unavailable,
    Unchanged,
    Written,
    Discarded,
}

#[derive(Default)]
struct OutputState {
    active: std::cell::Cell<bool>,
    cells_lost: std::cell::Cell<bool>,
}

/// Extends the graphics transaction through synchronized-output closure and cursor writes.
pub(crate) struct HostFrame {
    state: std::rc::Rc<OutputState>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    epoch: usize,
    committed: bool,
    started: std::time::Instant,
    paints_cells: bool,
    flush_time: std::rc::Rc<std::cell::Cell<Duration>>,
}

impl Drop for HostFrame {
    fn drop(&mut self) {
        self.state.active.set(false);
        if self.paints_cells {
            // Covers early returns during paint or cursor placement as well as
            // writes that appeared successful but were discarded on suspend.
            self.state.cells_lost.set(!self.committed);
        }
        if !self.committed {
            // Invalidate every upload/scene staged by this abandoned output transaction.
            self.dropped.fetch_add(1, Ordering::Relaxed);
            crate::core::terminal_metrics::update(|metrics| metrics.frames_failed += 1);
        }
    }
}

// Cursor modes and the foreground persist across frames. A dropped or failed transaction advances
// the output epoch, so no mode staged by that transaction can suppress a retry.
#[cfg(unix)]
#[derive(Default)]
struct OutputModes {
    epoch: usize,
    visible: Option<bool>,
    style: Option<control::CursorStyle>,
    foreground: Option<crate::render::style::Color>,
}

pub(crate) struct HostBackend<W: io::Write> {
    writer: W,
    /// Reuse the controlling terminal for size checks, never the size itself.
    #[cfg(unix)]
    size_tty: std::cell::OnceCell<Option<std::fs::File>>,
    frame_state: std::rc::Rc<OutputState>,
    frame_flush_time: std::rc::Rc<std::cell::Cell<Duration>>,
    title: Option<std::sync::Arc<str>>,
    pending_title: Option<(std::sync::Arc<str>, usize)>,
    /// Where the caret was last shown on a fullscreen surface.
    parked_caret: Option<crate::render::layout::Position>,
    fullscreen: bool,
    #[cfg(unix)]
    output_modes: OutputModes,
    /// Cells with this background are written with the host's default background instead.
    default_background: Option<crate::render::style::Color>,
    #[cfg(test)]
    test_flush_action: u8,
    /// The size a test terminal reports, so tests never ask a host that may not be a tty.
    #[cfg(test)]
    test_size: Option<crate::render::layout::Size>,
    #[cfg(all(test, feature = "terminal"))]
    test_output: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
    dropped: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(feature = "terminal-images")]
    images: crate::render::image_target::TerminalTarget,
    #[cfg(feature = "terminal-images")]
    composed_scene: crate::render::renderers::image::HostComposedScene,
    #[cfg(feature = "terminal-images")]
    kitty_uploads: crate::render::renderers::image::HostKittyUploads,
    #[cfg(feature = "terminal-images")]
    graphics_scene: crate::render::renderers::image::HostGraphicsScene,
    #[cfg(feature = "terminal-images")]
    pending_scene: Option<(
        crate::render::renderers::image::SceneTransition,
        usize,
        bool,
    )>,
    #[cfg(feature = "terminal-images")]
    retired_native_ids: Vec<u32>,
    #[cfg(feature = "terminal-images")]
    retired_native_epoch: Option<usize>,
    #[cfg(feature = "terminal-images")]
    uploads: Vec<(
        std::sync::Arc<crate::render::renderers::image::KittyUpload>,
        usize,
    )>,
}

impl<W: io::Write> HostBackend<W> {
    pub(crate) fn new(writer: W) -> Self {
        Self {
            writer,
            #[cfg(unix)]
            size_tty: Default::default(),
            frame_state: Default::default(),
            frame_flush_time: Default::default(),
            title: None,
            pending_title: None,
            parked_caret: None,
            fullscreen: false,
            #[cfg(unix)]
            output_modes: OutputModes::default(),
            default_background: None,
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

    /// Own the alternate screen. Keep the hidden cursor parked and reuse the
    /// previous foreground between managed draws.
    ///
    /// Hiding the cursor does not move it, so a hidden cursor otherwise sits wherever the last
    /// cell write left it. Terminals with cursor effects follow it there: Kitty's cursor trail
    /// flies to that cell and back on every blink of a software-blinked caret. Parking it on the
    /// caret keeps a blink a blink. Until a caret has been shown, the cursor parks on the origin,
    /// so a surface that never shows one keeps a still cursor too.
    ///
    /// Inline viewports position their own cursor to track the shell's reflow.
    pub(crate) fn fullscreen(mut self) -> Self {
        self.fullscreen = true;
        self
    }

    /// Write cells whose background is `color` with the host's default background (SGR 49), so a
    /// translucent terminal shows through them. Returns whether the value changed, in which case
    /// the caller must redraw every cell.
    pub(crate) fn set_default_background(&mut self, color: Option<crate::style::Color>) -> bool {
        let color = color.map(crate::render::common::to_cell_color);
        let changed = self.default_background != color;
        self.default_background = color;
        changed
    }

    /// Whether [`Self::set_default_background`] would change the value.
    pub(crate) fn default_background_differs(&self, color: Option<crate::style::Color>) -> bool {
        self.default_background != color.map(crate::render::common::to_cell_color)
    }

    #[cfg(unix)]
    fn output_modes(&mut self) -> &mut OutputModes {
        let epoch = self.output_epoch();
        if self.output_modes.epoch != epoch {
            self.output_modes = OutputModes {
                epoch,
                ..Default::default()
            };
        }
        &mut self.output_modes
    }

    fn set_cursor_visible(&mut self, visible: bool) -> io::Result<()> {
        #[cfg(unix)]
        {
            // Unmanaged writes (including terminal teardown) always restore
            // the requested state and leave no assumptions for the next frame.
            let active = self.frame_state.active.get();
            let last = &mut self.output_modes().visible;
            if active && *last == Some(visible) {
                return Ok(());
            }
            *last = active.then_some(visible);
        }
        if visible {
            control::queue(&mut self.writer, control::SHOW)
        } else {
            control::queue(&mut self.writer, control::HIDE)
        }
    }

    pub(crate) fn set_cursor_style(&mut self, style: control::CursorStyle) -> io::Result<()> {
        #[cfg(unix)]
        {
            let last = &mut self.output_modes().style;
            if *last == Some(style) {
                return Ok(());
            }
            *last = Some(style);
        }
        control::set_cursor_style(self, style)
    }

    pub(crate) fn set_title(&mut self, title: &str) -> io::Result<()> {
        if self.title.as_deref() == Some(title) {
            return Ok(());
        }
        self.pending_title = Some((std::sync::Arc::from(title), self.output_epoch()));
        self.writer
            .write_all(format!("\x1b]2;{title}\x07").as_bytes())
    }

    pub(crate) fn invalidate_host_state(&mut self) {
        // Whatever ran in our place may have reported its own resume command.
        crate::program_resume::reporter::host_forgot();
        #[cfg(unix)]
        {
            self.output_modes = OutputModes::default();
            self.size_tty.take();
        }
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

    pub(crate) fn cells_lost(&self) -> bool {
        self.frame_state.cells_lost.get()
    }

    pub(crate) fn begin_output_frame(&self) -> io::Result<HostFrame> {
        self.begin_frame(true)
    }

    fn begin_frame(&self, paints_cells: bool) -> io::Result<HostFrame> {
        if self.frame_state.active.replace(true) {
            return Err(io::Error::other("nested host output transaction"));
        }
        self.frame_flush_time.set(Duration::ZERO);
        crate::core::terminal_metrics::update(|metrics| {
            metrics.frames_requested += 1;
            metrics.frames_composed += u64::from(paints_cells);
        });
        Ok(HostFrame {
            state: std::rc::Rc::clone(&self.frame_state),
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
        frame.state.active.set(false);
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
        desired: crate::render::renderers::image::DesiredScene,
    ) -> io::Result<crate::render::renderers::image::SceneTransition> {
        if let Some((transition, epoch, ready)) = &self.pending_scene {
            if self.frame_state.active.get() && *ready && *epoch == self.output_epoch() {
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
        self.writer.write_all(b"\x1b[?2026h\x1b7")?;
        if let Some((transition, _, _)) = &self.pending_scene {
            for command in &transition.commands {
                self.writer.write_all(command.as_bytes())?;
            }
        }
        self.writer.write_all(b"\x1b8\x1b[?2026l")?;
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

    /// Buffer the opener with the first cells to avoid waking the terminal twice.
    pub(crate) fn queue_sync_start(&mut self) -> io::Result<()> {
        self.writer.write_all(b"\x1b[?2026h")
    }

    pub(crate) fn end_sync(&mut self) -> io::Result<()> {
        self.writer.write_all(b"\x1b[?2026l")?;
        self.flush_frame()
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
        let result = io::Write::flush(&mut self.writer);
        let duration = write_started.elapsed();
        self.frame_flush_time
            .set(self.frame_flush_time.get().saturating_add(duration));
        crate::core::terminal_metrics::update(|metrics| {
            metrics.host_write_us += duration.as_micros().min(u128::from(u64::MAX)) as u64
        });
        if self.frame_state.active.get() {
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
                    .writer
                    .write_all(commands.as_bytes())
                    .and_then(|()| io::Write::flush(&mut self.writer));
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
        // A raw write may contain text or change the rendition, even mid-frame.
        #[cfg(unix)]
        if !buf.is_empty() {
            self.release_foreground()?;
            self.output_modes.foreground = None;
        }
        self.writer.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_frame()
    }
}

impl<W: io::Write> HostBackend<W> {
    /// Leave default colors for raw output, erasure and unmanaged draws.
    fn release_foreground(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        if self.fullscreen
            && (self.output_modes.epoch != self.output_epoch()
                || self
                    .output_modes
                    .foreground
                    .is_some_and(|fg| fg != crate::render::style::Color::Reset))
        {
            self.writer.write_all(b"\x1b[0m")?;
            self.output_modes().foreground = Some(crate::render::style::Color::Reset);
        }
        Ok(())
    }

    fn draw_with<'a, I>(
        &mut self,
        content: I,
        encode: impl FnOnce(&mut W, I, &mut DrawStyle) -> io::Result<()>,
    ) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a crate::render::buffer::Cell)>,
    {
        let mut style = DrawStyle {
            default_background: self.default_background,
            foreground: None,
        };
        #[cfg(unix)]
        {
            use crate::render::style::Color;
            if self.fullscreen && self.frame_state.active.get() {
                let previous = self.output_modes().foreground.take();
                // A failed flush, host handoff or discarded frame can leave
                // any SGR active, even when the next text uses default colors.
                if previous.is_none() {
                    self.writer.write_all(b"\x1b[0m")?;
                }
                style.foreground = Some(previous.unwrap_or(Color::Reset));
            } else {
                self.release_foreground()?;
            }
        }
        #[cfg(feature = "terminal-images")]
        {
            let epoch = self.dropped.load(Ordering::Relaxed);
            if let Some(desired) = self.images.take_scene() {
                let transition = self.prepare_scene(desired)?;
                self.pending_scene = Some((transition, epoch, false));
                if let Some((transition, _, _)) = &self.pending_scene {
                    for command in &transition.commands {
                        self.writer.write_all(command.as_bytes())?;
                    }
                }
            }
            self.retired_native_ids
                .extend(crate::render::renderers::image::take_retired_native_ids());
            self.retired_native_epoch = None;
            for id in &self.retired_native_ids {
                write!(self.writer, "\x1b_Ga=d,q=2,d=I,i={id};\x1b\\")?;
            }
            self.retired_native_epoch = Some(epoch);
            if self.composed_scene.needs_preparation() {
                let mut prepared = self.kitty_uploads.prepare(content)?;
                for delete in self
                    .composed_scene
                    .prepare(&mut prepared, epoch, &self.kitty_uploads)
                {
                    self.writer.write_all(delete.as_bytes())?;
                }
                draw_cells(
                    &mut self.writer,
                    prepared.take_cells().into_iter(),
                    &mut style,
                )?;
                for command in &prepared.restored_placements {
                    self.writer.write_all(command.as_bytes())?;
                }
                self.composed_scene.drawn();
                // Draw may only fill BufWriter. Acknowledge after flush, provided FrameOutput
                // has not discarded any part of this frame during terminal release.
                self.uploads
                    .extend(prepared.uploads.into_iter().map(|upload| (upload, epoch)));
            } else {
                encode(&mut self.writer, content, &mut style)?;
            }
            if let Some((_, _, ready)) = self.pending_scene.as_mut() {
                *ready = true;
            }
        }
        #[cfg(not(feature = "terminal-images"))]
        encode(&mut self.writer, content, &mut style)?;
        #[cfg(unix)]
        {
            self.output_modes.foreground = style.foreground;
        }
        Ok(())
    }
}

/// Cursor queries go through the runner's input reader to avoid racing it
/// for replies and to handle hangups while waiting for an inline anchor.
impl<W: io::Write> Backend for HostBackend<W> {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a crate::render::buffer::Cell)>,
    {
        self.draw_with(content, draw_cells)
    }

    fn draw_changes(&mut self, changes: Changes<'_>) -> io::Result<()> {
        self.draw_with(changes, draw_changes)
    }

    #[cfg(feature = "terminal-images")]
    fn can_scroll_text(&self) -> bool {
        self.pending_scene.is_none()
            && !self.graphics_scene.has_placements()
            && !self.images.has_placements()
            && !self.composed_scene.needs_preparation()
    }

    #[cfg(feature = "terminal-images")]
    fn has_pending_graphics(&self) -> bool {
        self.images.has_scene()
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        for _ in 0..n {
            self.writer.write_all(b"\n")?;
        }
        self.writer.flush()
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.set_cursor_visible(false)?;
        if !self.fullscreen {
            return Ok(());
        }
        let position = self
            .parked_caret
            .unwrap_or(crate::render::layout::Position::ORIGIN);
        #[cfg(unix)]
        if position == crate::render::layout::Position::ORIGIN {
            return self.writer.write_all(b"\x1b[H");
        }
        control::move_to(&mut self.writer, position.x, position.y)
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.set_cursor_visible(true)
    }

    fn get_cursor_position(&mut self) -> io::Result<crate::render::layout::Position> {
        // Anything still buffered has to reach the terminal before it can say where the cursor is.
        self.flush_frame()?;
        match super::host_input::cursor_position(CURSOR_REPLY_TIMEOUT)? {
            Some((x, y)) => Ok(crate::render::layout::Position { x, y }),
            None => Err(io::Error::other("the cursor position could not be read")),
        }
    }

    fn set_cursor_position(&mut self, position: crate::render::layout::Position) -> io::Result<()> {
        self.parked_caret = Some(position);
        control::move_to(&mut self.writer, position.x, position.y)
    }

    fn clear_region(&mut self, clear_type: crate::backend::terminal::ClearType) -> io::Result<()> {
        #[cfg(feature = "terminal-images")]
        self.invalidate_graphics_state();
        self.release_foreground()?;
        control::clear(&mut self.writer, clear_type)
    }

    fn size(&self) -> io::Result<crate::render::layout::Size> {
        #[cfg(test)]
        if let Some(size) = self.test_size {
            return Ok(size);
        }
        #[cfg(unix)]
        if let Some(tty) = self
            .size_tty
            .get_or_init(|| std::fs::File::open("/dev/tty").ok())
            && let Ok(size) = crate::backend::unix_input::tty::window_size(tty)
        {
            return Ok(crate::render::layout::Size::new(size.columns, size.rows));
        }
        let (width, height) = control::size()?;
        Ok(crate::render::layout::Size::new(width, height))
    }

    fn flush(&mut self) -> io::Result<()> {
        // The runner flushes the closing sync marker even on draw failure.
        // Keep a small frame in one write instead of waking the host mid-update.
        if cfg!(unix) && self.frame_state.active.get() {
            return Ok(());
        }
        self.flush_frame()
    }

    fn scroll_region_up(
        &mut self,
        region: std::ops::Range<u16>,
        line_count: u16,
    ) -> io::Result<()> {
        self.release_foreground()?;
        write!(
            self.writer,
            "\x1b[{};{}r\x1b[{line_count}S\x1b[r",
            region.start + 1,
            region.end
        )
    }

    fn scroll_region_down(
        &mut self,
        region: std::ops::Range<u16>,
        line_count: u16,
    ) -> io::Result<()> {
        self.release_foreground()?;
        write!(
            self.writer,
            "\x1b[{};{}r\x1b[{line_count}T\x1b[r",
            region.start + 1,
            region.end
        )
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
    let mut backend = HostBackend::buffered(BufWriter::new(output)).fullscreen();
    backend.test_size = Some(crate::render::layout::Size::new(width, height));
    Ok(Terminal::fixed(
        backend,
        crate::render::layout::Rect::new(0, 0, width, height),
    ))
}

pub(crate) fn create_inline_terminal(height: u16) -> io::Result<Terminal> {
    Terminal::inline(HostBackend::buffered(buffered_stdout()), height.max(1))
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

pub(crate) fn set_mouse_all_motion_enabled(
    writer: &mut impl std::io::Write,
    enabled: bool,
) -> io::Result<()> {
    if enabled {
        control::send(writer, "\x1b[?1003h")?;
    } else {
        control::send(writer, "\x1b[?1003l")?;
        // Keep button and drag reports enabled without changing their coordinate encoding.
        // Re-enabling 1006 here can replace an active SGR-pixels (1016) mode while the input
        // decoder still expects pixel coordinates.
        control::send(writer, "\x1b[?1000h\x1b[?1002h")?;
    }
    Ok(())
}

pub(crate) fn set_mouse_capture_enabled(
    writer: &mut impl std::io::Write,
    enabled: bool,
) -> io::Result<()> {
    if enabled {
        control::queue(writer, control::MOUSE_ON)?;
    } else {
        writer.write_all(b"\x1b[?1003l\x1b[?1006l")?;
        control::queue(writer, control::MOUSE_OFF)?;
    }
    writer.flush()
}

pub(crate) struct ScreenResume {
    #[cfg(all(unix, feature = "dev-reload"))]
    pub(crate) silent: bool,
}

pub(crate) struct TerminalGuard {
    #[cfg(all(unix, feature = "dev-reload"))]
    pub(crate) silent: bool,
    #[cfg_attr(not(feature = "terminal"), allow(dead_code))]
    pub(crate) host_cursor_style: Option<crate::style::TerminalCursorStyle>,
    stdout: Stdout,
    policy: SurfaceTerminalPolicy,
    pub(crate) hold_screen: bool,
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
        query_colors: bool,
        panic_keyboard_enhancement: &AtomicBool,
        resume: Option<ScreenResume>,
    ) -> io::Result<(Terminal, Self, Option<crate::style::HostTerminalColors>)> {
        let policy = surface_terminal_policy(surface_mode);
        let mut stdout = io::stdout();
        let mut entry = policy;
        if resume.is_some() {
            if policy.uses_alternate_screen {
                // Keep the previous frame visible during probes and mounting.
                entry.uses_alternate_screen = false;
                entry.clear_on_start = false;
            } else {
                // The new build changed from fullscreen to an inline surface.
                control::queue(&mut stdout, control::LEAVE)?;
                control::queue(&mut stdout, control::SHOW)?;
                stdout.flush()?;
            }
        }
        // Input kept while starting, here or by a color query before `run()`, belongs to this run
        // only if it starts. Every early return below drops it.
        #[cfg(unix)]
        let startup_input = crate::style::startup_input::Claim::new();
        // On fullscreen surfaces that do not need a primary-screen UTF-8 refusal check, enter raw
        // mode and the alternate screen before probing. That keeps APC graphics and DECRQM probes
        // off the user's primary scrollback and avoids a cooked-mode gap where late replies could
        // echo before raw mode returns.
        #[cfg(unix)]
        let enter_screen_first = policy.uses_alternate_screen && !require_utf8;
        let mut executor = TransitionWriter::new(stdout);
        #[cfg(unix)]
        let pre_plan = if enter_screen_first {
            let plan = enter_screen_plan(entry);
            execute_plan_with_rollback(&mut executor, &plan)?;
            Some(plan)
        } else {
            None
        };
        // The object outlives the query so a terminal that declines it still finds it there, and is
        // unlinked when this scope ends whether or not the terminal read it.
        //
        // Nothing is asked of a host that cannot answer. When probing before the alternate screen,
        // a terminal that prints an `APC` string instead of consuming one leaves the question in
        // the user's scrollback for good.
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
        #[cfg(all(unix, feature = "image"))]
        let (image_plan, image_query) = {
            let allow_apc_graphics = enter_screen_first || !policy.uses_alternate_screen;
            image_support::startup_probe_query(allow_apc_graphics)
        };
        let extra_probe: Vec<u8> = {
            #[cfg(any(feature = "terminal-images", all(unix, feature = "image")))]
            let mut bytes = Vec::new();
            #[cfg(not(any(feature = "terminal-images", all(unix, feature = "image"))))]
            let bytes = Vec::new();
            #[cfg(feature = "terminal-images")]
            bytes.extend(
                graphics_probes
                    .iter()
                    .flat_map(|(_, _, (_, query))| query.bytes()),
            );
            #[cfg(all(unix, feature = "image"))]
            bytes.extend_from_slice(&image_query);
            bytes
        };
        #[cfg(unix)]
        crate::app::input::pixel_mouse::start_run();
        // A silent basic probe selects the default capabilities. Reuse those
        // only for the same fullscreen handoff and the same set of questions.
        #[cfg(all(unix, feature = "dev-reload"))]
        let basic = enter_screen_first && !query_colors && extra_probe.is_empty();
        #[cfg(all(unix, feature = "dev-reload"))]
        let cached = resume
            .as_ref()
            .filter(|screen| basic && screen.silent)
            .and_then(|_| crate::style::resume_silent_host());
        #[cfg(not(all(unix, feature = "dev-reload")))]
        let cached = None;
        let outcome = cached
            .or_else(|| query_host_startup_probe(&extra_probe, require_utf8, query_colors))
            .unwrap_or_default();
        let capabilities = outcome.capabilities;
        let host_cursor_style = outcome.cursor_style;
        // Refused here, before raw mode or the alternate screen, so the error lands on a terminal
        // that is exactly as the user left it. A probe reply still in flight is dropped first, or
        // it would surface at the shell prompt. The probe has already restored cooked mode, so raw
        // mode is held for the drain: in cooked mode the tty would echo the replies it reads.
        if require_utf8 && host_renders_utf8() == Some(false) {
            let raw = control::enable_raw_mode().is_ok();
            flush_pending_terminal_responses_on_exit();
            if raw {
                let _ = control::disable_raw_mode();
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
            if let Ok(size) = control::window_size() {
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
        #[cfg(unix)]
        if let Some(pre_plan) = pre_plan {
            let post_plan = enter_modes_plan(entry, mouse_enabled, keyboard_enhancement);
            if let Err(err) = execute_plan_with_rollback(&mut executor, &post_plan) {
                flush_pending_terminal_responses_on_exit();
                rollback_plan(&mut executor, &pre_plan);
                return Err(err);
            }
        } else {
            let plan = enter_plan(entry, mouse_enabled, keyboard_enhancement);
            execute_plan_with_rollback(&mut executor, &plan)?;
        }
        #[cfg(not(unix))]
        {
            let plan = enter_plan(entry, mouse_enabled, keyboard_enhancement);
            execute_plan_with_rollback(&mut executor, &plan)?;
        }
        panic_keyboard_enhancement.store(keyboard_enhancement, Ordering::SeqCst);
        let main_screen_keyboard = keyboard_enhancement && !policy.uses_alternate_screen;
        MAIN_SCREEN_KEYBOARD_WANTED.store(main_screen_keyboard, Ordering::SeqCst);
        MAIN_SCREEN_KEYBOARD_PUSHED.store(main_screen_keyboard, Ordering::SeqCst);

        #[cfg(all(unix, feature = "image"))]
        image_support::finish_startup_probe(image_plan, &outcome.replies);
        #[cfg(unix)]
        let colors = outcome.colors;
        #[cfg(all(not(unix), feature = "image"))]
        let colors = image_support::probe_image_capabilities(query_colors);
        #[cfg(all(not(unix), not(feature = "image")))]
        let colors = query_colors.then(crate::style::query_host_colors).flatten();

        // Every startup probe ends with an ordering sentinel (`CSI c` or `CSI 5 n`) and records
        // when it timed out without consuming it. Drain any already-queued reply bytes immediately,
        // waiting the grace window only if a probe left a reply outstanding.
        drain_pending_terminal_responses();

        let terminal = if policy.uses_alternate_screen {
            let backend = HostBackend::buffered(buffered_stdout()).fullscreen();
            match crate::backend::terminal::Terminal::new(backend) {
                Ok(mut terminal) => {
                    if resume.is_some() {
                        // Repaint even blank cells inside the first synchronized draw.
                        terminal.invalidate();
                    }
                    terminal
                }
                Err(err) => {
                    restore_terminal(&mut io::stdout(), policy, keyboard_enhancement, false);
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
                    restore_terminal(&mut io::stdout(), policy, keyboard_enhancement, false);
                    panic_keyboard_enhancement.store(false, Ordering::SeqCst);
                    return Err(err);
                }
            }
        };

        let guard = Self {
            #[cfg(all(unix, feature = "dev-reload"))]
            silent: basic && outcome.silent,
            host_cursor_style,
            stdout: io::stdout(),
            policy,
            hold_screen: false,
            keyboard_enhancement,
            modifier_key_reporting: false,
            #[cfg(unix)]
            theme_notifications: false,
        };
        #[cfg(unix)]
        startup_input.hand_over();
        Ok((terminal, guard, colors))
    }

    pub(crate) fn enable_theme_notifications(&mut self) -> io::Result<bool> {
        cfg_select! {
            unix => {
                if self.theme_notifications {
                    return Ok(true);
                }
                let plan = theme_notification_plan(true);
                let mut executor = TransitionWriter::new(&mut self.stdout);
                execute_plan_with_rollback(&mut executor, &plan)?;
                self.theme_notifications = true;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn set_modifier_key_reporting(&mut self, enabled: bool) -> io::Result<bool> {
        // Keep ordinary inline text reporting. Physical modifier tracking is fullscreen only.
        #[cfg(unix)]
        if !self.policy.uses_alternate_screen {
            return Ok(false);
        }
        if !self.keyboard_enhancement || self.modifier_key_reporting == enabled {
            return Ok(false);
        }
        let plan = modifier_key_reporting_plan(enabled);
        let mut executor = TransitionWriter::new(&mut self.stdout);
        execute_plan_with_rollback(&mut executor, &plan)?;
        self.modifier_key_reporting = enabled;
        #[cfg(unix)]
        super::unix_input::set_all_keys(enabled);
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

fn restore_terminal(
    out: &mut Stdout,
    mut policy: SurfaceTerminalPolicy,
    keyboard_enhancement: bool,
    hold_screen: bool,
) {
    withdraw_drag_and_drop(out);
    let pop = pop_keyboard_on_exit(policy, keyboard_enhancement);
    policy.uses_alternate_screen &= !hold_screen;
    execute_exit_plan(&mut TransitionWriter::new(out), policy, pop);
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
        super::unix_input::set_all_keys(false);
        #[cfg(unix)]
        super::terminal_handoff::pause_input_for_terminal_restore();
        #[cfg(unix)]
        if self.theme_notifications {
            // Stop notifications and flush the command while raw mode is still
            // active, then discard any report that raced input shutdown.
            let mut executor = TransitionWriter::new(&mut self.stdout);
            let _ = execute_plan(&mut executor, &theme_notification_plan(false));
            self.theme_notifications = false;
        }
        flush_program_resume_for_exit(&mut self.stdout);
        restore_terminal(
            &mut self.stdout,
            self.policy,
            self.keyboard_enhancement,
            self.hold_screen,
        );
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
    #[cfg(unix)]
    if theme_notifications {
        let mut executor = TransitionWriter::new(&mut stdout);
        let _ = execute_plan(&mut executor, &theme_notification_plan(false));
    }
    #[cfg(not(unix))]
    let _ = theme_notifications;
    restore_terminal(&mut stdout, policy, keyboard_enhancement, false);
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
    use crate::backend::host_input::{
        HostRead, InlineHostReader,
        pty_test::{child_report, run_on_pty, run_with_text},
    };
    use crate::core::event::KeyCode;
    use crate::host::HostEvent;

    #[test]
    fn size_checks_follow_the_terminal_across_resizes_and_handoff() {
        if let Some(report) = child_report() {
            report.line("ready", 1);
            let mut backend = HostBackend::new(io::sink());
            for (step, columns) in [("initial", 80), ("resize", 97), ("resume", 65)] {
                if step == "resume" {
                    backend.invalidate_host_state();
                }
                let size = libc::winsize {
                    ws_col: columns,
                    ws_row: 24,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                // SAFETY: stdin is the child PTY and size lives through the call.
                #[allow(unsafe_code)]
                let result = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCSWINSZ, &size) };
                assert_eq!(result, 0);
                report.line(step, backend.size().unwrap().width);
            }
            return;
        }

        let module = module_path!().split_once("::").unwrap().1;
        let name = format!("{module}::size_checks_follow_the_terminal_across_resizes_and_handoff");
        let report = run_on_pty(&name, |master| master);
        assert_eq!(report["initial"], "80");
        assert_eq!(report["resize"], "97");
        assert_eq!(report["resume"], "65");
    }

    #[test]
    fn inline_modifier_request_preserves_shifted_and_composed_text() {
        if let Some(report) = child_report() {
            control::enable_raw_mode().expect("raw PTY");
            let mut guard = TerminalGuard {
                #[cfg(feature = "dev-reload")]
                silent: false,
                host_cursor_style: None,
                stdout: io::stdout(),
                policy: surface_terminal_policy(SurfaceMode::InlineEphemeral { height: 3.into() }),
                hold_screen: false,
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

    #[cfg(feature = "image")]
    fn clean_pty_env(cmd: &mut std::process::Command) {
        for key in [
            "TMUX",
            "TERM_PROGRAM",
            "WEZTERM_EXECUTABLE",
            "KONSOLE_VERSION",
            "TUI_LIPAN_IMAGE_PROTOCOL",
            "TUI_LIPAN_SHARED_MEMORY_FRAMES",
            "KITTY_WINDOW_ID",
            "GHOSTTY_RESOURCES_DIR",
        ] {
            cmd.env_remove(key);
        }
        cmd.env("TERM", "xterm-256color");
    }

    #[cfg(feature = "image")]
    #[test]
    fn fullscreen_enter_runs_one_unified_probe_on_the_alternate_screen() {
        use crate::backend::host_input::pty_test::{read_child_until, run_on_pty_with};
        use crate::style::{CaretShape, Color, TerminalCursorStyle};
        use crate::widgets::ImageProtocol;
        use std::io::Write;

        if let Some(report) = child_report() {
            report.line("ready", 1);
            let panic_kb = AtomicBool::new(false);
            let (_terminal, guard, colors) =
                TerminalGuard::enter(SurfaceMode::Fullscreen, true, false, true, &panic_kb, None)
                    .expect("fullscreen enter");
            report.line("keyboard", guard.keyboard_enhancement);
            report.line("panic_kb", panic_kb.load(Ordering::SeqCst));
            report.line(
                "cursor",
                guard.host_cursor_style
                    == Some(TerminalCursorStyle {
                        shape: CaretShape::Bar,
                        blinking: false,
                    }),
            );
            report.line("dnd", crate::style::host_speaks_drag_and_drop());
            report.line(
                "colors",
                colors.is_some_and(|c| {
                    c.fg == Color::Rgb(0xee, 0xee, 0xee)
                        && c.bg == Color::Rgb(0x11, 0x11, 0x11)
                        && c.reported_ansi(2) == Some(Color::Rgb(0x00, 0xaa, 0x00))
                }),
            );
            let image_caps = image_support::capabilities();
            report.line("kitty_img", image_caps.protocol == ImageProtocol::Kitty);
            report.line(
                "cell",
                image_support::queried_host_cell_size() == Some((9, 21)),
            );
            report.line("input", crate::style::startup_input::take() == b"hi");
            drop(guard);
            return;
        }

        let module = module_path!().split_once("::").unwrap().1;
        let name =
            format!("{module}::fullscreen_enter_runs_one_unified_probe_on_the_alternate_screen");
        let report = run_on_pty_with(&name, clean_pty_env, |master| {
            let mut tty = std::fs::File::from(master);
            let mut output = Vec::new();
            read_child_until(&mut tty, &mut output, b"\x1b[6n\x1b[c");
            let alt_pos = output
                .windows(8)
                .position(|w| w == b"\x1b[?1049h")
                .expect("alternate screen entered before probe");
            let probe_pos = output
                .windows(4)
                .position(|w| w == b"\x1b[6n")
                .expect("unified probe");
            assert!(
                alt_pos < probe_pos,
                "alternate screen must be active before APC/DECRQM probe"
            );
            assert_eq!(output.windows(3).filter(|w| *w == b"\x1b[c").count(), 1);
            assert!(!output.windows(4).any(|w| w == b"\x1b[5n"));

            // Split replies across a short delay with interleaved user keys.
            tty.write_all(
                b"h\x1b[1;1R\x1b[?5u\x1b[?1016;2$y\x1bP1$r6 q\x1b\\\x1b_Gi=31;OK\x1b\\\x1b[6;21;9t",
            )
            .unwrap();
            std::thread::sleep(Duration::from_millis(15));
            tty.write_all(
                b"\x1b]72;t=q\x1b\\\x1b]4;2;rgb:00/aa/00\x07\x1b]10;rgb:ee/ee/ee\x07\x1b]11;rgb:11/11/11\x07i\x1b[1;1R\x1b[?64;4c",
            )
            .unwrap();
            read_child_until(&mut tty, &mut output, b"\x1b[>3u");
            // Answer teardown DA1 sentinel so drop finishes immediately.
            let _ = tty.write_all(b"\x1b[?64;4c");
            tty
        });
        for field in [
            "keyboard",
            "panic_kb",
            "cursor",
            "dnd",
            "colors",
            "kitty_img",
            "cell",
            "input",
        ] {
            assert_eq!(report[field], "true", "{field}");
        }
    }

    #[cfg(feature = "image")]
    #[test]
    fn silent_fullscreen_enter_pays_one_probe_budget_and_keeps_typed_keys() {
        use crate::backend::host_input::pty_test::{read_child_until, run_on_pty_with};
        use std::io::Write;

        if let Some(report) = child_report() {
            report.line("ready", 1);
            let started = std::time::Instant::now();
            let panic_kb = AtomicBool::new(false);
            let (_terminal, guard, colors) =
                TerminalGuard::enter(SurfaceMode::Fullscreen, true, false, true, &panic_kb, None)
                    .expect("silent fullscreen enter");
            let elapsed_ms = started.elapsed().as_millis();
            report.line("elapsed_ms", elapsed_ms);
            report.line("colors_none", colors.is_none());
            report.line("keyboard_false", !guard.keyboard_enhancement);
            report.line("input", crate::style::startup_input::take() == b"ok");
            // Avoid waiting out the exit flush ceiling inside the test.
            std::mem::forget(guard);
            return;
        }

        let module = module_path!().split_once("::").unwrap().1;
        let name =
            format!("{module}::silent_fullscreen_enter_pays_one_probe_budget_and_keeps_typed_keys");
        let report = run_on_pty_with(&name, clean_pty_env, |master| {
            let mut tty = std::fs::File::from(master);
            let mut output = Vec::new();
            read_child_until(&mut tty, &mut output, b"\x1b[6n\x1b[c");
            tty.write_all(b"ok").unwrap();
            // Do not send any terminal replies; verify no second DA1/DSR is sent.
            read_child_until(&mut tty, &mut output, b"\x1b[?1004h");
            assert_eq!(output.windows(3).filter(|w| *w == b"\x1b[c").count(), 1);
            assert!(!output.windows(4).any(|w| w == b"\x1b[5n"));
            tty
        });
        let elapsed_ms: u128 = report["elapsed_ms"].parse().expect("elapsed_ms");
        assert!(
            (230..400).contains(&elapsed_ms),
            "expected one 250ms probe budget (plus drain), got {elapsed_ms}ms"
        );
        assert_eq!(report["colors_none"], "true");
        assert_eq!(report["keyboard_false"], "true");
        assert_eq!(report["input"], "true");
    }
}

#[cfg(test)]
mod hidden_caret_tests {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    use crate::backend::terminal::Terminal;
    use crate::render::layout::{Position, Rect};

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
            backend = backend.fullscreen();
        }
        let mut terminal = Terminal::fixed(backend, Rect::new(0, 0, 20, 5));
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
            output.ends_with(if cfg!(unix) {
                b"\x1b[?25l\x1b[H"
            } else {
                b"\x1b[?25l\x1b[1;1H"
            }),
            "with no caret to return to, the cursor parks on the origin: {:?}",
            String::from_utf8_lossy(&output),
        );
    }

    #[test]
    fn without_parking_a_hidden_cursor_stays_where_the_frame_left_it() {
        // An inline viewport does not park: the viewport tracks its own anchor.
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
    use crate::backend::terminal::Backend;
    use crate::render::buffer::Cell;
    use crate::render::style::Color as RColor;
    use crate::style::Color;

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

    #[cfg(unix)]
    #[test]
    fn fullscreen_color_survives_only_contiguous_successful_frames() {
        let output = Output::default();
        let mut backend = HostBackend::new(output.clone()).fullscreen();
        let mut label = Cell::new("x");
        label.fg = RColor::Rgb(7, 42, 133);
        let draw = |backend: &mut HostBackend<Output>, cell: &Cell, discard: bool| {
            let frame = backend.begin_output_frame().unwrap();
            backend.draw([(4, 2, cell)].into_iter()).unwrap();
            if discard {
                backend
                    .dropped
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            backend.finish_output_frame(frame).unwrap();
            String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap()
        };
        let rgb = "\x1b[38;2;7;42;133m";
        assert!(draw(&mut backend, &label, false).contains(rgb));
        let repeated = draw(&mut backend, &label, false);
        assert!(
            repeated.ends_with('x') && !repeated.contains('m'),
            "{repeated:?}"
        );

        let plain = Cell::new("y");
        assert!(draw(&mut backend, &plain, false).contains("\x1b[39my"));
        draw(&mut backend, &label, true);
        assert!(draw(&mut backend, &label, false).contains(rgb));
        draw(&mut backend, &plain, true);
        assert!(draw(&mut backend, &plain, false).contains("\x1b[0m"));
        draw(&mut backend, &label, false);
        backend.invalidate_host_state();
        assert!(draw(&mut backend, &label, false).contains(rgb));
        std::io::Write::write_all(&mut backend, b"outside").unwrap();
        let raw = draw(&mut backend, &label, false);
        assert!(raw.starts_with("\x1b[0moutside") && raw.contains(rgb));

        backend.scroll_region_up(1..4, 1).unwrap();
        let scroll = draw(&mut backend, &label, false);
        assert!(scroll.starts_with("\x1b[0m") && scroll.contains(rgb));
        label.bg = RColor::Indexed(3);
        assert!(draw(&mut backend, &label, false).ends_with("\x1b[0m"));
        label.bg = RColor::Reset;
        assert!(draw(&mut backend, &label, false).contains(rgb));
        let mut escape = Cell::new("\x1b[32m");
        escape.fg = label.fg;
        assert!(draw(&mut backend, &escape, false).ends_with("\x1b[0m"));
        assert!(draw(&mut backend, &label, false).contains(rgb));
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
    fn solid_background_keeps_only_the_marked_cell_concrete() {
        let output = Output::default();
        let mut backend = HostBackend::new(output.clone());
        backend.set_default_background(Some(Color::Rgb(10, 20, 30)));
        let mut raised = Cell::new("X");
        raised.bg = RColor::Rgb(40, 50, 60);
        let mut marked = Cell::new("M");
        marked.bg = RColor::Rgb(10, 20, 30);
        marked.solid_background = true;
        let mut ordinary = Cell::new("U");
        ordinary.bg = RColor::Rgb(10, 20, 30);
        backend
            .draw([(0, 0, &raised), (1, 0, &marked), (2, 0, &ordinary)].into_iter())
            .unwrap();
        let bytes = String::from_utf8_lossy(&output.0.borrow()).into_owned();
        let x = bytes.find('X').expect("raised cell");
        let m = bytes.find('M').expect("marked cell");
        let u = bytes.find('U').expect("ordinary cell");
        assert!(
            bytes[x..m].contains("48;2;10;20;30"),
            "marked cell must keep concrete host_bg: {:?}",
            &bytes[x..m]
        );
        assert!(
            bytes[m..u].contains("49m") && !bytes[m..u].contains("48;2;10;20;30"),
            "ordinary cell must switch to default background: {:?}",
            &bytes[m..u]
        );
    }
}
