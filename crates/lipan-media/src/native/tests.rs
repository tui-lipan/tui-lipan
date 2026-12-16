use super::*;

#[test]
fn clock_wraps_late_ticks_and_replay_starts_at_zero() {
    // A silent audio timeline avoids spawning a process.
    let mut player = MediaPlayer {
        source: Source {
            path: PathBuf::new(),
            audio: true,
            video: false,
            duration: Duration::from_secs(2),
        },
        position: Duration::ZERO,
        started: None,
        looping: false,
        mix: None,
        audio: None,
        video: None,
        frame: None,
    };
    player.play().unwrap();
    let start = player.started.unwrap();
    player.tick_at(start + Duration::from_millis(750)).unwrap();
    player.pause();
    assert_eq!(player.position(), Duration::from_millis(750));
    player.tick_at(start + Duration::from_secs(10)).unwrap();
    assert_eq!(player.position(), Duration::from_millis(750));
    player.set_looping(true);
    player.play().unwrap();
    player
        .tick_at(player.started.unwrap() + Duration::from_secs(5))
        .unwrap();
    assert_eq!(player.position(), Duration::from_millis(1750));
    assert_eq!(player.state(), PlaybackState::Playing);
    player.set_looping(false);
    player
        .tick_at(player.started.unwrap() + Duration::from_secs(1))
        .unwrap();
    assert_eq!(player.position(), player.duration());
    assert_eq!(player.state(), PlaybackState::Ended);
    player.play().unwrap();
    assert_eq!(player.position(), Duration::ZERO);
    player.seek(Duration::MAX).unwrap();
    assert_eq!(player.state(), PlaybackState::Ended);
    player.stop();
    assert_eq!(player.state(), PlaybackState::Paused);
    assert_eq!(player.position(), Duration::ZERO);
}

fn wait_for_picture(player: &mut MediaPlayer, at: Instant) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.frame().is_none() {
        assert!(Instant::now() < deadline, "decoder did not return a frame");
        player.tick_at(at).unwrap();
        std::thread::yield_now();
    }
}

#[test]
#[ignore = "requires ffmpeg and ffprobe"]
fn plays_seeks_previews_and_discards_frames_from_the_previous_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("-two colors.mkv");
    assert!(Command::new("ffmpeg").args(["-v","error","-f","lavfi","-i",
        "color=red:s=64x32:r=8:d=1[r];color=blue:s=64x32:r=8:d=1[b];[r][b]concat=n=2:v=1:a=0",
        "-f","lavfi","-i","sine=duration=2","-c:v","ffv1","-c:a","pcm_s16le"])
        .arg(&path).status().unwrap().success());
    let mut player = MediaPlayer::open(path).unwrap();
    assert!(player.has_video() && player.has_audio());
    player.play().unwrap();
    let start = player.started.unwrap();
    wait_for_picture(&mut player, start);
    assert_eq!(player.frame().unwrap().dimensions(), (64, 32));
    assert!(player.frame().unwrap().rgb()[0] > 240);
    player.seek(Duration::from_millis(1250)).unwrap();
    assert_eq!(player.state(), PlaybackState::Playing);
    assert!(player.frame().is_none());
    let start = player.started.unwrap();
    wait_for_picture(&mut player, start);
    assert!(player.frame().unwrap().rgb()[2] > 240);
    player.pause();
    player.seek(Duration::ZERO).unwrap();
    wait_for_picture(&mut player, Instant::now());
    assert!(player.frame().unwrap().rgb()[0] > 240);
    assert_eq!(player.state(), PlaybackState::Paused);
    player.seek(Duration::MAX).unwrap();
    wait_for_picture(&mut player, Instant::now());
    assert!(player.frame().unwrap().rgb()[2] > 240);
    assert_eq!(player.state(), PlaybackState::Ended);
    player.set_looping(true);
    player.play().unwrap();
    player
        .tick_at(player.started.unwrap() + player.duration())
        .unwrap();
    let start = player.started.unwrap();
    wait_for_picture(&mut player, start);
    assert!(player.frame().unwrap().rgb()[0] > 240);
}
