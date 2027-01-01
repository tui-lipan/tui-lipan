//! Optional native mirror for a fullscreen Unix terminal. Only the UI thread touches the
//! render tree. The socket thread can fall behind by at most one waiting frame.

use std::collections::VecDeque;
use std::io::{self, IsTerminal, Read};
use std::net::Shutdown;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use super::input_coordinator::EventSender;
use super::render_service::HostScreen;
use super::{AppRunner, DirtyTracker, RunnerEvent};
use crate::app::presentation::Presentation;
use crate::core::component::Component;
use crate::dnd::DirectDrop;
use crate::host::{HostEvent, PaneFrame, PaneInput, PixelSize};

const IO_TIMEOUT: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(500);

pub(super) struct NativePane {
    pub(super) control: PaneControl,
    paint: Option<Paint>,
}

struct Paint {
    connection: Arc<UnixStream>,
    screen: HostScreen,
    presentation: Presentation,
    scroll: Option<super::scroll_input::ActivePixelScroll>,
    direct_drops: bool,
    outline_generation: Option<u64>,
}

#[derive(Clone)]
pub(super) struct PaneControl {
    state: Arc<Mutex<State>>,
    worker: thread::Thread,
}

#[derive(Default)]
struct State {
    paused: bool,
    stopped: bool,
    active: Option<Connection>,
    // A delivered preview outlives the socket. Clear it before reporting any
    // input from the next connection, even if it is already attached.
    leave_due: bool,
}

struct Connection {
    stream: Arc<UnixStream>,
    /// None while reading the desktop's hello. Handoff must release even a stalled handshake.
    cell: Option<PixelSize>,
    flags: u8,
    action_generation: Option<u64>,
    latest: Option<PaneFrame>,
    input: VecDeque<HostEvent>,
    previewing: bool,
}

impl State {
    fn disconnect(&mut self) {
        if let Some(active) = self.active.take() {
            self.leave_due |= active.previewing;
            // Interrupt an in-flight write before the shell or another app takes over.
            let _ = active.stream.shutdown(Shutdown::Both);
        }
    }
}

impl PaneControl {
    pub(super) fn next_input(&self) -> Option<HostEvent> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if std::mem::take(&mut state.leave_due) {
            return Some(HostEvent::DirectDrop(DirectDrop::Leave));
        }
        let active = state.active.as_mut()?;
        let event = loop {
            let event = active.input.pop_front()?;
            if let HostEvent::SemanticAction(action) = &event
                && (active.action_generation.is_none()
                    || active.action_generation != action.pane_generation)
            {
                continue;
            }
            break event;
        };
        if let HostEvent::DirectDrop(drop) = &event {
            active.previewing = matches!(drop, DirectDrop::Over { .. });
        }
        Some(event)
    }

    pub(super) fn pause(&self, paused: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.paused = paused;
        if paused {
            state.disconnect();
        }
        self.worker.unpark();
    }
}

impl NativePane {
    pub(super) fn attach(sender: EventSender) -> Option<Self> {
        let path = PathBuf::from(std::env::var_os("TUI_LIPAN_PANE")?);
        if !path.is_absolute() || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return None;
        }
        Self::start(path, in_foreground, move || {
            sender.send(RunnerEvent::Command).is_ok()
        })
    }

    pub(super) fn start(
        path: PathBuf,
        foreground: fn() -> bool,
        wake: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Option<Self> {
        let state = Arc::<Mutex<State>>::default();
        let shared = Arc::clone(&state);
        let worker = thread::Builder::new()
            .name("lipan-native-pane".into())
            .spawn(move || run(&path, &shared, foreground, wake))
            .ok()?;
        Some(Self {
            control: PaneControl {
                state,
                worker: worker.thread().clone(),
            },
            paint: None,
        })
    }

    /// The native presentation can scroll inside a cell even while the PTY
    /// paints whole rows. Only the current desktop supplies those metrics.
    pub(super) fn sync_profile<C: Component>(
        &self,
        runner: &mut AppRunner<C>,
        dirty: &mut DirtyTracker,
    ) {
        let cell = self
            .control
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active
            .as_ref()
            .and_then(|active| active.cell);
        let limit = if cell.is_some() {
            PaneFrame::MAX_LAYERS
        } else {
            1
        };
        if limit != runner.max_surfaces
            || (cell.is_some() && cell != runner.core.ctx.env().host_cell.get())
        {
            runner.forget_scroll(dirty);
            runner.max_surfaces = limit;
            let env = runner.core.ctx.env();
            env.host_cell.set(cell);
            env.host_surface_limit.set(limit);
            if cell.is_none() {
                runner.preedit = None;
                runner.apply_pointer_leave(dirty);
            }
            dirty.mark_full();
        }
    }

    pub(super) fn publish<C: Component>(&mut self, runner: &AppRunner<C>) {
        let shared = &self.control.state;
        let (connection, cell, flags) = {
            let state = shared.lock().unwrap_or_else(|e| e.into_inner());
            let Some(Connection {
                stream,
                flags,
                cell: Some(cell),
                ..
            }) = &state.active
            else {
                self.paint = None;
                return;
            };
            (Arc::clone(stream), *cell, *flags)
        };
        // A newly attached desktop gets a complete repaint even if the TTY is idle.
        if self
            .paint
            .as_ref()
            .is_some_and(|p| !Arc::ptr_eq(&p.connection, &connection))
        {
            self.paint = None;
        }
        let paint = self.paint.get_or_insert_with(|| Paint {
            connection: Arc::clone(&connection),
            screen: HostScreen::new(1, 1, cell, PaneFrame::MAX_LAYERS),
            presentation: Presentation::default(),
            scroll: None,
            direct_drops: false,
            outline_generation: None,
        });
        // A new commit can change the action behind an unchanged label.
        if flags & 1 != 0 && paint.outline_generation != Some(runner.core.generation()) {
            paint.outline_generation = Some(runner.core.generation());
            paint.presentation.invalidate();
        }
        let scroll = runner.active_pixel_scroll();
        if !runner.frame_rendered && paint.presentation.frame.is_some() && paint.scroll == scroll {
            return;
        }
        paint.scroll = scroll;
        let direct_drops = runner.core.component.accepts_direct_drops(&runner.core.ctx);
        if paint.direct_drops != direct_drops {
            // The receiver policy can change without changing any cells.
            paint.direct_drops = direct_drops;
            paint.presentation.invalidate();
        }
        let paragraphs = flags & 8 != 0;
        paint.screen.native = Some((false, paragraphs, paragraphs));
        let mut capture = runner.capture_native_pane(&mut paint.screen, &mut paint.presentation);
        if let Ok(Some(frame)) = &mut capture {
            frame.accept_direct_drops(direct_drops);
            if flags & 1 != 0 {
                frame.set_outline(
                    &runner.core.table_projection(runner.focus.focused, true),
                    flags & 4 != 0,
                );
            }
        }
        let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(active) = &mut state.active
            && Arc::ptr_eq(&active.stream, &connection)
        {
            match capture {
                Ok(Some(frame)) => {
                    active.action_generation = frame.action_generation();
                    active.latest = Some(frame);
                }
                Ok(None) => return,
                // Fall back to the terminal instead of leaving an obsolete frame on screen.
                Err(_) => state.disconnect(),
            }
            self.control.worker.unpark();
        }
    }
}

impl Drop for NativePane {
    fn drop(&mut self) {
        let mut state = self.control.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stopped = true;
        state.disconnect();
        self.control.worker.unpark();
    }
}

fn in_foreground() -> bool {
    // SAFETY: both calls take no pointers. A lost controlling TTY also fails this check.
    #[allow(unsafe_code)]
    unsafe {
        libc::tcgetpgrp(libc::STDOUT_FILENO) == libc::getpgrp()
    }
}

fn connect(path: &Path) -> io::Result<UnixStream> {
    super::control::require_private_dir(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    if !path.symlink_metadata()?.file_type().is_socket() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    Ok(stream)
}

fn handshake(mut stream: &UnixStream) -> io::Result<(PixelSize, u8)> {
    let mut hello = [0; 12];
    stream.read_exact(&mut hello)?;
    let width = u32::from(u16::from_le_bytes([hello[8], hello[9]]));
    let height = u32::from(u16::from_le_bytes([hello[10], hello[11]]));
    if &hello[..5] != b"LIPN\x02"
        || !matches!(hello[5] & !8, 0 | 1 | 5)
        || hello[6..8] != [0, 0]
        || !(1..=PaneFrame::MAX_CELL).contains(&width)
        || !(1..=PaneFrame::MAX_CELL).contains(&height)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((PixelSize { width, height }, hello[5]))
}

fn run(
    path: &Path,
    shared: &Mutex<State>,
    foreground: fn() -> bool,
    wake: impl Fn() -> bool + Sync,
) {
    loop {
        let paused = {
            let state = shared.lock().unwrap_or_else(|e| e.into_inner());
            if state.stopped {
                return;
            }
            state.paused
        };
        if paused {
            thread::park();
            continue;
        }
        if foreground()
            && let Ok(stream) = connect(path)
        {
            let stream = Arc::new(stream);
            {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                if state.paused || state.stopped {
                    continue;
                }
                state.active = Some(Connection {
                    stream: Arc::clone(&stream),
                    cell: None,
                    flags: 0,
                    action_generation: None,
                    latest: None,
                    input: VecDeque::new(),
                    previewing: false,
                });
            }
            let ready = if let Ok((cell, flags)) = handshake(&stream) {
                let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                let Some(active) = &mut state.active else {
                    continue;
                };
                active.cell = Some(cell);
                active.flags = flags;
                true
            } else {
                false
            };
            if ready && wake() && stream.set_read_timeout(None).is_ok() {
                // A slow frame upload must never delay reading pointer gestures.
                thread::scope(|scope| {
                    let worker = thread::current();
                    let input_stream = &stream;
                    let notify = &wake;
                    let reader = thread::Builder::new()
                        .name("lipan-pane-input".into())
                        .spawn_scoped(scope, move || {
                            let _ = read_input(shared, input_stream, foreground, notify);
                            shared
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .disconnect();
                            worker.unpark();
                        });
                    if reader.is_ok() {
                        let _ = send_frames(shared, &stream, foreground);
                        let _ = stream.shutdown(Shutdown::Both);
                    }
                });
            }
            shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .disconnect();
            if ready && !wake() {
                return;
            }
        }
        thread::park_timeout(RETRY);
    }
}

fn read_input(
    shared: &Mutex<State>,
    mut stream: &UnixStream,
    foreground: fn() -> bool,
    wake: &impl Fn() -> bool,
) -> io::Result<()> {
    loop {
        let event = PaneInput::read_from(&mut stream)?;
        if !foreground() {
            return Ok(());
        }
        let notify = {
            let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
            let Some(active) = &mut state.active else {
                return Ok(());
            };
            // Overload tears down the mirror, restoring the live terminal. No
            // input or queued frame can cross the new connection boundary.
            if active.input.len() >= 256 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let notify = active.input.is_empty();
            active.input.push_back(event);
            notify
        };
        if notify && !wake() {
            return Ok(());
        }
    }
}

fn send_frames(
    shared: &Mutex<State>,
    stream: &UnixStream,
    foreground: fn() -> bool,
) -> io::Result<()> {
    while foreground() {
        let frame = {
            let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
            let Some(active) = &mut state.active else {
                return Ok(());
            };
            active.latest.take()
        };
        if let Some(frame) = frame {
            frame.write_to(stream)?;
        } else {
            thread::park_timeout(RETRY);
        }
    }
    Ok(())
}
