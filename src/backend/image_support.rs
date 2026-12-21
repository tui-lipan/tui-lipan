use std::sync::{OnceLock, RwLock};
use std::time::Duration;
use web_time::Instant;

use crate::render::layout::Size;
use crate::widgets::ImageProtocol;

pub(crate) mod kitty;
mod probe;

/// Image settings for the attached terminal. The default is also used for in-memory painting.
#[derive(Clone, Copy)]
pub(crate) struct ImageCapabilities {
    pub(crate) protocol: ImageProtocol,
    pub(crate) tmux: bool,
    cell: Size,
}

impl Default for ImageCapabilities {
    fn default() -> Self {
        Self {
            protocol: ImageProtocol::Halfblocks,
            cell: Size::new(10, 20),
            tmux: false,
        }
    }
}

impl ImageCapabilities {
    pub(crate) fn font_size(self) -> Size {
        self.cell
    }
}

/// A tmux passthrough DCS doubles embedded escapes, including string terminators.
pub(crate) fn passthrough(data: String, tmux: bool) -> String {
    if tmux {
        format!("\x1bPtmux;{}\x1b\\", data.replace('\x1b', "\x1b\x1b"))
    } else {
        data
    }
}

#[cfg(test)]
thread_local! {
    static TEST_HOST: std::cell::RefCell<Option<(ImageCapabilities, bool)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, feature = "terminal-core-images"))]
pub(crate) fn test_kitty_host(cell: (u16, u16), measured: bool) -> impl Drop {
    struct Scope(Option<(ImageCapabilities, bool)>);
    impl Drop for Scope {
        fn drop(&mut self) {
            TEST_HOST.with(|host| *host.borrow_mut() = self.0.take());
        }
    }
    let caps = ImageCapabilities {
        protocol: ImageProtocol::Kitty,
        cell: Size::new(cell.0, cell.1),
        tmux: false,
    };
    Scope(TEST_HOST.with(|host| host.replace(Some((caps, measured)))))
}

/// Whether output reaches the terminal through tmux, which does not forward Kitty placements.
#[cfg(feature = "terminal-core-images")]
pub(crate) fn host_is_behind_tmux() -> bool {
    #[cfg(test)]
    if TEST_HOST.with(|host| host.borrow().is_some()) {
        return false;
    }
    std::env::var_os("TMUX").is_some()
}

fn capability_state() -> &'static RwLock<ImageCapabilities> {
    static CAPABILITIES: OnceLock<RwLock<ImageCapabilities>> = OnceLock::new();
    CAPABILITIES.get_or_init(RwLock::default)
}

#[cfg(not(test))]
fn render_suspend_until() -> &'static RwLock<Option<Instant>> {
    static SUSPEND_UNTIL: OnceLock<RwLock<Option<Instant>>> = OnceLock::new();
    SUSPEND_UNTIL.get_or_init(|| RwLock::new(None))
}

/// A test's own: what one test suspends must not reach another.
#[cfg(test)]
fn render_suspend_until() -> &'static RwLock<Option<Instant>> {
    thread_local! {
        static UNTIL: &'static RwLock<Option<Instant>> = Box::leak(Box::default());
    }
    UNTIL.with(|until| *until)
}

/// Whether [`probe_image_capabilities`] got its font size from the host rather than guessing.
static CELL_SIZE_QUERIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Environment override for the image protocol, for a host whose answer cannot be trusted.
///
/// Detection asks the host and believes the answer, which is right until the answer is wrong: a
/// terminal behind a relay that swallows the reply, or one that draws pictures without admitting it,
/// both end up rendering half-blocks. Naming a protocol here settles it. The cell size is still
/// whatever detection found, since that question is answered separately.
const PROTOCOL_ENV: &str = "TUI_LIPAN_IMAGE_PROTOCOL";

fn forced_protocol() -> Option<ImageProtocol> {
    let value = std::env::var(PROTOCOL_ENV).ok()?;
    match value.trim().to_ascii_lowercase().as_str() {
        "kitty" => Some(ImageProtocol::Kitty),
        "sixel" => Some(ImageProtocol::Sixel),
        "iterm2" => Some(ImageProtocol::Iterm2),
        "halfblocks" => Some(ImageProtocol::Halfblocks),
        _ => None,
    }
}

fn record_capabilities(mut caps: ImageCapabilities, cell_size_queried: bool) {
    CELL_SIZE_QUERIED.store(cell_size_queried, std::sync::atomic::Ordering::Release);
    if let Some(protocol) = forced_protocol() {
        caps.protocol = protocol;
    }
    if let Ok(mut slot) = capability_state().write() {
        *slot = caps;
    }
}

#[cfg(unix)]
pub(crate) use probe::StartupProbePlan;

#[cfg(unix)]
pub(crate) fn startup_probe_query(allow_apc_graphics: bool) -> (StartupProbePlan, Vec<u8>) {
    probe::startup_query(allow_apc_graphics)
}

#[cfg(unix)]
pub(crate) fn finish_startup_probe(plan: StartupProbePlan, replies: &[u8]) {
    let (caps, cell_size_queried) = probe::finish_startup(plan, replies);
    record_capabilities(caps, cell_size_queried);
}

#[cfg(not(unix))]
pub(crate) fn probe_image_capabilities(
    query_colors: bool,
) -> Option<crate::style::HostTerminalColors> {
    let (caps, cell_size_queried, colors) = probe::query(query_colors);
    record_capabilities(caps, cell_size_queried);
    colors
}

/// Forget the previous run's answer until this run's query replaces it.
#[cfg(unix)]
pub(crate) fn forget_queried_cell_size() {
    CELL_SIZE_QUERIED.store(false, std::sync::atomic::Ordering::Release);
}

/// The cell size in pixels the host itself reported, or `None` when it was never asked or did not
/// answer.
///
/// Unlike [`host_cell_size`] this never falls back to the image encoder's guess, so it can be
/// divided into a pixel coordinate without putting the pointer in the wrong cell.
#[cfg(any(unix, feature = "terminal-core-images"))]
pub(crate) fn queried_host_cell_size() -> Option<(u16, u16)> {
    if !CELL_SIZE_QUERIED.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    let size = capabilities().font_size();
    Some((size.width, size.height))
}

/// Exact dimensions required by unscaled native Kitty placements.
#[cfg(feature = "terminal-core-images")]
pub(crate) fn measured_host_cell_size() -> Option<(u16, u16)> {
    #[cfg(test)]
    if let Some(cell) = TEST_HOST.with(|host| {
        host.borrow().as_ref().map(|(caps, measured)| {
            let size = caps.font_size();
            measured.then_some((size.width, size.height))
        })
    }) {
        return cell;
    }

    #[cfg(unix)]
    if let Some(cell) = crate::app::input::pixel_mouse::cell_size() {
        return Some(cell);
    }
    queried_host_cell_size()
}

/// The host terminal's cell size in pixels.
///
/// The window size the host reports comes first: it divides into the grid exactly or not at all, it
/// follows a font zoom, and it is there even when the host ignores the size query the image encoder
/// asks. Only with neither is this the encoder's own guess, which is what a test backend and a plain
/// pipe both leave it as.
///
/// Whoever is drawing pictures needs this to be the truth rather than a plausible number. A pane
/// sized by a guess tells the program inside it that its window is a resolution the host will never
/// display, so every frame it draws has to be resampled to fit - which costs more per frame than
/// drawing it did.
#[cfg(feature = "terminal-core-images")]
pub(crate) fn host_cell_size() -> crate::widgets::TerminalCellSize {
    #[cfg(unix)]
    if let Some((width, height)) = crate::app::input::pixel_mouse::cell_size() {
        return crate::widgets::TerminalCellSize::new(width, height);
    }
    let size = capabilities().font_size();
    crate::widgets::TerminalCellSize::new(size.width, size.height)
}

pub(crate) fn capabilities() -> ImageCapabilities {
    #[cfg(test)]
    if let Some(caps) = TEST_HOST.with(|host| host.borrow().as_ref().map(|(caps, _)| *caps)) {
        return caps;
    }

    capability_state()
        .read()
        .map(|caps| *caps)
        .unwrap_or_default()
}

pub(crate) fn suspend_image_rendering_for(duration: Duration) {
    let now = Instant::now();
    let deadline = now + duration;
    if let Ok(mut slot) = render_suspend_until().write() {
        let current = *slot;
        *slot = Some(current.map(|value| value.max(deadline)).unwrap_or(deadline));
    }
}

pub(crate) fn image_rendering_suspended() -> bool {
    #[cfg(test)]
    if TEST_HOST.with(|host| host.borrow().is_some()) {
        return false;
    }

    let now = Instant::now();
    let Ok(mut slot) = render_suspend_until().write() else {
        return false;
    };

    match *slot {
        Some(deadline) if now < deadline => true,
        Some(_) => {
            *slot = None;
            false
        }
        None => false,
    }
}
