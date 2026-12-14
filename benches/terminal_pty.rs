//! Unix PTY transport, independent of the selected terminal emulator. See docs/perf.md.
#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() {
    if std::env::args().any(|arg| arg == "--worker") {
        unix::worker();
    } else if std::env::args().any(|arg| arg == "--bench") {
        unix::measure();
    }
}

#[cfg(unix)]
mod unix {
    use std::io::{Read, Write};
    use std::os::fd::AsFd;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    use tui_lipan::{TerminalPty, TerminalPtyConfig, TerminalPtyEvent};

    const LINES: usize = 2 * 1024 * 1024;
    const BULK: usize = 64 * 1024 * 1024;
    const ECHO: &[u8] = "界".as_bytes();

    pub(super) fn worker() {
        // Avoid the buffering of stdout. Each key gets a separate three-byte write.
        let mut output =
            std::fs::File::from(std::io::stdout().as_fd().try_clone_to_owned().unwrap());
        let lines = b"abcdefg\n".repeat(1024);
        output.write_all(b"!").unwrap();
        for byte in std::io::stdin().lock().bytes() {
            match byte.unwrap() {
                b'x' => output.write_all(ECHO).unwrap(),
                b'l' => {
                    for _ in 0..LINES / 1024 {
                        output.write_all(&lines).unwrap();
                    }
                }
                b'b' => {
                    for _ in 0..BULK / 8192 {
                        output.write_all(&[b'a'; 8192]).unwrap();
                    }
                }
                b'q' => return,
                _ => unreachable!(),
            }
        }
    }

    fn usage() -> (u64, u64) {
        let mut value = std::mem::MaybeUninit::uninit();
        // SAFETY: getrusage fills this writable struct on success.
        assert_eq!(
            unsafe { libc::getrusage(libc::RUSAGE_SELF, value.as_mut_ptr()) },
            0
        );
        // SAFETY: checked success above.
        let value = unsafe { value.assume_init() };
        let us = |t: libc::timeval| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64;
        (
            us(value.ru_utime) + us(value.ru_stime),
            value.ru_nvcsw as u64,
        )
    }

    pub(super) fn measure() {
        let (tx, rx) = channel();
        let pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh")
                .arg("-c")
                .arg("stty raw -echo opost onlcr && exec \"$0\" --worker")
                .arg(std::env::current_exe().unwrap().to_str().unwrap()),
            move |event| {
                let _ = tx.send((Instant::now(), event));
            },
        )
        .unwrap();
        let next = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(next().1, TerminalPtyEvent::Output(data) if &*data == b"!"));
        for (case, input, expected, rounds, write_size) in [
            ("key", b"x".as_slice(), ECHO.to_vec(), 2048, 1),
            ("burst", b"xxxxxxxx", ECHO.repeat(8), 1024, 8),
            ("split", b"xxxxxxxx", ECHO.repeat(8), 1024, 1),
            ("lines", b"l", b"abcdefg\r\n".repeat(LINES), 1, 1),
            ("bulk", b"b", vec![b'a'; BULK], 1, 1),
        ] {
            let mut durations = Vec::with_capacity(rounds);
            let mut events = 0;
            let (cpu, switches) = usage();
            let start = Instant::now();
            for _ in 0..rounds {
                let sent = Instant::now();
                for chunk in input.chunks(write_size) {
                    pty.write(chunk).unwrap();
                }
                let mut pending = expected.as_slice();
                while !pending.is_empty() {
                    let (time, TerminalPtyEvent::Output(bytes)) = next() else {
                        panic!("expected PTY output");
                    };
                    events += 1;
                    pending = pending.strip_prefix(&*bytes).expect("corrupt PTY stream");
                    if pending.is_empty() {
                        durations.push(time.duration_since(sent).as_nanos());
                    }
                }
            }
            let wall = start.elapsed().as_micros();
            let (after_cpu, after_switches) = usage();
            durations.sort_unstable();
            let percentile = |p: usize| durations[(p * rounds).div_ceil(100) - 1];
            println!(
                "{case} rounds={rounds} bytes={} events={events} wall_us={wall} cpu_us={} voluntary={} p50_ns={} p95_ns={} p99_ns={}",
                rounds * expected.len(),
                after_cpu - cpu,
                after_switches - switches,
                percentile(50),
                percentile(95),
                percentile(99)
            );
        }
        pty.write(b"q").unwrap();
        assert!(matches!(next().1, TerminalPtyEvent::Exited(0)));
    }
}
