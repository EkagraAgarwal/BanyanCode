//! The parser against a slow one that is easy to check by eye, and its speed on large events.

use std::hint::black_box;
use std::time::{Duration, Instant};

use super::Parser;

/// Follows the event stream specification on a whole text at once.
fn reference(stream: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(stream).replace("\r\n", "\n").replace('\r', "\n");
    let Some((complete, _)) = text.rsplit_once('\n') else { return Vec::new() };
    let mut events = Vec::new();
    let mut data: Vec<&str> = Vec::new();
    for line in complete.split('\n') {
        match line.split_once(':').unwrap_or((line, "")) {
            ("", "") if line.is_empty() => {
                if !data.is_empty() {
                    events.push(data.join("\n"));
                }
                data.clear();
            }
            ("data", value) => data.push(value.strip_prefix(' ').unwrap_or(value)),
            _ => {}
        }
    }
    events
}

struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }
}

#[test]
fn agrees_with_a_simple_parser_on_random_streams() {
    let pieces: [&[u8]; 16] = [
        b"data: ",
        b"data:",
        b"data",
        b"event: x",
        b": note",
        b":",
        b" ",
        b"\n",
        b"\n",
        b"\r\n",
        b"\r",
        b"\n\n",
        "\u{e9}\u{1F333}".as_bytes(),
        b"\xf0\x9f",
        b"{\"id\":1}",
        &[b'x'; 150],
    ];
    for seed in 1..4000 {
        let mut random = Random(seed);
        let count = random.below(40);
        let stream: Vec<u8> = (0..count).flat_map(|_| pieces[random.below(pieces.len())]).copied().collect();
        let mut parser = Parser::default();
        let mut events = Vec::new();
        let mut rest = stream.as_slice();
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(1 + random.below(rest.len().min(200)));
            events.extend(parser.push(chunk));
            rest = tail;
        }
        assert_eq!(events, reference(&stream), "seed {seed}: {}", String::from_utf8_lossy(&stream));
    }
}

/// `cargo test --release -p banyan-client --lib -- --ignored --nocapture parser_speed`
#[test]
#[ignore = "prints timings"]
fn parser_speed() {
    let text = "crates/app/src/state.rs:120: let value = 1; // seen\\n".repeat(20) + "\u{2713} caf\u{e9} \u{1F333}\\n";
    for (name, events, size) in [("small events", 1_000, 1_100), ("1 MB event", 4, 1 << 20), ("5 MB event", 1, 5 << 20)]
    {
        let stream = format!("data: {{\"text\":\"{}\"}}\n\n", text.repeat(size / text.len())).repeat(events);
        let best = (0..40).map(|_| {
            let mut parser = Parser::default();
            let started = Instant::now();
            for chunk in stream.as_bytes().chunks(16 * 1024) {
                black_box(parser.push(chunk));
            }
            started.elapsed()
        });
        let best = best.min().unwrap_or(Duration::ZERO);
        let speed = stream.len() as f64 / best.as_secs_f64() / 1e6;
        println!("{name}: {:.3} ms, {speed:.0} MB/s", best.as_secs_f64() * 1e3);
    }
}
