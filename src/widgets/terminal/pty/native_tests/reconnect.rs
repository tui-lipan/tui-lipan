//! A long-lived PTY server and two clients with independent address spaces.
use super::{Session, TerminalEngineKind, TerminalScreen, encode_paste};
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use crate::widgets::terminal::key_event_to_bytes;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CLIENT: &str = "TUI_LIPAN_TEST_RECONNECT_ADDR";
const TIMEOUT: Duration = Duration::from_secs(30);

fn configure(stream: &TcpStream) {
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
}

fn client(address: SocketAddr) {
    assert!(address.ip().is_loopback());
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
    configure(&stream);
    let mut len = [0; 4];
    stream.read_exact(&mut len).unwrap();
    let len = u32::from_be_bytes(len) as usize;
    assert!(len <= 1024 * 1024);
    let mut replay = vec![0; len];
    stream.read_exact(&mut replay).unwrap();
    let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 18, 64, 50);
    screen.process_bytes(&replay);

    if !screen.has_images() {
        assert!(screen.snapshot().contains("READY"));
        let modes = screen.key_modes();
        let key = KeyEvent::new(KeyCode::Char('k'), KeyMods::NONE);
        stream
            .write_all(&key_event_to_bytes(key, modes).unwrap())
            .unwrap();
        stream.write_all(&encode_paste("-paste\r", modes)).unwrap();
        return;
    }
    assert!(screen.snapshot().contains("ACK-k-paste-18 64"));
    check_image(&mut screen);
    stream.write_all(b"again\r").unwrap();
    stream.shutdown(Shutdown::Write).unwrap();
    let mut live = [0; 128];
    loop {
        let count = stream.read(&mut live).unwrap();
        if count == 0 {
            break;
        }
        screen.process_bytes(&live[..count]);
    }
    assert!(screen.snapshot().contains("DONE-again"));
    check_image(&mut screen);
}

fn check_image(screen: &mut TerminalScreen) {
    let snapshot = screen.render_snapshot();
    assert_eq!(snapshot.images.len(), 1);
    let image = &snapshot.images[0];
    assert_eq!((image.row, image.col, image.rows, image.cols), (9, 4, 2, 3));
    let pixels = image.image.pixels().unwrap().to_rgb8();
    assert_eq!(pixels.dimensions(), (2, 1));
    assert_eq!(pixels.as_raw(), &[255, 0, 0, 0, 255, 0]);
}

fn attach(listener: &TcpListener, session: &mut Session, expected: &[u8], follow: bool) {
    let address = listener.local_addr().unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let exe = std::env::current_exe().unwrap();
    let accepted = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let child = scope.spawn(|| {
            let output = Command::new(&exe)
                .args([
                    "--exact",
                    &format!("{module}::native_pty_reconnect"),
                    "--nocapture",
                ])
                .env(CLIENT, address.to_string())
                .output();
            // Wake accept even if the client couldn't launch or the test filter matched nothing.
            if !accepted.load(Ordering::Acquire) {
                let _ = TcpStream::connect_timeout(&address, TIMEOUT);
            }
            let output = output.unwrap();
            assert!(output.status.success(), "{output:?}");
        });
        let (mut stream, _) = listener.accept().unwrap();
        accepted.store(true, Ordering::Release);
        configure(&stream);
        let replay = session.screen.export_replay_bytes();
        stream
            .write_all(&(replay.len() as u32).to_be_bytes())
            .unwrap();
        stream.write_all(&replay).unwrap();
        let mut input = Vec::new();
        (&mut stream).take(64).read_to_end(&mut input).unwrap();
        assert_eq!(input, expected);
        if follow {
            session.pty.write(&input).unwrap();
            session.wait_for(None, &mut stream);
        }
        drop(stream);
        child.join().unwrap();
        if !follow {
            // The producer runs through the gap between the two connections.
            session.pty.write(&input).unwrap();
        }
    });
}

#[test]
fn native_pty_reconnect() {
    if let Ok(address) = std::env::var(CLIENT) {
        return client(address.parse().unwrap());
    }
    const IMAGE: &str =
        "\x1b7\x1b[10;5H\x1b_Ga=T,f=24,s=2,v=1,i=7,q=2,C=1,c=3,r=2;/wAAAP8A\x1b\\\x1b8";
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut session = Session::start(IMAGE);
    attach(&listener, &mut session, b"k-paste\r", false);
    session.wait_for(Some("ACK-k-paste-18 64"), std::io::sink());
    // Unix sends the Kitty APC through the PTY. ConPTY can translate the
    // shell's output, so exercise replay from the server's VT boundary there.
    #[cfg(windows)]
    session.screen.process_bytes(IMAGE.as_bytes());
    check_image(&mut session.screen);
    attach(&listener, &mut session, b"again\r", true);
    assert!(session.screen.snapshot().contains("DONE-again"));
}
