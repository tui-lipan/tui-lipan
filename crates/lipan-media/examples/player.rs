//! cargo run -p lipan-media --example player -- movie.mkv [music.wav]
//! Starts muted. Press M to enable sound.
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use lipan_media::{
    AudioMix, MediaError, MediaPlayer, PlaybackState, TimelineView, VideoFrame, VideoView, Waveform,
};
use tui_lipan::prelude::*;
use tui_lipan::{CancellationToken, CommandLink};

const SPEED_STEPS: [f64; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];

struct Player {
    path: PathBuf,
    track: Option<PathBuf>,
}

enum Action {
    Toggle,
    Back,
    Forward,
    Seek(Duration),
    Rewind,
    Loop,
    Nudge(bool),
    MarkStart,
    LoopFromMark,
    ClearRegion,
    Speed(i8),
    ResetSpeed,
    Mute,
    Presented,
}

struct Display {
    status: String,
    region: String,
    position: Duration,
    duration: Duration,
    loop_region: Option<Range<Duration>>,
    waveform: Option<Waveform>,
    frame: Option<VideoFrame>,
    label: &'static str,
}

#[derive(Default)]
struct State {
    actions: Option<Sender<Action>>,
    display: Option<Display>,
    scrub: Option<Duration>,
    cells: bool,
}

enum Message {
    Frame(std::result::Result<Display, MediaError>),
    Scrub(Duration),
    Seek(Duration),
}

fn clock(time: Duration) -> String {
    format!("{:02}:{:02}", time.as_secs() / 60, time.as_secs() % 60)
}

/// Millisecond times for placing the ends of a region.
fn precise(time: Duration) -> String {
    format!("{}.{:03}", clock(time), time.subsec_millis())
}

fn step_speed(current: f64, delta: i8) -> f64 {
    let idx = SPEED_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - current).abs().total_cmp(&(*b - current).abs()))
        .map_or(3, |(i, _)| i);
    let next = (idx as isize + isize::from(delta)).clamp(0, (SPEED_STEPS.len() - 1) as isize);
    SPEED_STEPS[next as usize]
}

struct WaveformTask {
    cancel: Arc<AtomicBool>,
    rx: Receiver<Waveform>,
    handle: Option<JoinHandle<()>>,
}

impl WaveformTask {
    fn spawn(path: PathBuf, bins: usize, token: CancellationToken) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::Builder::new()
            .name("lipan-waveform".into())
            .spawn(move || {
                if let Ok(Some(wave)) = Waveform::extract_cancellable(path, bins, || {
                    flag.load(Ordering::Relaxed) || token.is_cancelled()
                }) {
                    let _ = tx.send(wave);
                }
            })
            .ok();
        Self { cancel, rx, handle }
    }

    fn try_recv(&self) -> Option<Waveform> {
        self.rx.try_recv().ok()
    }
}

impl Drop for WaveformTask {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn playback(
    path: PathBuf,
    track: Option<PathBuf>,
    actions: Receiver<Action>,
    link: &CommandLink<Message>,
) -> std::result::Result<(), MediaError> {
    let mut player = MediaPlayer::open(&path)?;
    let mut muted = true;
    let mut mark = Duration::ZERO;
    let mut note = String::new();
    let mix = match track {
        Some(track) => AudioMix::new(60).track(track, 40),
        None => AudioMix::new(100),
    }
    .volume(30);

    // Extract the waveform asynchronously and reap FFmpeg if playback exits or fails early.
    let wave_task = player
        .has_audio()
        .then(|| WaveformTask::spawn(path, 240, link.cancellation_token()));
    let mut waveform: Option<Waveform> = None;

    player.play()?;
    let mut ready = true;
    let mut dirty = true;
    while !link.is_cancelled() {
        if waveform.is_none()
            && let Some(wave) = wave_task.as_ref().and_then(WaveformTask::try_recv)
        {
            waveform = Some(wave);
            dirty = true;
        }
        let had_frame = player.frame().is_some();
        let was_playing = player.state() == PlaybackState::Playing;
        player.tick()?;
        dirty |= was_playing || had_frame != player.frame().is_some();
        if ready && dirty {
            let sync_note = player
                .audio_sync()
                .map(|sync| format!("  sync {:+}ms", sync.drift_ms()))
                .unwrap_or_default();
            let display = Display {
                status: format!(
                    "{:?}  {} / {}  {:.2}×  {}  {}{}",
                    player.state(),
                    precise(player.position()),
                    clock(player.duration()),
                    player.speed(),
                    if muted { "Muted" } else { "Sound" },
                    if player.looping() { "Loop" } else { "Once" },
                    sync_note
                ),
                region: match player.loop_region() {
                    _ if !note.is_empty() => note.clone(),
                    Some(r) => format!("A–B {}–{} • X clear", precise(r.start), precise(r.end)),
                    None => "A start • B loop • ,/. step • [/] speed • 0 reset".into(),
                },
                position: player.position(),
                duration: player.duration(),
                loop_region: player.loop_region(),
                waveform: waveform.clone(),
                frame: player.frame().cloned(),
                label: if player.has_video() {
                    "Video"
                } else {
                    "Audio only"
                },
            };
            if !link.send_if_not_cancelled(Message::Frame(Ok(display))) {
                break;
            }
            // Only one snapshot may be waiting in the UI queue.
            ready = false;
            dirty = false;
        }
        let step = Duration::from_secs(5);
        let interval = Duration::from_millis(if player.needs_tick() { 32 } else { 250 });
        // One sampled picture, for placing the ends of a region.
        let picture = Duration::from_secs(1) / 24;
        let mut action = actions.recv_timeout(interval);
        if matches!(action, Ok(Action::Presented)) {
            ready = true;
            action = actions.recv_timeout(interval);
        }
        if !matches!(action, Err(_) | Ok(Action::Presented)) {
            note.clear();
        }
        match action {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) | Ok(Action::Presented) => continue,
            Ok(Action::Toggle) if player.state() == PlaybackState::Playing => player.pause(),
            Ok(Action::Toggle) => player.play()?,
            Ok(Action::Loop) => player.set_looping(!player.looping()),
            Ok(Action::Rewind) => {
                player.seek(player.loop_region().map_or(Duration::ZERO, |r| r.start))?;
            }
            Ok(Action::Seek(target)) => player.seek(target)?,
            Ok(Action::Nudge(forward)) => {
                player.pause();
                let position = player.position();
                player.seek(if forward {
                    position.saturating_add(picture)
                } else {
                    position.saturating_sub(picture)
                })?;
            }
            Ok(Action::MarkStart) => {
                mark = player.position();
                player.set_loop_region(None)?;
                note = format!("A {} • B loop to here • ,/. step", precise(mark));
            }
            Ok(Action::LoopFromMark) => {
                match player.set_loop_region(Some(mark..player.position())) {
                    Err(MediaError::InvalidRegion) => note = "B must follow A by 250 ms".into(),
                    result => result?,
                }
            }
            Ok(Action::ClearRegion) => player.set_loop_region(None)?,
            Ok(Action::Speed(delta)) => {
                player.set_speed(step_speed(player.speed(), delta))?;
            }
            Ok(Action::ResetSpeed) => player.set_speed(1.0)?,
            Ok(Action::Back) => player.seek(player.position().saturating_sub(step))?,
            Ok(Action::Forward) => player.seek(player.position().saturating_add(step))?,
            Ok(Action::Mute) => {
                muted = !muted;
                player.set_audio((!muted).then(|| mix.clone()))?;
            }
        }
        dirty = true;
    }
    Ok(())
}

impl Component for Player {
    type Properties = ();
    type State = State;
    type Message = Message;

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let (sender, actions) = mpsc::channel();
        ctx.state.actions = Some(sender);
        let path = self.path.clone();
        let track = self.track.clone();
        Update::command_only(ctx.link().command(move |link| {
            if let Err(error) = playback(path, track, actions, &link) {
                link.send(Message::Frame(Err(error)));
            }
        }))
    }

    fn unmount(&mut self, ctx: &mut Context<Self>) {
        ctx.state.actions = None;
    }

    fn update(&mut self, msg: Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Message::Frame(result) => {
                ctx.state.display = Some(result.unwrap_or_else(|error| Display {
                    status: error.to_string(),
                    region: String::new(),
                    position: Duration::ZERO,
                    duration: Duration::ZERO,
                    loop_region: None,
                    waveform: None,
                    frame: None,
                    label: "Playback failed",
                }));
                if let Some(tx) = &ctx.state.actions {
                    let _ = tx.send(Action::Presented);
                }
                Update::render()
            }
            Message::Scrub(target) => {
                ctx.state.scrub = Some(target);
                Update::render()
            }
            Message::Seek(target) => {
                ctx.state.scrub = None;
                if let Some(tx) = &ctx.state.actions {
                    let _ = tx.send(Action::Seek(target));
                }
                Update::render()
            }
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        let action = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                ctx.quit();
                return KeyUpdate::handled(Update::none());
            }
            KeyCode::Char('c') => {
                ctx.state.cells = !ctx.state.cells;
                return KeyUpdate::handled(Update::render());
            }
            KeyCode::Char(' ') => Action::Toggle,
            KeyCode::Left => Action::Back,
            KeyCode::Right => Action::Forward,
            KeyCode::Home => Action::Rewind,
            KeyCode::Char('l') => Action::Loop,
            KeyCode::Char(',') => Action::Nudge(false),
            KeyCode::Char('.') => Action::Nudge(true),
            KeyCode::Char('a') => Action::MarkStart,
            KeyCode::Char('b') => Action::LoopFromMark,
            KeyCode::Char('x') => Action::ClearRegion,
            KeyCode::Char('[') => Action::Speed(-1),
            KeyCode::Char(']') => Action::Speed(1),
            KeyCode::Char('0') => Action::ResetSpeed,
            KeyCode::Char('m') => Action::Mute,
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        ctx.state.scrub = None;
        if let Some(tx) = &ctx.state.actions {
            let _ = tx.send(action);
        }
        KeyUpdate::handled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let Some(display) = &ctx.state.display else {
            return Text::new("Opening media…").into();
        };
        let area = ctx.viewport();
        let compact = area.w < 65;
        let timeline_rows = if display.waveform.is_some() && area.h >= 12 {
            3
        } else {
            1
        };
        let chrome_rows = timeline_rows + if compact { 4 } else { 3 };
        let shown_position = ctx.state.scrub.unwrap_or(display.position);
        let status = match ctx.state.scrub {
            Some(target) => format!("{}  → {}", display.status, precise(target)),
            None => display.status.clone(),
        };
        let mut body = VStack::new()
            .child(
                VideoView::new(display.frame.as_ref())
                    .size(area.w, area.h.saturating_sub(chrome_rows).max(1))
                    .alt(display.label)
                    .cells(ctx.state.cells)
                    .automation_id("picture"),
            )
            .child(
                TimelineView::new(shown_position, display.duration)
                    .waveform(display.waveform.as_ref())
                    .loop_region(display.loop_region.clone())
                    .size(area.w, timeline_rows)
                    .label("Playback timeline")
                    .on_scrub(ctx.link().callback(Message::Scrub))
                    .on_seek(ctx.link().callback(Message::Seek))
                    .automation_id("timeline"),
            )
            .child(Text::new(status));
        if compact {
            body = body
                .child(Text::new("Space play/pause • Click/drag or ←/→ seek"))
                .child(Text::new("[/] speed • L loop • M mute • C cells • Q quit"));
        } else {
            body = body.child(Text::new(
                "Space play/pause • Click/drag or ←/→ seek • [/] speed • L loop • M mute • C cells • Q quit",
            ));
        }
        body.child(Text::new(display.region.clone())).into()
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next() else {
        eprintln!("Usage: player <media file> [additional soundtrack]");
        return Ok(());
    };
    App::new()
        .mount(Player {
            path: path.into(),
            track: args.next().map(Into::into),
        })
        .run()
}
