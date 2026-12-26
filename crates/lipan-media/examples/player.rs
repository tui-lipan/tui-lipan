//! cargo run -p lipan-media --example player -- movie.mkv [music.wav]
//! Starts muted. Press M to enable sound.
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use lipan_media::{AudioMix, MediaError, MediaPlayer, PlaybackState, VideoFrame, VideoView};
use tui_lipan::CommandLink;
use tui_lipan::prelude::*;

struct Player {
    path: PathBuf,
    track: Option<PathBuf>,
}

enum Action {
    Toggle,
    Back,
    Forward,
    Rewind,
    Loop,
    Nudge(bool),
    MarkStart,
    LoopFromMark,
    ClearRegion,
    Mute,
    Presented,
}

struct Display {
    status: String,
    region: String,
    progress: f64,
    frame: Option<VideoFrame>,
    label: &'static str,
}

#[derive(Default)]
struct State {
    actions: Option<Sender<Action>>,
    display: Option<Display>,
    cells: bool,
}

type Message = std::result::Result<Display, MediaError>;

fn clock(time: Duration) -> String {
    format!("{:02}:{:02}", time.as_secs() / 60, time.as_secs() % 60)
}

/// Millisecond times for placing the ends of a region.
fn precise(time: Duration) -> String {
    format!("{}.{:03}", clock(time), time.subsec_millis())
}

fn playback(
    path: PathBuf,
    track: Option<PathBuf>,
    actions: Receiver<Action>,
    link: &CommandLink<Message>,
) -> std::result::Result<(), MediaError> {
    let mut player = MediaPlayer::open(path)?;
    let mut muted = true;
    let mut mark = Duration::ZERO;
    let mut note = String::new();
    let mix = match track {
        Some(track) => AudioMix::new(60).track(track, 40),
        None => AudioMix::new(100),
    }
    .volume(30);
    player.play()?;
    let mut ready = true;
    let mut dirty = true;
    while !link.is_cancelled() {
        let had_frame = player.frame().is_some();
        let was_playing = player.state() == PlaybackState::Playing;
        player.tick()?;
        dirty |= was_playing || had_frame != player.frame().is_some();
        if ready && dirty {
            let display = Display {
                status: format!(
                    "{:?}  {} / {}  {}  {}",
                    player.state(),
                    precise(player.position()),
                    clock(player.duration()),
                    if muted { "Muted" } else { "Sound" },
                    if player.looping() { "Loop" } else { "Once" }
                ),
                region: match player.loop_region() {
                    _ if !note.is_empty() => note.clone(),
                    Some(r) => format!("A–B {}–{} • X clear", precise(r.start), precise(r.end)),
                    None => "A start • B loop to here • ,/. step".into(),
                },
                progress: player.position().as_secs_f64() / player.duration().as_secs_f64(),
                frame: player.frame().cloned(),
                label: if player.has_video() {
                    "Video"
                } else {
                    "Audio only"
                },
            };
            if !link.send_if_not_cancelled(Ok(display)) {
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
                link.send(Err(error));
            }
        }))
    }

    fn unmount(&mut self, ctx: &mut Context<Self>) {
        ctx.state.actions = None;
    }

    fn update(&mut self, msg: Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.display = Some(msg.unwrap_or_else(|error| Display {
            status: error.to_string(),
            region: String::new(),
            progress: 0.0,
            frame: None,
            label: "Playback failed",
        }));
        if let Some(tx) = &ctx.state.actions {
            let _ = tx.send(Action::Presented);
        }
        Update::render()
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
            KeyCode::Char('m') => Action::Mute,
            _ => return KeyUpdate::unhandled(Update::none()),
        };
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
        let mut body = VStack::new()
            .child(
                VideoView::new(display.frame.as_ref())
                    .size(area.w, area.h.saturating_sub(if compact { 5 } else { 4 }))
                    .alt(display.label)
                    .cells(ctx.state.cells)
                    .automation_id("picture"),
            )
            .child(ProgressBar::new(display.progress).show_percentage(false))
            .child(Text::new(display.status.clone()));
        if compact {
            body = body
                .child(Text::new("Space play/pause • ←/→ seek"))
                .child(Text::new("L loop • M mute • C cells • Q quit"));
        } else {
            body = body.child(Text::new(
                "Space play/pause • ←/→ seek • L loop • M mute • C cells • Q quit",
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
