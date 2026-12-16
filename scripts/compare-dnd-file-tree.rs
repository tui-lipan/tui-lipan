// The launcher supplies both revisions of the private modules.
use new_dnd::base64 as new_codec;
use old_dnd::base64 as old_codec;
use std::{hint::black_box, time::Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};

fn compare(label: &str, operations: usize, mut run: impl FnMut(bool)) {
    let mut samples = [Vec::new(), Vec::new()];
    for round in 0..17 {
        for side in [round % 2, (round + 1) % 2] {
            let start = Instant::now();
            run(side == 0);
            let ns = start.elapsed().as_nanos() as f64 / operations as f64;
            if round >= 2 {
                samples[side].push(ns);
            }
        }
    }
    let [old, new] = samples.map(|mut times| {
        times.sort_by(f64::total_cmp);
        times[7]
    });
    println!(
        "{label:40} {old:9.1} ns -> {new:9.1} ns  {:5.1}x",
        old / new
    );
}

fn decode(size: usize) {
    let bytes: Vec<_> = (0..size).map(|i| (i * 137) as u8).collect();
    let input = STANDARD_NO_PAD.encode(&bytes);
    let mut out = Vec::with_capacity(size);
    for chunk in [input.len(), 47, 1] {
        let label = format!("Base64 {} bytes, chunk {chunk}", input.len());
        let count = 300_000 / size;
        macro_rules! message {
            ($codec:ident) => {{
                out.clear();
                let mut decoder = $codec::Decoder::default();
                for piece in black_box(input.as_bytes()).chunks(chunk) {
                    decoder.push(piece, &mut out).unwrap();
                }
                decoder.finish(&mut out).unwrap();
                black_box(&out);
            }};
        }
        message!(old_codec);
        assert_eq!(out, bytes);
        message!(new_codec);
        assert_eq!(out, bytes);
        compare(&label, count, |old| {
            for _ in 0..count {
                if old {
                    message!(old_codec);
                } else {
                    message!(new_codec);
                }
            }
        });
    }
}

fn write_stream(size: usize) {
    let bytes: Vec<_> = (0..size).map(|i| (i * 137) as u8).collect();
    for chunk in [size, 47] {
        let label = format!("Write OSC 72 {size} bytes, chunk {chunk}");
        let count = 300_000 / size;
        let mut out = Vec::new();
        macro_rules! send {
            ($dnd:ident) => {{
                out.clear();
                let mut stream =
                    $dnd::stream::DataStreamWriter::new($dnd::wire::Metadata::of(b'r'));
                for piece in black_box(&bytes).chunks(chunk) {
                    stream.write(piece, &mut out);
                }
                stream.finish(&mut out);
                black_box(&out);
            }};
        }
        send!(old_dnd);
        let expected = out.clone();
        send!(new_dnd);
        assert_eq!(out, expected);
        compare(&label, count, |old| {
            for _ in 0..count {
                if old {
                    send!(old_dnd);
                } else {
                    send!(new_dnd);
                }
            }
        });
    }
}

fn paths(root: &str) {
    let before = old_paths::ProvidedPath::root(root);
    let after = new_paths::ProvidedPath::root(root);
    let inputs = [
        "src/widgets/file_tree/component.rs",
        "src/../Cargo.toml",
        r"..\sibling",
        "README.md",
        "../outside/root",
        "目录/文档/笔记.md",
    ];
    for input in inputs {
        let old = before.resolve(input);
        let new = after.resolve(input);
        assert_eq!(
            old.as_ref().map(|p| p.as_str()),
            new.as_ref().map(|p| p.as_str()),
            "{root} {input}",
        );
    }
    compare(root, 1000 * inputs.len(), |old| {
        for _ in 0..1000 {
            for input in black_box(inputs) {
                macro_rules! walk {
                    ($base:ident) => {
                        if let Some(path) = $base.resolve(input) {
                            black_box(path.parent());
                            black_box(path.file_name());
                            black_box(path.strip_prefix(&$base));
                        }
                    };
                }
                if old {
                    walk!(before);
                } else {
                    walk!(after);
                }
            }
        }
    });
}

fn main() {
    for size in [48, 768, 3072, 65536] {
        decode(size);
        write_stream(size);
    }
    for root in [
        "/home/user/remote/repo",
        r"C:\home\user\repo",
        r"\\server\share\repo",
        r"\\?\C:\src\project",
    ] {
        paths(root);
    }
}
