//! Kitty graphics protocol (`APC _G`) support for [`TerminalScreen`](super::TerminalScreen).
//!
//! The child program speaks the [Kitty graphics protocol]; the host terminal may speak something
//! else entirely (sixel, iTerm2, or nothing at all). So this module does not forward the child's
//! escape sequences to the host: it decodes them into pixels, anchors each *placement* to an
//! absolute scrollback line, and hands the renderer a plain list of "these pixels, at this cell
//! rect". The renderer re-encodes through the same protocol encoders the
//! [`Image`](crate::widgets::Image) widget uses, which is what makes images survive a host that
//! cannot speak Kitty, a pane that is only half on screen, and two panes that both picked image
//! id `1`.
//!
//! [`TerminalScreen`](super::TerminalScreen) splits the byte stream around each
//! command, so the grid sees a stream with the graphics escapes removed, plus the cursor movement
//! the protocol specifies for a placement. Images are a parallel layer keyed to the same
//! absolute-line space as [`SemanticMark`](super::SemanticMark)s, and they scroll, evict, and
//! reset with it.
//!
//! ## Implemented
//!
//! - Direct transmission (`t=d`), chunked with `m=1`, in RGB (`f=24`), RGBA (`f=32`) and PNG
//!   (`f=100`), with optional zlib compression (`o=z`).
//! - Out-of-band transmission through a file (`t=f`), a temporary file (`t=t`) or a shared-memory
//!   object (`t=s`), with the `O=`/`S=` window into it, subject to a
//!   [`GraphicsMediaPolicy`]. This is the difference between a sender pasting every pixel into the
//!   stream and naming where they already are, so it is also the difference between a frame that
//!   must be compressed to be affordable and one that costs a hundred bytes.
//! - Transmit (`a=t`), transmit-and-display (`a=T`), display a stored image (`a=p`), delete
//!   (`a=d`), and query (`a=q`).
//! - Root-frame edits (`a=f` with `r=1`): direct data overwriting (`X=1`) or blended over (`X=0`)
//!   a rectangle of an existing image, keeping its placements.
//! - Source cropping (`x`/`y`/`w`/`h`), explicit cell sizing (`c`/`r`), z-index (`z`), suppressed
//!   cursor movement (`C=1`), image numbers (`I=`), and response quieting (`q=`).
//! - Virtual placements (`U=1`) shown through Unicode placeholder cells.
//!
//! ## Not implemented
//!
//! - Animation (`a=a`, `a=c`, and `a=f` for any frame but the root or with a background frame),
//!   and relative placements.
//!
//! Unsupported requests are answered with the protocol's own error report, so a child that probes
//! before drawing gets a clean "no" instead of silence.
//!
//! [Kitty graphics protocol]: https://sw.kovidgoyal.net/kitty/graphics-protocol/

mod composite;

pub(crate) use composite::{
    composite_terminal_images, terminal_images_use_placements, unoccluded_terminal_images,
};

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::alphabet;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use image::{DynamicImage, GenericImageView};

use super::graphics_media::{self, GraphicsMediaPolicy, GraphicsMedium, GraphicsRelayPolicy};
use super::screen::TerminalCellSize;

/// Decoder for the payloads a child sends.
///
/// The protocol only says "base64", and the reference terminal takes it with or without the `=`
/// padding. Kitty's own `icat` sends it unpadded, so insisting on padding drops its pictures.
const PAYLOAD_BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Largest payload accumulated across `m=1` chunks, before decoding.
// High-DPI full-window RGBA frames can exceed 32 MiB. Keep the same bound for named
// media and inline replay so a frame accepted from a file survives reconnect.
const MAX_TRANSMIT_BYTES: usize = 64 * 1024 * 1024;

/// Largest single `APC` sequence buffered before it is abandoned.
///
/// The protocol tells senders to chunk at 4096 base64 bytes, but this is deliberately not held to
/// that: plenty of senders emit raw pixels in one escape, which clears 64 KiB with a picture only
/// a few hundred cells wide, and a dropped transmission is indistinguishable - from the sender's
/// side - from a terminal with no graphics support at all. What this bound is actually for is
/// stopping an *unterminated* `APC` from growing without end. Larger transmissions must use chunks
/// or named media, rather than a larger single escape sequence.
const MAX_APC_BYTES: usize = 32 * 1024 * 1024;

/// Default decoded-pixel budget kept per screen, across every stored image.
///
/// Decoded pixels are 4 bytes each, so this is roughly sixteen 1080p frames. The budget is what
/// stops a session that keeps plotting from growing without bound; images beyond it are evicted
/// least-recently-used.
const DEFAULT_IMAGE_BUDGET_BYTES: usize = 96 * 1024 * 1024;

/// Keep room for layered senders even on a small grid.
const MIN_PLACEMENTS: usize = 1024;

/// Guard on decoded dimensions, applied before pixels are allocated.
const MAX_IMAGE_DIMENSION: u32 = 16384;

/// First auto-assigned image id.
///
/// Clients that transmit without `i=` get an id from here up, above the range a client numbering
/// its own images from `1` would ever reach, so the two never collide.
const FIRST_AUTO_ID: u32 = 1 << 24;

/// Namespace terminal image streams across screens.
///
/// Child-assigned image ids restart at small integers in every pane. The renderer needs a stable
/// owner id as well, both to keep the previous frame visible during an encode and to avoid sharing
/// one host-protocol placement between unrelated panes that both chose image id `1`.
static NEXT_STREAM_NAMESPACE: AtomicU64 = AtomicU64::new(1);

fn next_stream_namespace() -> u64 {
    NEXT_STREAM_NAMESPACE.fetch_add(1, Ordering::Relaxed)
}

// ─── Public types ────────────────────────────────────────────────────────────

/// Logical source identity, independent of decoded pixels and host resources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ImageSourceKey {
    /// Lifetime of the retained screen's graphics namespace.
    pub screen_lifetime: u64,
    /// Producer id, including the assigned id for an id-less transmission.
    pub producer_image_id: u32,
    /// Distinguishes deletion followed by reuse of a producer id.
    pub incarnation: u64,
}

/// Identity of a retained placement within its source incarnation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ImagePlacementIdentity {
    /// A caller-created placement without parser identity.
    #[default]
    Unassigned,
    /// Cursor placement, retained until deleted.
    Cursor(u64),
    /// Placeholder grid origin in absolute retained coordinates.
    Placeholder {
        /// Lifetime of the retained grid containing the placeholder.
        grid_lifetime: u64,
        /// Producer placement ID carried by the underline colour, or zero.
        producer_placement_id: u32,
        /// Absolute retained line of the virtual placement origin.
        line: i64,
        /// Retained column of the virtual placement origin.
        column: i32,
        /// Whether the cells belong to the alternate grid.
        alternate: bool,
    },
}

/// Logical placement identity, independent of current viewport geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ImagePlacementKey {
    /// Logical source incarnation.
    pub source: ImageSourceKey,
    /// Placement within that incarnation.
    pub placement: ImagePlacementIdentity,
}

/// Monotonic revision of one logical source incarnation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ImageSourceRevision(pub u64);

/// Decoded pixels the child transmitted.
///
/// Opaque on purpose: the pixels live behind this crate's `image` dependency, and pinning that
/// crate's types into the public API would make each of its releases a breaking change here.
#[derive(Clone)]
pub struct TerminalImage {
    source: ImageSource,
    source_key: ImageSourceKey,
    source_lifetime: Arc<()>,
    placement_lifetime: Option<Arc<()>>,
    placement_identity: ImagePlacementIdentity,
    source_revision: ImageSourceRevision,
    native: Arc<crate::render::renderers::image::NativeImageLease>,
    width: u32,
    height: u32,
    source_hash: u64,
    stream_namespace: u64,
    geometry: Option<ImageGeometry>,
    composition: Option<Arc<std::sync::Mutex<composite::CompositionCache>>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ImageGeometry {
    pub(crate) offset: (u32, u32),
    pub(crate) size: (u32, u32),
    pub(crate) cell: (u16, u16),
    requested_cells: (u32, u32),
}

/// Everything [`decode_payload`] needs, kept so the decode can happen later.
#[derive(Debug)]
struct DeferredDecode {
    payload: std::sync::Mutex<Option<Vec<u8>>>,
    /// Uncompressed RGB with every pixel's bytes present, so it is known to draw opaque.
    opaque: bool,
    compressed: bool,
    format: u32,
    width: u32,
    height: u32,
}

/// Where an image's pixels are: already decoded, or still a payload waiting to be asked for.
///
/// A sender streaming frames replaces one id's image far faster than anything draws it - at 300
/// frames a second against a client painting 120, roughly two thirds of the frames are superseded
/// before they are ever looked at. Decoding those costs a full inflate and a full frame of memory
/// traffic for pixels nothing will see. Deferring means the superseded ones are simply dropped.
///
/// Deferring is only safe when nothing is waiting to be told whether the payload was good, which is
/// why [`GraphicsStore::finish_transmit`] applies it to `q=2` transmissions alone. See there.
#[derive(Clone)]
enum ImageSource {
    File {
        input: Arc<crate::backend::file_frame::FilePixels>,
        decoded: Arc<std::sync::OnceLock<Option<Arc<DynamicImage>>>>,
    },
    Decoded(Arc<DynamicImage>),
    Deferred {
        input: Arc<DeferredDecode>,
        /// `None` once decoding has been attempted and failed, so a broken payload is not retried
        /// on every frame.
        decoded: Arc<std::sync::OnceLock<Option<Arc<DynamicImage>>>>,
    },
}

impl TerminalImage {
    /// Logical source identity, stable across retransmission and scrolling.
    pub(crate) fn source_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.source_lifetime)
    }

    pub(crate) fn placement_lifetime(&self) -> Option<std::sync::Weak<()>> {
        self.placement_lifetime.as_ref().map(Arc::downgrade)
    }

    // Host retry storage owns pixels, but must not keep logical producer resources alive.
    pub(crate) fn detach_logical_lifetimes(&mut self) {
        self.source_lifetime = Arc::default();
        self.placement_lifetime = None;
    }

    /// Stable producer source identity, independent of decoded pixel allocations.
    pub fn source_key(&self) -> ImageSourceKey {
        self.source_key
    }

    /// Revision of this immutable retained source.
    pub fn source_revision(&self) -> ImageSourceRevision {
        self.source_revision
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Stable hash of the transmitted payload.
    ///
    /// Two images with the same hash decoded from the same bytes. The renderer combines this with
    /// the screen and placement identity so unchanged frames hit the cache without letting two
    /// panes accidentally share one host-protocol placement.
    pub fn source_hash(&self) -> u64 {
        self.source_hash
    }

    /// The pixels, decoding them now if that was put off. `None` for a payload that turns out not
    /// to decode - which the renderer treats as nothing to draw, the same as it would an image the
    /// budget evicted.
    pub(crate) fn pixels(&self) -> Option<&Arc<DynamicImage>> {
        match &self.source {
            ImageSource::File { input, decoded } => decoded
                .get_or_init(|| {
                    let bytes = input.read().ok()?;
                    let pixels = match input.format {
                        24 => DynamicImage::ImageRgb8(image::RgbImage::from_raw(
                            self.width,
                            self.height,
                            bytes,
                        )?),
                        _ => DynamicImage::ImageRgba8(image::RgbaImage::from_raw(
                            self.width,
                            self.height,
                            bytes,
                        )?),
                    };
                    Some(Arc::new(pixels))
                })
                .as_ref(),
            ImageSource::Decoded(pixels) => Some(pixels),
            ImageSource::Deferred { input, decoded } => decoded
                .get_or_init(|| decode_deferred(input).map(Arc::new))
                .as_ref(),
        }
    }

    /// Whether every pixel is opaque, known without decoding: an RGB transmission has no alpha.
    ///
    /// Only a payload certain to decode qualifies, because one that fails draws nothing and must
    /// not hide what is under it. A compressed payload can fail to inflate, so it never qualifies.
    pub(crate) fn is_opaque(&self) -> bool {
        match &self.source {
            ImageSource::File { input, decoded } => {
                input.format == 24 && !matches!(decoded.get(), Some(None))
            }
            ImageSource::Decoded(pixels) => !pixels.color().has_alpha(),
            ImageSource::Deferred { input, decoded } => {
                input.opaque && !matches!(decoded.get(), Some(None))
            }
        }
    }

    pub(crate) fn file_pixels(&self) -> Option<&Arc<crate::backend::file_frame::FilePixels>> {
        match &self.source {
            ImageSource::File { input, .. } => Some(input),
            _ => None,
        }
    }

    pub(crate) fn image_lifetime(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        let cache = self.composition.as_ref()?;
        Some(Arc::clone(
            &cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .alive,
        ))
    }

    #[cfg(test)]
    pub(crate) fn native_lease(&self) -> Arc<crate::render::renderers::image::NativeImageLease> {
        Arc::clone(&self.native)
    }

    pub(crate) fn geometry(&self) -> Option<ImageGeometry> {
        self.geometry
    }

    pub(crate) fn stream_namespace(&self) -> u64 {
        self.stream_namespace
    }
}

impl PartialEq for TerminalImage {
    /// Same payload, same image: contents are immutable once decoded.
    fn eq(&self, other: &Self) -> bool {
        self.source_hash == other.source_hash && self.geometry == other.geometry
    }
}

impl std::fmt::Debug for TerminalImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalImage")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("source_hash", &self.source_hash)
            .finish()
    }
}

/// An image the child asked to have shown, positioned against the current viewport.
///
/// A placement scrolled entirely out of view is absent from a snapshot; one that is partly visible
/// still reports its whole rect (with `row`/`col` allowed to go negative), so the renderer can
/// crop the pixels instead of squashing them into what is left. That includes one whose top rows
/// are gone from history.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalImagePlacement {
    /// The image id the child assigned, which is what distinguishes two placements that happen to
    /// hold identical pixels.
    ///
    /// The renderer must key its encoding on this and not on the pixels alone. A host that draws
    /// through Kitty identifies a placement by image id, so two placements sharing one id are one
    /// placement to it - and two copies of the same picture would collapse into a single one on
    /// screen, the other simply not drawn.
    pub image_id: u32,
    /// The pixels to draw.
    pub image: TerminalImage,
    /// Top row, relative to the top of the viewport.
    pub row: i32,
    /// Left column, relative to the left of the viewport.
    pub col: i32,
    /// Height in cells.
    pub rows: u16,
    /// Width in cells.
    pub cols: u16,
    /// Kitty z-index; negative sits behind text. Placements are ordered back to front.
    pub z: i32,
    /// Source sub-rectangle to draw, when the child asked for one (`x`/`y`/`w`/`h`).
    pub source_crop: Option<TerminalImageCrop>,
}

impl TerminalImagePlacement {
    /// Stable identity assigned by the retained parser.
    pub fn placement_key(&self) -> ImagePlacementKey {
        ImagePlacementKey {
            source: self.image.source_key,
            placement: self.image.placement_identity,
        }
    }
}

/// A source-pixel sub-rectangle of a transmitted image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TerminalImageCrop {
    /// Left edge in source pixels.
    pub x: u32,
    /// Top edge in source pixels.
    pub y: u32,
    /// Width in source pixels.
    pub width: u32,
    /// Height in source pixels.
    pub height: u32,
}

/// Map the visible cells of a placement back onto the source pixels they show.
pub(crate) fn crop_for_visible_cells(
    source: TerminalImageCrop,
    placement_cells: (u32, u32),
    visible_cells: (u32, u32, u32, u32),
) -> Option<TerminalImageCrop> {
    let (cols, rows) = placement_cells;
    let (skip_x, skip_y, keep_w, keep_h) = visible_cells;
    if source.width == 0 || source.height == 0 || cols == 0 || rows == 0 {
        return None;
    }

    let x = source.x + skip_x * source.width / cols;
    let y = source.y + skip_y * source.height / rows;
    // Round up, so a partly covered cell still gets pixels rather than a seam.
    let width = (keep_w * source.width)
        .div_ceil(cols)
        .min(source.x + source.width - x);
    let height = (keep_h * source.height)
        .div_ceil(rows)
        .min(source.y + source.height - y);

    (width > 0 && height > 0).then_some(TerminalImageCrop {
        x,
        y,
        width,
        height,
    })
}

// ─── Wire scanning ───────────────────────────────────────────────────────────

/// A piece of a byte stream, split around the graphics commands in it.
#[derive(Debug)]
pub(super) enum GraphicsSegment {
    /// `bytes[range]` of the scanned chunk, to be handed to the VT parser unchanged.
    Text(Range<usize>),
    /// A lone `ESC` held back from the previous chunk that did not start a graphics command.
    ///
    /// Carried separately because it belongs to a slice the caller no longer has.
    HeldEscape,
    /// The ESC of an APC can end a preceding OSC even when the APC is discarded.
    ApcStart,
    /// A complete, well-formed graphics command. Boxed to keep the enum small.
    Command(Box<GraphicsCommand>),
    /// Lossless ordered APC bytes, emitted only when output transaction recording is enabled.
    Wire(Vec<u8>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ScanState {
    /// Outside any escape sequence.
    #[default]
    Ground,
    /// Saw `ESC`, waiting to find out whether `_` follows.
    Escape,
    /// Inside `APC …`, accumulating.
    Apc,
    /// Inside `APC …`, saw `ESC`, waiting for the `\` that ends it.
    ApcEscape,
}

/// Splits a PTY byte stream into VT bytes and Kitty graphics commands.
///
/// Every `APC` sequence is swallowed, not just the graphics ones: the VT parser discards `APC`
/// bodies wholesale, so removing them from its input cannot change the grid, and it saves this
/// scanner from having to reproduce the parser's string-state rules byte for byte.
#[derive(Clone, Debug)]
pub(super) struct GraphicsScanner {
    state: ScanState,
    /// Body of the `APC` being accumulated, without the `ESC _` introducer.
    apc: Vec<u8>,
    /// Set once the body passed [`MAX_APC_BYTES`] and is being discarded.
    overflowed: bool,
    decode_payload: bool,
    decode_continuation_payload: bool,
    record_output: bool,
    wire: Vec<u8>,
    wire_ordered: bool,
    held_escape_forwarded: bool,
}

impl Default for GraphicsScanner {
    fn default() -> Self {
        Self {
            state: ScanState::default(),
            apc: Vec::new(),
            overflowed: false,
            decode_payload: true,
            decode_continuation_payload: false,
            record_output: false,
            wire: Vec::new(),
            wire_ordered: false,
            held_escape_forwarded: false,
        }
    }
}

impl GraphicsScanner {
    pub(super) fn set_record_output(&mut self, enabled: bool) {
        self.record_output = enabled;
        self.wire.clear();
        self.wire_ordered = self.state != ScanState::Ground;
    }

    pub(super) fn holds_escape(&self) -> bool {
        self.state == ScanState::Escape
    }

    pub(super) fn apc_pending(&self) -> bool {
        matches!(self.state, ScanState::Apc | ScanState::ApcEscape)
    }

    pub(super) fn output_pending(&self) -> bool {
        self.state != ScanState::Ground
    }

    /// Force pending bytes ordered before an external resize/reset/exit barrier. Parsing remains
    /// in flight, so later continuation bytes cannot become an independent replacement.
    pub(super) fn flush_pending_wire(&mut self) -> Vec<u8> {
        self.wire_ordered = true;
        if self.record_output && self.state == ScanState::Escape && !self.held_escape_forwarded {
            self.held_escape_forwarded = true;
            vec![0x1b]
        } else {
            std::mem::take(&mut self.wire)
        }
    }

    // Bound additional transaction buffering. Large APCs remain exact ordered fragments while
    // the existing command parser continues with its own established payload limit.
    fn record_wire(&mut self, byte: u8, out: &mut Vec<GraphicsSegment>) {
        if !self.record_output {
            return;
        }
        self.wire.push(byte);
        if self.wire.len() >= 1024 * 1024 {
            self.wire_ordered = true;
            out.push(GraphicsSegment::Wire(std::mem::take(&mut self.wire)));
        }
    }

    fn finish_ordered_wire(&mut self, out: &mut Vec<GraphicsSegment>) {
        if !self.wire.is_empty() {
            out.push(GraphicsSegment::Wire(std::mem::take(&mut self.wire)));
        }
    }

    pub(super) fn set_decode_payload(&mut self, enabled: bool) {
        self.decode_payload = enabled;
        self.reset();
    }

    /// Whether `bytes` can go to the VT parser whole, with no splitting and no allocation.
    ///
    /// The overwhelmingly common case for a terminal is a chunk with no graphics in it at all, so
    /// it is worth one linear scan to keep [`scan`](Self::scan)'s bookkeeping off that path.
    ///
    /// A chunk ending on a bare `ESC` is never plain: the `_` that would make it a graphics
    /// introducer is in the next chunk, and taking this path would leave the scanner unaware.
    pub(super) fn is_plain(&self, bytes: &[u8]) -> bool {
        static INTRODUCER: std::sync::LazyLock<memchr::memmem::Finder<'static>> =
            std::sync::LazyLock::new(|| memchr::memmem::Finder::new(b"\x1b_"));
        self.state == ScanState::Ground
            && bytes.last() != Some(&0x1b)
            && INTRODUCER.find(bytes).is_none()
    }

    /// Split `bytes`, in order.
    ///
    /// Ranges in [`GraphicsSegment::Text`] index `bytes`; whatever is needed to finish a command
    /// straddling the chunk boundary stays in `self`.
    pub(super) fn scan(&mut self, bytes: &[u8]) -> Vec<GraphicsSegment> {
        self.scan_prefix(bytes, false).0
    }

    pub(super) fn scan_media_prefix(&mut self, bytes: &[u8]) -> (Vec<GraphicsSegment>, usize) {
        self.scan_prefix(bytes, true)
    }

    fn scan_prefix(&mut self, bytes: &[u8], stop_at_media: bool) -> (Vec<GraphicsSegment>, usize) {
        let mut out = Vec::new();
        let mut text_start = 0;
        let mut idx = 0;
        while idx < bytes.len() {
            let byte = bytes[idx];
            match self.state {
                ScanState::Ground => self.scan_ground(bytes, &mut idx, &mut text_start, &mut out),
                ScanState::Escape => self.scan_escape(byte, &mut idx, &mut text_start, &mut out),
                ScanState::Apc => {
                    // A transmission body is megabytes of base64 with no byte the state machine
                    // reacts to; take each such run whole.
                    let run = apc_run(&bytes[idx..]);
                    if run > 0 {
                        self.extend_apc(&bytes[idx..idx + run], &mut out);
                        idx += run;
                    } else {
                        self.scan_apc_byte(byte, &mut out);
                        idx += 1;
                    }
                    text_start = idx;
                }
                ScanState::ApcEscape => {
                    if self.scan_apc_escape(byte, &mut idx, &mut text_start, &mut out)
                        && stop_at_media
                    {
                        return (out, idx);
                    }
                }
            }
        }
        if self.state == ScanState::Ground && text_start < bytes.len() {
            out.push(GraphicsSegment::Text(text_start..bytes.len()));
        }
        (out, bytes.len())
    }

    fn scan_ground(
        &mut self,
        bytes: &[u8],
        idx: &mut usize,
        text_start: &mut usize,
        out: &mut Vec<GraphicsSegment>,
    ) {
        // Preserve contiguous VT runs. Only APC or an unresolved
        // trailing escape needs to split a text segment.
        if bytes[*idx] == 0x1b && bytes.get(*idx + 1).is_none_or(|&b| b == b'_') {
            if *text_start < *idx {
                out.push(GraphicsSegment::Text(*text_start..*idx));
            }
            *text_start = *idx;
            self.state = ScanState::Escape;
        }
        *idx += 1;
    }

    fn scan_escape(
        &mut self,
        byte: u8,
        idx: &mut usize,
        text_start: &mut usize,
        out: &mut Vec<GraphicsSegment>,
    ) {
        if byte == b'_' {
            out.push(GraphicsSegment::ApcStart);
            self.state = ScanState::Apc;
            self.apc.clear();
            self.overflowed = false;
            self.wire_ordered = self.held_escape_forwarded;
            if self.record_output {
                self.wire = if self.held_escape_forwarded {
                    b"_".to_vec()
                } else {
                    b"\x1b_".to_vec()
                };
            }
            self.held_escape_forwarded = false;
            *idx += 1;
            *text_start = *idx;
        } else {
            self.state = ScanState::Ground;
            if *text_start == *idx && !self.held_escape_forwarded {
                out.push(GraphicsSegment::HeldEscape);
            }
            self.held_escape_forwarded = false;
            // Re-read in Ground, so ESC ESC begins a fresh sequence.
        }
    }

    fn scan_apc_escape(
        &mut self,
        byte: u8,
        idx: &mut usize,
        text_start: &mut usize,
        out: &mut Vec<GraphicsSegment>,
    ) -> bool {
        if byte == b'\\' {
            self.record_wire(byte, out);
            self.finish_apc(out);
            self.state = ScanState::Ground;
            *idx += 1;
            *text_start = *idx;
            matches!(out.last(), Some(GraphicsSegment::Command(command)) if command.needs_media())
        } else {
            self.finish_ordered_wire(out);
            self.apc.clear();
            self.overflowed = false;
            self.state = ScanState::Ground;
            *text_start = *idx;
            false
        }
    }

    fn scan_apc_byte(&mut self, byte: u8, out: &mut Vec<GraphicsSegment>) {
        self.record_wire(byte, out);
        match byte {
            0x1b => self.state = ScanState::ApcEscape,
            // Some emitters end a string with BEL. Protocol payloads are base64 and
            // never contain one, so accepting it costs nothing.
            0x07 => {
                self.finish_apc(out);
                self.state = ScanState::Ground;
            }
            // CAN / SUB abort a string in flight.
            0x18 | 0x1a => {
                self.finish_ordered_wire(out);
                self.apc.clear();
                self.overflowed = false;
                self.state = ScanState::Ground;
            }
            _ => self.push_apc(byte),
        }
    }

    fn push_apc(&mut self, byte: u8) {
        if self.overflowed {
            return;
        }
        if self.apc.len() >= MAX_APC_BYTES {
            self.apc.clear();
            self.overflowed = true;
            return;
        }
        self.apc.push(byte);
    }

    /// [`Self::scan_apc_byte`] for a run of ordinary body bytes, with the same body limit and
    /// wire chunking.
    fn extend_apc(&mut self, run: &[u8], out: &mut Vec<GraphicsSegment>) {
        if self.record_output {
            let mut rest = run;
            while !rest.is_empty() {
                let room = (1024 * 1024 - self.wire.len()).min(rest.len());
                self.wire.extend_from_slice(&rest[..room]);
                rest = &rest[room..];
                if self.wire.len() >= 1024 * 1024 {
                    self.wire_ordered = true;
                    out.push(GraphicsSegment::Wire(std::mem::take(&mut self.wire)));
                }
            }
        }
        if self.overflowed {
            return;
        }
        if self.apc.len() + run.len() > MAX_APC_BYTES {
            self.apc.clear();
            self.overflowed = true;
            return;
        }
        self.apc.extend_from_slice(run);
    }

    fn finish_apc(&mut self, out: &mut Vec<GraphicsSegment>) {
        let body = std::mem::take(&mut self.apc);
        let overflowed = std::mem::take(&mut self.overflowed);
        if overflowed {
            self.finish_ordered_wire(out);
            return;
        }
        // Any other `APC` application command; the VT parser ignores those as well.
        let Some(rest) = body.strip_prefix(b"G") else {
            self.finish_ordered_wire(out);
            return;
        };
        if let Some(mut command) = GraphicsCommand::parse(
            rest,
            self.decode_payload || self.decode_continuation_payload,
        ) {
            self.decode_continuation_payload = command.more
                && (self.decode_payload
                    || self.decode_continuation_payload
                    || command.format == 100
                    || matches!(command.action, GraphicsAction::Query));
            if self.record_output && !self.wire_ordered {
                command.wire = Some(std::mem::take(&mut self.wire));
            } else {
                self.finish_ordered_wire(out);
            }
            out.push(GraphicsSegment::Command(Box::new(command)));
        } else {
            self.finish_ordered_wire(out);
        }
    }

    /// Drop any sequence in flight, for a hard reset of the screen.
    pub(super) fn reset(&mut self) {
        self.state = ScanState::Ground;
        self.apc.clear();
        self.overflowed = false;
        self.decode_continuation_payload = false;
        self.wire.clear();
        self.wire_ordered = false;
        self.held_escape_forwarded = false;
    }
}

/// Length of the prefix of an `APC` body holding none of the bytes [`GraphicsScanner`] acts on
/// there: `ESC`, `BEL`, `CAN` and `SUB`.
fn apc_run(bytes: &[u8]) -> usize {
    let end = memchr::memchr3(0x1b, 0x07, 0x18, bytes).unwrap_or(bytes.len());
    memchr::memchr(0x1a, &bytes[..end]).unwrap_or(end)
}

// ─── Command model ───────────────────────────────────────────────────────────

/// What a command asks for (`a=`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum GraphicsAction {
    /// `a=t` - store without showing.
    #[default]
    Transmit,
    /// `a=T` - store and place at the cursor.
    TransmitAndDisplay,
    /// `a=p` - place an already-stored image.
    Display,
    /// `a=d` - delete images and/or placements.
    Delete,
    /// `a=q` - capability probe.
    Query,
    /// `a=f` - frame data. Only editing the root frame (`r=1`) is supported: that rewrites part of
    /// an image's pixels in place, which is what a relay sends instead of a whole frame.
    Frame,
    /// `a=a`, `a=c` - animation, which this implementation does not do.
    Animate,
}

impl GraphicsAction {
    /// Whether this stores an image.
    fn transmits(self) -> bool {
        matches!(self, Self::Transmit | Self::TransmitAndDisplay)
    }

    /// Whether this carries image data, and so can be one chunk of an `m=1` run.
    fn carries_data(self) -> bool {
        self.transmits() || self == Self::Frame
    }
}

/// The effect of one graphics command on the images a synchronized frame owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrameOp {
    /// A complete transmission under an explicit id. Retransmission retires every placement the
    /// image had, so the image's whole state afterwards comes from this command; `places` adds
    /// one placement at the cursor without moving it.
    Replace { id: u32, places: bool },
    /// `a=d,d=I` by id: the image and its data are gone whatever existed before.
    Remove { id: u32 },
    /// `a=d,d=i` by id: drops placements and keeps the data, so the result depends on the past.
    Unplace { id: u32 },
}

/// A parsed `APC _G` command.
#[derive(Clone, Debug)]
pub(super) struct GraphicsCommand {
    action: GraphicsAction,
    medium: GraphicsMedium,
    /// `f=` - 24 (RGB), 32 (RGBA), or 100 (PNG).
    format: u32,
    /// `s=` / `v=` - pixel dimensions, required by the raw formats.
    width: u32,
    height: u32,
    /// `i=` - client-assigned image id.
    id: u32,
    /// `I=` - client-assigned image number, mapped to an id on transmit.
    number: u32,
    /// `p=` - placement id.
    placement: u32,
    /// `m=1` - more chunks follow.
    more: bool,
    /// `o=z` - payload is zlib-compressed.
    compressed: bool,
    /// `x` / `y` / `w` / `h` - source rectangle to display.
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
    /// `X` / `Y` - displacement within the cursor cell, in pixels.
    pixel_x: u32,
    pixel_y: u32,
    /// `c` / `r` - explicit cell size of the placement.
    cols: u32,
    rows: u32,
    /// `z=` - stacking order against the text layer.
    z: i32,
    /// `C=1` - leave the cursor where it is.
    no_cursor_move: bool,
    /// `U=1` - a virtual placement, shown wherever placeholder cells name it rather than here.
    virtual_placement: bool,
    /// `d=` - what a delete applies to.
    delete: u8,
    /// `q=` - 1 suppresses success reports, 2 suppresses failures too.
    quiet: u32,
    /// `O=` - where in an out-of-band source the pixels start.
    source_offset: u64,
    /// `S=` - how much of an out-of-band source to read; 0 means to the end.
    source_size: usize,
    /// Payload with the base64 already undone. For an out-of-band medium this names the source
    /// rather than holding the pixels, until [`TerminalGraphics::resolve_medium`] swaps it for
    /// what the source held.
    payload: Vec<u8>,
    payload_len: usize,
    /// The payload is not base64. The keys still parsed, so the command can be answered with an
    /// error instead of vanishing, but it must not be acted on.
    malformed: bool,
    wire: Option<Vec<u8>>,
    coalescing_safe: bool,
    prepared: Option<Box<PreparedGraphicsMedia>>,
    /// Every key is one a by-id delete inside a synchronized frame may carry, each at most once.
    delete_safe: bool,
}

type FilePixels = crate::backend::file_frame::FilePixels;

/// The pixels downstream readers hold for one image, so a relay can send only what a replacement
/// changes. Cheap to take: it shares the stored image's buffers.
#[derive(Clone)]
pub(super) struct RelayBase {
    id: u32,
    format: u32,
    width: u32,
    height: u32,
    source: ImageSource,
}

impl std::fmt::Debug for RelayBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayBase")
            .field("id", &self.id)
            .field("format", &self.format)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl RelayBase {
    /// The raw pixels, in the layout `format` names.
    fn pixels(&self) -> Option<Cow<'_, [u8]>> {
        let decoded = match &self.source {
            ImageSource::File { input, decoded } => match decoded.get() {
                Some(decoded) => decoded.as_ref(),
                None => return input.read().ok().map(Cow::Owned),
            },
            ImageSource::Decoded(decoded) => Some(decoded),
            ImageSource::Deferred { input, decoded } => decoded
                .get_or_init(|| decode_deferred(input).map(Arc::new))
                .as_ref(),
        }?;
        match (self.format, decoded.as_ref()) {
            (32, DynamicImage::ImageRgba8(_)) | (24, DynamicImage::ImageRgb8(_)) => {
                Some(Cow::Borrowed(decoded.as_bytes()))
            }
            _ => None,
        }
    }
}

/// Where a screen keeps raw pixels as immutable files rather than heap buffers, handed to
/// preparation off the screen's thread.
#[derive(Clone, Debug)]
pub(super) struct MediaFiles {
    pool: Arc<crate::backend::file_frame::SnapshotPool>,
    budget: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PreparedGraphicsMedia {
    payload: Vec<u8>,
    decoded: Option<Arc<DynamicImage>>,
    /// Raw pixels kept in an immutable snapshot instead of `decoded`.
    file: Option<Arc<FilePixels>>,
    error: Option<&'static str>,
    wire: Option<Vec<u8>>,
    /// The relay policy `wire` was built for.
    wire_relay: Option<super::graphics_media::GraphicsRelayPolicy>,
    /// A later replacement in the same input took this command's place. See
    /// [`GraphicsCommand::supersede`].
    superseded: bool,
    /// `wire` edits the image readers already hold. See [`GraphicsCommand::relays_edit`].
    edit: bool,
}

impl PreparedGraphicsMedia {
    fn relay_bytes(&self) -> io::Result<Cow<'_, [u8]>> {
        if !self.payload.is_empty() {
            return Ok(Cow::Borrowed(&self.payload));
        }
        if let Some(file) = &self.file {
            return file.read().map(Cow::Owned);
        }
        Ok(Cow::Borrowed(
            self.decoded.as_ref().map_or(&[], |image| image.as_bytes()),
        ))
    }

    /// The snapshot a recorded `t=f` reference names, which must outlive that output's readers.
    fn relayed_file(&self) -> Option<&Arc<FilePixels>> {
        (self.wire_relay == Some(super::graphics_media::GraphicsRelayPolicy::NamedAsFiles))
            .then_some(self.file.as_ref())
            .flatten()
    }
}

impl GraphicsCommand {
    pub(super) fn output_file(&self) -> Option<super::output::TerminalImmutableFile> {
        self.prepared
            .as_ref()?
            .relayed_file()
            .map(|file| super::output::TerminalImmutableFile::export(Arc::clone(file)))
    }

    pub(super) fn import_file(
        &mut self,
        file: super::output::TerminalImmutableFile,
    ) -> io::Result<()> {
        if self.medium != GraphicsMedium::File
            || self.raw_file_len(usize::MAX) != Some(file.byte_len())
            || self.source_offset != 0
            || self.format != file.format()
            || self.malformed
            || self.more
        {
            return Err(io::Error::other(
                "immutable resource does not match its command",
            ));
        }
        self.prepared = Some(Box::new(PreparedGraphicsMedia {
            file: Some(file.0),
            ..Default::default()
        }));
        Ok(())
    }

    pub(super) fn medium(&self) -> GraphicsMedium {
        self.medium
    }

    pub(super) fn needs_media(&self) -> bool {
        self.medium.is_out_of_band()
            && (self.action.transmits() || self.action == GraphicsAction::Query)
    }

    /// Acquire this command's source and build what readers receive in its place. `base` is what
    /// they hold for the image this replaces, when they may be sent only the change.
    pub(super) fn prepare_media(
        &mut self,
        policy: GraphicsMediaPolicy,
        relay: super::graphics_media::GraphicsRelayPolicy,
        recording: bool,
        files: Option<&MediaFiles>,
        base: Option<&RelayBase>,
    ) {
        if !self.needs_media() || self.is_superseded() {
            return;
        }
        let mut prepared = match self.prepared.take() {
            Some(prepared) => *prepared,
            None => match self.prepare_media_contents(policy, files) {
                Ok(prepared) => prepared,
                Err(error) => PreparedGraphicsMedia {
                    error: Some(error),
                    ..Default::default()
                },
            },
        };
        if recording && relay.relays(self.medium) {
            // Never hand a downstream reader a consuming name, including failed probes or reads.
            // The authoritative screen still sends errors to the child.
            if prepared.wire.is_none() || prepared.wire_relay != Some(relay) {
                let (wire, edit) = self.relay_wire(&prepared, relay, base);
                prepared.wire = Some(wire);
                prepared.wire_relay = Some(relay);
                prepared.edit = edit;
            }
        } else {
            prepared.wire = None;
            prepared.wire_relay = None;
            prepared.edit = false;
        }
        self.prepared = Some(Box::new(prepared));
    }

    /// Whether this command's relayed output edits the image readers already hold instead of
    /// replacing it, so it depends on everything before it.
    pub(super) fn relays_edit(&self) -> bool {
        self.prepared.as_ref().is_some_and(|prepared| prepared.edit)
    }

    /// What downstream readers receive in place of this command's source reference.
    /// Returns the bytes, and whether they are an edit of `base` rather than a whole image.
    fn relay_wire(
        &self,
        prepared: &PreparedGraphicsMedia,
        relay: GraphicsRelayPolicy,
        base: Option<&RelayBase>,
    ) -> (Vec<u8>, bool) {
        // Local re-readable sources without an eligible raw snapshot keep the producer's
        // representation. Consuming references must always be rewritten, including failures.
        if relay == GraphicsRelayPolicy::NamedAsFiles
            && self.medium == GraphicsMedium::File
            && prepared.file.is_none()
        {
            return (self.wire.clone().unwrap_or_default(), false);
        }
        let (None, Some(wire)) = (prepared.error, self.wire.as_deref()) else {
            return (Vec::new(), false);
        };
        if relay == GraphicsRelayPolicy::NamedAsFiles
            && let Some(file) = &prepared.file
        {
            file.expose();
            return (file_transmission(wire, file.path()), false);
        }
        let Ok(data) = prepared.relay_bytes() else {
            return (Vec::new(), false);
        };
        if relay == GraphicsRelayPolicy::AllWithEdits
            && let Some(base) = base.filter(|base| self.may_relay_as_edit_of(base))
            && let Some(old) = base.pixels()
            && let Some(edit) = super::relay_edit::edit_transmission(
                wire,
                self.action == GraphicsAction::TransmitAndDisplay,
                base.id,
                base.format,
                base.width,
                &old,
                &data,
            )
        {
            return (edit, true);
        }
        (inline_transmission(wire, &data), false)
    }

    /// Whether readers holding `base` reach the same state from edits of it as from this
    /// transmission: a whole replacement of that image with pixels of the same size and layout.
    fn may_relay_as_edit_of(&self, base: &RelayBase) -> bool {
        self.replaces_whole_image()
            && self.id == base.id
            && self.format == base.format
            && matches!(self.format, 24 | 32)
            && !self.compressed
            && (self.width, self.height) == (base.width, base.height)
    }

    /// Byte length of this command's raw pixels, when they can be kept as an immutable file.
    /// The exact length is checked on acquisition, so such pixels always decode.
    fn raw_file_len(&self, budget: usize) -> Option<usize> {
        let channels = match self.format {
            24 => 3usize,
            32 => 4usize,
            _ => return None,
        };
        if !self.action.transmits()
            || self.compressed
            || self.width == 0
            || self.height == 0
            || self.width > MAX_IMAGE_DIMENSION
            || self.height > MAX_IMAGE_DIMENSION
        {
            return None;
        }
        let bytes = (self.width as usize)
            .checked_mul(self.height as usize)?
            .checked_mul(channels)?;
        (bytes <= MAX_TRANSMIT_BYTES
            && bytes <= budget
            && (self.source_size == 0 || self.source_size == bytes))
            .then_some(bytes)
    }

    fn prepare_media_contents(
        &self,
        policy: GraphicsMediaPolicy,
        files: Option<&MediaFiles>,
    ) -> Result<PreparedGraphicsMedia, &'static str> {
        if self.malformed {
            return Err("EINVAL:payload is not base64");
        }
        if !policy.allows(self.medium) {
            return Err("ENOTSUPP:file transmission");
        }
        let file_len = files.and_then(|files| Some((files, self.raw_file_len(files.budget)?)));
        // A re-readable file is copied straight into a snapshot. Any failure, including a length
        // mismatch, takes the ordinary path below so the sender gets the ordinary answer.
        if let Some((files, bytes)) = file_len
            && self.medium == GraphicsMedium::File
            && self.source_offset == 0
            && let Ok(path) = graphics_media::decode_path(&self.payload)
            && let Ok(file) = files.pool.snapshot(&path, bytes, self.format)
        {
            return Ok(PreparedGraphicsMedia {
                file: Some(Arc::new(file)),
                ..Default::default()
            });
        }
        // A consumed source cannot be read twice, so its snapshot is reserved before it is opened
        // and filled straight from it. A window of another length is read into memory instead,
        // which reports the mismatch exactly as before.
        let writer = file_len.and_then(|(files, bytes)| files.pool.writer(bytes).ok());
        let acquired = graphics_media::acquire(
            self.medium,
            &self.payload,
            self.source_offset,
            self.source_size,
            MAX_TRANSMIT_BYTES,
            |window| {
                let expected = file_len.map(|(_, bytes)| bytes);
                match (window, writer) {
                    (graphics_media::Window::Stream(mut reader, len), Some(mut writer))
                        if Some(len) == expected =>
                    {
                        writer
                            .copy_from(&mut reader)
                            .map_err(|_| "EIO:cannot read source")?;
                        Ok(Ok(writer.finish(self.format)))
                    }
                    (window, writer) => {
                        let data = window.into_bytes()?;
                        // Darwin shared memory is already copied out; keep it in the file too.
                        if let Some(mut writer) = writer
                            && Some(data.len()) == expected
                            && writer.copy_from(&mut &data[..]).is_ok()
                        {
                            return Ok(Ok(writer.finish(self.format)));
                        }
                        Ok(Err(data))
                    }
                }
            },
        )?;
        let payload = match acquired {
            Ok(file) => {
                return Ok(PreparedGraphicsMedia {
                    file: Some(Arc::new(file)),
                    ..Default::default()
                });
            }
            Err(payload) => payload,
        };
        // Raw pixels become the decoded image without a second pixel allocation. Keeping the
        // owned image here also prevents a later replay/attach from decoding on the caller thread.
        // Encoded PNG/zlib bytes stay available for relay-policy changes without reopening sources.
        let (payload, decoded) = if matches!(self.format, 24 | 32) && !self.compressed {
            (Vec::new(), Arc::new(decode_payload(self, payload)?))
        } else {
            let decoded = Arc::new(decode_payload(self, payload.clone())?);
            (payload, decoded)
        };
        Ok(PreparedGraphicsMedia {
            payload,
            decoded: Some(decoded),
            ..Default::default()
        })
    }

    pub(super) fn adopt_preparation(&mut self, other: Self) {
        self.prepared = other.prepared;
    }

    pub(super) fn take_prepared_wire(&mut self) -> Option<Vec<u8>> {
        self.prepared.as_mut()?.wire.take()
    }
}

impl Default for GraphicsCommand {
    fn default() -> Self {
        Self {
            action: GraphicsAction::default(),
            medium: GraphicsMedium::default(),
            format: 32,
            width: 0,
            height: 0,
            id: 0,
            number: 0,
            placement: 0,
            more: false,
            compressed: false,
            src_x: 0,
            src_y: 0,
            src_w: 0,
            src_h: 0,
            cols: 0,
            rows: 0,
            pixel_x: 0,
            pixel_y: 0,
            z: 0,
            no_cursor_move: false,
            virtual_placement: false,
            delete: b'a',
            quiet: 0,
            source_offset: 0,
            source_size: 0,
            payload: Vec::new(),
            payload_len: 0,
            malformed: false,
            wire: None,
            coalescing_safe: true,
            prepared: None,
            delete_safe: true,
        }
    }
}

impl GraphicsCommand {
    fn parse(body: &[u8], decode_payload: bool) -> Option<Self> {
        let (control, payload) = match body.iter().position(|byte| *byte == b';') {
            Some(at) => (&body[..at], &body[at + 1..]),
            None => (body, &body[body.len()..]),
        };

        let mut command = Self::default();
        let mut seen = 0u128;
        for pair in control.split(|byte| *byte == b',') {
            let mut halves = pair.splitn(2, |byte| *byte == b'=');
            let ([key], Some(value)) = (halves.next()?, halves.next()) else {
                command.coalescing_safe = false;
                command.delete_safe = false;
                continue;
            };
            let bit = 1u128.checked_shl(u32::from(*key)).unwrap_or(0);
            let repeated = bit == 0 || seen & bit != 0;
            seen |= bit;
            command.coalescing_safe &= !repeated && Self::safe_pair(*key, value);
            command.delete_safe &= !repeated && Self::delete_pair(*key, value);
            command.apply_key(*key, value);
        }
        // Only direct data is chunked. Kitty ignores `m=1` on a named medium and loads it whole,
        // and mpv's shared-memory output sends exactly that.
        if command.medium.is_out_of_band() {
            command.more = false;
        }

        // An out-of-band payload is a name, not pixels, and it is short: decode it even on a
        // screen that skips payloads, because the name is the only part that has to be understood
        // before the pixels are fetched.
        let must_decode = decode_payload
            || matches!(command.action, GraphicsAction::Query)
            || command.medium.is_out_of_band()
            || command.format == 100;
        // A payload that does not decode makes the whole command malformed rather than empty:
        // acting on half an image would draw garbage.
        if must_decode {
            match PAYLOAD_BASE64.decode(payload) {
                Ok(decoded) => {
                    command.payload_len = decoded.len();
                    command.payload = decoded;
                }
                Err(_) => command.malformed = true,
            }
        } else {
            match base64_decoded_len(payload) {
                Some(len) => command.payload_len = len,
                None => command.malformed = true,
            }
        }
        Some(command)
    }

    fn safe_pair(key: u8, value: &[u8]) -> bool {
        match key {
            b'a' => matches!(value, b"t" | b"T"),
            b't' => matches!(value, b"d" | b"f" | b"t" | b"s"),
            b'o' => value == b"z",
            b'z' => std::str::from_utf8(value).is_ok_and(|value| value.parse::<i32>().is_ok()),
            b'f' => matches!(value, b"24" | b"32" | b"100"),
            b'm' | b'C' => matches!(value, b"0" | b"1"),
            b'q' => matches!(value, b"0" | b"1" | b"2"),
            b'O' => std::str::from_utf8(value).is_ok_and(|value| value.parse::<u64>().is_ok()),
            b'S' => std::str::from_utf8(value).is_ok_and(|value| value.parse::<usize>().is_ok()),
            b's' | b'v' | b'i' | b'p' | b'X' | b'Y' | b'c' | b'r' => {
                std::str::from_utf8(value).is_ok_and(|value| value.parse::<u32>().is_ok())
            }
            _ => false,
        }
    }

    fn delete_pair(key: u8, value: &[u8]) -> bool {
        match key {
            b'a' => value == b"d",
            b'd' => matches!(value, b"i" | b"I"),
            b'q' => matches!(value, b"0" | b"1" | b"2"),
            b'i' | b'p' => {
                std::str::from_utf8(value).is_ok_and(|value| value.parse::<u32>().is_ok())
            }
            _ => false,
        }
    }

    /// What this command does to the state a synchronized frame owns, when that is provable from
    /// its keys alone. `None` means it reads or changes state the frame cannot account for.
    pub(super) fn frame_op(&self, relay: GraphicsRelayPolicy) -> Option<FrameOp> {
        if self.independent_candidate(relay) {
            return Some(FrameOp::Replace {
                id: self.id,
                places: self.action == GraphicsAction::TransmitAndDisplay,
            });
        }
        if self.action != GraphicsAction::Delete
            || !self.delete_safe
            || self.malformed
            || self.id == 0
            || self.quiet != 2
        {
            return None;
        }
        match (self.delete, self.placement) {
            (b'I', 0) => Some(FrameOp::Remove { id: self.id }),
            (b'i', _) => Some(FrameOp::Unplace { id: self.id }),
            // Freeing data with a placement selector depends on which placements remain.
            _ => None,
        }
    }

    pub(super) fn transmitted_id(&self) -> Option<u32> {
        (self.action.transmits() && self.id != 0).then_some(self.id)
    }

    /// Whether recorded output of this command may be dropped for a later replacement of the same
    /// image. A consuming reference may be dropped only once relay has rewritten it, because a
    /// reader skipping the original would leave the source unclaimed.
    pub(super) fn independent_candidate(&self, relay: GraphicsRelayPolicy) -> bool {
        self.streams_whole_frames(relay) && !self.relays_edit()
    }

    /// Whether this replaces its image whole as far as the producer is concerned, whatever
    /// relay records for it. See [`super::output::GraphicsDependency::EditsPrevious`].
    pub(super) fn streams_whole_frames(&self, relay: GraphicsRelayPolicy) -> bool {
        self.replaces_whole_image() && (!self.medium.consumes_source() || relay.relays(self.medium))
    }

    /// A complete, silent transmission under an explicit id that neither moves the cursor nor
    /// depends on the image's past: afterwards the image's whole state comes from this command,
    /// provided it succeeds. See [`FrameOp::Replace`].
    pub(super) fn replaces_whole_image(&self) -> bool {
        self.coalescing_safe
            && !self.malformed
            && !self.more
            && self.id != 0
            && self.number == 0
            && self.quiet == 2
            && !self.virtual_placement
            && self.action.transmits()
            && (self.action == GraphicsAction::Transmit || self.no_cursor_move)
    }

    /// Format and pixel dimensions of a raw transmission, which fix what it costs the image
    /// budget once stored. `None` for PNG, whose size only the decoder knows.
    pub(super) fn declared_raw_size(&self) -> Option<(u32, u32, u32)> {
        (matches!(self.format, 24 | 32) && self.width > 0 && self.height > 0).then_some((
            self.format,
            self.width,
            self.height,
        ))
    }

    /// Whether a later replacement in the same input made this command's effect unobservable,
    /// so the parser skips it. Its source has been claimed without being read.
    pub(super) fn is_superseded(&self) -> bool {
        self.prepared
            .as_ref()
            .is_some_and(|prepared| prepared.superseded)
    }

    /// Claim this command's source without reading it, for a replacement that succeeded later in
    /// the same input. Only call this for a command that [`Self::replaces_whole_image`].
    pub(super) fn supersede(&mut self, policy: GraphicsMediaPolicy) {
        if policy.allows(self.medium) && !self.malformed {
            graphics_media::discard(self.medium, &self.payload);
        }
        self.prepared = Some(Box::new(PreparedGraphicsMedia {
            superseded: true,
            ..Default::default()
        }));
    }

    /// Whether preparation acquired this command's pixels.
    pub(super) fn prepared_successfully(&self) -> bool {
        self.prepared
            .as_ref()
            .is_some_and(|prepared| prepared.error.is_none() && !prepared.superseded)
    }

    pub(super) fn wire_bytes(&self) -> Option<&[u8]> {
        self.wire.as_deref()
    }

    pub(super) fn take_wire(&mut self) -> Option<Vec<u8>> {
        self.wire.take()
    }

    fn apply_key(&mut self, key: u8, value: &[u8]) {
        let text = std::str::from_utf8(value).unwrap_or("");
        let first = value.first().copied().unwrap_or(0);
        match key {
            b'a' => {
                self.action = match first {
                    b'T' => GraphicsAction::TransmitAndDisplay,
                    b'p' => GraphicsAction::Display,
                    b'd' => GraphicsAction::Delete,
                    b'q' => GraphicsAction::Query,
                    b'f' => GraphicsAction::Frame,
                    b'a' | b'c' => GraphicsAction::Animate,
                    _ => GraphicsAction::Transmit,
                }
            }
            b't' => self.medium = GraphicsMedium::from_key(first),
            b'O' => self.source_offset = text.parse().unwrap_or(0),
            b'S' => self.source_size = text.parse().unwrap_or(0),
            b'f' => self.format = text.parse().unwrap_or(32),
            b's' => self.width = text.parse().unwrap_or(0),
            b'v' => self.height = text.parse().unwrap_or(0),
            b'i' => self.id = text.parse().unwrap_or(0),
            b'I' => self.number = text.parse().unwrap_or(0),
            b'p' => self.placement = text.parse().unwrap_or(0),
            b'm' => self.more = text.parse().unwrap_or(0) == 1,
            b'o' => self.compressed = first == b'z',
            b'x' => self.src_x = text.parse().unwrap_or(0),
            b'y' => self.src_y = text.parse().unwrap_or(0),
            b'w' => self.src_w = text.parse().unwrap_or(0),
            b'h' => self.src_h = text.parse().unwrap_or(0),
            b'X' => self.pixel_x = text.parse().unwrap_or(0),
            b'Y' => self.pixel_y = text.parse().unwrap_or(0),
            b'c' => self.cols = text.parse().unwrap_or(0),
            b'r' => self.rows = text.parse().unwrap_or(0),
            b'z' => self.z = text.parse().unwrap_or(0),
            b'C' => self.no_cursor_move = text.parse().unwrap_or(0) == 1,
            b'U' => self.virtual_placement = text.parse().unwrap_or(0) == 1,
            b'd' => self.delete = first,
            b'q' => self.quiet = text.parse().unwrap_or(0),
            _ => {}
        }
    }

    /// Whether a report about this command goes back to the child. As in Kitty, only a command that
    /// names its image, by `i=` or `I=`, gets one: a client that sent neither cannot match a reply
    /// to its command, and a shell that never reads replies would get it as typed input.
    fn reports(&self, ok: bool) -> bool {
        if self.id == 0 && self.number == 0 {
            return false;
        }
        match self.quiet {
            0 => true,
            1 => !ok,
            _ => false,
        }
    }
}

/// What `payload` decodes to, in bytes, without decoding it. Padding is optional, as it is for
/// [`PAYLOAD_BASE64`].
fn base64_decoded_len(payload: &[u8]) -> Option<usize> {
    let padding = payload
        .iter()
        .rev()
        .take_while(|byte| **byte == b'=')
        .count();
    let symbols = &payload[..payload.len() - padding];
    if symbols
        .iter()
        .any(|byte| !byte.is_ascii_alphanumeric() && !matches!(*byte, b'+' | b'/'))
    {
        return None;
    }
    // A trailing group of two symbols holds one byte and three hold two; one symbol is only six
    // bits, which is no byte at all. Padding may fill that group out, fully or in part, but never
    // runs past it. The bits of the last symbol that fall past the final byte must be zero: the
    // decoder refuses anything else, and a screen that only counts has to refuse it too.
    let (tail, most_padding, unused_bits) = match symbols.len() % 4 {
        0 => (0, 0, 0u8),
        2 => (1, 2, 0b1111),
        3 => (2, 1, 0b11),
        _ => return None,
    };
    if padding > most_padding {
        return None;
    }
    if let Some(&last) = symbols.last()
        && base64_symbol_value(last) & unused_bits != 0
    {
        return None;
    }
    Some(symbols.len() / 4 * 3 + tail)
}

/// The six bits a symbol of the standard alphabet stands for; the caller has already checked it is
/// one.
fn base64_symbol_value(symbol: u8) -> u8 {
    match symbol {
        b'A'..=b'Z' => symbol - b'A',
        b'a'..=b'z' => symbol - b'a' + 26,
        b'0'..=b'9' => symbol - b'0' + 52,
        b'+' => 62,
        _ => 63,
    }
}

// ─── Unicode placeholders ────────────────────────────────────────────────────

use crate::backend::image_support::kitty::diacritic_value;
pub(crate) use crate::backend::image_support::kitty::{PLACEHOLDER, diacritic};

/// One placeholder cell, as read off the grid.
#[derive(Clone, Copy, Debug)]
pub(super) struct PlaceholderCell {
    pub(super) placement_id: u32,
    /// Viewport row.
    pub(super) row: u16,
    /// Viewport column.
    pub(super) col: u16,
    /// The low 24 bits of the image id, carried by the cell's foreground colour.
    pub(super) id_low: u32,
    /// Image row, when the cell spelled one out.
    pub(super) image_row: Option<u16>,
    /// Image column, when the cell spelled one out.
    pub(super) image_col: Option<u16>,
    /// High byte of the image id, for ids that do not fit in a colour.
    pub(super) id_high: Option<u16>,
}

impl PlaceholderCell {
    /// Read the position marks off a cell's combining characters.
    ///
    /// The protocol lets a cell omit any of them, in which case it continues the cell to its left:
    /// that is what keeps a row of placeholders down to one escape sequence instead of one per
    /// cell, and it is why these are resolved in a left-to-right pass rather than per cell.
    pub(super) fn new(row: u16, col: u16, id_low: u32, marks: &[char]) -> Self {
        let mut values = marks.iter().filter_map(|mark| diacritic_value(*mark));
        Self {
            placement_id: 0,
            row,
            col,
            id_low,
            image_row: values.next(),
            image_col: values.next(),
            id_high: values.next(),
        }
    }
}

/// A resolved run of placeholder cells: one screen row of one image.
#[derive(Clone, Copy, Debug)]
struct PlaceholderRun {
    placement_id: u32,
    image_id: u32,
    /// High byte of the image id, kept so the cells continuing this run can inherit it.
    id_high: u16,
    row: u16,
    col: u16,
    width: u16,
    image_row: u16,
    image_col: u16,
}

/// Resolve placeholder cells into runs, applying the protocol's inheritance rules.
///
/// Everything a cell can leave out is inherited from the cell to its left: its row, its column
/// (which advances by one), and the high byte of the image id. Inheriting the id byte matters as
/// much as the position - ids above 24 bits split across the foreground colour and a third
/// combining mark, and a sender writes that mark on the first cell of a row only. Defaulting it
/// to zero instead of inheriting makes every cell after the first name a *different* image, which
/// looks exactly like an image one column wide.
fn placeholder_runs(cells: &[PlaceholderCell]) -> Vec<PlaceholderRun> {
    let mut runs: Vec<PlaceholderRun> = Vec::new();
    let mut open: Option<PlaceholderRun> = None;

    for cell in cells {
        // Adjacency has to be settled before the id, since the id is what may be inherited.
        let adjacent =
            open.is_some_and(|run| run.row == cell.row && run.col + run.width == cell.col);
        let inherited_high = match (adjacent, open) {
            (true, Some(run)) => run.id_high,
            _ => 0,
        };
        let id_high = cell.id_high.unwrap_or(inherited_high);
        let image_id = (u32::from(id_high) << 24) | (cell.id_low & 0x00ff_ffff);

        let continues = adjacent
            && open.is_some_and(|run| {
                run.image_id == image_id
                    && run.placement_id == cell.placement_id
                    && cell.image_row.is_none_or(|value| value == run.image_row)
                    && cell
                        .image_col
                        .is_none_or(|value| value == run.image_col + run.width)
            });

        if continues {
            if let Some(run) = open.as_mut() {
                run.width += 1;
            }
            continue;
        }

        if let Some(run) = open.take() {
            runs.push(run);
        }
        open = Some(PlaceholderRun {
            placement_id: cell.placement_id,
            image_id,
            id_high,
            row: cell.row,
            col: cell.col,
            width: 1,
            image_row: cell.image_row.unwrap_or(0),
            image_col: cell.image_col.unwrap_or(0),
        });
    }

    runs.extend(open);
    runs
}

/// A rectangle of one image, assembled from the rows of placeholders covering it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlaceholderRect {
    placement_id: u32,
    image_id: u32,
    row: u16,
    col: u16,
    width: u16,
    height: u16,
    image_row: u16,
    image_col: u16,
}

/// Stack runs into rectangles, so a whole image is one placement instead of one per row.
///
/// It matters: each placement is separately cropped and encoded, so leaving a 40-row picture as 40
/// strips would mean 40 encodes and 40 sequences on the wire for what the sender meant as one
/// image. Rows that do not line up stay separate rather than being forced together.
fn merge_placeholder_runs(runs: &[PlaceholderRun]) -> Vec<PlaceholderRect> {
    let mut rects: Vec<PlaceholderRect> = Vec::new();

    for run in runs {
        let stackable = rects.iter_mut().find(|rect| {
            rect.image_id == run.image_id
                && rect.placement_id == run.placement_id
                && rect.col == run.col
                && rect.width == run.width
                && rect.image_col == run.image_col
                && rect.row + rect.height == run.row
                && rect.image_row + rect.height == run.image_row
        });
        if let Some(rect) = stackable {
            rect.height += 1;
            continue;
        }
        rects.push(PlaceholderRect {
            placement_id: run.placement_id,
            image_id: run.image_id,
            row: run.row,
            col: run.col,
            width: run.width,
            height: 1,
            image_row: run.image_row,
            image_col: run.image_col,
        });
    }

    rects
}

// ─── Store ───────────────────────────────────────────────────────────────────

/// What the screen tells the store so a placement lands in the right place.
#[derive(Clone, Copy, Debug)]
pub(super) struct GraphicsContext {
    /// Absolute line the cursor sits on, in the same space as
    /// [`TerminalScreen::total_text_lines`](super::TerminalScreen::total_text_lines).
    pub(super) cursor_line: usize,
    /// Cursor column.
    pub(super) cursor_col: u16,
    /// Absolute line at the top of the live viewport, for screen-addressed deletes.
    pub(super) viewport_top_line: usize,
    /// Whether the alternate screen is active.
    pub(super) alt_screen: bool,
    /// Host cell size, for converting pixels to cells.
    pub(super) cell: TerminalCellSize,
    /// Viewport width in cells.
    pub(super) cols: u16,
    /// Viewport height in cells.
    pub(super) rows: u16,
}

/// What the screen does after the store handled a command.
#[derive(Debug, Default)]
pub(super) struct GraphicsOutcome {
    /// A protocol report to write back to the child.
    pub(super) response: Option<Vec<u8>>,
    /// Cursor movement the placement implies, as `(rows down, columns right)`.
    pub(super) advance: Option<(u16, u16)>,
}

/// A stored image plus the accounting the budget needs.
struct StoredImage {
    image: TerminalImage,
    bytes: usize,
    /// Monotonic tick of the last transmit or placement, for LRU eviction.
    used: u64,
    /// `c`/`r` from the image's virtual placement: the cell box the pixels are to be fitted to.
    ///
    /// The protocol has a sender declare this once and then write placeholder cells naming
    /// positions *within it*, so without it a cell's position says nothing about which pixels it
    /// covers. `None` means no explicit virtual cell box; a declared virtual placement then uses
    /// the cell grid its pixels imply. Without a virtual placement, placeholders display nothing.
    virtual_cells: Option<(u32, u32)>,
    virtual_placement: bool,
}

impl StoredImage {
    fn replay_payload(&self) -> io::Result<(Cow<'_, [u8]>, u32, bool)> {
        Ok(match &self.image.source {
            ImageSource::File { input, .. } => (Cow::Owned(input.read()?), input.format, false),
            ImageSource::Decoded(image) => (Cow::Owned(image.to_rgba8().into_raw()), 32, false),
            ImageSource::Deferred { input, .. } => {
                let payload = input
                    .payload
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(payload) = payload.as_ref() {
                    return Ok((Cow::Owned(payload.clone()), input.format, input.compressed));
                }
                drop(payload);
                let rgba = self
                    .image
                    .pixels()
                    .map_or_else(Vec::new, |pixels| pixels.to_rgba8().into_raw());
                (Cow::Owned(rgba), 32, false)
            }
        })
    }
}

/// A live placement of a stored image.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Placement {
    lifetime: Arc<()>,
    serial: u64,
    image_id: u32,
    placement_id: u32,
    /// Absolute line of the placement's top row, negative once history dropped that row. The rows
    /// above line 0 are gone for good, and no view reaches them.
    line: i64,
    col: u16,
    rows: u16,
    cols: u16,
    z: i32,
    crop: Option<TerminalImageCrop>,
    geometry: ImageGeometry,
    /// Placements made on the alternate screen die with it.
    alt_screen: bool,
}

impl Placement {
    /// Ownership changes on retransmission; only the displayed state governs safe replacement.
    fn same_display(&self, previous: &Self) -> bool {
        (
            self.image_id,
            self.placement_id,
            self.line,
            self.col,
            self.rows,
            self.cols,
            self.z,
            self.crop,
            self.geometry,
            self.alt_screen,
        ) == (
            previous.image_id,
            previous.placement_id,
            previous.line,
            previous.col,
            previous.rows,
            previous.cols,
            previous.z,
            previous.crop,
            previous.geometry,
            previous.alt_screen,
        )
    }

    fn covers_cell(&self, line: usize, col: u16) -> bool {
        self.covers_line(line) && self.covers_column(col)
    }

    fn covers_line(&self, line: usize) -> bool {
        let line = line as i64;
        line >= self.line && line < self.end_line()
    }

    /// The absolute line below the placement's last row.
    fn end_line(&self) -> i64 {
        self.line.saturating_add(i64::from(self.rows))
    }

    /// How many rows history dropped from the top.
    fn lost_rows(&self) -> u16 {
        self.line.min(0).unsigned_abs() as u16
    }

    /// The first line the placement still covers.
    fn first_line(&self) -> usize {
        self.line.max(0) as usize
    }

    /// Move the first remaining row to `line`, which is negative if history dropped that row too.
    /// The lost rows stay lost: below line 0 there is nowhere for them to hide, so there they are
    /// cut off the picture.
    fn move_first_line(&mut self, line: i64, images: &HashMap<u32, (u32, u32)>) {
        if line > 0 && self.lost_rows() > 0 {
            let image = images.get(&self.image_id).copied().unwrap_or_default();
            *self = self.without_lost_rows(image);
        }
        self.line = line.saturating_sub(i64::from(self.lost_rows()));
    }

    /// The same picture as a placement of its remaining rows, for when the lost ones can no
    /// longer hang above line 0. `image` is the size of the stored image.
    ///
    /// The crop is in whole source pixels, so a scaled image can shift by a fraction of one.
    fn without_lost_rows(&self, image: (u32, u32)) -> Self {
        let lost = self.lost_rows();
        let mut placement = self.clone();
        if lost == 0 {
            return placement;
        }
        let ImageGeometry {
            offset,
            size,
            cell,
            requested_cells,
        } = self.geometry;
        let source = self.crop.unwrap_or(TerminalImageCrop {
            x: 0,
            y: 0,
            width: image.0,
            height: image.1,
        });
        let scale = |length: u32, by: u32, of: u32| {
            let scaled = u64::from(length) * u64::from(by) / u64::from(of.max(1));
            u32::try_from(scaled).unwrap_or(u32::MAX)
        };
        let rows = self.rows - lost;
        let cut = (u32::from(lost) * u32::from(cell.1)).saturating_sub(offset.1);
        let source_cut = scale(cut, source.height, size.1).min(source.height.saturating_sub(1));
        let crop = TerminalImageCrop {
            y: source.y + source_cut,
            height: source.height - source_cut,
            ..source
        };
        let mut requested = (requested_cells.0, requested_cells.1.min(u32::from(rows)));
        // One explicit axis sizes the other from the source, which a rounded crop can throw off by
        // a whole cell. State both then.
        if requested.0 != 0 && requested_cells.1 == 0 {
            let height = scale(size.0, crop.height, crop.width);
            if height.div_ceil(u32::from(cell.1)) != u32::from(rows) {
                requested.1 = u32::from(rows);
            }
        } else if requested.1 != 0 && requested_cells.0 == 0 {
            let cells = |width: u32| width.saturating_add(offset.0).div_ceil(u32::from(cell.0));
            let width = scale(u32::from(rows) * u32::from(cell.1), crop.width, crop.height);
            // A picture wider than the pane has no column count that keeps its width.
            let fits = cells(size.0) == u32::from(self.cols);
            if fits && cells(width) != cells(size.0) {
                requested.0 = u32::from(self.cols);
            }
        }
        placement.line = 0;
        placement.rows = rows;
        placement.crop = Some(crop);
        placement.geometry = ImageGeometry {
            offset: (offset.0, 0),
            size: (size.0, size.1 - cut),
            cell,
            requested_cells: requested,
        };
        placement
    }

    fn covers_column(&self, col: u16) -> bool {
        col >= self.col && col < self.col.saturating_add(self.cols)
    }
}

/// Live placements in insertion order, which is also their stacking order within a z plane.
///
/// Per-cell senders place thousands of images, nearly all under new ids. The key index lets such a
/// placement skip the scan for one it would replace; an actual replacement still searches the list.
/// Reads go through the slice; changes that add or remove a placement go through these methods, so
/// the index cannot drift from the list.
#[derive(Default)]
struct PlacementList {
    items: Vec<Placement>,
    keys: std::collections::HashSet<(u32, u32)>,
}

impl PlacementList {
    fn key(placement: &Placement) -> (u32, u32) {
        (placement.image_id, placement.placement_id)
    }

    fn push(&mut self, placement: Placement) {
        self.keys.insert(Self::key(&placement));
        self.items.push(placement);
    }

    /// Removes and returns the placement with these ids, if there is one.
    fn take(&mut self, image_id: u32, placement_id: u32) -> Option<Placement> {
        if !self.keys.remove(&(image_id, placement_id)) {
            return None;
        }
        let index = self.items.iter().position(|placement| {
            placement.image_id == image_id && placement.placement_id == placement_id
        })?;
        Some(self.items.remove(index))
    }

    fn remove(&mut self, index: usize) -> Placement {
        let placement = self.items.remove(index);
        self.keys.remove(&Self::key(&placement));
        placement
    }

    fn clear(&mut self) {
        self.items.clear();
        self.keys.clear();
    }

    fn retain(&mut self, mut keep: impl FnMut(&Placement) -> bool) {
        self.retain_mut(|placement| keep(placement));
    }

    fn retain_mut(&mut self, mut keep: impl FnMut(&mut Placement) -> bool) {
        let keys = &mut self.keys;
        self.items.retain_mut(|placement| {
            let kept = keep(placement);
            if !kept {
                keys.remove(&Self::key(placement));
            }
            kept
        });
    }
}

impl std::ops::Deref for PlacementList {
    type Target = [Placement];

    fn deref(&self) -> &[Placement] {
        &self.items
    }
}

impl std::ops::DerefMut for PlacementList {
    // Callers adjust positions in place; ids never change after a placement is made.
    fn deref_mut(&mut self) -> &mut [Placement] {
        &mut self.items
    }
}

/// A transmission still accumulating `m=1` chunks.
struct PendingTransmit {
    id: u32,
    /// The first chunk's keys, which carry the format and any display request.
    header: GraphicsCommand,
    data: Vec<u8>,
}

impl PendingTransmit {
    /// A later chunk may carry `q=` besides `m=`, and a non-zero one governs the run's reports
    /// from then on, as it does in the reference terminal. `q=0` is what an absent key parses to,
    /// so it leaves the run as it was.
    fn adopt_quiet(&mut self, chunk: &GraphicsCommand) {
        if chunk.quiet != 0 {
            self.header.quiet = chunk.quiet;
        }
    }
}

/// Decoded images and their placements for one [`TerminalScreen`](super::TerminalScreen).
pub(super) struct ReplacementObservation {
    pub(super) source: ImageSourceKey,
    pub(super) revision: ImageSourceRevision,
    placements: Vec<Placement>,
    virtual_cells: Option<(u32, u32)>,
    virtual_placement: bool,
}

impl ReplacementObservation {
    pub(super) fn independently_replaces(&self, previous: &Self) -> bool {
        self.source == previous.source
            && self.revision != previous.revision
            && self.placements.len() == previous.placements.len()
            && self
                .placements
                .iter()
                .zip(&previous.placements)
                .all(|(current, previous)| current.same_display(previous))
            && self.virtual_cells == previous.virtual_cells
            && self.virtual_placement == previous.virtual_placement
    }
}

pub(super) struct PlaceholderViewport {
    pub(super) top: i64,
    pub(super) oldest: i64,
    pub(super) rows: u16,
    pub(super) alternate: bool,
}

#[derive(Default)]
struct PlaceholderLifetimes {
    rows: std::collections::BTreeMap<(bool, i64), HashMap<ImagePlacementKey, Arc<()>>>,
    owners: HashMap<ImagePlacementKey, std::sync::Weak<()>>,
}

pub(super) struct TerminalGraphics {
    placeholder_lifetimes: std::cell::RefCell<PlaceholderLifetimes>,
    alternate_grid_lifetime: u64,
    stream_namespace: u64,
    damage: super::damage::GraphicsDamage,
    images: HashMap<u32, StoredImage>,
    image_dimensions: HashMap<u32, (u32, u32)>,
    /// `I=` image numbers mapped to the ids they were transmitted under.
    numbers: HashMap<u32, u32>,
    placements: PlacementList,
    pending: Option<PendingTransmit>,
    /// A chunked run failed part-way. Its remaining chunks carry only `m=`, so they cannot be told
    /// from a new transmission by their keys: everything up to and including the `m=0` that ends
    /// the run is consumed without a word.
    discarding_run: bool,
    next_auto_id: u32,
    budget: usize,
    used_bytes: usize,
    clock: u64,
    storage_enabled: bool,
    file_storage_enabled: bool,
    file_pool: Arc<crate::backend::file_frame::SnapshotPool>,
    media: GraphicsMediaPolicy,
    /// Counts transmissions that named their pixels rather than carrying them. See
    /// [`TerminalGraphics::named_source_identity`].
    source_serial: u64,
    next_incarnation: u64,
    next_placement: u64,
    composition: Arc<std::sync::Mutex<composite::CompositionCache>>,
    /// Images dropped to stay within budget. Which ones go depends on everything stored, so a
    /// frame that evicted anything cannot claim its effect is independent of earlier output.
    evictions: u64,
    relay: super::graphics_media::GraphicsRelayPolicy,
}

impl Default for TerminalGraphics {
    fn default() -> Self {
        Self {
            placeholder_lifetimes: Default::default(),
            alternate_grid_lifetime: 0,
            stream_namespace: next_stream_namespace(),
            damage: super::damage::GraphicsDamage::None,
            images: HashMap::new(),
            image_dimensions: HashMap::new(),
            numbers: HashMap::new(),
            placements: PlacementList::default(),
            pending: None,
            discarding_run: false,
            next_auto_id: FIRST_AUTO_ID,
            budget: DEFAULT_IMAGE_BUDGET_BYTES,
            used_bytes: 0,
            clock: 0,
            storage_enabled: true,
            file_storage_enabled: false,
            file_pool: Arc::new(crate::backend::file_frame::SnapshotPool::new(
                DEFAULT_IMAGE_BUDGET_BYTES,
            )),
            media: GraphicsMediaPolicy::default(),
            source_serial: 0,
            next_incarnation: 0,
            next_placement: 0,
            composition: Arc::default(),
            evictions: 0,
            relay: super::graphics_media::GraphicsRelayPolicy::default(),
        }
    }
}

impl TerminalGraphics {
    pub(super) fn replacement_observation(&self, id: u32) -> Option<ReplacementObservation> {
        let image = self.images.get(&id)?;
        Some(ReplacementObservation {
            source: image.image.source_key(),
            revision: image.image.source_revision(),
            placements: self
                .placements
                .iter()
                .filter(|placement| placement.image_id == id)
                .cloned()
                .collect(),
            virtual_cells: image.virtual_cells,
            virtual_placement: image.virtual_placement,
        })
    }

    /// What readers of the recorded output hold for image `id`, when a replacement of it may be
    /// relayed as an edit. A virtual placement is excluded because an edit keeps it while a
    /// retransmission would end it.
    pub(super) fn relay_base(&self, id: u32) -> Option<RelayBase> {
        if !self.storage_enabled || self.pending.is_some() {
            return None;
        }
        let stored = self
            .images
            .get(&id)
            .filter(|stored| !stored.virtual_placement)?;
        let format = match &stored.image.source {
            ImageSource::File { input, .. } => input.format,
            ImageSource::Decoded(decoded) => match decoded.as_ref() {
                DynamicImage::ImageRgba8(_) => 32,
                DynamicImage::ImageRgb8(_) => 24,
                _ => return None,
            },
            ImageSource::Deferred { input, .. } => input.format,
        };
        Some(RelayBase {
            id,
            format,
            width: stored.image.width,
            height: stored.image.height,
            source: stored.image.source.clone(),
        })
    }

    pub(super) fn evictions(&self) -> u64 {
        self.evictions
    }

    pub(super) fn has_pending_transmission(&self) -> bool {
        self.pending.is_some() || self.discarding_run
    }

    pub(super) fn take_damage(&mut self) -> super::damage::GraphicsDamage {
        std::mem::take(&mut self.damage)
    }

    /// Whether any image has been transmitted, so a session with none can skip the grid walk
    /// that looks for placeholder cells.
    pub(super) fn has_images(&self) -> bool {
        !self.images.is_empty()
    }

    /// Replace the decoded-pixel budget, evicting immediately if it shrank.
    pub(super) fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
        self.file_pool.set_budget(bytes);
        self.enforce_budget();
    }

    pub(super) fn set_storage_enabled(&mut self, enabled: bool) {
        if self.storage_enabled == enabled {
            return;
        }
        self.storage_enabled = enabled;
        self.reset();
    }

    pub(super) fn set_file_storage_enabled(&mut self, enabled: bool) {
        self.file_storage_enabled = enabled;
        if !enabled {
            self.replace_file_pool();
        }
    }

    pub(super) fn set_media_policy(&mut self, media: GraphicsMediaPolicy) {
        self.media = media;
    }

    pub(super) fn set_relay_policy(&mut self, policy: super::graphics_media::GraphicsRelayPolicy) {
        self.relay = policy;
    }

    pub(super) fn media_options(
        &self,
    ) -> (
        GraphicsMediaPolicy,
        super::graphics_media::GraphicsRelayPolicy,
    ) {
        (self.media, self.relay)
    }

    /// File storage for preparation, matching what [`Self::snapshot_file`] would retain.
    pub(super) fn media_files(&self) -> Option<MediaFiles> {
        (self.storage_enabled && self.file_storage_enabled).then(|| MediaFiles {
            pool: Arc::clone(&self.file_pool),
            budget: self.budget,
        })
    }

    fn replace_file_pool(&mut self) {
        self.file_pool = Arc::new(crate::backend::file_frame::SnapshotPool::new(self.budget));
    }

    /// Drop everything, for `RIS` or a screen reset.
    pub(super) fn reset(&mut self) {
        self.damage = super::damage::GraphicsDamage::Reset;
        self.stream_namespace = next_stream_namespace();
        self.placeholder_lifetimes = Default::default();
        self.images.clear();
        self.replace_file_pool();
        self.image_dimensions.clear();
        self.numbers.clear();
        self.placements.clear();
        self.pending = None;
        self.discarding_run = false;
        self.used_bytes = 0;
        self.source_serial = 0;
        self.composition = Arc::default();
    }

    /// The first remaining cell of every placement, as an absolute line and a column, in placement
    /// order. A reflow tracks these through the rewrap; see [`Self::relocate_placements`].
    pub(super) fn placement_anchors(&self) -> Vec<(usize, u16, bool)> {
        self.placements
            .iter()
            .map(|placement| (placement.first_line(), placement.col, placement.alt_screen))
            .collect()
    }

    /// Move each placement to where its anchor cell went in a rewrap, by placement order. Drop the
    /// ones whose anchor went off the bottom, or so far off the top that no row is left. Only the
    /// primary screen is rewrapped, so placements on the alternate one stay where they are.
    pub(super) fn relocate_placements(&mut self, anchors: &[Option<(i64, u16)>]) {
        if self.placements.is_empty() {
            return;
        }
        self.damage.merge(super::damage::GraphicsDamage::Placements);
        let mut index = 0;
        self.placements.retain_mut(|placement| {
            let anchor = anchors.get(index).copied().flatten();
            index += 1;
            if placement.alt_screen {
                return true;
            }
            let Some((line, col)) = anchor else {
                return false;
            };
            placement.move_first_line(line, &self.image_dimensions);
            placement.col = col;
            placement.end_line() > 0
        });
        self.clear_composed_tiles();
    }

    /// Drop placements made on the alternate screen, on the way back to the primary one.
    pub(super) fn clear_alt_screen(&mut self) -> bool {
        self.alternate_grid_lifetime = self.alternate_grid_lifetime.saturating_add(1);
        self.placeholder_lifetimes
            .borrow_mut()
            .rows
            .retain(|(alternate, _), _| !alternate);
        let before = self.placements.len();
        self.placements.retain(|placement| !placement.alt_screen);
        self.clear_composed_tiles();
        let changed = before != self.placements.len();
        if changed {
            self.damage.merge(super::damage::GraphicsDamage::Placements);
        }
        changed
    }

    /// Shift placements up by the lines that just fell out of scrollback.
    ///
    /// Mirrors the semantic-mark bookkeeping: eviction is only observable as it happens, so a
    /// placement not corrected here silently slides onto unrelated text.
    pub(super) fn drop_evicted(&mut self, evicted: usize) -> bool {
        self.drop_evicted_from(evicted, |_| true)
    }

    /// Like [`Self::drop_evicted`] for the lines a resize pushed out. They always come from the
    /// primary screen, even while it is hidden behind the alternate one.
    pub(super) fn drop_evicted_by_resize(&mut self, evicted: usize) {
        self.drop_evicted_from(evicted, |placement| !placement.alt_screen);
    }

    /// Move the alternate screen's placements up by the `rows` it scrolled to keep its cursor on a
    /// shorter screen. It has no history, so rows past its top are gone.
    pub(super) fn scroll_alt_screen(&mut self, rows: usize) {
        self.drop_evicted_from(rows, |placement| placement.alt_screen);
    }

    fn drop_evicted_from(&mut self, evicted: usize, moved: impl Fn(&Placement) -> bool) -> bool {
        if evicted == 0 || self.placements.is_empty() {
            return false;
        }
        self.damage.merge(super::damage::GraphicsDamage::Placements);
        // An image scrolling off the top keeps its remaining rows, so it fades out row by row
        // instead of vanishing whole.
        self.placements.retain_mut(|placement| {
            if !moved(placement) {
                return true;
            }
            placement.line = placement.line.saturating_sub_unsigned(evicted as u64);
            placement.end_line() > 0
        });
        self.clear_composed_tiles();
        true
    }

    /// Shift primary-screen placements down by `prepended` lines inserted ahead of existing
    /// scrollback history (mirroring [`Self::drop_evicted`] in reverse).
    pub(super) fn shift_prepended(&mut self, prepended: usize) {
        if prepended == 0 {
            return;
        }
        let mut shifted = false;
        for placement in self.placements.iter_mut() {
            if !placement.alt_screen {
                let line = placement.first_line().saturating_add(prepended);
                let line = i64::try_from(line).unwrap_or(i64::MAX);
                placement.move_first_line(line, &self.image_dimensions);
                shifted = true;
            }
        }
        {
            let mut lifetimes = self.placeholder_lifetimes.borrow_mut();
            if !lifetimes.rows.is_empty() {
                let delta = i64::try_from(prepended).unwrap_or(i64::MAX);
                let old = std::mem::take(&mut lifetimes.rows);
                for ((alternate, line), entries) in old {
                    let next_line = if alternate {
                        line
                    } else {
                        line.saturating_add(delta)
                    };
                    lifetimes.rows.insert((alternate, next_line), entries);
                }
            }
        }
        if shifted {
            self.damage.merge(super::damage::GraphicsDamage::Placements);
            self.clear_composed_tiles();
        }
    }

    /// Placements overlapping a viewport of `rows` rows and `cols` columns, back to front.
    ///
    /// `history_lines` is the number of lines above the live viewport (the grid's history size),
    /// and `display_offset` is how far the view is scrolled into it. Only placements belonging to
    /// the grid currently on screen are returned: the alternate screen has an absolute-line space
    /// of its own, so primary-screen placements would land on unrelated rows there.
    pub(super) fn visible(
        &self,
        history_lines: usize,
        display_offset: usize,
        rows: u16,
        cols: u16,
        alt_screen: bool,
    ) -> Vec<TerminalImagePlacement> {
        let mut visible: Vec<_> = self
            .placements
            .iter()
            .filter(|placement| placement.alt_screen == alt_screen && placement.col < cols)
            .filter_map(|placement| {
                let row = placement.line - history_lines as i64 + display_offset as i64;
                if row + i64::from(placement.rows) <= 0 || row >= i64::from(rows) {
                    return None;
                }
                Some(TerminalImagePlacement {
                    image_id: placement.image_id,
                    image: {
                        let mut image = self.images.get(&placement.image_id)?.image.clone();
                        image.geometry = Some(placement.geometry);
                        image.placement_identity = ImagePlacementIdentity::Cursor(placement.serial);
                        image.placement_lifetime = Some(Arc::clone(&placement.lifetime));
                        image
                    },
                    row: row.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
                    col: i32::from(placement.col),
                    rows: placement.rows,
                    cols: placement.cols,
                    z: placement.z,
                    source_crop: placement.crop,
                })
            })
            .collect();
        visible.sort_by_key(|placement| (placement.z, placement.image_id));
        visible
    }

    /// Turn the placeholder cells on screen into placements.
    ///
    /// Unlike a direct placement, a virtual one is not anchored to a scrollback line: it *is* the
    /// text, so it scrolls, clears, and reflows for free, and it disappears the moment the cells
    /// holding it do. That is why these are derived per snapshot rather than stored.
    fn prune_placeholder_lifetimes(&self, viewport: &PlaceholderViewport) -> Vec<Arc<()>> {
        let mut previous = Vec::new();
        let mut lifetimes = self.placeholder_lifetimes.borrow_mut();
        lifetimes.rows.retain(|(alternate, line), placements| {
            if *alternate == viewport.alternate
                && (*line < viewport.oldest
                    || (*line >= viewport.top && *line < viewport.top + i64::from(viewport.rows)))
            {
                previous.extend(placements.values().cloned());
                return false;
            }
            placements.retain(|key, _| {
                self.images
                    .get(&key.source.producer_image_id)
                    .is_some_and(|image| image.image.source_key == key.source)
            });
            !placements.is_empty()
        });
        lifetimes
            .owners
            .retain(|_, owner| owner.strong_count() != 0);
        previous
    }

    fn placeholder_lifetime(
        &self,
        key: ImagePlacementKey,
        viewport: &PlaceholderViewport,
        row: u16,
        height: u16,
    ) -> Arc<()> {
        let mut lifetimes = self.placeholder_lifetimes.borrow_mut();
        let owner = lifetimes
            .owners
            .get(&key)
            .and_then(std::sync::Weak::upgrade)
            .unwrap_or_default();
        lifetimes.owners.insert(key, Arc::downgrade(&owner));
        for row in row..row.saturating_add(height) {
            lifetimes
                .rows
                .entry((viewport.alternate, viewport.top + i64::from(row)))
                .or_default()
                .insert(key, Arc::clone(&owner));
        }
        owner
    }

    pub(super) fn placeholder_placements(
        &self,
        cells: &[PlaceholderCell],
        cell: TerminalCellSize,
        viewport: PlaceholderViewport,
    ) -> Vec<TerminalImagePlacement> {
        let _previous_rows = self.prune_placeholder_lifetimes(&viewport);
        merge_placeholder_runs(&placeholder_runs(cells))
            .into_iter()
            .filter_map(|rect| {
                let stored = self.images.get(&rect.image_id)?;
                if !stored.virtual_placement {
                    return None;
                }
                let (width, height) = (stored.image.width(), stored.image.height());
                // The source region a rect covers. A virtual placement said how many cells the
                // whole image spans, so a cell's share of the pixels follows from that; without one
                // the only thing left to read positions against is the grid the pixels themselves
                // imply. Clamped either way: a rect running past the pixels it names is a sender
                // that rounded up, not an image that should stretch.
                let (x, y, crop_width, crop_height) = match stored.virtual_cells {
                    Some((cols, rows)) if cols != 0 && rows != 0 => (
                        width * u32::from(rect.image_col) / cols,
                        height * u32::from(rect.image_row) / rows,
                        width * u32::from(rect.width) / cols,
                        height * u32::from(rect.height) / rows,
                    ),
                    _ => (
                        u32::from(rect.image_col) * u32::from(cell.width),
                        u32::from(rect.image_row) * u32::from(cell.height),
                        u32::from(rect.width) * u32::from(cell.width),
                        u32::from(rect.height) * u32::from(cell.height),
                    ),
                };
                if x >= width || y >= height {
                    return None;
                }
                let crop = TerminalImageCrop {
                    x,
                    y,
                    width: crop_width.min(width - x).max(1),
                    height: crop_height.min(height - y).max(1),
                };
                Some(TerminalImagePlacement {
                    image_id: rect.image_id,
                    image: {
                        let mut image = stored.image.clone();
                        image.placement_identity = ImagePlacementIdentity::Placeholder {
                            grid_lifetime: if viewport.alternate {
                                self.alternate_grid_lifetime
                            } else {
                                0
                            },
                            producer_placement_id: rect.placement_id,
                            line: viewport.top + i64::from(rect.row) - i64::from(rect.image_row),
                            column: i32::from(rect.col) - i32::from(rect.image_col),
                            alternate: viewport.alternate,
                        };
                        image.placement_lifetime = Some(self.placeholder_lifetime(
                            ImagePlacementKey {
                                source: image.source_key,
                                placement: image.placement_identity,
                            },
                            &viewport,
                            rect.row,
                            rect.height,
                        ));
                        image.geometry = Some(ImageGeometry {
                            offset: (0, 0),
                            size: (
                                u32::from(rect.width) * u32::from(cell.width),
                                u32::from(rect.height) * u32::from(cell.height),
                            ),
                            cell: (cell.width, cell.height),
                            requested_cells: (u32::from(rect.width), u32::from(rect.height)),
                        });
                        image
                    },
                    row: i32::from(rect.row),
                    col: i32::from(rect.col),
                    rows: rect.height,
                    cols: rect.width,
                    z: 0,
                    source_crop: Some(crop),
                })
            })
            .collect()
    }

    /// Handle one command.
    pub(super) fn apply(
        &mut self,
        command: GraphicsCommand,
        ctx: GraphicsContext,
    ) -> GraphicsOutcome {
        self.clock = self.clock.wrapping_add(1);
        // A named medium is never a continuation chunk. Kitty starts it as a new transmission,
        // abandoning a direct run its sender never finished, such as one cut off by a killed
        // program, rather than appending the name to that run's data.
        if command.medium.is_out_of_band() && command.action.carries_data() {
            self.pending = None;
            self.discarding_run = false;
        }
        if self.discarding_run && command.action.carries_data() {
            self.discarding_run = command.more;
            return GraphicsOutcome::default();
        }
        if command.malformed {
            return self.reject_malformed(&command);
        }
        match command.action {
            GraphicsAction::Query => self.query(&command),
            GraphicsAction::Delete => {
                self.delete(&command, ctx);
                GraphicsOutcome::default()
            }
            GraphicsAction::Display => self.display_stored(&command, ctx),
            GraphicsAction::Transmit | GraphicsAction::TransmitAndDisplay => {
                self.transmit(command, ctx)
            }
            GraphicsAction::Frame if command.more || self.pending.is_some() => {
                self.transmit_chunked(command, ctx)
            }
            GraphicsAction::Frame => {
                let payload = command.payload.clone();
                self.finish_frame(command.id, &command, payload)
            }
            GraphicsAction::Animate => GraphicsOutcome {
                response: report(&command, command.id, Err("ENOTSUPP:animation")),
                advance: None,
            },
        }
    }

    /// Answer a command whose payload is not base64, and act on none of it.
    ///
    /// A malformed chunk poisons the transmission it belongs to: the run is abandoned, and the
    /// error goes out under that run's id and quietness, since a later chunk carries only `m=`.
    fn reject_malformed(&mut self, command: &GraphicsCommand) -> GraphicsOutcome {
        const ERROR: &str = "EINVAL:payload is not base64";
        if !command.action.carries_data() {
            return GraphicsOutcome {
                response: report(command, command.id, Err(ERROR)),
                advance: None,
            };
        }
        let response = match self.pending.take() {
            Some(mut pending) => {
                pending.adopt_quiet(command);
                report(&pending.header, pending.id, Err(ERROR))
            }
            None => report(command, command.id, Err(ERROR)),
        };
        self.discarding_run = command.more;
        GraphicsOutcome {
            response,
            advance: None,
        }
    }

    /// Answer a capability probe without storing anything.
    ///
    /// A probe carries a real (tiny) payload, so it is validated exactly like a transmission: the
    /// client learns from the answer whether this terminal understands the format it wants to use.
    fn query(&mut self, command: &GraphicsCommand) -> GraphicsOutcome {
        if let Some(prepared) = &command.prepared {
            return GraphicsOutcome {
                response: report(command, command.id, prepared.error.map_or(Ok(()), Err)),
                advance: None,
            };
        }
        let result = self
            .resolve_medium(command, command.payload.clone())
            .and_then(|payload| decode_payload(command, payload).map(|_| ()));
        GraphicsOutcome {
            response: report(command, command.id, result),
            advance: None,
        }
    }

    /// Turn a command's payload into pixels, fetching them when the command only named where they
    /// are. A direct payload is already the pixels and passes straight through.
    fn resolve_medium(
        &self,
        command: &GraphicsCommand,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, &'static str> {
        if let Some(prepared) = &command.prepared {
            return prepared.error.map_or(Ok(payload), Err);
        }
        if !command.medium.is_out_of_band() {
            return Ok(payload);
        }
        if !self.media.allows(command.medium) {
            return Err("ENOTSUPP:file transmission");
        }
        graphics_media::load(
            command.medium,
            &payload,
            command.source_offset,
            command.source_size,
            MAX_TRANSMIT_BYTES,
        )
    }

    fn transmit(&mut self, command: GraphicsCommand, ctx: GraphicsContext) -> GraphicsOutcome {
        if command.more || self.pending.is_some() {
            return self.transmit_chunked(command, ctx);
        }
        let id = self.resolve_id(command.id, command.number);
        // Prepared media already carries its decoded pixels, so the payload stays the short name
        // the child sent and identity hashes that, not the acquired bytes.
        let payload = command.payload.clone();
        self.finish_transmit(id, &command, payload, ctx)
    }

    /// Accumulate a `m=1` run.
    ///
    /// Only the first chunk carries the format and display keys; every later chunk is payload with
    /// an `m` flag, so the first chunk's command is what the completed transmission is judged by.
    fn transmit_chunked(
        &mut self,
        command: GraphicsCommand,
        ctx: GraphicsContext,
    ) -> GraphicsOutcome {
        let mut pending = self.pending.take().unwrap_or_else(|| PendingTransmit {
            id: 0,
            header: GraphicsCommand {
                payload: Vec::new(),
                payload_len: 0,
                ..command.clone()
            },
            data: Vec::new(),
        });
        if pending.id == 0 {
            // A frame edits an image that already exists; it never allocates an id.
            pending.id = if pending.header.action == GraphicsAction::Frame {
                pending.header.id
            } else {
                self.resolve_id(pending.header.id, pending.header.number)
            };
        }
        pending.adopt_quiet(&command);

        if pending
            .header
            .payload_len
            .saturating_add(command.payload_len)
            > MAX_TRANSMIT_BYTES
        {
            self.discarding_run = command.more;
            return GraphicsOutcome {
                response: report(&pending.header, pending.id, Err("EFBIG:payload too large")),
                advance: None,
            };
        }
        pending.header.payload_len = pending
            .header
            .payload_len
            .saturating_add(command.payload_len);
        pending.data.extend_from_slice(&command.payload);

        if command.more {
            self.pending = Some(pending);
            return GraphicsOutcome::default();
        }
        if pending.header.action == GraphicsAction::Frame {
            return self.finish_frame(pending.id, &pending.header, pending.data);
        }
        self.finish_transmit(pending.id, &pending.header, pending.data, ctx)
    }

    /// Apply a complete `a=f` command.
    fn finish_frame(
        &mut self,
        id: u32,
        command: &GraphicsCommand,
        payload: Vec<u8>,
    ) -> GraphicsOutcome {
        let result = self.edit_root_frame(id, command, payload);
        GraphicsOutcome {
            response: report(command, id, result),
            advance: None,
        }
    }

    /// Overwrite (`X=1`) or alpha-blend (`X=0`) a rectangle of an image's pixels at `x`/`y`.
    ///
    /// The protocol's `r` names the frame to edit and `c` a background frame; only the root frame
    /// exists here, so anything else is animation. The image keeps its placements and gets a new
    /// revision, so every placement redraws with the new pixels.
    fn edit_root_frame(
        &mut self,
        id: u32,
        command: &GraphicsCommand,
        payload: Vec<u8>,
    ) -> Result<(), &'static str> {
        // For `a=f` these keys are the frame number, the background frame and the composition mode.
        let (frame, background, overwrite) = (command.rows, command.cols, command.pixel_x == 1);
        if frame != 1 || background != 0 {
            return Err("ENOTSUPP:animation");
        }
        if command.medium != GraphicsMedium::Direct {
            return Err("ENOTSUPP:out-of-band frame data");
        }
        let (width, height) = *self
            .image_dimensions
            .get(&id)
            .ok_or("ENOENT:no such image")?;
        let fits = |offset: u32, extent: u32, limit: u32| {
            extent > 0 && offset.checked_add(extent).is_some_and(|end| end <= limit)
        };
        if !self.storage_enabled {
            return (command.format == 100
                || fits(command.src_x, command.width, width)
                    && fits(command.src_y, command.height, height))
            .then_some(())
            .ok_or("EINVAL:frame rectangle outside image");
        }
        let patch = decode_payload(command, payload)?;
        if !fits(command.src_x, patch.width(), width)
            || !fits(command.src_y, patch.height(), height)
        {
            return Err("EINVAL:frame rectangle outside image");
        }
        let stored = self.images.get(&id).ok_or("ENOENT:no such image")?;
        let base = stored
            .image
            .pixels()
            .ok_or("EINVAL:image does not decode")?;
        let mut pixels = DynamicImage::clone(base);
        paste(&mut pixels, &patch, command.src_x, command.src_y, overwrite);
        let source_hash = stored.image.source_hash.rotate_left(29)
            ^ hash_payload(command.format, patch.as_bytes());
        let bytes = decoded_bytes(&pixels);
        let image = self.decoded_image(source_hash, Arc::new(pixels));
        self.replace_pixels(id, image, bytes);
        Ok(())
    }

    fn retain_image(
        &mut self,
        command: &GraphicsCommand,
        payload: Vec<u8>,
        source_hash: u64,
    ) -> Result<(TerminalImage, usize), &'static str> {
        if let Some(prepared) = &command.prepared {
            if let Some(file) = &prepared.file {
                let bytes = file.len();
                return Ok((
                    self.file_image(command, source_hash, Arc::clone(file)),
                    bytes,
                ));
            }
            if let Some(decoded) = &prepared.decoded {
                let bytes = decoded_bytes(decoded);
                return Ok((self.decoded_image(source_hash, Arc::clone(decoded)), bytes));
            }
        }
        let file = if command.prepared.is_some() {
            None
        } else {
            self.snapshot_file(command, &payload)
        };
        let (image, bytes) = if let Some((input, bytes)) = file {
            (
                self.file_image(command, source_hash, Arc::new(input)),
                bytes,
            )
        } else {
            let payload = self.resolve_medium(command, payload)?;
            let (image, bytes) = match deferrable(command) {
                // Nothing is waiting to hear whether this decodes and the size is already known, so the
                // work waits until something asks to draw it. A frame superseded before then - the
                // common case for a sender streaming under one id - is dropped without ever being
                // inflated. See [`ImageSource`].
                Some((width, height, channels)) => {
                    let bytes = (width as usize)
                        .saturating_mul(height as usize)
                        .saturating_mul(channels);
                    let image = TerminalImage {
                        source_key: ImageSourceKey::default(),
                        source_lifetime: Arc::default(),
                        placement_lifetime: None,
                        placement_identity: ImagePlacementIdentity::default(),
                        source_revision: ImageSourceRevision::default(),
                        native: Arc::default(),
                        source: ImageSource::Deferred {
                            input: Arc::new(DeferredDecode {
                                opaque: channels == 3
                                    && !command.compressed
                                    && payload.len() >= bytes,
                                payload: std::sync::Mutex::new(Some(payload)),
                                compressed: command.compressed,
                                format: command.format,
                                width,
                                height,
                            }),
                            decoded: Arc::new(std::sync::OnceLock::new()),
                        },
                        width,
                        height,
                        source_hash,
                        stream_namespace: self.stream_namespace,
                        geometry: None,
                        composition: Some(Arc::clone(&self.composition)),
                    };
                    (image, bytes)
                }
                None => {
                    let decoded = decode_payload(command, payload)?;
                    let bytes = decoded_bytes(&decoded);
                    let image = self.decoded_image(source_hash, Arc::new(decoded));
                    (image, bytes)
                }
            };
            (image, bytes)
        };
        Ok((image, bytes))
    }

    fn snapshot_file(
        &self,
        command: &GraphicsCommand,
        payload: &[u8],
    ) -> Option<(crate::backend::file_frame::FilePixels, usize)> {
        if !self.file_storage_enabled
            || command.medium != GraphicsMedium::File
            || !self.media.allows(command.medium)
            || command.compressed
            || command.source_offset != 0
        {
            return None;
        }
        let (width, height, channels) = deferrable(command)?;
        let bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(channels)?;
        if bytes > MAX_TRANSMIT_BYTES
            || bytes > self.budget
            || (command.source_size != 0 && command.source_size != bytes)
        {
            return None;
        }
        let path = graphics_media::decode_path(payload).ok()?;
        let input = self.file_pool.snapshot(&path, bytes, command.format).ok()?;
        Some((input, bytes))
    }

    fn finish_transmit(
        &mut self,
        id: u32,
        command: &GraphicsCommand,
        payload: Vec<u8>,
        ctx: GraphicsContext,
    ) -> GraphicsOutcome {
        if !self.storage_enabled {
            let dimensions = match self.metadata_dimensions(command, &payload) {
                Ok(dimensions) => dimensions,
                Err(error) => {
                    return GraphicsOutcome {
                        response: report(command, id, Err(error)),
                        advance: None,
                    };
                }
            };
            self.damage.merge(super::damage::GraphicsDamage::Sources);
            self.retire_placements(id);
            self.image_dimensions.insert(id, dimensions);
            if command.number != 0 {
                self.numbers.insert(command.number, id);
            }
            return GraphicsOutcome {
                response: report(command, id, Ok(())),
                advance: (command.action == GraphicsAction::TransmitAndDisplay)
                    .then(|| self.place(id, command, ctx))
                    .flatten(),
            };
        }

        // Identity is taken from what the child *named*, before the pixels are loaded. An out-of-band
        // transmission's payload is a path, tens of bytes; hashing the 2 MB it points at would be
        // most of a scrolling pane's remaining CPU, and a child that reuses a path (a ring of files
        // rewritten in place) would then hash as identical frames. The serial is what keeps those
        // distinct. Inline pixels are still hashed in full: they are the identity, and there is no
        // cheaper one.
        let source_hash = if command.medium.is_out_of_band() {
            self.named_source_identity(command.format, &payload)
        } else {
            hash_payload(command.format, &payload)
        };
        let (image, bytes) = match self.retain_image(command, payload, source_hash) {
            Ok(stored) => stored,
            Err(error) => {
                return GraphicsOutcome {
                    response: report(command, id, Err(error)),
                    advance: None,
                };
            }
        };
        self.insert_image(id, image, bytes);
        if command.number != 0 {
            self.numbers.insert(command.number, id);
        }

        GraphicsOutcome {
            response: report(command, id, Ok(())),
            advance: (command.action == GraphicsAction::TransmitAndDisplay)
                .then(|| self.place(id, command, ctx))
                .flatten(),
        }
    }

    /// Prepared input already owns its pixels, including on a metadata-only screen.
    fn metadata_dimensions(
        &mut self,
        command: &GraphicsCommand,
        payload: &[u8],
    ) -> Result<(u32, u32), &'static str> {
        if let Some(prepared) = &command.prepared {
            if let Some(error) = prepared.error {
                return Err(error);
            }
            if let Some(decoded) = &prepared.decoded {
                return Ok((decoded.width(), decoded.height()));
            }
            if prepared.file.is_some() {
                return Ok((command.width, command.height));
            }
        }
        if !self.media.allows(command.medium) {
            return Err("ENOTSUPP:file transmission");
        }
        validate_transmit_dimensions(command, payload)
    }

    fn file_image(
        &self,
        command: &GraphicsCommand,
        source_hash: u64,
        input: Arc<FilePixels>,
    ) -> TerminalImage {
        TerminalImage {
            source_key: ImageSourceKey::default(),
            source_lifetime: Arc::default(),
            placement_lifetime: None,
            placement_identity: ImagePlacementIdentity::default(),
            source_revision: ImageSourceRevision::default(),
            native: Arc::default(),
            source: ImageSource::File {
                input,
                decoded: Arc::default(),
            },
            width: command.width,
            height: command.height,
            source_hash,
            stream_namespace: self.stream_namespace,
            geometry: None,
            composition: Some(Arc::clone(&self.composition)),
        }
    }

    fn decoded_image(&self, source_hash: u64, decoded: Arc<DynamicImage>) -> TerminalImage {
        TerminalImage {
            source_key: ImageSourceKey::default(),
            source_lifetime: Arc::default(),
            placement_lifetime: None,
            placement_identity: ImagePlacementIdentity::default(),
            source_revision: ImageSourceRevision::default(),
            native: Arc::default(),
            width: decoded.width(),
            height: decoded.height(),
            source: ImageSource::Decoded(decoded),
            source_hash,
            stream_namespace: self.stream_namespace,
            geometry: None,
            composition: Some(Arc::clone(&self.composition)),
        }
    }

    /// Identity of a transmission that named its pixels rather than carrying them.
    ///
    /// The payload here is the path or shm name, not the pixels. Hashing those pixels would spend
    /// most of a scrolling pane's remaining CPU on a walk whose answer we already know: this is a
    /// new transmission. The serial is mixed in because a child that rewrites a file in place
    /// (a ring of paths) would otherwise hash as the same frame forever.
    ///
    /// The serial is spread across the word before it is combined: XORed in raw it only ever
    /// touches the low bits, so two paths would collide whenever their name hashes differed by the
    /// small number that separates two serials, rather than by a full word.
    fn named_source_identity(&mut self, format: u32, name: &[u8]) -> u64 {
        const PRIME: u64 = 0x9E37_79B9_7F4A_7C15;

        self.source_serial = self.source_serial.wrapping_add(1);
        hash_payload(format, name) ^ self.source_serial.wrapping_mul(PRIME).rotate_left(31)
    }

    fn display_stored(
        &mut self,
        command: &GraphicsCommand,
        ctx: GraphicsContext,
    ) -> GraphicsOutcome {
        let id = match self.lookup(command.id, command.number) {
            Some(id) => id,
            None => {
                return GraphicsOutcome {
                    response: report(command, command.id, Err("ENOENT:no such image")),
                    advance: None,
                };
            }
        };
        let advance = self.place(id, command, ctx);
        GraphicsOutcome {
            response: report(command, id, Ok(())),
            advance,
        }
    }

    /// Add a placement, returning the cursor movement it implies.
    fn place(
        &mut self,
        id: u32,
        command: &GraphicsCommand,
        ctx: GraphicsContext,
    ) -> Option<(u16, u16)> {
        let (image_w, image_h) = *self.image_dimensions.get(&id)?;
        if let Some(stored) = self.images.get_mut(&id) {
            stored.used = self.clock;
        }
        // A virtual placement draws nothing here and moves nothing: the sender goes on to write
        // placeholder cells naming this image, and those are what put it on screen. What it does
        // carry is the box those cells are positions in, which is the only statement of how big the
        // image is meant to be - a frame drawn at twice the cell resolution is read as covering half
        // as many cells without it.
        if command.virtual_placement {
            self.set_virtual_cells(id, command);
            return None;
        }
        if image_w == 0 || image_h == 0 {
            return None;
        }

        let crop = source_crop(command, image_w, image_h);
        let (src_w, src_h) = crop
            .map(|crop| (crop.width, crop.height))
            .unwrap_or((image_w, image_h));

        let geometry = placement_geometry(command, ctx, (src_w, src_h));
        let cols = (geometry.size.0 + geometry.offset.0)
            .div_ceil(u32::from(geometry.cell.0))
            .max(geometry.requested_cells.0)
            .clamp(1, u32::from(ctx.cols.max(1))) as u16;
        let rows = (geometry.size.1 + geometry.offset.1)
            .div_ceil(u32::from(geometry.cell.1))
            .max(geometry.requested_cells.1)
            .clamp(1, u32::from(u16::MAX)) as u16;

        if self.storage_enabled {
            // A second placement with the same ids replaces the first, as the protocol specifies.
            let previous = self.placements.take(id, command.placement);
            let serial = previous
                .as_ref()
                .map(|placement| placement.serial)
                .unwrap_or_else(|| {
                    self.next_placement = self.next_placement.saturating_add(1);
                    self.next_placement
                });
            let placement = Placement {
                lifetime: previous
                    .as_ref()
                    .map_or_else(Arc::default, |placement| Arc::clone(&placement.lifetime)),
                serial,
                image_id: id,
                placement_id: command.placement,
                line: ctx.cursor_line as i64,
                col: ctx.cursor_col,
                rows,
                cols,
                z: command.z,
                crop,
                geometry,
                alt_screen: ctx.alt_screen,
            };
            if previous.as_ref() != Some(&placement) {
                self.damage.merge(super::damage::GraphicsDamage::Placements);
            }
            self.placements.push(placement);
            self.trim_placements(ctx);
        }

        (!command.no_cursor_move).then_some((rows, cols))
    }

    fn trim_placements(&mut self, ctx: GraphicsContext) {
        // Two layers of per-cell placements fit without evicting a visible image as it streams in.
        let limit = (usize::from(ctx.cols) * usize::from(ctx.rows) * 2).max(MIN_PLACEMENTS);
        while self.placements.len() > limit {
            let index = self
                .placements
                .iter()
                .position(|placement| placement.alt_screen != ctx.alt_screen)
                .or_else(|| {
                    self.placements.iter().position(|placement| {
                        placement.end_line() <= ctx.viewport_top_line as i64
                            || placement.first_line()
                                >= ctx.viewport_top_line.saturating_add(usize::from(ctx.rows))
                            || placement.col >= ctx.cols
                    })
                })
                .unwrap_or(0);
            self.placements.remove(index);
        }
    }

    fn set_virtual_cells(&mut self, id: u32, command: &GraphicsCommand) {
        let Some(stored) = self.images.get_mut(&id) else {
            return;
        };
        let cells = if command.cols != 0 && command.rows != 0 {
            Some((command.cols, command.rows))
        } else {
            stored.virtual_cells
        };
        if !stored.virtual_placement || stored.virtual_cells != cells {
            self.damage.merge(super::damage::GraphicsDamage::Placements);
        }
        stored.virtual_placement = true;
        stored.virtual_cells = cells;
    }

    fn delete(&mut self, command: &GraphicsCommand, ctx: GraphicsContext) {
        // An uppercase selector also frees the image data; lowercase only drops placements.
        let free_data = command.delete.is_ascii_uppercase();
        let selector = command.delete.to_ascii_lowercase();
        // Screen-addressed deletes use 1-based viewport coordinates.
        let target_col = command.src_x.saturating_sub(1).min(u32::from(u16::MAX)) as u16;
        let target_line = ctx
            .viewport_top_line
            .saturating_add(command.src_y.saturating_sub(1) as usize);

        let hit: Box<dyn Fn(&Placement) -> bool> = match selector {
            b'a' => Box::new(|_| true),
            b'i' => {
                let (id, placement) = (command.id, command.placement);
                Box::new(move |item| {
                    item.image_id == id && (placement == 0 || item.placement_id == placement)
                })
            }
            b'n' => {
                let id = self.numbers.get(&command.number).copied().unwrap_or(0);
                Box::new(move |item| id != 0 && item.image_id == id)
            }
            b'c' => {
                let (line, col) = (ctx.cursor_line, ctx.cursor_col);
                Box::new(move |item| item.covers_cell(line, col))
            }
            b'z' => {
                let z = command.z;
                Box::new(move |item| item.z == z)
            }
            b'p' => Box::new(move |item| item.covers_cell(target_line, target_col)),
            b'x' => Box::new(move |item| item.covers_column(target_col)),
            b'y' => Box::new(move |item| item.covers_line(target_line)),
            _ => return,
        };

        let before = self.placements.len();
        let mut freed: Vec<u32> = Vec::new();
        self.placements.retain(|item| {
            if !hit(item) {
                return true;
            }
            if free_data {
                freed.push(item.image_id);
            }
            false
        });

        if before != self.placements.len() {
            self.damage.merge(super::damage::GraphicsDamage::Placements);
        }
        self.clear_composed_tiles();
        if free_data {
            match selector {
                // "Delete all" frees every stored image, placed or not.
                b'a' => {
                    let ids: Vec<u32> = self.image_dimensions.keys().copied().collect();
                    for id in ids {
                        self.remove_image(id);
                    }
                }
                b'i' if command.placement == 0 => self.remove_image(command.id),
                b'n' => {
                    if let Some(id) = self.numbers.get(&command.number).copied() {
                        self.remove_image(id);
                    }
                }
                _ => {
                    for id in freed {
                        self.remove_image(id);
                    }
                }
            }
        }
    }

    fn retire_placements(&mut self, id: u32) {
        let before = self.placements.len();
        self.placements.retain(|placement| placement.image_id != id);
        let had_virtual = self
            .images
            .get(&id)
            .is_some_and(|stored| stored.virtual_placement);
        if before != self.placements.len() || had_virtual {
            self.damage.merge(super::damage::GraphicsDamage::Placements);
        }
        let mut lifetimes = self.placeholder_lifetimes.borrow_mut();
        lifetimes.rows.retain(|_, placements| {
            placements.retain(|key, _| key.source.producer_image_id != id);
            !placements.is_empty()
        });
        lifetimes
            .owners
            .retain(|key, _| key.source.producer_image_id != id);
        drop(lifetimes);
        self.clear_composed_tiles();
    }

    fn insert_image(&mut self, id: u32, mut image: TerminalImage, bytes: usize) {
        self.damage.merge(super::damage::GraphicsDamage::Sources);
        // Kitty retransmission retires every producer placement. Retain only the source's
        // internal reservation so the backend can reuse its upload ID for the next revision.
        self.retire_placements(id);
        if let Some(previous) = self.images.remove(&id) {
            self.used_bytes = self.used_bytes.saturating_sub(previous.bytes);
            image.source_key = previous.image.source_key;
            image.source_lifetime = Arc::clone(&previous.image.source_lifetime);
            image.source_revision =
                ImageSourceRevision(previous.image.source_revision.0.saturating_add(1));
            image.native = Arc::new(previous.image.native.next_revision());
        } else {
            self.next_incarnation = self.next_incarnation.saturating_add(1);
            image.source_key = ImageSourceKey {
                screen_lifetime: self.stream_namespace,
                producer_image_id: id,
                incarnation: self.next_incarnation,
            };
            image.source_revision = ImageSourceRevision(1);
        }
        self.image_dimensions
            .insert(id, (image.width(), image.height()));
        let clock = self.clock;
        self.images.insert(
            id,
            StoredImage {
                image,
                bytes,
                used: clock,
                virtual_cells: None,
                virtual_placement: false,
            },
        );
        self.used_bytes = self.used_bytes.saturating_add(bytes);
        self.enforce_budget();
    }

    /// Give a stored image edited pixels of the same size: a new revision of the same source that,
    /// unlike a retransmission, keeps every placement.
    fn replace_pixels(&mut self, id: u32, mut image: TerminalImage, bytes: usize) {
        let Some(stored) = self.images.get_mut(&id) else {
            return;
        };
        self.damage.merge(super::damage::GraphicsDamage::Sources);
        image.source_key = stored.image.source_key;
        image.source_lifetime = Arc::clone(&stored.image.source_lifetime);
        image.source_revision =
            ImageSourceRevision(stored.image.source_revision.0.saturating_add(1));
        image.native = Arc::new(stored.image.native.next_revision());
        self.used_bytes = self
            .used_bytes
            .saturating_sub(stored.bytes)
            .saturating_add(bytes);
        stored.image = image;
        stored.bytes = bytes;
        stored.used = self.clock;
        self.enforce_budget();
    }

    fn remove_image(&mut self, id: u32) {
        if self.image_dimensions.contains_key(&id) {
            self.damage.merge(super::damage::GraphicsDamage::Sources);
        }
        if self
            .placements
            .iter()
            .any(|placement| placement.image_id == id)
        {
            self.damage.merge(super::damage::GraphicsDamage::Placements);
        }
        if let Some(stored) = self.images.remove(&id) {
            self.used_bytes = self.used_bytes.saturating_sub(stored.bytes);
        }
        self.image_dimensions.remove(&id);
        self.numbers.retain(|_, mapped| *mapped != id);
        self.placements.retain(|placement| placement.image_id != id);
        self.clear_composed_tiles();
    }

    // With no placements left, no render can reach the composition cache to clear it.
    fn clear_composed_tiles(&self) {
        if !self.placements.is_empty() {
            return;
        }
        self.composition
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tiles
            .clear();
    }

    /// Write the retained image definitions before a replay repaints either grid.
    ///
    /// Images are always sent inline: a named file or shared-memory source may no longer exist by
    /// the time a session is reattached, while `finish_transmit` has already claimed its contents.
    pub(super) fn write_replay_transmissions<W: io::Write>(
        &self,
        writer: &mut W,
    ) -> io::Result<()> {
        // Advance a fresh screen to the source's next automatic assignment so later id-less
        // commands from the live stream resolve identically. The marker is restored or removed
        // below if its id still names a retained image.
        if self.next_auto_id > FIRST_AUTO_ID {
            let marker_id = self.next_auto_id - 1;
            write_replay_image(
                writer,
                marker_id,
                None,
                None,
                1,
                1,
                32,
                false,
                &[0, 0, 0, 0],
            )?;
            write!(writer, "\x1b_Ga=d,d=I,i={marker_id},q=2;\x1b\\")?;
        }

        let mut ids: Vec<_> = self.images.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            self.write_stored_replay_image(writer, id, &self.images[&id])?;
        }
        Ok(())
    }

    fn write_stored_replay_image<W: io::Write>(
        &self,
        writer: &mut W,
        id: u32,
        stored: &StoredImage,
    ) -> io::Result<()> {
        let (payload, format, compressed) = stored.replay_payload()?;
        let mut numbers: Vec<_> = self
            .numbers
            .iter()
            .filter_map(|(number, mapped)| (*mapped == id).then_some(*number))
            .collect();
        numbers.sort_unstable();
        if numbers.is_empty() {
            numbers.push(0);
        }
        for number in numbers {
            write_replay_image(
                writer,
                id,
                (number != 0).then_some(number),
                stored
                    .virtual_placement
                    .then_some(stored.virtual_cells.unwrap_or((0, 0))),
                stored.image.width,
                stored.image.height,
                format,
                compressed,
                payload.as_ref(),
            )?;
        }
        Ok(())
    }

    pub(super) fn has_replay_placements(&self, line: usize, cols: u16, alt_screen: bool) -> bool {
        self.replay_placements(line, cols, alt_screen)
            .next()
            .is_some()
    }

    /// The placements whose first line is `line`. One past the right edge is left out: the cursor
    /// cannot go there, so the replay would draw it over the last column.
    fn replay_placements(
        &self,
        line: usize,
        cols: u16,
        alt_screen: bool,
    ) -> impl Iterator<Item = &Placement> {
        self.placements.iter().filter(move |placement| {
            placement.first_line() == line
                && placement.col < cols
                && placement.alt_screen == alt_screen
        })
    }

    /// Recreate direct placements as the first line they cover is repainted into the replay stream.
    pub(super) fn write_replay_placements<W: io::Write>(
        &self,
        writer: &mut W,
        line: usize,
        cols: u16,
        alt_screen: bool,
    ) -> io::Result<()> {
        for placement in self.replay_placements(line, cols, alt_screen) {
            let image = self.image_dimensions.get(&placement.image_id).copied();
            let placement = placement.without_lost_rows(image.unwrap_or_default());
            write!(
                writer,
                "\x1b[{}G\x1b_Ga=p,i={}",
                placement.col + 1,
                placement.image_id
            )?;
            if placement.placement_id != 0 {
                write!(writer, ",p={}", placement.placement_id)?;
            }
            if let Some(crop) = placement.crop {
                write!(
                    writer,
                    ",x={},y={},w={},h={}",
                    crop.x, crop.y, crop.width, crop.height
                )?;
            }
            write!(
                writer,
                ",X={},Y={}",
                placement.geometry.offset.0, placement.geometry.offset.1
            )?;
            if placement.geometry.requested_cells.0 != 0 {
                write!(writer, ",c={}", placement.geometry.requested_cells.0)?;
            }
            if placement.geometry.requested_cells.1 != 0 {
                write!(writer, ",r={}", placement.geometry.requested_cells.1)?;
            }
            write!(writer, ",z={},C=1,q=2;\x1b\\\r", placement.z)?;
        }
        Ok(())
    }

    /// Drop least-recently-used images until the decoded-pixel budget is met.
    ///
    /// Placed images are not exempt: a session that keeps drawing must not be able to pin memory
    /// just by leaving old plots on screen. The placement goes with the pixels, so an evicted
    /// image disappears rather than rendering as a hole.
    ///
    /// The last image standing is never evicted. One picture larger than the whole budget is a
    /// budget that is too small, not a picture that should silently fail to appear.
    fn enforce_budget(&mut self) {
        while self.used_bytes > self.budget && self.images.len() > 1 {
            let victim = self
                .images
                .iter()
                .min_by_key(|(_, stored)| (stored.used, stored.bytes))
                .map(|(id, _)| *id);
            let Some(victim) = victim else { break };
            self.evictions = self.evictions.wrapping_add(1);
            self.remove_image(victim);
        }
    }

    /// The id a command addresses, for commands that do not create one.
    fn lookup(&self, id: u32, number: u32) -> Option<u32> {
        if id != 0 {
            return self.image_dimensions.contains_key(&id).then_some(id);
        }
        let mapped = *self.numbers.get(&number)?;
        self.image_dimensions
            .contains_key(&mapped)
            .then_some(mapped)
    }

    /// The id a transmission stores under, assigning one when the client did not.
    fn resolve_id(&mut self, id: u32, number: u32) -> u32 {
        if id != 0 {
            // Keep automatic ids clear of explicitly named images. Replay uses this to restore the
            // source screen's next assignment without a private side channel.
            if id >= self.next_auto_id && id < u32::MAX {
                self.next_auto_id = id + 1;
            }
            return id;
        }
        if number != 0
            && let Some(existing) = self.numbers.get(&number).copied()
        {
            return existing;
        }
        let assigned = self.next_auto_id;
        self.next_auto_id = self.next_auto_id.checked_add(1).unwrap_or(FIRST_AUTO_ID);
        assigned
    }
}

#[allow(clippy::too_many_arguments)]
fn write_replay_image<W: io::Write>(
    writer: &mut W,
    id: u32,
    number: Option<u32>,
    virtual_cells: Option<(u32, u32)>,
    width: u32,
    height: u32,
    format: u32,
    compressed: bool,
    payload: &[u8],
) -> io::Result<()> {
    const RAW_CHUNK_BYTES: usize = 3 * 1024;

    let mut chunks = payload.chunks(RAW_CHUNK_BYTES).peekable();
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        if first {
            first = false;
            write_replay_image_header(
                writer,
                id,
                number,
                virtual_cells,
                width,
                height,
                format,
                compressed,
                more,
            )?;
        } else {
            write!(writer, "\x1b_Gq=2,m={more};")?;
        }
        let encoded = BASE64.encode(chunk);
        writer.write_all(encoded.as_bytes())?;
        writer.write_all(b"\x1b\\")?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_replay_image_header<W: io::Write>(
    writer: &mut W,
    id: u32,
    number: Option<u32>,
    virtual_cells: Option<(u32, u32)>,
    width: u32,
    height: u32,
    format: u32,
    compressed: bool,
    more: u8,
) -> io::Result<()> {
    let action = if virtual_cells.is_some() { 'T' } else { 't' };
    write!(
        writer,
        "\x1b_Ga={action},f={format},s={width},v={height},t=d,i={id},q=2"
    )?;
    if let Some(number) = number {
        write!(writer, ",I={number}")?;
    }
    if compressed {
        writer.write_all(b",o=z")?;
    }
    if let Some((cols, rows)) = virtual_cells {
        write!(writer, ",U=1,c={cols},r={rows}")?;
    }
    write!(writer, ",m={more};")
}

fn source_crop(command: &GraphicsCommand, width: u32, height: u32) -> Option<TerminalImageCrop> {
    if command.src_x == 0 && command.src_y == 0 && command.src_w == 0 && command.src_h == 0 {
        return None;
    }
    let x = command.src_x.min(width.saturating_sub(1));
    let y = command.src_y.min(height.saturating_sub(1));
    let w = match command.src_w {
        0 => width - x,
        requested => requested.min(width - x),
    };
    let h = match command.src_h {
        0 => height - y,
        requested => requested.min(height - y),
    };
    (w > 0 && h > 0).then_some(TerminalImageCrop {
        x,
        y,
        width: w,
        height: h,
    })
}

/// Decode a transmitted payload into pixels, or say why it could not be.
///
/// Errors are the protocol's own codes, so they can be reported straight back to the child.
fn validate_transmit_dimensions(
    command: &GraphicsCommand,
    payload: &[u8],
) -> Result<(u32, u32), &'static str> {
    // An out-of-band command names its pixels instead of carrying them, and reading the source is
    // how `t=t` and `t=s` are claimed. A screen that only tracks metadata must not claim one out
    // from under the reader that actually needs it, so it goes on what the command declared.
    if command.medium.is_out_of_band() {
        if command.width > MAX_IMAGE_DIMENSION || command.height > MAX_IMAGE_DIMENSION {
            return Err("EFBIG:image too large");
        }
        if command.format != 100 && (command.width == 0 || command.height == 0) {
            return Err("EINVAL:missing s/v for raw pixels");
        }
        return Ok((command.width, command.height));
    }

    match command.format {
        format @ (24 | 32) => {
            let (width, height) = (command.width, command.height);
            if width == 0 || height == 0 {
                return Err("EINVAL:missing s/v for raw pixels");
            }
            if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
                return Err("EFBIG:image too large");
            }
            if !command.compressed {
                let channels = if format == 24 { 3usize } else { 4usize };
                let expected = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|pixels| pixels.checked_mul(channels))
                    .ok_or("EFBIG:image too large")?;
                if command.payload_len < expected {
                    return Err("EINVAL:truncated pixel payload");
                }
            }
            Ok((width, height))
        }
        // Only the compressed size is known up front for a PNG, so its dimensions cost a decode.
        // This runs on a metadata-only screen, which never sees a raw frame's pixels at all.
        100 => {
            decode_payload(command, payload.to_vec()).map(|image| (image.width(), image.height()))
        }
        _ => Err("ENOTSUPP:unsupported format"),
    }
}

/// Turn a transmitted payload into pixels, consuming it.
///
/// By value rather than by reference because raw formats hand the buffer straight to the image: a
/// full window of pixels arriving sixty times a second cannot afford a copy that exists only to
/// satisfy a signature.
/// Whether a transmission's decode can be put off, and the size it will decode to.
///
/// Two conditions, both strict:
///
/// - **`q=2`.** Deferring moves the moment a bad payload is discovered from the transmission to the
///   first draw, and by then there is nobody to tell. Under `q=2` the child has asked for no
///   reports at all - neither success nor failure - so nothing is lost. `q=0` and `q=1` both still
///   hear about errors, and are decoded immediately so that they do.
/// - **Raw pixels with a declared size.** The dimensions have to be known without decoding, because
///   layout asks for them long before anything draws. `f=24`/`f=32` carry them in `s`/`v`; a PNG
///   only reveals its size to the decoder.
///
/// Between them these describe a sender streaming frames, which is the only case where the saving
/// exists in the first place.
fn deferrable(command: &GraphicsCommand) -> Option<(u32, u32, usize)> {
    if command.quiet < 2 {
        return None;
    }
    let channels = match command.format {
        24 => 3usize,
        32 => 4usize,
        _ => return None,
    };
    let (width, height) = (command.width, command.height);
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return None;
    }
    Some((width, height, channels))
}

/// Run a decode that [`ImageSource::Deferred`] put off.
fn decode_deferred(input: &DeferredDecode) -> Option<DynamicImage> {
    let payload = input.payload.lock().ok()?.take()?;
    decode_payload(
        &GraphicsCommand {
            compressed: input.compressed,
            format: input.format,
            width: input.width,
            height: input.height,
            ..GraphicsCommand::default()
        },
        payload,
    )
    .ok()
}

/// Keys that only describe where an out-of-band source is, or how a run was chunked.
const SOURCE_KEYS: [u8; 4] = *b"tOSm";

/// Base64 characters per chunk of a rewritten transmission, as the protocol recommends.
const RELAY_CHUNK: usize = 4096;

/// Rewrite one out-of-band transmission as the inline transmission it stands for.
///
/// `wire` is the original escape, which named a file or shared-memory object; `data` is what this
/// screen read from it. Every other key is kept, so the receiver stores, places and answers exactly
/// as it would have. Raw pixels are compressed for the trip unless the sender already compressed
/// them or sent PNG, and the result is split into the chunks the protocol expects.
pub(super) fn inline_transmission(wire: &[u8], data: &[u8]) -> Vec<u8> {
    let (control, mut keys) = transmission_keys(wire);
    let key = |name: u8| {
        keys.iter()
            .find_map(|pair| pair.strip_prefix(&[name, b'='][..]))
    };
    let quiet = key(b'q').map(<[u8]>::to_vec);
    let compressed = key(b'o') == Some(&b"z"[..]);
    let png = key(b'f') == Some(&b"100"[..]);
    let compressed_data;
    let data = if compressed || png {
        data
    } else {
        compressed_data = super::zlib_bands::compress(data);
        match &compressed_data {
            Some(bytes) => {
                keys.push(b"o=z");
                bytes
            }
            None => data,
        }
    };
    let mut out = Vec::with_capacity(data.len() * 4 / 3 + control.len() + 64);
    write_chunked(&mut out, &keys, None, quiet.as_deref(), data);
    out
}

/// Append one command carrying `data` under `keys`, base64-encoded and split into protocol
/// chunks. Continuation chunks repeat `quiet`, and `action` when the protocol requires it there:
/// frame data (`a=f`) names its action on every chunk, a transmission only on the first.
pub(super) fn write_chunked(
    out: &mut Vec<u8>,
    keys: &[&[u8]],
    action: Option<&[u8]>,
    quiet: Option<&[u8]>,
    data: &[u8],
) {
    let encoded = BASE64.encode(data);
    let chunks: Vec<&[u8]> = if encoded.is_empty() {
        vec![&[][..]]
    } else {
        encoded.as_bytes().chunks(RELAY_CHUNK).collect()
    };
    out.reserve(encoded.len() + chunks.len() * 16);
    for (index, chunk) in chunks.iter().enumerate() {
        let more = index + 1 < chunks.len();
        out.extend_from_slice(b"\x1b_G");
        if index == 0 {
            out.extend_from_slice(&keys.join(&b","[..]));
            if chunks.len() > 1 {
                out.extend_from_slice(if keys.is_empty() { b"m=1" } else { b",m=1" });
            }
        } else {
            if let Some(action) = action {
                out.extend_from_slice(action);
                out.push(b',');
            }
            out.extend_from_slice(if more { b"m=1" } else { b"m=0" });
            if let Some(quiet) = quiet {
                out.extend_from_slice(b",q=");
                out.extend_from_slice(quiet);
            }
        }
        out.push(b';');
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
}

/// The control data of a transmission, and its keys other than [`SOURCE_KEYS`].
pub(super) fn transmission_keys(wire: &[u8]) -> (&[u8], Vec<&[u8]>) {
    let body = wire
        .strip_prefix(b"\x1b_G")
        .map(|rest| rest.strip_suffix(b"\x1b\\").unwrap_or(rest))
        .unwrap_or(wire);
    let control = &body[..body
        .iter()
        .position(|byte| *byte == b';')
        .unwrap_or(body.len())];
    let keys = control
        .split(|byte| *byte == b',')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| !matches!(pair, [key, b'=', ..] if SOURCE_KEYS.contains(key)))
        .collect();
    (control, keys)
}

/// Rewrite one out-of-band transmission as a re-readable `t=f` reference to `path`, which holds
/// exactly the pixels the original named. Every other key is kept.
fn file_transmission(wire: &[u8], path: &std::path::Path) -> Vec<u8> {
    let (_, mut keys) = transmission_keys(wire);
    keys.push(b"t=f");
    let name = BASE64.encode(path.as_os_str().as_encoded_bytes());
    let mut out = Vec::with_capacity(name.len() + 64);
    out.extend_from_slice(b"\x1b_G");
    out.extend_from_slice(&keys.join(&b","[..]));
    out.push(b';');
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(b"\x1b\\");
    out
}

fn decode_payload(
    command: &GraphicsCommand,
    payload: Vec<u8>,
) -> Result<DynamicImage, &'static str> {
    let mut data = if command.compressed {
        decompress(&payload).ok_or("EINVAL:bad zlib payload")?
    } else {
        payload
    };

    match command.format {
        100 => decode_png(&data),
        format @ (24 | 32) => {
            let channels = if format == 24 { 3usize } else { 4usize };
            let (width, height) = (command.width, command.height);
            if width == 0 || height == 0 {
                return Err("EINVAL:missing s/v for raw pixels");
            }
            if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
                return Err("EFBIG:image too large");
            }
            let expected = (width as usize)
                .checked_mul(height as usize)
                .and_then(|pixels| pixels.checked_mul(channels))
                .ok_or("EFBIG:image too large")?;
            if data.len() < expected {
                return Err("EINVAL:truncated pixel payload");
            }
            data.truncate(expected);
            if channels == 3 {
                image::RgbImage::from_raw(width, height, data).map(DynamicImage::ImageRgb8)
            } else {
                image::RgbaImage::from_raw(width, height, data).map(DynamicImage::ImageRgba8)
            }
            .ok_or("EINVAL:bad pixel payload")
        }
        _ => Err("ENOTSUPP:unsupported format"),
    }
}

fn decode_png(data: &[u8]) -> Result<DynamicImage, &'static str> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(data), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_TRANSMIT_BYTES as u64);
    reader.limits(limits);
    reader.decode().map_err(|_| "EINVAL:bad PNG payload")
}

fn decompress(payload: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read as _;

    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(payload)
        .take(MAX_TRANSMIT_BYTES as u64)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// Put `patch` into `base` with its top-left corner at `x`/`y`, which the caller has checked
/// keeps it inside. Overwriting copies rows; blending composites `patch` over what is there.
fn paste(base: &mut DynamicImage, patch: &DynamicImage, x: u32, y: u32, overwrite: bool) {
    let (x, y) = (i64::from(x), i64::from(y));
    match base {
        DynamicImage::ImageRgba8(base) if overwrite => copy_rows(base, &patch.to_rgba8(), x, y),
        DynamicImage::ImageRgba8(base) => image::imageops::overlay(base, &patch.to_rgba8(), x, y),
        DynamicImage::ImageRgb8(base) if overwrite || !patch.color().has_alpha() => {
            copy_rows(base, &patch.to_rgb8(), x, y);
        }
        _ => {
            let mut rgba = base.to_rgba8();
            image::imageops::overlay(&mut rgba, &patch.to_rgba8(), x, y);
            *base = DynamicImage::ImageRgba8(rgba);
        }
    }
}

/// Copy every row of `patch` into `base`.
fn copy_rows<P: image::Pixel<Subpixel = u8>>(
    base: &mut image::ImageBuffer<P, Vec<u8>>,
    patch: &image::ImageBuffer<P, Vec<u8>>,
    x: i64,
    y: i64,
) {
    let channels = usize::from(P::CHANNEL_COUNT);
    let (width, x, y) = (base.width() as usize, x as usize, y as usize);
    let row = patch.width() as usize * channels;
    if row == 0 {
        return;
    }
    let base: &mut [u8] = base;
    for (index, source) in patch.as_raw().chunks_exact(row).enumerate() {
        let start = ((y + index) * width + x) * channels;
        base[start..start + row].copy_from_slice(source);
    }
}

fn decoded_bytes(image: &DynamicImage) -> usize {
    (image.width() as usize)
        .saturating_mul(image.height() as usize)
        .saturating_mul(4)
}

/// Identity of a transmitted payload, for the render cache.
///
/// Not a general-purpose hash: it exists so the renderer can see that pixels changed. A collision
/// costs one stale frame on screen. Inline transmissions still hash every pixel, so this is on the
/// hot path in a way its size suggests it is not: a 1.5 MB frame at 60 fps is 90 MB/s through here,
/// and one dependent multiply per eight bytes held that to about 5.6 GB/s. Out-of-band
/// transmissions skip this walk: they take identity from the name and a serial.
///
/// Four lanes fix that without changing the mixing: the multiplies within a 32-byte block do not
/// depend on each other, so the processor overlaps them instead of waiting out each latency in
/// turn, and the loop becomes limited by memory rather than by arithmetic. The values differ from
/// the single-lane version, which costs nothing - the hash keys an in-process cache and is never
/// persisted, sent to the server, or compared across builds.
fn hash_payload(format: u32, payload: &[u8]) -> u64 {
    const PRIME: u64 = 0x9E37_79B9_7F4A_7C15;
    const LANES: usize = 4;
    const BLOCK: usize = LANES * 8;

    let seed = u64::from(format)
        .wrapping_mul(PRIME)
        .wrapping_add(payload.len() as u64);
    // Distinct starting points, so a block of identical words does not leave the lanes equal.
    let mut lanes = [
        seed,
        seed.wrapping_add(PRIME),
        seed.wrapping_add(PRIME.wrapping_mul(2)),
        seed.wrapping_add(PRIME.wrapping_mul(3)),
    ];

    let (blocks, remainder) = payload.as_chunks::<BLOCK>();
    for block in blocks {
        for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
            let word = u64::from_le_bytes(*word);
            *lane = (*lane ^ word).wrapping_mul(PRIME).rotate_left(31);
        }
    }

    // Whatever did not fill a block folds into one lane, position included so that the same bytes
    // arriving at a different offset do not hash alike.
    let mut state = lanes[0];
    let (words, tail_bytes) = remainder.as_chunks::<8>();
    for word in words {
        let word = u64::from_le_bytes(*word);
        state = (state ^ word).wrapping_mul(PRIME).rotate_left(31);
    }
    let mut tail = 0u64;
    for (index, byte) in tail_bytes.iter().enumerate() {
        tail |= u64::from(*byte) << (index * 8);
    }
    state = (state ^ tail).wrapping_mul(PRIME);

    for lane in &lanes[1..] {
        state = (state ^ lane).wrapping_mul(PRIME).rotate_left(27);
    }
    state ^= state >> 29;
    state = state.wrapping_mul(PRIME);
    state ^ (state >> 32)
}

/// Build the protocol's report for a command, when it asked for one.
fn report(command: &GraphicsCommand, id: u32, result: Result<(), &str>) -> Option<Vec<u8>> {
    if !command.reports(result.is_ok()) {
        return None;
    }
    let mut response = format!("\x1b_Gi={id}");
    if command.number != 0 {
        let _ = write!(response, ",I={}", command.number);
    }
    if command.placement != 0 {
        let _ = write!(response, ",p={}", command.placement);
    }
    let body = result.err().unwrap_or("OK");
    let _ = write!(response, ";{body}\x1b\\");
    Some(response.into_bytes())
}

fn placement_geometry(
    command: &GraphicsCommand,
    ctx: GraphicsContext,
    source: (u32, u32),
) -> ImageGeometry {
    let cell = (ctx.cell.width.max(1), ctx.cell.height.max(1));
    let requested_cells = (
        command.cols.min(u32::from(ctx.cols.max(1))),
        command.rows.min(u32::from(u16::MAX)),
    );
    let offset = (
        command.pixel_x.min(u32::from(cell.0) - 1),
        command.pixel_y.min(u32::from(cell.1) - 1),
    );
    // Match Kitty's ordinary renderer, which stretches both explicit axes despite the protocol
    // prose describing letterboxing. Virtual Unicode placements use separate aspect-fit geometry.
    // https://github.com/kovidgoyal/kitty/blob/72ffcb5733b2e69c484840c0868690247eb744d6/kitty/graphics.c#L1554-L1572
    // With just one axis specified,
    // derive the other from the source aspect ratio. Offsets are inside the requested box.
    let width = requested_cells.0 * u32::from(cell.0);
    let height = requested_cells.1 * u32::from(cell.1);
    let size = match requested_cells {
        (0, 0) => source,
        (_, 0) => {
            let width = width - offset.0;
            (
                width,
                (u64::from(width) * u64::from(source.1) / u64::from(source.0.max(1))) as u32,
            )
        }
        (0, _) => {
            let height = height - offset.1;
            (
                (u64::from(height) * u64::from(source.0) / u64::from(source.1.max(1))) as u32,
                height,
            )
        }
        _ => (width - offset.0, height - offset.1),
    };
    ImageGeometry {
        offset,
        size,
        cell,
        requested_cells,
    }
}

/// Opaque non-default backgrounds cover very low planes; glyph occlusion is resolved in PNGs.
pub(crate) fn image_covers_cell(z: i32, has_background: bool) -> bool {
    z >= i32::MIN / 2 || !has_background
}

/// Transparent padding in a composed z-plane tile must not hide cells in lower planes.
pub(crate) fn image_cell_has_pixels(
    pixels: &DynamicImage,
    cells: (u16, u16),
    cell: (u16, u16),
) -> bool {
    if !pixels.color().has_alpha() {
        return true;
    }
    let (left, top, right, bottom) = image_cell_bounds(pixels, cells, cell);
    (top..bottom).any(|y| (left..right).any(|x| pixels.get_pixel(x, y).0[3] != 0))
}

/// Only fully opaque cells can discard lower capture layers.
pub(crate) fn image_cell_is_opaque(
    pixels: &DynamicImage,
    cells: (u16, u16),
    cell: (u16, u16),
) -> bool {
    if !pixels.color().has_alpha() {
        return true;
    }
    let (left, top, right, bottom) = image_cell_bounds(pixels, cells, cell);
    left < right
        && top < bottom
        && (top..bottom).all(|y| (left..right).all(|x| pixels.get_pixel(x, y).0[3] == 255))
}

fn image_cell_bounds(
    pixels: &DynamicImage,
    cells: (u16, u16),
    cell: (u16, u16),
) -> (u32, u32, u32, u32) {
    let (width, height) = pixels.dimensions();
    let bounds = |index: u16, length: u32, count: u16| {
        let start = u64::from(index) * u64::from(length) / u64::from(count);
        let end = ((u64::from(index) + 1) * u64::from(length)).div_ceil(u64::from(count));
        (start as u32, end.min(u64::from(length)) as u32)
    };
    let (left, right) = bounds(cell.0, width, cells.0);
    let (top, bottom) = bounds(cell.1, height, cells.1);
    (left, top, right, bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A base64 direct-transmission command for a `width` x `height` solid RGB image.
    fn rgb_command(keys: &str, width: u32, height: u32) -> Vec<u8> {
        let pixels = vec![0xa0u8; (width * height * 3) as usize];
        let payload = BASE64.encode(pixels);
        format!("\x1b_Gf=24,s={width},v={height},t=d,{keys};{payload}\x1b\\").into_bytes()
    }

    /// A cache key that missed a changed byte would leave a stale frame on screen, and one that
    /// ignored position would do the same for a frame whose content merely moved.
    #[test]
    fn the_payload_hash_separates_frames_that_differ_anywhere() {
        // Longer than one 32-byte block, and deliberately not a whole number of them, so the
        // block loop, the word remainder and the byte tail are all exercised.
        let base: Vec<u8> = (0..205u32).map(|byte| byte as u8).collect();
        let hash = hash_payload(24, &base);

        for index in [0usize, 7, 8, 31, 32, 100, 199, 200, 204] {
            let mut changed = base.clone();
            changed[index] ^= 0x01;
            assert_ne!(
                hash_payload(24, &changed),
                hash,
                "a byte at {index} changed without changing the hash"
            );
        }

        assert_ne!(
            hash_payload(32, &base),
            hash,
            "the format is part of the identity"
        );
        assert_ne!(
            hash_payload(24, &base[..204]),
            hash,
            "the length is part of the identity"
        );

        let mut swapped = base.clone();
        swapped.swap(0, 8);
        assert_ne!(
            hash_payload(24, &swapped),
            hash,
            "two words exchanged is a different frame, not the same one reordered"
        );
        assert_eq!(hash_payload(24, &base), hash, "and it is stable");
    }

    #[test]
    fn file_storage_retains_immutable_pixels_and_replays_without_decoding() {
        use std::io::Write;
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255].repeat(200)).unwrap();
        let mut graphics = TerminalGraphics::default();
        graphics.set_file_storage_enabled(true);
        let command = GraphicsCommand {
            action: GraphicsAction::TransmitAndDisplay,
            medium: GraphicsMedium::File,
            quiet: 2,
            format: 32,
            width: 10,
            height: 20,
            id: 7,
            payload: source.path().to_str().unwrap().as_bytes().to_vec(),
            ..GraphicsCommand::default()
        };
        graphics.apply(command, context());
        let stored = &graphics.images[&7];
        let ImageSource::File { decoded, .. } = &stored.image.source else {
            panic!("expected file-backed image");
        };
        assert!(decoded.get().is_none());
        std::fs::write(source.path(), [9, 8, 7, 255].repeat(200)).unwrap();
        drop(source);
        let mut replay = Vec::new();
        graphics.write_replay_transmissions(&mut replay).unwrap();
        assert!(
            decoded.get().is_none(),
            "replay reads files without populating the pixel cache"
        );
        let mut restored = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &replay);
        for command in commands {
            restored.apply(command, context());
        }
        assert_eq!(
            restored.images[&7].image.pixels().unwrap().as_bytes(),
            &[1, 2, 3, 255].repeat(200)
        );
        let visible = graphics.visible(0, 0, 24, 80, false);
        let composed = composite::composite_terminal_images(&visible, 80, 24);
        assert!(composed[0].image.file_pixels().is_some());
        assert!(decoded.get().is_none(), "aligned frames bypass composition");
        let snapshot = stored.image.clone();
        let first = stored.image.pixels().unwrap();
        assert!(Arc::ptr_eq(first, snapshot.pixels().unwrap()));
    }

    #[test]
    fn large_file_frames_survive_inline_replay_without_decoding() {
        use std::io::{Seek, SeekFrom, Write};
        let (width, height) = (8192, 1025);
        let bytes = (width * height * 4) as usize;
        assert!(bytes > 32 * 1024 * 1024 && bytes < MAX_TRANSMIT_BYTES);
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.as_file().set_len(bytes as u64).unwrap();
        source.write_all(&[0xab]).unwrap();
        source.seek(SeekFrom::End(-1)).unwrap();
        source.write_all(&[0xcd]).unwrap();
        let command = GraphicsCommand {
            medium: GraphicsMedium::File,
            quiet: 2,
            format: 32,
            width,
            height,
            id: 7,
            payload: source.path().to_str().unwrap().as_bytes().to_vec(),
            ..GraphicsCommand::default()
        };
        let mut graphics = TerminalGraphics::default();
        graphics.set_file_storage_enabled(true);
        graphics.set_budget(bytes - 1);
        assert!(graphics.snapshot_file(&command, &command.payload).is_none());
        graphics.set_budget(bytes);
        graphics.apply(command, context());
        let ImageSource::File { decoded, .. } = &graphics.images[&7].image.source else {
            panic!("large frame must remain file-backed");
        };

        #[derive(Default)]
        struct Replay {
            scanner: GraphicsScanner,
            graphics: TerminalGraphics,
        }
        impl Write for Replay {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let (_, commands) = scan_all(&mut self.scanner, bytes);
                for command in commands {
                    self.graphics.apply(command, context());
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut replay = Replay::default();
        graphics.write_replay_transmissions(&mut replay).unwrap();
        assert!(decoded.get().is_none());
        let stored = &replay.graphics.images[&7];
        assert_eq!(stored.bytes, bytes);
        let ImageSource::Deferred { input, decoded } = &stored.image.source else {
            panic!("inline replay must defer decoding");
        };
        assert!(decoded.get().is_none());
        let payload = input.payload.lock().unwrap();
        let payload = payload.as_ref().unwrap();
        assert_eq!(payload.len(), bytes);
        assert_eq!((payload[0], payload[bytes - 1]), (0xab, 0xcd));
    }

    #[test]
    fn file_storage_replacement_reclaims_previous_frame() {
        use std::io::Write;
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255]).unwrap();
        let mut graphics = TerminalGraphics::default();
        graphics.set_file_storage_enabled(true);
        let command = GraphicsCommand {
            medium: GraphicsMedium::File,
            quiet: 2,
            format: 32,
            width: 1,
            height: 1,
            id: 7,
            payload: source.path().to_str().unwrap().as_bytes().to_vec(),
            ..GraphicsCommand::default()
        };
        graphics.apply(command.clone(), context());
        let first = Arc::downgrade(graphics.images[&7].image.file_pixels().unwrap());
        for _ in 0..60 {
            graphics.apply(command.clone(), context());
        }
        assert!(first.upgrade().is_none());
        assert_eq!(graphics.images.len(), 1);
        assert_eq!(graphics.used_bytes, 4);
        let last = Arc::downgrade(graphics.images[&7].image.file_pixels().unwrap());
        graphics.reset();
        assert!(last.upgrade().is_none());
    }

    #[test]
    fn reset_and_disable_release_the_old_snapshot_pool() {
        let mut graphics = TerminalGraphics::default();
        graphics.set_file_storage_enabled(true);
        let previous = Arc::downgrade(&graphics.file_pool);
        graphics.reset();
        assert!(previous.upgrade().is_none());
        let previous = Arc::downgrade(&graphics.file_pool);
        graphics.set_file_storage_enabled(false);
        assert!(previous.upgrade().is_none());
    }

    #[test]
    fn file_storage_respects_disabled_file_media() {
        use std::io::Write;
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255]).unwrap();
        let mut graphics = TerminalGraphics::default();
        graphics.set_file_storage_enabled(true);
        graphics.set_media_policy(GraphicsMediaPolicy::NONE);
        graphics.apply(
            GraphicsCommand {
                medium: GraphicsMedium::File,
                quiet: 2,
                format: 32,
                width: 1,
                height: 1,
                id: 7,
                payload: source.path().to_str().unwrap().as_bytes().to_vec(),
                ..GraphicsCommand::default()
            },
            context(),
        );
        assert!(graphics.images.is_empty());
    }

    /// Deferring a decode moves the moment a bad payload is noticed to the first draw, so it is
    /// allowed only where nobody is listening for the verdict and the size is already known.
    #[test]
    fn only_a_quiet_raw_transmission_may_have_its_decode_deferred() {
        let raw_quiet = GraphicsCommand {
            quiet: 2,
            format: 24,
            width: 4,
            height: 4,
            ..GraphicsCommand::default()
        };
        assert_eq!(deferrable(&raw_quiet), Some((4, 4, 3)));
        assert_eq!(
            deferrable(&GraphicsCommand {
                format: 32,
                ..raw_quiet.clone()
            }),
            Some((4, 4, 4)),
            "an alpha channel is still raw"
        );

        for quiet in [0, 1] {
            assert_eq!(
                deferrable(&GraphicsCommand {
                    quiet,
                    ..raw_quiet.clone()
                }),
                None,
                "q={quiet} still hears about a payload that does not decode"
            );
        }
        assert_eq!(
            deferrable(&GraphicsCommand {
                format: 100,
                ..raw_quiet.clone()
            }),
            None,
            "a PNG only tells the decoder how big it is"
        );
        assert_eq!(
            deferrable(&GraphicsCommand {
                width: 0,
                ..raw_quiet.clone()
            }),
            None,
            "no declared size to lay out against"
        );
    }

    /// The pixels a deferred decode produces are the pixels an immediate one would have.
    #[test]
    fn a_deferred_decode_yields_the_same_image() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("q=2,i=7,a=T", 3, 2));
        for command in commands {
            graphics.apply(command, context());
        }
        let stored = &graphics.images.get(&7).expect("stored image").image;
        assert!(
            matches!(stored.source, ImageSource::Deferred { .. }),
            "a quiet raw transmission is kept undecoded"
        );
        // Declared before anything is decoded, because layout asks long before the first draw.
        assert_eq!((stored.width(), stored.height()), (3, 2));
        let pixels = stored.pixels().expect("decodes on demand");
        assert_eq!(pixels.width(), 3);
        assert_eq!(pixels.height(), 2);
        assert_eq!(pixels.to_rgb8().as_raw(), &vec![0xa0u8; 3 * 2 * 3]);
    }

    #[test]
    fn snapshots_share_one_decode_and_release_the_consumed_upload() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("q=2,i=7,a=T", 3, 2));
        for command in commands {
            graphics.apply(command, context());
        }
        let stored = &graphics.images.get(&7).unwrap().image;
        let first = stored.clone();
        let second = stored.clone();
        let ImageSource::Deferred { input, .. } = &stored.source else {
            panic!("deferred source");
        };
        let buffer = input.payload.lock().unwrap().as_ref().unwrap().as_ptr();
        let first_pixels = first.pixels().unwrap();
        assert!(Arc::ptr_eq(first_pixels, second.pixels().unwrap()));
        assert!(Arc::ptr_eq(first_pixels, stored.pixels().unwrap()));
        assert!(
            input.payload.lock().unwrap().is_none(),
            "the decoded source must release its upload"
        );
        assert_eq!(
            first_pixels.as_rgb8().unwrap().as_raw().as_ptr(),
            buffer,
            "a raw upload becomes the decoded image without a full-frame copy"
        );
        let weak = Arc::downgrade(first_pixels);
        drop(first);
        drop(second);
        graphics.reset();
        assert!(
            weak.upgrade().is_none(),
            "dropping the screen releases the shared pixel buffer"
        );
    }

    #[test]
    fn replay_preserves_a_deferred_image_before_and_after_decoding() {
        let mut original = crate::widgets::TerminalScreen::new(8, 10, 0);
        original.process_bytes(&rgb_command("q=2,i=7,a=T", 3, 2));
        let before = original.export_replay_bytes();
        let snapshot = original.render_snapshot();
        let expected = snapshot.images[0].image.pixels().unwrap().to_rgba8();
        let after = original.export_replay_bytes();
        for replay in [before, after] {
            let mut restored = crate::widgets::TerminalScreen::new(8, 10, 0);
            restored.process_bytes(&replay);
            assert_eq!(
                restored.render_snapshot().images[0]
                    .image
                    .pixels()
                    .unwrap()
                    .to_rgba8(),
                expected
            );
        }
    }

    fn context() -> GraphicsContext {
        GraphicsContext {
            cursor_line: 0,
            cursor_col: 0,
            viewport_top_line: 0,
            alt_screen: false,
            cell: TerminalCellSize::new(10, 20),
            cols: 80,
            rows: 24,
        }
    }

    fn scan_all(scanner: &mut GraphicsScanner, bytes: &[u8]) -> (Vec<u8>, Vec<GraphicsCommand>) {
        let mut text = Vec::new();
        let mut commands = Vec::new();
        for segment in scanner.scan(bytes) {
            match segment {
                GraphicsSegment::Text(range) => text.extend_from_slice(&bytes[range]),
                GraphicsSegment::ApcStart => {}
                GraphicsSegment::HeldEscape => text.push(0x1b),
                GraphicsSegment::Command(command) => commands.push(*command),
                GraphicsSegment::Wire(_) => unreachable!("wire recording disabled"),
            }
        }
        (text, commands)
    }

    #[test]
    fn image_stream_namespaces_are_unique_per_screen_and_reset() {
        let mut first = TerminalGraphics::default();
        let second = TerminalGraphics::default();
        assert_ne!(first.stream_namespace, second.stream_namespace);

        let before_reset = first.stream_namespace;
        first.reset();
        assert_ne!(first.stream_namespace, before_reset);
        assert_ne!(first.stream_namespace, second.stream_namespace);
    }

    #[test]
    fn scanner_lifts_commands_out_of_surrounding_text() {
        let mut scanner = GraphicsScanner::default();
        let mut stream = b"before".to_vec();
        stream.extend_from_slice(&rgb_command("a=T", 2, 2));
        stream.extend_from_slice(b"after");

        let (text, commands) = scan_all(&mut scanner, &stream);
        assert_eq!(text, b"beforeafter");
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].action, GraphicsAction::TransmitAndDisplay);
        assert_eq!(commands[0].payload.len(), 2 * 2 * 3);
    }

    #[test]
    fn scanner_survives_a_command_split_across_chunks() {
        let command = rgb_command("a=T", 2, 2);
        // Every split point must produce the same command: the PTY chooses where chunks land.
        for split in 1..command.len() {
            let mut scanner = GraphicsScanner::default();
            let (head_text, head) = scan_all(&mut scanner, &command[..split]);
            let (tail_text, tail) = scan_all(&mut scanner, &command[split..]);
            assert!(
                head_text.is_empty() && tail_text.is_empty(),
                "split at {split} leaked graphics bytes into the grid stream"
            );
            assert_eq!(
                head.len() + tail.len(),
                1,
                "split at {split} lost or duplicated the command"
            );
        }
    }

    /// What a scan produced, with text merged so chunking alone cannot change it.
    fn scan_record(scanner: &mut GraphicsScanner, chunks: &[&[u8]]) -> Vec<(u8, Vec<u8>)> {
        let mut record: Vec<(u8, Vec<u8>)> = Vec::new();
        let mut push = |kind: u8, bytes: &[u8]| match record.last_mut() {
            Some((0, text)) if kind == 0 => text.extend_from_slice(bytes),
            _ => record.push((kind, bytes.to_vec())),
        };
        for chunk in chunks {
            for segment in scanner.scan(chunk) {
                match segment {
                    GraphicsSegment::Text(range) => push(0, &chunk[range]),
                    GraphicsSegment::ApcStart => {}
                    GraphicsSegment::HeldEscape => push(0, b"\x1b"),
                    GraphicsSegment::Wire(bytes) => push(1, &bytes),
                    GraphicsSegment::Command(command) => {
                        let mut description = command.payload.clone();
                        description.extend(command.wire.unwrap_or_default());
                        description.push(command.malformed as u8);
                        push(2, &description);
                    }
                }
            }
        }
        record
    }

    #[test]
    fn bulk_body_scanning_matches_byte_at_a_time_scanning() {
        let mut stream = b"text".to_vec();
        stream.extend(rgb_command("a=T", 2, 2));
        stream.extend(b"\x1b_Ga=q,f=24,s=1,v=1;AAAA\x07bell-ended");
        stream.extend(b"\x1b_Ga=T,f=24;AAAA\x18cancelled\x1b_Ga=T;AA\x1aAA\x1b\\");
        stream.extend(b"\x1b_Xnot graphics\x1b\\\x1b[0mtail\x1b");
        for record_output in [false, true] {
            let mut whole = GraphicsScanner::default();
            whole.set_record_output(record_output);
            let mut bytewise = whole.clone();
            let expected = scan_record(&mut whole, &[&stream]);
            let single: Vec<&[u8]> = stream.chunks(1).collect();
            assert_eq!(scan_record(&mut bytewise, &single), expected);
        }
    }

    #[test]
    fn bulk_body_scanning_keeps_the_body_limit_exact() {
        for extra in [0, 1] {
            let mut stream = b"\x1b_Ga=q;".to_vec();
            stream.resize(2 + MAX_APC_BYTES + extra, b'A');
            stream.extend(b"\x1b\\after");
            let mut whole = GraphicsScanner::default();
            let mut chunked = whole.clone();
            let expected = scan_record(&mut whole, &[&stream]);
            let chunks: Vec<&[u8]> = stream.chunks(1024 * 1024 + 7).collect();
            assert_eq!(scan_record(&mut chunked, &chunks), expected);
            let commands = expected.iter().filter(|(kind, _)| *kind == 2).count();
            assert_eq!(
                commands,
                1 - extra,
                "a body of the limit is kept, one over is not"
            );
        }
    }

    #[test]
    fn escape_that_is_not_a_command_reaches_the_grid() {
        let mut scanner = GraphicsScanner::default();
        // Split so the chunk ends on the bare ESC, the case `is_plain` must refuse.
        assert!(!scanner.is_plain(b"red\x1b"));
        let (first, _) = scan_all(&mut scanner, b"red\x1b");
        let (second, commands) = scan_all(&mut scanner, b"[0m");
        let mut text = first;
        text.extend_from_slice(&second);
        assert_eq!(text, b"red\x1b[0m");
        assert!(commands.is_empty());
    }

    #[test]
    fn non_graphics_apc_is_swallowed_like_the_vt_parser_would() {
        let mut scanner = GraphicsScanner::default();
        let (text, commands) = scan_all(&mut scanner, b"a\x1b_Xsomething\x1b\\b");
        assert_eq!(text, b"ab");
        assert!(commands.is_empty());
    }

    #[test]
    fn transmit_and_display_places_the_image_and_moves_the_cursor() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        // 30x40 pixels in 10x20 cells is 3 columns by 2 rows.
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,i=7", 30, 40));

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(outcome.advance, Some((2, 3)));

        let visible = graphics.visible(0, 0, 24, 80, false);
        assert_eq!(visible.len(), 1);
        assert_eq!((visible[0].row, visible[0].col), (0, 0));
        assert_eq!((visible[0].rows, visible[0].cols), (2, 3));
    }

    #[test]
    fn explicit_cell_size_overrides_the_pixel_size() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,c=8,r=4", 30, 40));

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(outcome.advance, Some((4, 8)));
    }

    #[test]
    fn explicit_axes_stretch_crops_and_single_axes_preserve_aspect_ratio() {
        let ctx = GraphicsContext {
            cell: TerminalCellSize::new(14, 32),
            ..context()
        };
        let command = GraphicsCommand {
            cols: 1,
            rows: 1,
            ..GraphicsCommand::default()
        };
        assert_eq!(placement_geometry(&command, ctx, (13, 32)).size, (14, 32));
        let command = GraphicsCommand { rows: 0, ..command };
        assert_eq!(placement_geometry(&command, ctx, (7, 16)).size, (14, 32));
        let command = GraphicsCommand {
            cols: 0,
            rows: 1,
            ..command
        };
        assert_eq!(placement_geometry(&command, ctx, (7, 16)).size, (14, 32));
    }

    #[test]
    fn explicit_axes_match_kitty_ordinary_placement_with_offsets() {
        // Kitty's test_image_put displays a 3x5 crop in ten 10x20 cells, one row high,
        // with offsets (3, 1). Its destination bounds are 97x19, rather than aspect-fitted.
        // https://github.com/kovidgoyal/kitty/blob/72ffcb5733b2e69c484840c0868690247eb744d6/kitty_tests/graphics.py#L901-L914
        let geometry = placement_geometry(
            &GraphicsCommand {
                cols: 10,
                rows: 1,
                pixel_x: 3,
                pixel_y: 1,
                ..GraphicsCommand::default()
            },
            GraphicsContext {
                cell: TerminalCellSize::new(10, 20),
                ..context()
            },
            (3, 5),
        );
        assert_eq!(geometry.size, (97, 19));
        assert_eq!(geometry.offset, (3, 1));
        assert_eq!(geometry.requested_cells, (10, 1));
    }

    #[test]
    fn placement_pressure_evicts_stale_screens_then_offscreen_before_visible_cells() {
        let mut graphics = TerminalGraphics::default();
        let mut ctx = GraphicsContext {
            cols: 40,
            rows: 16,
            ..context()
        };
        graphics.apply(
            GraphicsCommand {
                action: GraphicsAction::Transmit,
                id: 7,
                quiet: 2,
                format: 24,
                width: 1,
                height: 1,
                payload: vec![1, 2, 3],
                ..GraphicsCommand::default()
            },
            ctx,
        );
        let limit = usize::from(ctx.cols) * usize::from(ctx.rows) * 2;
        for id in 1..=limit as u32 {
            graphics.apply(
                GraphicsCommand {
                    action: GraphicsAction::Display,
                    id: 7,
                    placement: id,
                    cols: 1,
                    rows: 1,
                    quiet: 2,
                    no_cursor_move: true,
                    ..GraphicsCommand::default()
                },
                ctx,
            );
        }
        // The oldest placement is visible. Later entries on a stale screen and below the viewport
        // must go first, even though the visible placement would otherwise be FIFO's victim.
        graphics.placements[10].alt_screen = true;
        graphics.placements[20].line = 100;
        for id in limit as u32 + 1..=limit as u32 + 2 {
            ctx.cursor_col = 1;
            graphics.apply(
                GraphicsCommand {
                    action: GraphicsAction::Display,
                    id: 7,
                    placement: id,
                    cols: 1,
                    rows: 1,
                    quiet: 2,
                    no_cursor_move: true,
                    ..GraphicsCommand::default()
                },
                ctx,
            );
        }
        assert_eq!(graphics.placements.len(), limit);
        assert!(graphics.placements.iter().any(|p| p.placement_id == 1));
        assert!(!graphics.placements.iter().any(|p| p.placement_id == 11));
        assert!(!graphics.placements.iter().any(|p| p.placement_id == 21));
    }

    #[test]
    fn placement_index_follows_replacements_and_deletes() {
        let mut graphics = TerminalGraphics::default();
        let ctx = context();
        graphics.apply(
            GraphicsCommand {
                action: GraphicsAction::Transmit,
                id: 7,
                quiet: 2,
                format: 24,
                width: 1,
                height: 1,
                payload: vec![1, 2, 3],
                ..GraphicsCommand::default()
            },
            ctx,
        );
        let place = |graphics: &mut TerminalGraphics, placement, col| {
            graphics.apply(
                GraphicsCommand {
                    action: GraphicsAction::Display,
                    id: 7,
                    placement,
                    quiet: 2,
                    no_cursor_move: true,
                    ..GraphicsCommand::default()
                },
                GraphicsContext {
                    cursor_col: col,
                    ..ctx
                },
            );
        };
        place(&mut graphics, 1, 0);
        place(&mut graphics, 2, 1);
        let serial = graphics.placements[0].serial;
        // Same ids: replaced in place of a second entry, keeping its serial, and moved last.
        place(&mut graphics, 1, 5);
        assert_eq!(graphics.placements.len(), 2);
        assert_eq!(graphics.placements[1].placement_id, 1);
        assert_eq!(graphics.placements[1].col, 5);
        assert_eq!(graphics.placements[1].serial, serial);
        // A delete removes the key too, so placing the same ids again makes a new placement.
        graphics.apply(
            GraphicsCommand {
                action: GraphicsAction::Delete,
                delete: b'i',
                id: 7,
                placement: 1,
                quiet: 2,
                ..GraphicsCommand::default()
            },
            ctx,
        );
        assert_eq!(graphics.placements.len(), 1);
        assert_eq!(graphics.placements.keys.len(), 1);
        place(&mut graphics, 1, 3);
        assert_eq!(graphics.placements.len(), 2);
        assert_ne!(graphics.placements[1].serial, serial);
        assert_eq!(graphics.placements.keys.len(), graphics.placements.len());
    }

    #[test]
    fn suppressed_cursor_movement_still_places() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,C=1", 30, 40));

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(outcome.advance, None);
        assert_eq!(graphics.visible(0, 0, 24, 80, false).len(), 1);
    }

    #[test]
    fn a_probe_is_answered_without_storing_anything() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=q,i=31", 1, 1));

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(
            outcome.response.as_deref(),
            Some(b"\x1b_Gi=31;OK\x1b\\".as_ref())
        );
        assert!(graphics.visible(0, 0, 24, 80, false).is_empty());
    }

    /// Write a frame where a child would leave one, and return the `t=f` command naming it.
    fn out_of_band_frame(name: &str, width: u32, height: u32) -> (std::path::PathBuf, Vec<u8>) {
        let path = std::env::temp_dir().join(format!("tui-lipan-oob-{name}"));
        std::fs::write(&path, vec![0x7fu8; (width * height * 4) as usize]).expect("write frame");
        let named = BASE64.encode(path.to_string_lossy().as_bytes());
        let escape =
            format!("\x1b_Ga=T,t=f,f=32,s={width},v={height},i=7;{named}\x1b\\").into_bytes();
        (path, escape)
    }

    #[test]
    fn a_file_the_child_named_is_read_instead_of_the_escape_payload() {
        let (path, escape) = out_of_band_frame("read", 4, 3);
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &escape);

        let outcome = graphics.apply(commands[0].clone(), context());
        let response = String::from_utf8(outcome.response.expect("a report")).unwrap();
        assert!(response.contains("OK"), "unexpected report: {response}");

        let placed = graphics.visible(0, 0, 24, 80, false);
        assert_eq!(placed.len(), 1);
        assert_eq!((placed[0].image.width(), placed[0].image.height()), (4, 3));
        assert!(path.exists(), "t=f leaves the frame for the next reader");
        std::fs::remove_file(&path).ok();
    }

    /// A child that rewrites a file in place (a ring of paths) would hash as the same frame if
    /// identity were the path, and hashing the pixels would spend a scrolling pane's remaining
    /// budget on a walk whose answer we already know: this is a new transmission.
    #[test]
    fn a_named_file_rewritten_in_place_is_a_new_frame() {
        let (path, escape) = out_of_band_frame("rewrite", 4, 3);
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();

        let (_, first) = scan_all(&mut scanner, &escape);
        graphics.apply(first[0].clone(), context());
        let first_hash = graphics.images.get(&7).expect("stored").image.source_hash();

        std::fs::write(&path, vec![0x11u8; 4 * 3 * 4]).expect("rewrite");
        let (_, second) = scan_all(&mut scanner, &escape);
        graphics.apply(second[0].clone(), context());
        let second_hash = graphics
            .images
            .get(&7)
            .expect("replaced")
            .image
            .source_hash();

        assert_ne!(
            first_hash, second_hash,
            "the same path with new pixels must miss the render cache"
        );
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_screen_that_only_tracks_metadata_answers_without_claiming_the_source() {
        let (path, escape) = out_of_band_frame("metadata", 4, 3);
        let mut graphics = TerminalGraphics::default();
        graphics.set_storage_enabled(false);
        let mut scanner = GraphicsScanner::default();
        scanner.set_decode_payload(false);
        let (_, commands) = scan_all(&mut scanner, &escape);

        let outcome = graphics.apply(commands[0].clone(), context());
        let response = String::from_utf8(outcome.response.expect("a report")).unwrap();
        assert!(response.contains("OK"), "unexpected report: {response}");
        assert_eq!(graphics.image_dimensions.get(&7), Some(&(4, 3)));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_policy_without_consuming_media_keeps_the_re_readable_one() {
        let (path, escape) = out_of_band_frame("policy", 2, 2);
        let mut graphics = TerminalGraphics::default();
        graphics.set_media_policy(GraphicsMediaPolicy::SHARED);
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &escape);
        let outcome = graphics.apply(commands[0].clone(), context());
        let response = String::from_utf8(outcome.response.expect("a report")).unwrap();
        assert!(response.contains("OK"), "unexpected report: {response}");

        let claiming = escape
            .windows(4)
            .position(|window| window == b"t=f,")
            .map(|at| {
                let mut bytes = escape.clone();
                bytes[at + 2] = b't';
                bytes
            })
            .expect("the escape names its medium");
        let (_, commands) = scan_all(&mut scanner, &claiming);
        let outcome = graphics.apply(commands[0].clone(), context());
        let response = String::from_utf8(outcome.response.expect("a report")).unwrap();
        assert!(
            response.contains("ENOTSUPP"),
            "unexpected report: {response}"
        );
        assert!(
            path.exists(),
            "a refused medium must not consume the source"
        );
        std::fs::remove_file(&path).ok();
    }

    /// The exchange a child uses to decide how it will send every later frame. It asks with one
    /// pixel in each medium it can produce, and the cheapest medium that answers `OK` is the one it
    /// commits to. Answering the file probe with an error is what makes a sender fall back to
    /// pasting compressed pixels into the stream, so this answer is worth a frame rate.
    #[test]
    fn a_capability_probe_for_a_file_is_answered_from_the_file() {
        let (path, _) = out_of_band_frame("probe", 1, 1);
        let named = BASE64.encode(path.to_string_lossy().as_bytes());
        let probe = format!("\x1b_Gi=300,a=q,t=f,f=32,s=1,v=1;{named}\x1b\\").into_bytes();
        let mut graphics = TerminalGraphics::default();
        graphics.set_media_policy(GraphicsMediaPolicy::SHARED);
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &probe);

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(
            outcome.response.as_deref(),
            Some(b"\x1b_Gi=300;OK\x1b\\".as_ref())
        );
        assert!(path.exists(), "a probe must not consume what it asks about");
        std::fs::remove_file(&path).ok();
    }

    /// Both ends of the shared-memory medium, checked against each other: the sequences this
    /// framework writes to a host are parsed by the same framework's terminal. A malformed query
    /// would be answered `EINVAL` rather than `OK`, which reads as "the host does not support it" and
    /// would silently keep every frame on the inline path forever.
    #[cfg(all(unix, feature = "terminal-images", not(target_arch = "wasm32")))]
    #[test]
    fn the_named_frame_sequences_this_writes_to_a_host_are_the_ones_it_reads() {
        use crate::backend::shared_frame::{Medium, SharedFrame, kitty_frame_probe};
        use crate::render::renderers::image::kitty_transmit_shared_memory;

        for medium in [Medium::SharedMemory, Medium::TempFile] {
            let (mut probe_frame, query) = kitty_frame_probe(300, medium).expect("probe frame");
            probe_frame.handed_over();
            let mut graphics = TerminalGraphics::default();
            let mut scanner = GraphicsScanner::default();
            let (_, commands) = scan_all(&mut scanner, query.as_bytes());
            let outcome = graphics.apply(commands[0].clone(), context());
            assert_eq!(
                outcome.response.as_deref(),
                Some(b"\x1b_Gi=300;OK\x1b\\".as_ref()),
                "the {medium:?} probe a host is asked with has to be a transmission it can answer"
            );

            let mut frame = SharedFrame::write_in(medium, &[0x40u8; 4 * 3 * 3]).expect("frame");
            let transmit = kitty_transmit_shared_memory(
                frame.name(),
                frame.medium(),
                4,
                3,
                24,
                7,
                crate::render::layout::Size::new(6, 2),
            );
            frame.handed_over();
            let (_, commands) = scan_all(&mut scanner, transmit.as_bytes());
            graphics.apply(commands[0].clone(), context());

            // A `U=1` transmission draws nothing where it happens, so what proves it arrived is the
            // stored image the placeholder cells will later name.
            let stored = graphics.images.get(&7).expect("stored under its own id");
            assert_eq!((stored.image.width(), stored.image.height()), (4, 3));

            // And the cell box travels with it. The renderer transmits a frame at whatever
            // resolution it arrived in and leaves the fitting to the terminal, so the box has to be
            // what placeholder positions are read against: against the pixels' own cell grid
            // instead, these six columns of a four-pixel-wide image would each claim a whole cell's
            // worth and show the first fraction of it magnified.
            let placement = whole_box_placement(&graphics, 7, 6, 2);
            assert_eq!((placement.cols, placement.rows), (6, 2));
            let crop = placement.source_crop.expect("a source region");
            assert_eq!((crop.x, crop.y, crop.width, crop.height), (0, 0, 4, 3));
        }
    }

    /// A named frame is never a continuation chunk: one arriving after a direct run whose sender
    /// was killed mid-frame is a new transmission, as in kitty, not data appended to that run.
    #[cfg(all(unix, feature = "terminal-images", not(target_arch = "wasm32")))]
    #[test]
    fn an_out_of_band_transmission_abandons_an_unfinished_direct_run() {
        use crate::backend::shared_frame::SharedFrame;

        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        // The first chunk of a direct frame whose sender was killed before the rest.
        let (_, commands) = scan_all(
            &mut scanner,
            b"\x1b_Ga=T,f=24,s=2,v=1,C=1,q=2,m=1;AAAA\x1b\\",
        );
        graphics.apply(commands[0].clone(), context());
        assert!(graphics.pending.is_some());

        let mut frame = SharedFrame::write(&[0x40u8; 3 * 4 * 2]).expect("frame");
        let name = BASE64.encode(frame.name());
        frame.handed_over();
        let escape = format!("\x1b_Ga=T,t=s,f=24,s=4,v=2,C=1,q=2,m=1;{name}\x1b\\");
        let (_, commands) = scan_all(&mut scanner, escape.as_bytes());
        graphics.apply(commands[0].clone(), context());

        assert!(graphics.pending.is_none(), "the cut-off run is gone");
        let stored: Vec<_> = graphics.images.values().collect();
        assert_eq!(stored.len(), 1, "only the shared-memory frame is stored");
        assert_eq!((stored[0].image.width(), stored[0].image.height()), (4, 2));
        let pixels = stored[0].image.pixels().expect("the frame decodes");
        assert!(pixels.to_rgb8().pixels().all(|px| px.0 == [0x40; 3]));
    }

    /// Nor does a run already poisoned by a malformed chunk swallow the next named frame.
    #[cfg(all(unix, feature = "terminal-images", not(target_arch = "wasm32")))]
    #[test]
    fn an_out_of_band_transmission_ends_a_discarded_run() {
        use crate::backend::shared_frame::SharedFrame;

        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, b"\x1b_Ga=T,f=24,s=4,v=2,q=2,m=1;!!!!\x1b\\");
        graphics.apply(commands[0].clone(), context());
        assert!(graphics.discarding_run);

        let mut frame = SharedFrame::write(&[0x40u8; 3 * 4 * 2]).expect("frame");
        let name = BASE64.encode(frame.name());
        frame.handed_over();
        let escape = format!("\x1b_Ga=T,t=s,f=24,s=4,v=2,C=1,q=2;{name}\x1b\\");
        let (_, commands) = scan_all(&mut scanner, escape.as_bytes());
        graphics.apply(commands[0].clone(), context());

        assert!(!graphics.discarding_run);
        assert_eq!(
            graphics.images.len(),
            1,
            "the shared-memory frame is stored"
        );
    }

    /// `m=1` only chunks a direct transmission. mpv's `--vo-kitty-use-shm=yes` names each frame in
    /// one escape that still carries `m=1`; kitty ignores the flag for every other medium and loads
    /// the frame, so treating it as the start of a run would leave the pane blank, silently under
    /// `q=2`.
    #[cfg(all(unix, feature = "terminal-images", not(target_arch = "wasm32")))]
    #[test]
    fn an_out_of_band_transmission_ignores_the_chunking_flag() {
        use crate::backend::shared_frame::SharedFrame;

        let mut frame = SharedFrame::write(&[0x40u8; 3 * 4 * 2]).expect("frame");
        let name = BASE64.encode(frame.name());
        frame.handed_over();
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let escape = format!("\x1b_Ga=T,t=s,f=24,s=4,v=2,C=1,q=2,m=1;{name}\x1b\\");
        let (_, commands) = scan_all(&mut scanner, escape.as_bytes());
        graphics.apply(commands[0].clone(), context());

        assert!(
            graphics.pending.is_none(),
            "no run is waiting for more chunks"
        );
        let stored = graphics
            .images
            .values()
            .next()
            .expect("the frame is stored");
        assert_eq!((stored.image.width(), stored.image.height()), (4, 2));
    }

    /// The placement a full box of placeholder cells resolves to, which is what a host showing the
    /// image actually draws from.
    #[cfg(feature = "terminal-images")]
    fn whole_box_placement(
        graphics: &TerminalGraphics,
        image_id: u32,
        cols: u16,
        rows: u16,
    ) -> TerminalImagePlacement {
        let cells: Vec<PlaceholderCell> = (0..rows)
            .flat_map(|row| {
                (0..cols).map(move |col| {
                    PlaceholderCell::new(row, col, image_id, &[diacritic(row), diacritic(col)])
                })
            })
            .collect();
        let mut placements = graphics.placeholder_placements(
            &cells,
            TerminalCellSize::new(10, 20),
            PlaceholderViewport {
                top: 0,
                oldest: 0,
                rows,
                alternate: false,
            },
        );
        assert_eq!(placements.len(), 1, "one image, one rectangle of cells");
        placements.remove(0)
    }

    #[test]
    fn placeholder_owners_follow_retained_grid_origins_and_producer_placement_ids() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(
            &mut scanner,
            b"\x1b_Ga=T,U=1,i=7,p=9,c=2,r=2,f=24,s=2,v=2,q=2;YWJjYWJjYWJjYWJj\x1b\\",
        );
        graphics.apply(commands[0].clone(), context());
        let viewport = |top, oldest| PlaceholderViewport {
            top,
            oldest,
            rows: 1,
            alternate: false,
        };
        let mut first_cell = PlaceholderCell::new(0, 0, 7, &[diacritic(0), diacritic(0)]);
        first_cell.placement_id = 9;
        let first = graphics.placeholder_placements(
            &[first_cell],
            TerminalCellSize::new(1, 1),
            viewport(0, 0),
        );
        let mut scrolled_cell = PlaceholderCell::new(0, 0, 7, &[diacritic(1), diacritic(0)]);
        scrolled_cell.placement_id = 9;
        let scrolled = graphics.placeholder_placements(
            &[scrolled_cell],
            TerminalCellSize::new(1, 1),
            viewport(1, 0),
        );
        assert_eq!(first[0].placement_key(), scrolled[0].placement_key());
        assert!(Arc::ptr_eq(
            first[0].image.placement_lifetime.as_ref().unwrap(),
            scrolled[0].image.placement_lifetime.as_ref().unwrap()
        ));
        scrolled_cell.placement_id = 10;
        let different = graphics.placeholder_placements(
            &[scrolled_cell],
            TerminalCellSize::new(1, 1),
            viewport(1, 0),
        );
        assert_ne!(scrolled[0].placement_key(), different[0].placement_key());
        drop((first, scrolled, different));
        graphics.placeholder_placements(&[], TerminalCellSize::new(1, 1), viewport(100, 100));
        graphics.placeholder_placements(&[], TerminalCellSize::new(1, 1), viewport(100, 100));
        let lifetimes = graphics.placeholder_lifetimes.borrow();
        assert!(lifetimes.rows.is_empty());
        assert!(lifetimes.owners.is_empty());
    }

    #[test]
    fn out_of_band_transmission_is_refused_when_the_policy_allows_nothing() {
        let mut graphics = TerminalGraphics::default();
        graphics.set_media_policy(GraphicsMediaPolicy::NONE);
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, b"\x1b_Ga=T,t=f,i=3;L3RtcC9pbWcucG5n\x1b\\");

        let outcome = graphics.apply(commands[0].clone(), context());
        let response = String::from_utf8(outcome.response.expect("a refusal is reported")).unwrap();
        assert!(
            response.contains("ENOTSUPP"),
            "unexpected report: {response}"
        );
    }

    #[test]
    fn quiet_two_suppresses_even_failures() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, b"\x1b_Ga=T,t=f,q=2;Lw==\x1b\\");

        assert!(
            graphics
                .apply(commands[0].clone(), context())
                .response
                .is_none()
        );
    }

    #[test]
    fn chunked_transmission_reassembles_before_decoding() {
        let mut graphics = TerminalGraphics::default();
        let pixels = vec![0x40u8; 30 * 40 * 3];
        let encoded = BASE64.encode(&pixels);
        let (head, tail) = encoded.split_at(encoded.len() / 2);

        let mut scanner = GraphicsScanner::default();
        let mut stream = format!("\x1b_Ga=T,f=24,s=30,v=40,t=d,i=9,m=1;{head}\x1b\\").into_bytes();
        stream.extend_from_slice(format!("\x1b_Gm=0;{tail}\x1b\\").as_bytes());
        let (_, commands) = scan_all(&mut scanner, &stream);
        assert_eq!(commands.len(), 2);

        assert!(
            graphics
                .apply(commands[0].clone(), context())
                .advance
                .is_none()
        );
        let outcome = graphics.apply(commands[1].clone(), context());
        assert_eq!(outcome.advance, Some((2, 3)));
        assert_eq!(graphics.visible(0, 0, 24, 80, false).len(), 1);
    }

    #[test]
    fn prepared_named_media_hashes_the_name_not_the_acquired_bytes() {
        use std::io::Write as _;

        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&[1, 2, 3, 255].repeat(64)).unwrap();
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&encoder.finish().unwrap()).unwrap();
        let name = source.path().to_str().unwrap().as_bytes().to_vec();
        let mut command = GraphicsCommand {
            medium: GraphicsMedium::File,
            quiet: 2,
            format: 32,
            compressed: true,
            width: 8,
            height: 8,
            id: 7,
            payload: name.clone(),
            ..GraphicsCommand::default()
        };
        command.prepare_media(
            GraphicsMediaPolicy::SHARED,
            graphics_media::GraphicsRelayPolicy::None,
            false,
            None,
            None,
        );

        let mut graphics = TerminalGraphics::default();
        graphics.set_media_policy(GraphicsMediaPolicy::SHARED);
        graphics.apply(command, context());
        let expected = TerminalGraphics::default().named_source_identity(32, &name);
        assert_eq!(graphics.images[&7].image.source_hash, expected);
        assert_eq!(
            graphics.images[&7].image.pixels().unwrap().as_bytes(),
            &[1, 2, 3, 255].repeat(64)
        );
    }

    #[test]
    fn renderer_compressed_kitty_output_round_trips() {
        use std::io::Write as _;

        let pixels = vec![0x40u8; 30 * 40 * 4];
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&pixels).unwrap();
        let compressed = encoder.finish().unwrap();
        let wire = crate::render::renderers::image::kitty_transmit_compressed_for(
            &compressed,
            30,
            40,
            33,
            crate::render::layout::Size::new(5, 4),
            false,
        );

        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, wire.as_bytes());
        for command in commands {
            graphics.apply(command, context());
        }

        let decoded = graphics
            .images
            .get(&33)
            .unwrap()
            .image
            .pixels()
            .expect("pixels decode")
            .to_rgba8();
        assert_eq!(decoded.as_raw(), &pixels);
        let placement = whole_box_placement(&graphics, 33, 5, 4);
        let crop = placement.source_crop.expect("a source region");
        assert_eq!((crop.x, crop.y, crop.width, crop.height), (0, 0, 30, 40));
    }

    #[test]
    fn deleting_by_id_drops_the_placement() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,i=4", 30, 40));
        graphics.apply(commands[0].clone(), context());

        let (_, deletes) = scan_all(&mut scanner, b"\x1b_Ga=d,d=i,i=4;\x1b\\");
        graphics.apply(deletes[0].clone(), context());
        assert!(graphics.visible(0, 0, 24, 80, false).is_empty());
    }

    #[test]
    fn evicted_scrollback_pulls_placements_up_and_then_off() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T", 30, 40));
        let mut ctx = context();
        ctx.cursor_line = 5;
        graphics.apply(commands[0].clone(), ctx);

        graphics.drop_evicted(3);
        assert_eq!(graphics.visible(0, 0, 24, 80, false)[0].row, 2);

        // Two rows tall: evicting the top row leaves the bottom one, still on screen.
        graphics.drop_evicted(3);
        let placement = &graphics.visible(0, 0, 24, 80, false)[0];
        assert_eq!((placement.row, placement.rows), (-1, 2));

        // The placement only disappears once its last row is gone too.
        graphics.drop_evicted(4);
        assert!(graphics.visible(0, 0, 24, 80, false).is_empty());
    }

    #[test]
    fn alt_screen_placements_are_kept_apart_from_the_primary_ones() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,i=1", 30, 40));
        graphics.apply(commands[0].clone(), context());

        let (_, alt) = scan_all(&mut scanner, &rgb_command("a=T,i=2", 30, 40));
        let mut alt_ctx = context();
        alt_ctx.alt_screen = true;
        graphics.apply(alt[0].clone(), alt_ctx);

        assert_eq!(graphics.visible(0, 0, 24, 80, true).len(), 1);
        assert_eq!(graphics.visible(0, 0, 24, 80, false).len(), 1);

        graphics.clear_alt_screen();
        assert!(graphics.visible(0, 0, 24, 80, true).is_empty());
        assert_eq!(graphics.visible(0, 0, 24, 80, false).len(), 1);
    }

    #[test]
    fn the_budget_evicts_least_recently_used_images() {
        let mut graphics = TerminalGraphics::default();
        // Room for one 30x40 image's decoded pixels, and no more.
        graphics.set_budget(30 * 40 * 4);

        let mut scanner = GraphicsScanner::default();
        let (_, first) = scan_all(&mut scanner, &rgb_command("a=T,i=1", 30, 40));
        graphics.apply(first[0].clone(), context());
        let (_, second) = scan_all(&mut scanner, &rgb_command("a=T,i=2", 31, 40));
        graphics.apply(second[0].clone(), context());

        let visible = graphics.visible(0, 0, 24, 80, false);
        assert_eq!(visible.len(), 1, "the older image must have been evicted");
        assert_eq!(visible[0].image.width(), 31);
    }

    #[test]
    fn metadata_only_storage_preserves_image_cursor_movement() {
        let mut graphics = TerminalGraphics::default();
        graphics.set_storage_enabled(false);
        let mut scanner = GraphicsScanner::default();
        scanner.set_decode_payload(false);
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,i=7", 30, 40));
        assert!(commands[0].payload.is_empty());
        assert_eq!(commands[0].payload_len, 30 * 40 * 3);

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(outcome.advance, Some((2, 3)));
        assert!(!graphics.has_images());
        assert_eq!(graphics.image_dimensions.get(&7), Some(&(30, 40)));

        let (_, display) = scan_all(&mut scanner, b"\x1b_Ga=p,i=7;\x1b\\");
        assert_eq!(
            graphics.apply(display[0].clone(), context()).advance,
            Some((2, 3))
        );
    }

    /// `payload` in base64 without the `=` padding, the way Kitty's `icat` writes it.
    fn unpadded(payload: &[u8]) -> String {
        let encoded = BASE64.encode(payload);
        encoded.trim_end_matches('=').to_owned()
    }

    /// A PNG whose base64 needs padding, so sending it unpadded is a real difference.
    fn png_needing_padding() -> Vec<u8> {
        (1..16)
            .map(|width| {
                let mut png = Vec::new();
                image::DynamicImage::new_rgb8(width, 40)
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .unwrap();
                png
            })
            .find(|png| !png.len().is_multiple_of(3))
            .unwrap()
    }

    /// Kitty's `icat` sends its PNG unpadded and quiet, as one `a=T` command. Dropping it drew
    /// nothing and moved the cursor nowhere, which left only icat's trailing newline behind.
    #[test]
    fn an_unpadded_png_is_shown_on_every_kind_of_screen() {
        let png = png_needing_padding();
        let stream = format!("\x1b_Ga=T,q=2,f=100,X=4;{}\x1b\\", unpadded(&png)).into_bytes();
        for storage in [true, false] {
            let mut graphics = TerminalGraphics::default();
            graphics.set_storage_enabled(storage);
            let mut scanner = GraphicsScanner::default();
            scanner.set_decode_payload(storage);
            let (_, commands) = scan_all(&mut scanner, &stream);
            assert_eq!(commands.len(), 1, "storage={storage}");

            let outcome = graphics.apply(commands[0].clone(), context());
            assert_eq!(
                outcome.response, None,
                "q=2 hears nothing, storage={storage}"
            );
            assert_eq!(outcome.advance, Some((2, 1)), "storage={storage}");
        }
    }

    /// Only the last chunk of a run can end short of a whole group, and a screen that only counts
    /// the bytes has to arrive at the same size as one that decodes them.
    #[test]
    fn an_unpadded_final_chunk_completes_a_raw_transmission() {
        // RGBA, since three-byte pixels always fill whole groups.
        let pixels = vec![0x40u8; 50 * 70 * 4];
        assert!(!pixels.len().is_multiple_of(3));
        let encoded = unpadded(&pixels);
        let (head, tail) = encoded.split_at(encoded.len() / 8 * 4);
        let mut stream = format!("\x1b_Ga=T,f=32,s=50,v=70,i=9,m=1;{head}\x1b\\").into_bytes();
        stream.extend_from_slice(format!("\x1b_Gm=0;{tail}\x1b\\").as_bytes());

        for storage in [true, false] {
            let mut graphics = TerminalGraphics::default();
            graphics.set_storage_enabled(storage);
            let mut scanner = GraphicsScanner::default();
            scanner.set_decode_payload(storage);
            let (_, commands) = scan_all(&mut scanner, &stream);
            assert_eq!(
                commands.iter().map(|c| c.payload_len).sum::<usize>(),
                pixels.len(),
                "storage={storage}"
            );
            graphics.apply(commands[0].clone(), context());
            let outcome = graphics.apply(commands[1].clone(), context());
            assert_eq!(
                outcome.response.as_deref(),
                Some(&b"\x1b_Gi=9;OK\x1b\\"[..]),
                "storage={storage}"
            );
            assert_eq!(outcome.advance, Some((4, 5)), "storage={storage}");
        }
    }

    /// icat's `t=t` probe names its file in unpadded base64. It used to vanish without an answer;
    /// it has to be refused out loud, so the child knows to pick another medium.
    #[test]
    fn an_unpadded_probe_is_answered() {
        let mut graphics = TerminalGraphics::default();
        graphics.set_media_policy(GraphicsMediaPolicy::SHARED);
        let name = unpadded(b"/dev/shm/kitty-tty-graphics-protocol-2368549092");
        assert!(!name.len().is_multiple_of(4));
        let stream = format!("\x1b_Ga=q,f=24,t=t,s=1,v=1,S=47,i=2;{name}\x1b\\");
        let (_, commands) = scan_all(&mut GraphicsScanner::default(), stream.as_bytes());

        let outcome = graphics.apply(commands[0].clone(), context());
        assert_eq!(
            outcome.response.as_deref(),
            Some(&b"\x1b_Gi=2;ENOTSUPP:file transmission\x1b\\"[..])
        );
    }

    /// A payload that is not base64 used to drop the whole command, reply and all. It is answered
    /// under the id it names, and a bad chunk takes the rest of its run down with it.
    #[test]
    fn a_payload_that_is_not_base64_is_refused_out_loud() {
        let error = &b"\x1b_Gi=5;EINVAL:payload is not base64\x1b\\"[..];
        for decode in [true, false] {
            let mut scanner = GraphicsScanner::default();
            scanner.set_decode_payload(decode);
            let (_, commands) = scan_all(&mut scanner, b"\x1b_Ga=T,f=24,s=1,v=1,i=5;A\x1b\\");
            let mut graphics = TerminalGraphics::default();
            let outcome = graphics.apply(commands[0].clone(), context());
            assert_eq!(outcome.response.as_deref(), Some(error), "decode={decode}");
            assert_eq!(outcome.advance, None, "decode={decode}");
            assert!(!graphics.has_images(), "decode={decode}");
        }

        let (_, quiet) = scan_all(
            &mut GraphicsScanner::default(),
            b"\x1b_Ga=T,q=2,f=24,s=1,v=1,i=5;!!!!\x1b\\",
        );
        let outcome = TerminalGraphics::default().apply(quiet[0].clone(), context());
        assert_eq!(outcome.response, None, "q=2 still hears nothing");

        let mut graphics = TerminalGraphics::default();
        let head = BASE64.encode(vec![0x40u8; 30 * 40 * 3]);
        let mut stream = format!("\x1b_Ga=T,f=24,s=30,v=40,i=5,m=1;{head}\x1b\\").into_bytes();
        stream.extend_from_slice(b"\x1b_Gm=0;A\x1b\\");
        let (_, commands) = scan_all(&mut GraphicsScanner::default(), &stream);
        assert_eq!(
            graphics.apply(commands[0].clone(), context()).response,
            None
        );
        let outcome = graphics.apply(commands[1].clone(), context());
        assert_eq!(
            outcome.response.as_deref(),
            Some(error),
            "under the run's id"
        );
        assert!(graphics.pending.is_none(), "the run is abandoned");
        assert!(!graphics.has_images());
    }

    /// The chunks after a bad one carry only `m=`, so they look like the start of a new
    /// transmission. They belong to the abandoned run, up to and including its `m=0`, and must be
    /// swallowed rather than stored or answered.
    #[test]
    fn a_bad_chunk_swallows_the_rest_of_its_run() {
        let error = &b"\x1b_Gi=5;EINVAL:payload is not base64\x1b\\"[..];
        let piece = BASE64.encode(vec![0x40u8; 30 * 20 * 3]);
        for bad_at in [0, 1] {
            let mut chunks = vec![
                format!("\x1b_Ga=T,f=24,s=30,v=40,i=5,m=1;{piece}\x1b\\"),
                format!("\x1b_Gm=1;{piece}\x1b\\"),
                format!("\x1b_Gm=0;{piece}\x1b\\"),
            ];
            chunks[bad_at] = if bad_at == 0 {
                "\x1b_Ga=T,f=24,s=30,v=40,i=5,m=1;A\x1b\\".to_owned()
            } else {
                "\x1b_Gm=1;A\x1b\\".to_owned()
            };
            chunks.push(String::from_utf8(rgb_command("a=T,i=6", 30, 40)).unwrap());
            let (_, commands) =
                scan_all(&mut GraphicsScanner::default(), chunks.concat().as_bytes());
            assert_eq!(commands.len(), 4);

            let mut graphics = TerminalGraphics::default();
            let outcomes: Vec<_> = commands
                .into_iter()
                .map(|command| graphics.apply(command, context()))
                .collect();
            let replies: Vec<_> = outcomes[..3]
                .iter()
                .filter_map(|outcome| outcome.response.as_deref())
                .collect();
            assert_eq!(replies, [error], "exactly one error, bad_at={bad_at}");
            assert!(
                outcomes[..3]
                    .iter()
                    .all(|outcome| outcome.advance.is_none()),
                "nothing from the abandoned run is placed, bad_at={bad_at}"
            );
            assert!(!graphics.images.contains_key(&5), "bad_at={bad_at}");
            assert!(graphics.pending.is_none() && !graphics.discarding_run);

            assert_eq!(
                outcomes[3].response.as_deref(),
                Some(&b"\x1b_Gi=6;OK\x1b\\"[..]),
                "the next transmission is its own, bad_at={bad_at}"
            );
            assert_eq!(outcomes[3].advance, Some((2, 3)));
        }
    }

    /// A later chunk may set `q=` for the rest of its run, so the chunk that fails - or the one that
    /// completes the run - decides whether the child hears about it.
    #[test]
    fn a_later_chunk_quietness_governs_the_run_report() {
        let piece = BASE64.encode(vec![0x40u8; 30 * 20 * 3]);
        let run = |first_quiet: u32, last: String| {
            let stream =
                format!("\x1b_Ga=T,f=24,s=30,v=40,i=5,q={first_quiet},m=1;{piece}\x1b\\{last}");
            let (_, commands) = scan_all(&mut GraphicsScanner::default(), stream.as_bytes());
            let mut graphics = TerminalGraphics::default();
            let first = graphics.apply(commands[0].clone(), context());
            assert_eq!(first.response, None, "a run is answered once, at its end");
            graphics.apply(commands[1].clone(), context()).response
        };

        assert_eq!(run(0, "\x1b_Gm=1,q=2;A\x1b\\".to_owned()), None);
        assert_eq!(
            run(2, "\x1b_Gm=1,q=1;A\x1b\\".to_owned()).as_deref(),
            Some(&b"\x1b_Gi=5;EINVAL:payload is not base64\x1b\\"[..]),
            "q=1 still hears failures, under the run's id"
        );
        assert_eq!(
            run(0, format!("\x1b_Gm=0,q=1;{piece}\x1b\\")),
            None,
            "q=1 on the completing chunk silences the success report"
        );
        assert_eq!(
            run(1, format!("\x1b_Gm=0;{piece}\x1b\\")),
            None,
            "a chunk without q= leaves the run's quietness alone"
        );
    }

    /// The size a screen that skips payloads works out must match what decoding would produce,
    /// and it must refuse exactly what the decoder refuses.
    #[test]
    fn the_counted_payload_length_agrees_with_the_decoder() {
        for payload in [
            "", "QQ", "QQ=", "QQ==", "QUI", "QUI=", "QUJD", "QUJDRA", "QUJDRA==", "Q", "Q===",
            "QQ===", "QUI==", "QU=I", "QUJD=", "QU!D", "AB", "AB==", "AAAAAB", "QR", "QUJ", "QUJ=",
            "QUJDR", "//", "/w", "//8", "+/8",
        ] {
            assert_eq!(
                base64_decoded_len(payload.as_bytes()),
                PAYLOAD_BASE64.decode(payload).ok().map(|bytes| bytes.len()),
                "{payload:?}"
            );
        }
    }

    #[test]
    fn a_source_rectangle_is_carried_to_the_renderer() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (_, commands) = scan_all(&mut scanner, &rgb_command("a=T,x=5,y=6,w=10,h=12", 30, 40));
        graphics.apply(commands[0].clone(), context());

        let visible = graphics.visible(0, 0, 24, 80, false);
        assert_eq!(
            visible[0].source_crop,
            Some(TerminalImageCrop {
                x: 5,
                y: 6,
                width: 10,
                height: 12,
            })
        );
        // The placement is sized from the crop, not from the whole image.
        assert_eq!((visible[0].rows, visible[0].cols), (1, 1));
    }

    #[test]
    fn a_large_unchunked_transmission_is_not_dropped() {
        // The protocol tells senders to chunk at 4096 base64 bytes, but plenty do not - anything
        // emitting raw pixels in one escape clears 64 KiB with a picture barely 300 cells wide.
        // Dropping those on the floor is indistinguishable, from the sender's side, from the
        // terminal not supporting graphics at all.
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        let (text, commands) = scan_all(&mut scanner, &rgb_command("a=T,i=1", 280, 160));

        assert!(
            text.is_empty(),
            "the escape must not leak into the grid stream"
        );
        assert_eq!(
            commands.len(),
            1,
            "a large single-escape transmit must survive scanning"
        );
        assert_eq!(
            graphics.apply(commands[0].clone(), context()).advance,
            Some((8, 28))
        );
    }

    #[test]
    fn a_truncated_raw_payload_is_reported_rather_than_drawn() {
        let mut graphics = TerminalGraphics::default();
        let mut scanner = GraphicsScanner::default();
        // Claims 30x40 RGB but sends one pixel.
        let payload = BASE64.encode([1u8, 2, 3]);
        let (_, commands) = scan_all(
            &mut scanner,
            format!(
                "\x1b_Ga=T,f=24,s=30,v=40,t=d;{payload}\x1b\\\
                 \x1b_Ga=T,i=7,f=24,s=30,v=40,t=d;{payload}\x1b\\"
            )
            .as_bytes(),
        );

        // As in Kitty, a command that names no image gets no report, which a shell would read as
        // typed input.
        let unnamed = graphics.apply(commands[0].clone(), context());
        assert_eq!(unnamed.response, None);
        let outcome = graphics.apply(commands[1].clone(), context());
        let response = String::from_utf8(outcome.response.expect("a refusal is reported")).unwrap();
        assert!(
            response.starts_with("\x1b_Gi=7;EINVAL"),
            "unexpected report: {response}"
        );
        assert!(graphics.visible(0, 0, 24, 80, false).is_empty());
    }
}
