//! A local byte stream in each direction. Resize markers travel in order
//! with output so the two VT parsers always see the same geometry.

use std::io::{self, Read, Write};
use tui_lipan::TerminalViewport;

pub enum Packet {
    Failed,
    Size(TerminalViewport),
    Data(Vec<u8>),
}

pub fn read(mut socket: impl Read) -> io::Result<Packet> {
    let mut word = [0; 4];
    socket.read_exact(&mut word)?;
    let len = u32::from_be_bytes(word) as usize;
    if len == u32::MAX as usize {
        return Ok(Packet::Failed);
    }
    if len == 0 {
        socket.read_exact(&mut word)?;
        let [a, b, c, d] = word;
        let cols = u16::from_be_bytes([a, b]);
        let rows = u16::from_be_bytes([c, d]);
        if cols == 0 || rows == 0 || u32::from(cols) * u32::from(rows) > 250_000 {
            return Err(io::Error::other("invalid terminal dimensions"));
        }
        Ok(Packet::Size(TerminalViewport { cols, rows }))
    } else {
        if len > 65536 {
            return Err(io::Error::other("oversized packet"));
        }
        let mut bytes = vec![0; len];
        socket.read_exact(&mut bytes)?;
        Ok(Packet::Data(bytes))
    }
}

pub fn failed(mut socket: impl Write) -> io::Result<()> {
    socket.write_all(&u32::MAX.to_be_bytes())
}

pub fn resize(mut socket: impl Write, size: TerminalViewport) -> io::Result<()> {
    let [a, b] = size.cols.to_be_bytes();
    let [c, d] = size.rows.to_be_bytes();
    socket.write_all(&[0, 0, 0, 0, a, b, c, d])
}

pub fn send(mut socket: impl Write, bytes: &[u8]) -> io::Result<()> {
    for chunk in bytes.chunks(65536) {
        socket.write_all(&(chunk.len() as u32).to_be_bytes())?;
        socket.write_all(chunk)?;
    }
    Ok(())
}
