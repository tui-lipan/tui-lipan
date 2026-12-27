use super::*;

/// An audio timeline with no mix never spawns a process.
fn silent(duration: Duration) -> MediaPlayer {
    MediaPlayer::new(Source {
        path: PathBuf::new(),
        audio: true,
        video: false,
        duration,
    })
}

#[test]
fn clock_wraps_late_ticks_and_replay_starts_at_zero() {
    let mut player = silent(Duration::from_secs(2));
    player.play().unwrap();
    let start = player.last_tick.unwrap();
    player.tick_at(start + Duration::from_millis(750)).unwrap();
    player.pause();
    assert_eq!(player.position(), Duration::from_millis(750));
    player.tick_at(start + Duration::from_secs(10)).unwrap();
    assert_eq!(player.position(), Duration::from_millis(750));
    player.set_looping(true);
    player.play().unwrap();
    player
        .tick_at(player.last_tick.unwrap() + Duration::from_secs(5))
        .unwrap();
    assert_eq!(player.position(), Duration::from_millis(1750));
    assert_eq!(player.state(), PlaybackState::Playing);
    player.set_looping(false);
    player
        .tick_at(player.last_tick.unwrap() + Duration::from_secs(1))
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

#[test]
fn playback_speed_scales_clock_validates_bounds_and_works_with_regions() {
    let ms = Duration::from_millis;
    let mut player = silent(ms(10_000));
    assert_eq!(player.speed(), 1.0);

    for invalid in [0.0, -1.0, 0.24, 4.01, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            player.set_speed(invalid),
            Err(MediaError::InvalidSpeed)
        ));
    }
    assert_eq!(player.speed(), 1.0);

    // 2.0x speed advances media time twice as fast.
    player.set_speed(2.0).unwrap();
    assert_eq!(player.speed(), 2.0);
    player.play().unwrap();
    let t0 = player.last_tick.unwrap();
    player.tick_at(t0 + ms(500)).unwrap();
    assert_eq!(player.position(), ms(1000));

    // Changing to 0.5x mid-playback keeps prior position and halves subsequent rate.
    player.set_speed(0.5).unwrap();
    let t1 = player.last_tick.unwrap();
    player.tick_at(t1 + ms(1000)).unwrap();
    // Allow tiny wall time between tick_at and set_speed's internal tick().
    assert!(
        player.position() >= ms(1500) && player.position() < ms(1700),
        "pos={:?}",
        player.position()
    );

    // Pausing at 4.0x scales elapsed wall time cleanly.
    player.pause();
    player.seek(ms(1000)).unwrap();
    player.set_speed(4.0).unwrap();
    player.play().unwrap();
    let t2 = player.last_tick.unwrap();
    player.pause_at(t2 + ms(250));
    assert_eq!(player.position(), ms(2000));
    assert_eq!(player.state(), PlaybackState::Paused);

    // Loop regions wrap properly at non-unit speeds (0.25x and 2.0x).
    player.set_loop_region(Some(ms(1000)..ms(2000))).unwrap();
    assert_eq!(player.position(), ms(1000));
    player.set_speed(2.0).unwrap();
    player.play().unwrap();
    let t3 = player.last_tick.unwrap();
    // 750 ms wall * 2.0 = 1500 ms media -> wraps once into 1500 ms.
    player.tick_at(t3 + ms(750)).unwrap();
    assert_eq!(player.position(), ms(1500));
    assert_eq!(player.state(), PlaybackState::Playing);

    player.pause();
    player.set_speed(0.25).unwrap();
    player.play().unwrap();
    let t4 = player.last_tick.unwrap();
    player.tick_at(t4 + ms(800)).unwrap();
    assert_eq!(player.position(), ms(1700));
}

#[test]
fn region_repeats_on_the_clock_and_leaves_other_transport_rules_alone() {
    let ms = Duration::from_millis;
    let advance = |player: &mut MediaPlayer, time| {
        player.tick_at(player.last_tick.unwrap() + time).unwrap();
        player.position()
    };
    let mut player = silent(ms(5000));
    player.set_loop_region(Some(ms(1000)..ms(2000))).unwrap();
    assert_eq!(player.loop_region(), Some(ms(1000)..ms(2000)));
    assert_eq!(player.position(), ms(1000));
    assert_eq!(player.state(), PlaybackState::Paused);
    for invalid in [
        Range {
            start: ms(3000),
            end: ms(2000),
        },
        ms(1000)..ms(1249),
        ms(6000)..ms(7000),
    ] {
        assert!(matches!(
            player.set_loop_region(Some(invalid)),
            Err(MediaError::InvalidRegion)
        ));
    }
    assert_eq!(player.loop_region(), Some(ms(1000)..ms(2000)));

    // The end belongs to the next pass, and a stalled caller stays in time.
    player.play().unwrap();
    assert_eq!(advance(&mut player, ms(999)), ms(1999));
    assert_eq!(advance(&mut player, ms(1)), ms(1000));
    assert_eq!(advance(&mut player, ms(3700)), ms(1700));

    // Pausing after the end passed must not escape the region.
    player.pause_at(player.last_tick.unwrap() + ms(900));
    assert!(player.loop_region().unwrap().contains(&player.position()));
    player.play().unwrap();
    assert_eq!(
        advance(&mut player, ms(500)),
        ms(1500) - Duration::from_nanos(1)
    );

    // A lead-in enters the loop. Playing from the end or later runs out.
    player.seek(ms(500)).unwrap();
    assert_eq!(advance(&mut player, ms(1600)), ms(1100));
    player.seek(ms(2000)).unwrap();
    assert_eq!(advance(&mut player, ms(500)), ms(2500));
    assert_eq!(advance(&mut player, ms(2500)), ms(5000));
    assert_eq!(player.state(), PlaybackState::Ended);

    // A region up to the end of the file never reaches the ended state.
    player
        .set_loop_region(Some(ms(4000)..Duration::MAX))
        .unwrap();
    player.play().unwrap();
    assert_eq!(advance(&mut player, ms(1000)), ms(4000));
    player.set_loop_region(None).unwrap();
    assert_eq!(player.state(), PlaybackState::Playing);
    player.pause();
    player.play().unwrap();
    advance(&mut player, ms(1000));
    assert_eq!(player.state(), PlaybackState::Ended);
}

#[test]
fn region_marked_by_picture_steps_keeps_its_start_and_length() {
    let picture = Duration::from_secs(1) / 24;
    let ms = Duration::from_millis;
    let mut player = silent(ms(5000));
    // Six truncated steps are 249.999996 ms.
    player
        .set_loop_region(Some(Duration::ZERO..picture * 6))
        .unwrap();
    assert_eq!(player.loop_region(), Some(Duration::ZERO..ms(250)));

    let start = picture * 2;
    let mut region = |steps| {
        player.set_loop_region(Some(start..start + picture * steps))?;
        Ok::<_, MediaError>(player.loop_region().unwrap())
    };
    assert_eq!(region(6).unwrap(), start..start + ms(250));
    // Rounding 291.67 ms up would reach into the picture after the end.
    assert_eq!(region(7).unwrap(), start..start + ms(291));
    assert!(matches!(region(5), Err(MediaError::InvalidRegion)));

    // The margin must not push the end past the file, or it would never repeat.
    let end = start + picture * 6;
    let mut player = silent(end);
    player.set_loop_region(Some(start..end)).unwrap();
    player.play().unwrap();
    player
        .tick_at(player.last_tick.unwrap() + (end - start))
        .unwrap();
    assert_eq!(player.state(), PlaybackState::Playing);
    assert_eq!(player.position(), start);
}

fn wait_for_color(player: &mut MediaPlayer, at: Instant, channel: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        player.tick_at(at).unwrap();
        if player
            .frame()
            .is_some_and(|frame| frame.rgb()[channel] > 240)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "decoder did not return the expected picture"
        );
        std::thread::yield_now();
    }
}

fn generate_two_color_clip(path: &Path) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("color=red:s=64x32:r=8:d=1[r];color=blue:s=64x32:r=8:d=1[b];[r][b]concat=n=2:v=1:a=0")
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            "ffv1",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
#[ignore = "requires ffmpeg and ffprobe"]
fn plays_seeks_previews_and_discards_frames_from_the_previous_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("-two colors.mkv");
    generate_two_color_clip(&path);
    let mut player = MediaPlayer::open(path).unwrap();
    assert!(player.has_video() && player.has_audio());
    player.play().unwrap();
    // Pausing before the first tick must not strand the placeholder.
    player.pause();
    assert!(player.needs_tick());
    wait_for_color(&mut player, Instant::now(), 0);
    assert!(!player.needs_tick());
    player.play().unwrap();
    assert_eq!(player.frame().unwrap().dimensions(), (64, 32));
    assert!(player.frame().unwrap().rgb()[0] > 240);
    player.seek(Duration::from_millis(1250)).unwrap();
    assert_eq!(player.state(), PlaybackState::Playing);
    assert!(player.frame().is_none());
    let start = player.last_tick.unwrap();
    wait_for_color(&mut player, start, 2);
    player.pause();
    player.seek(Duration::ZERO).unwrap();
    wait_for_color(&mut player, Instant::now(), 0);
    assert_eq!(player.state(), PlaybackState::Paused);
    player.seek(Duration::MAX).unwrap();
    wait_for_color(&mut player, Instant::now(), 2);
    assert_eq!(player.state(), PlaybackState::Ended);
    player.set_looping(true);
    player.play().unwrap();
    player
        .tick_at(player.last_tick.unwrap() + player.duration())
        .unwrap();
    let start = player.last_tick.unwrap();
    wait_for_color(&mut player, start, 0);
    // Keep the decoder running across the color cut, with no seek or restart.
    wait_for_color(&mut player, start + Duration::from_millis(1200), 2);
    assert_eq!(player.position(), Duration::from_millis(1200));
}

#[test]
#[ignore = "requires ffmpeg and ffprobe"]
fn video_playback_respects_adjustable_speed_and_waveform_extraction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("speed.mkv");
    generate_two_color_clip(&path);

    let mut player = MediaPlayer::open(&path).unwrap();
    let wave = player.waveform(24).unwrap();
    assert_eq!(wave.len(), 24);
    assert!(
        wave.peaks().iter().all(|&p| (0.10..=0.20).contains(&p)),
        "expected uniform sine peaks (~0.125) across clip: {:?}",
        wave.peaks()
    );
    assert!(player.waveform(0).unwrap().is_empty());

    // At 2.0x, the cut from red (0..1s) to blue (1..2s) happens at 500 ms wall time.
    player.set_speed(2.0).unwrap();
    player.play().unwrap();
    let start = player.last_tick.unwrap();
    wait_for_color(&mut player, start, 0);
    wait_for_color(&mut player, start + Duration::from_millis(600), 2);
    assert_eq!(player.position(), Duration::from_millis(1200));

    // Paused seek preview still returns the exact target frame at 2.0x.
    player.pause();
    player.seek(Duration::from_millis(200)).unwrap();
    wait_for_color(&mut player, Instant::now(), 0);
    assert!(!player.needs_tick());

    // At 0.5x, 1200 ms of wall time is 600 ms of media (still red), and 2400 ms is blue.
    player.set_speed(0.5).unwrap();
    player.seek(Duration::ZERO).unwrap();
    player.play().unwrap();
    let start = player.last_tick.unwrap();
    wait_for_color(&mut player, start + Duration::from_millis(1200), 0);
    assert_eq!(player.position(), Duration::from_millis(600));
    wait_for_color(&mut player, start + Duration::from_millis(2400), 2);
    assert_eq!(player.position(), Duration::from_millis(1200));
}

#[test]
#[ignore = "requires ffmpeg and ffprobe"]
fn dummy_audio_syncs_playhead_supports_speed_and_regions_and_reaps() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synced.mkv");
    generate_two_color_clip(&path);

    let mut player = MediaPlayer::open(&path).unwrap();
    // Never open a real OS audio device in automated tests.
    player.use_dummy_audio();

    // Starts muted with no active audio sync.
    player.play().unwrap();
    player.tick().unwrap();
    assert!(player.audio_sync().is_none());

    // Enable dummy audio output and observe live playhead synchronization.
    player
        .set_audio(Some(AudioMix::new(80).volume(30)))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut observed = None;
    while Instant::now() < deadline {
        player.tick().unwrap();
        if let Some(sync) = player.audio_sync()
            && sync.playhead() >= Duration::from_millis(120)
        {
            observed = Some(sync);
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let sync = observed.expect("ffplay dummy sink did not report advancing playhead");
    assert!(
        sync.drift_ms().abs() <= 60,
        "steady-state drift too large: {sync:?}"
    );
    assert!(player.position() > Duration::ZERO);

    // Speed change while audible restarts the mix at 2.0x and keeps syncing.
    player.set_speed(2.0).unwrap();
    let before_pos = player.position();
    let speed_deadline = Instant::now() + Duration::from_secs(4);
    let mut resynced = false;
    while Instant::now() < speed_deadline {
        player.tick().unwrap();
        if let Some(sync) = player.audio_sync()
            && sync.playhead() >= Duration::from_millis(80)
            && player.position() > before_pos + Duration::from_millis(120)
        {
            resynced = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(resynced, "2.0x dummy audio did not advance and resync");

    // Buffered loop region with dummy audio stays inside the region.
    let region = Duration::from_millis(300)..Duration::from_millis(800);
    player.set_loop_region(Some(region.clone())).unwrap();
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(25));
        player.tick().unwrap();
        assert!(region.contains(&player.position()));
    }

    // Pause, mute, and stop clear audio sync and reap child processes cleanly.
    player.pause();
    assert!(player.audio_sync().is_none());
    player.stop();
    assert_eq!(player.position(), Duration::ZERO);
    assert_eq!(player.state(), PlaybackState::Paused);
}

#[test]
#[ignore = "requires ffmpeg and ffprobe"]
fn region_hands_over_to_a_waiting_decoder_and_never_shows_outside_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("three colors.mp4");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        // The region covers pictures 8 to 13. MP4 keeps their fractional times.
        .arg(
            "color=red:s=64x32:r=24:d=3,\
             drawbox=c=lime:t=fill:enable='between(n,8,13)',\
             drawbox=c=blue:t=fill:enable='gte(n,14)'",
        )
        .args(["-c:v", "ffv1"])
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let ms = Duration::from_millis;
    let mut player = MediaPlayer::open(path).unwrap();
    // Video-only file yields an empty waveform without error.
    assert!(player.waveform(32).unwrap().is_empty());
    let picture = Duration::from_secs(1) / 24;
    // Already inside the region, but with no picture after open or stop.
    for _ in 0..2 {
        player
            .set_loop_region(Some(Duration::ZERO..picture * 8))
            .unwrap();
        assert!(player.needs_tick(), "no preview was requested");
        wait_for_color(&mut player, Instant::now(), 0);
        assert_eq!(player.state(), PlaybackState::Paused);
        assert!(!player.needs_tick());
        player.stop();
    }
    player
        .set_loop_region(Some(picture * 8..picture * 14))
        .unwrap();
    assert_eq!(player.state(), PlaybackState::Paused);
    wait_for_color(&mut player, Instant::now(), 1);
    assert!(!player.needs_tick());

    player.play().unwrap();
    let start = player.last_tick.unwrap();
    for step in 0..75 {
        let at = start + ms(40) * step;
        player.tick_at(at).unwrap();
        assert!(player.next.is_some(), "no decoder waits for the next pass");
        let deadline = Instant::now() + Duration::from_secs(10);
        while player.frame().is_none() {
            assert!(Instant::now() < deadline, "no picture at {step}");
            std::thread::yield_now();
            player.tick_at(at).unwrap();
        }
        let rgb = player.frame().unwrap().rgb();
        assert!(
            rgb[0] < 16 && rgb[1] > 240 && rgb[2] < 16,
            "picture from outside at {step}"
        );
    }

    player.pause();
    assert!(player.next.is_none() && !player.needs_tick());
    player.seek(ms(2500)).unwrap();
    wait_for_color(&mut player, Instant::now(), 2);
    player.play().unwrap();
    let start = player.last_tick.unwrap();
    player.tick_at(start + ms(100)).unwrap();
    assert!(player.next.is_none());
    player.tick_at(start + ms(600)).unwrap();
    assert_eq!(player.state(), PlaybackState::Ended);
}
